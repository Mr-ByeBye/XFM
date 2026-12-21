//! 虚拟身份随预览位置交接, 本地副本仅交给现有解码器.
use super::*;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use xfm_core::{DevicePreview, NetworkMode, tr};
use xfm_filesystem::virtual_file::{Cache, DeviceFile, LocalCopy, VirtualFile};
use xfm_platform::Platform;
use xfm_preview::{
    album::Album,
    thumbnails::{Quality, Tile},
};

mod playback;
pub(super) struct State {
    pub source: Option<DeviceFile>,
    pub active: Option<Arc<LocalCopy>>,
    platform: Arc<dyn Platform>,
    cache: Cache,
    stop: Option<Arc<AtomicBool>>,
    offline: bool,
    fallback: bool,
}
impl State {
    pub fn new(platform: Arc<dyn Platform>) -> Self {
        Self {
            platform,
            source: None,
            active: None,
            cache: Cache::default(),
            stop: None,
            offline: false,
            fallback: false,
        }
    }
    pub fn cancel(&mut self) {
        if let Some(c) = self.stop.take() {
            c.store(true, Ordering::Release)
        }
    }
    pub fn release(&mut self, clear: bool) {
        self.cancel();
        self.active = None;
        self.source = None;
        self.offline = false;
        self.fallback = false;
        if clear {
            self.cache.trim(0)
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel()
    }
}
pub(super) struct Gallery {
    pub files: Vec<DeviceFile>,
    pub prefs: DevicePreview,
    platform: Arc<dyn Platform>,
}
struct Guard(Arc<AtomicBool>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release)
    }
}
impl Gallery {
    pub fn request(
        &self,
        index: usize,
        edge: u32,
        cx: &mut Context<Preview>,
    ) -> Option<async_channel::Receiver<Option<Tile>>> {
        let (tx, rx) = async_channel::bounded(1);
        let source = self.files.get(index)?.clone();
        let api = self.platform.clone();
        let prefs = self.prefs;
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = Guard(cancel.clone());
        cx.spawn(async move |_, cx| {
            let _guard = guard;
            let stop = tx.clone();
            let job = cx.background_spawn(async move {
                for thumb in [true, false] {
                    if stop.is_closed() || cancel.load(Ordering::Acquire) {
                        return None;
                    }
                    if thumb && !prefs.thumbnails
                        || !thumb && source.object.bytes.is_none_or(|n| n > limit(prefs))
                    {
                        continue;
                    }
                    let Ok(tmp) = LocalCopy::create(source.clone(), &*api, cancel.clone(), thumb)
                    else {
                        continue;
                    };
                    let mut file = std::fs::File::open(&tmp.entry.path).ok()?;
                    let ext = tmp.entry.extension.as_ref()?.to_str()?.to_ascii_lowercase();
                    let len = tmp.entry.size? as usize;
                    let kind = if thumb { "jpg" } else { &ext };
                    if let Some((pixels, source)) =
                        xfm_preview::album::decode(&*api, &mut file, len, kind, edge, &|| {
                            stop.is_closed()
                        })
                    {
                        return Some(Tile {
                            pixels,
                            source,
                            quality: Quality::Final,
                        });
                    }
                }
                None
            });
            futures_lite::future::or(
                async {
                    let _ = tx.send(job.await).await;
                },
                async {
                    tx.closed().await;
                },
            )
            .await;
        })
        .detach();
        Some(rx)
    }
}
fn limit(prefs: DevicePreview) -> u64 {
    u64::from(prefs.limit_mib.clamp(1, 4096)) << 20
}
fn automatic(e: &Entry, p: DevicePreview) -> bool {
    if p.mode == NetworkMode::Off {
        return false;
    }
    if e.kind == xfm_core::Kind::Directory {
        return p.folders;
    }
    let ext = e
        .extension
        .as_ref()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    e.size.is_some_and(|n| n <= limit(p))
        && (xfm_preview::is_image(e)
            || (p.mode == NetworkMode::All
                && (xfm_preview::supports_package(&ext)
                    || matches!(ext.as_str(), "7z" | "rar")
                    || playback::mime(&e.name.to_string_lossy()).is_some()))
            || xfm_preview::document::supports(&ext)
            || matches!(ext.as_str(), "pdf" | "csv" | "tsv"))
}
enum Loaded {
    File(Arc<LocalCopy>),
    Folder(Arc<Album>, Gallery),
}
impl Preview {
    pub(super) fn partial_device(&self) -> bool {
        self.device.active.as_ref().is_some_and(|v| v.partial)
    }
    pub(super) fn device_presence(&mut self, owner: &Workspace, win: &mut Window) -> bool {
        if self.prefs.device.clear_disconnect {
            self.device.cache.retain_devices(&owner.browser.portable)
        }
        if let Some(s) = &self.device.source
            && !self.device.offline
            && !owner.browser.portable.iter().any(|d| d.id == s.device)
        {
            self.reset(win);
            self.device.active = None;
            self.device.offline = true;
            self.reason = tr("便携设备已断开");
            return true;
        }
        false
    }
    pub(super) fn device_preferences(
        &mut self,
        last: xfm_core::PreviewSettings,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prefs.device != last.device {
            self.device.cache.trim(self.prefs.device.cache_mib);
            if self.device.source.is_some() && !self.device.offline {
                self.network.manual = false;
                self.load(false, win, cx)
            }
        }
    }
    pub(super) fn begin_device(
        &mut self,
        high: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source) = self.device.source.clone() else {
            return false;
        };
        let child = self
            .wall
            .as_ref()
            .and_then(|w| w.device.as_ref()?.files.get(w.single?))
            .cloned();
        let single = child.is_some();
        let item = child.unwrap_or(source);
        let prefs = self.prefs.device;
        if self
            .device
            .active
            .as_ref()
            .is_some_and(|a| a.source == item)
            && (high || self.icon_size != 0)
        {
            return false;
        }
        self.device.active = None;
        if !self.network.manual && !single && self.pane.is_some() && !automatic(&self.entry, prefs)
        {
            self.reason = tr("便携设备, 点击加载以读取内容");
            self.network.offer = true;
            return true;
        }
        let serial = self.serial;
        let platform = self.device.platform.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.device.cancel();
        self.device.stop = Some(cancel.clone());
        let ext = self
            .entry
            .extension
            .as_ref()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let prefix = (!self.network.manual
            && xfm_preview::document::supports(&ext)
            && !matches!(ext.as_str(), "csv" | "tsv"))
        .then_some(1024 * 1024);
        let cached = self.device.cache.get(&item);
        let delay = if self.pane.is_some() && !self.network.manual && !single {
            prefs.delay_ms.min(3000)
        } else {
            0
        };
        let wait = cx
            .background_executor()
            .timer(Duration::from_millis(delay.into()));
        let mime = if item.object.folder {
            None
        } else {
            playback::mime(&item.object.name)
        };
        if let Some(kind) = mime
            && !self.device.fallback
        {
            self.device_player(kind, None, Duration::from_millis(delay.into()), win, cx);
            return true;
        }
        self.task = Some(cx.spawn_in(win, async move |weak, cx| {
            wait.await;
            let result = cx
                .background_spawn(async move {
                    if cancel.load(Ordering::Acquire) {
                        return None;
                    }
                    if item.object.folder {
                        let mut rows = platform
                            .portable_children(&item.device, Some(&item.object.id), cancel.clone())
                            .ok()?;
                        rows.retain(|e| e.available && !e.folder);
                        rows.sort_by(|a, b| {
                            xfm_core::compare_names_naturally(a.name.as_ref(), b.name.as_ref())
                        });
                        let mut images = Vec::new();
                        let mut files = Vec::new();
                        let mut truncated = false;
                        for object in rows {
                            if cancel.load(Ordering::Acquire) {
                                return None;
                            }
                            let file = DeviceFile {
                                device: item.device.clone(),
                                object,
                            };
                            let e = file.descriptor();
                            if !xfm_preview::is_image(&e) {
                                continue;
                            }
                            if files.len() >= 10000 {
                                truncated = true;
                                break;
                            }
                            files.push(file);
                            images.push(e)
                        }
                        let album = Arc::new(Album::virtual_images(item.id(), images, truncated));
                        Some(Loaded::Folder(
                            album,
                            Gallery {
                                platform,
                                files,
                                prefs,
                            },
                        ))
                    } else {
                        if let Some(c) = cached.filter(|c| c.valid()) {
                            return Some(Loaded::File(c));
                        }
                        LocalCopy::stage(item, &*platform, cancel, false, prefix)
                            .ok()
                            .map(|v| Loaded::File(Arc::new(v)))
                    }
                })
                .await;
            let _ = weak.update_in(cx, |this, win, cx| {
                if this.serial != serial {
                    return;
                }
                this.task = None;
                match result {
                    Some(Loaded::File(copy)) => {
                        this.device.cache.put(copy.clone(), prefs.cache_mib);
                        this.device.active = Some(copy);
                        if let Some(kind) = mime {
                            this.device_player(
                                kind,
                                this.device.active.clone(),
                                Duration::ZERO,
                                win,
                                cx,
                            )
                        } else {
                            this.load_provider(high, win, cx);
                        }
                    }
                    Some(Loaded::Folder(album, source)) => {
                        if album.images.is_empty() {
                            this.reason = tr("当前设备目录没有可预览的图片")
                        } else if let Ok(store) =
                            this.owner.read_with(cx, |o, _| o.thumbnails.clone())
                        {
                            let mut wall = waterfall::Wall::new(
                                album,
                                store,
                                this.prefs.thumbnails,
                                this.resume.wall.take(),
                                this.pane.is_some(),
                                false,
                            );
                            wall.device = Some(source);
                            let resume = wall.single.is_some();
                            this.wall = Some(wall);
                            this.reason = "";
                            if resume {
                                this.load(false, win, cx)
                            }
                        }
                    }
                    None => {
                        this.reason = tr("设备读取失败, 请检查连接或稍后重试");
                        this.network.offer = true;
                    }
                }
                cx.notify()
            });
        }));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_policy_checks_limits_folders_and_extensions() {
        let p = DevicePreview::default();
        let mut e = DeviceFile {
            device: "x".into(),
            object: xfm_platform::PortableEntry {
                id: "1".into(),
                name: "a.jpg".into(),
                folder: false,
                available: true,
                bytes: Some(1),
                modified: None,
                capacity: None,
                free: None,
            },
        }
        .descriptor();
        assert!(automatic(&e, p));
        let mut unknown = e.clone();
        unknown.extension = Some("bin".into());
        unknown.name = "huge.bin".into();
        assert!(!automatic(
            &unknown,
            DevicePreview {
                mode: NetworkMode::All,
                ..p
            }
        ));
        e.size = Some(limit(p) + 1);
        assert!(!automatic(&e, p));
        e.size = None;
        assert!(!automatic(&e, p));
        e.kind = xfm_core::Kind::Directory;
        assert!(automatic(&e, p));
        assert!(!automatic(
            &e,
            DevicePreview {
                folders: false,
                ..p
            }
        ));
        assert!(!automatic(
            &e,
            DevicePreview {
                mode: NetworkMode::Off,
                ..p
            }
        ));
    }
}
