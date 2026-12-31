use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Draft,
    Final,
}

pub struct Tile {
    pub pixels: RgbaImage,
    pub source: (u32, u32),
    pub quality: Quality,
}
type Job = Box<dyn FnOnce() + Send>;
type Queue = OnceLock<Option<Sender<Job>>>;
#[derive(Default)]
pub(super) struct Queues {
    fast: Queue,
    slow: Queue,
    network: Queue,
}
fn workers(n: usize) -> Option<Sender<Job>> {
    let (tx, rx) = async_channel::bounded::<Job>(12);
    for i in 0..n {
        let rx = rx.clone();
        if std::thread::Builder::new()
            .name("xfm-tiles".into())
            .spawn(move || {
                while let Ok(job) = rx.recv_blocking() {
                    job();
                }
            })
            .is_err()
            && i == 0
        {
            return None;
        }
    }
    Some(tx)
}

pub(super) struct Input<'a> {
    pub(super) path: &'a Path,
    pub(super) ext: &'a str,
    pub(super) stamp: FileStamp,
    pub(super) remote: bool,
    pub(super) edge: u32,
    pub(super) quality: Quality,
}
impl Store {
    pub fn request(
        self: &Arc<Self>,
        album: Arc<Album>,
        index: usize,
        edge: u32,
        limit: u32,
        quality: Quality,
    ) -> Option<Receiver<Option<Tile>>> {
        let (queue, count) = if album.remote {
            (&self.queues.network, 1)
        } else if album.solid_state {
            (&self.queues.fast, 3)
        } else {
            (&self.queues.slow, 1)
        };
        let queue = queue.get_or_init(|| workers(count)).as_ref()?;
        let (tx, rx) = async_channel::bounded(1);
        let store = Arc::downgrade(self);
        let generation = self.generation();
        // 展示队列有界. 过快滚动时旧的待办已经失效, 最新视口优先.
        let job = Box::new(move || {
            let Some(store) = store.upgrade() else { return };
            let cancelled = || tx.is_closed() || generation != store.generation();
            if cancelled() {
                return;
            }
            let image = album.images.get(index).and_then(|entry| {
                let ext = entry.extension()?.to_str()?.to_ascii_lowercase();
                if !album.remote && crate::font::supports(&entry.path) {
                    return album.read_child(
                        store.platform.as_ref(),
                        index,
                        crate::font::LIMIT as u64,
                        cancelled,
                        |file, stamp| {
                            let bytes = crate::font::read_open(file, stamp.bytes, cancelled)?;
                            let pixels = crate::font::thumbnail(&bytes, edge, cancelled)?;
                            Some(Tile {
                                source: pixels.dimensions(),
                                pixels,
                                quality: Quality::Final,
                            })
                        },
                    );
                }
                let max = album::limit(&ext, album.remote, limit);
                album.read_child(
                    store.platform.as_ref(),
                    index,
                    max,
                    cancelled,
                    |file, stamp| {
                        store.resolve_tile(
                            true,
                            file,
                            Input {
                                path: &entry.path,
                                ext: &ext,
                                stamp,
                                remote: album.remote,
                                edge,
                                quality,
                            },
                            cancelled,
                        )
                    },
                )
            });
            if !cancelled() {
                let _ = tx.try_send(image);
            }
        });
        queue.force_send(job).ok()?;
        Some(rx)
    }
    pub(super) fn resolve(
        &self,
        file: &mut File,
        input: Input<'_>,
        cancel: impl Fn() -> bool,
    ) -> Option<Tile> {
        self.resolve_tile(false, file, input, cancel)
    }
    fn resolve_tile(
        &self,
        wall: bool,
        file: &mut File,
        input: Input<'_>,
        cancel: impl Fn() -> bool,
    ) -> Option<Tile> {
        let Input {
            path,
            ext,
            stamp,
            remote,
            edge,
            quality,
        } = input;
        let edge = edge.clamp(1, 1024);
        let (settings, token) = {
            let settings = self.options.lock().ok()?;
            (*settings, self.generation())
        };
        let share = (!remote || settings.network)
            && (settings.memory_mib > 0 || settings.disk)
            && !self.clearing.load(Ordering::Acquire);
        let k = key(path, stamp, remote);
        if share
            && let Some(img) = self.find(&k, settings, token)
            && (fits(&img, edge) || quality == Quality::Draft)
        {
            let (pixels, source) = scaled(&img, edge);
            return Some(Tile {
                pixels,
                source,
                quality: if fits(&img, edge) {
                    Quality::Final
                } else {
                    Quality::Draft
                },
            });
        }
        if cancel() {
            return None;
        }
        let bitmap = if !remote && crate::media::is_video(ext) {
            album::poster(self.platform.as_ref(), path, stamp, edge)?
        } else if quality == Quality::Draft {
            album::draft(file, edge, &cancel)?
        } else {
            album::decode(
                self.platform.as_ref(),
                file,
                usize::try_from(stamp.bytes).ok()?,
                ext,
                edge,
                &cancel,
            )?
        };
        let final_size = quality == Quality::Final || fits(&bitmap, edge);
        if cancel() {
            return None;
        }
        // 大图由照片墙持有, 默认不再向共享缓存复制第二份. 开启磁盘缓存时保留写入流程
        if share && final_size && (!wall || settings.disk || bitmap.0.len() <= 128 * 1024) {
            self.remember(k, Arc::new(bitmap.clone()), settings, token, true);
        }
        Some(Tile {
            pixels: bitmap.0,
            source: bitmap.1,
            quality: if final_size {
                Quality::Final
            } else {
                Quality::Draft
            },
        })
    }
    /// 列表仅在原本就允许取图片缩略图的本地视图中使用. 不将远程文件交给解码器.
    pub fn list_image(&self, kind: &FileIconKind) -> Option<RgbaImage> {
        let FileIconKind::Preview {
            path,
            modified,
            bytes,
            pixels,
            image: PreviewImage::ThumbnailOnly | PreviewImage::ThumbnailOrSystemIcon,
        } = kind
        else {
            return None;
        };
        if bytes.is_none() && (24..=256).contains(pixels) {
            return self.folder(path, *pixels, *modified);
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if !(xfm_core::office_family(&ext).is_some()
            || crate::embedded::supports(&ext)
            || crate::media::is_video(&ext)
            || matches!(
                ext.as_str(),
                "jpg"
                    | "jpeg"
                    | "jpe"
                    | "png"
                    | "bmp"
                    | "tiff"
                    | "tif"
                    | "webp"
                    | "avif"
                    | "gif"
                    | "ico"
            ))
            || !(1..=256).contains(pixels)
        {
            return None;
        }
        let tile = self.local_tile(
            path,
            &ext,
            *pixels,
            |stamp| *modified == stamp.modified && *bytes == Some(stamp.bytes),
            || false,
        )?;
        let mut square = RgbaImage::new(*pixels, *pixels);
        let w = tile.pixels.width().min(*pixels);
        let h = tile.pixels.height().min(*pixels);
        image::imageops::replace(
            &mut square,
            &tile.pixels,
            ((*pixels - w) / 2).into(),
            ((*pixels - h) / 2).into(),
        );
        Some(square)
    }

    fn local_tile(
        &self,
        path: &Path,
        ext: &str,
        edge: u32,
        accepts: impl FnOnce(FileStamp) -> bool,
        cancel: impl Fn() -> bool,
    ) -> Option<Tile> {
        let p = self.platform.as_ref();
        let (mut file, stamp) = xfm_filesystem::preview::local_text(p, path).ok()?;
        if !accepts(stamp) || stamp.bytes > album::limit(ext, false, 0) || cancel() {
            return None;
        }
        let tile = self.resolve(
            &mut file,
            Input {
                path,
                ext,
                stamp,
                remote: false,
                edge,
                quality: Quality::Final,
            },
            &cancel,
        )?;
        let ops = p.file_ops()?;
        if cancel()
            || ops.inspect_open_file(&file).ok()?.stamp != stamp
            || ops.inspect(path).ok()?.stamp.id != stamp.id
        {
            return None;
        }
        Some(tile)
    }

    // 路径引用在命中缓存前仍核对原文件, 剪贴板只从内存解码, 不查文件或写磁盘缓存
    pub async fn station_image(
        self: &Arc<Self>,
        entry: xfm_core::Entry,
        source: crate::StationSource,
        edge: u32,
    ) -> Option<RgbaImage> {
        if !crate::is_image(&entry) || !(1..=512).contains(&edge) {
            return None;
        }
        let ext = entry.extension()?.to_str()?.to_ascii_lowercase();
        let queue = self.queues.fast.get_or_init(|| workers(3)).as_ref()?;
        let (tx, rx) = async_channel::bounded(1);
        let generation = self.generation();
        let store = Arc::downgrade(self);
        let job = Box::new(move || {
            let Some(store) = store.upgrade() else { return };
            let cancelled = || tx.is_closed() || store.generation() != generation;
            if cancelled() {
                return;
            }
            let pixels = match source {
                crate::StationSource::Path(id) => store
                    .local_tile(
                        &entry.path,
                        &ext,
                        edge,
                        |stamp| {
                            stamp.id == id
                                && Some(stamp.bytes) == entry.size
                                && stamp.modified == entry.modified
                        },
                        cancelled,
                    )
                    .map(|tile| tile.pixels),
                crate::StationSource::Clipboard(bytes) => {
                    if bytes.len() as u64 > album::limit(&ext, false, 0) {
                        return;
                    }
                    album::decode_bytes(store.platform.as_ref(), &bytes, &ext, edge, &cancelled)
                        .map(|v| v.0)
                }
            };
            if !cancelled() {
                let _ = tx.try_send(pixels);
            }
        });
        queue.send(job).await.ok()?;
        rx.recv().await.ok()?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io};
    struct Local;
    impl Platform for Local {
        fn places(&self) -> Vec<xfm_platform::Place> {
            vec![]
        }
        fn open(&self, _: &Path) -> io::Result<()> {
            unreachable!()
        }
        fn is_hidden(&self, _: &Path, _: Option<&fs::Metadata>) -> bool {
            false
        }
        fn preview_summary_access(&self, _: &Path) -> PreviewAccess {
            PreviewAccess::Local
        }
    }
    #[test]
    fn station_clipboard_uses_memory_only_and_limits_bad_requests() {
        use crate::StationSource;
        let store = Store::new(Arc::new(Local), None, ThumbnailSettings::default());
        let image = RgbaImage::from_pixel(48, 24, image::Rgba([255, 0, 0, 255]));
        let mut data = io::Cursor::new(Vec::new());
        image.write_to(&mut data, image::ImageFormat::Png).unwrap();
        let bytes: Arc<[u8]> = data.into_inner().into();
        let entry = xfm_core::Entry {
            path: "virtual/clipboard.png".into(),
            label: Default::default(),
            kind: xfm_core::Kind::File,
            symlink: false,
            hidden: false,
            size: Some(bytes.len() as u64),
            modified: None,
            details: Default::default(),
        };
        let load = |source, edge| {
            futures_lite::future::block_on(store.station_image(entry.clone(), source, edge))
        };
        let pixels = load(StationSource::Clipboard(bytes.clone()), 24).unwrap();
        assert_eq!(pixels.dimensions(), (24, 12));
        assert_eq!(pixels.get_pixel(5, 5).0, [0, 0, 255, 255]);
        assert!(load(StationSource::Clipboard(bytes), 513).is_none());
        assert!(load(StationSource::Clipboard(Arc::from(&b"invalid"[..])), 24).is_none());
        assert!(load(StationSource::Path(xfm_platform::FileId(1, 2)), 24).is_none());
        assert_eq!(store.ram.lock().unwrap().bytes, 0);
        assert!(store.writer.get().is_none());
    }
    #[test]
    fn disk_hit_respects_network_setting_and_clear_across_restarts() {
        let root = std::env::temp_dir().join(format!(
            "xfm-thumb-restart-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("source.jpg");
        // 有意使用无法解码的数据, 得到图片表示确实复用了缓存.
        fs::write(&path, b"invalid").unwrap();
        let stamp = FileStamp {
            id: xfm_platform::FileId(1, 2),
            kind: xfm_platform::ObjectKind::File,
            bytes: 7,
            modified: None,
            changed: 10,
            attributes: 0,
        };
        let k = key(&path, stamp, true);
        let settings = ThumbnailSettings {
            disk: true,
            network: true,
            memory_mib: 0,
            ..Default::default()
        };
        let create = |options| Store::new(Arc::new(Local), Some(root.clone()), options);
        let load = |store: &Store| {
            store.resolve(
                &mut File::open(&path).unwrap(),
                Input {
                    path: &path,
                    ext: "jpg",
                    stamp,
                    remote: true,
                    edge: 64,
                    quality: Quality::Final,
                },
                || false,
            )
        };
        let store = create(settings);
        let pixels = RgbaImage::from_pixel(96, 64, image::Rgba([1, 3, 7, 255]));
        store.remember(
            k,
            Arc::new((pixels, (1920, 1280))),
            settings,
            store.generation(),
            true,
        );
        let (tx, rx) = async_channel::bounded(1);
        store
            .writer()
            .unwrap()
            .send_blocking(Write::Trim(64 << 20, Some(tx)))
            .unwrap();
        assert!(rx.recv_blocking().unwrap());
        assert_eq!(store.ram.lock().unwrap().bytes, 0);
        drop(store);
        let reopened = create(ThumbnailSettings {
            network: false,
            ..settings
        });
        assert!(load(&reopened).is_none());
        reopened.configure(settings);
        let tile = load(&reopened).unwrap();
        assert_eq!(tile.source, (1920, 1280));
        assert_eq!(tile.pixels.dimensions(), (64, 43));
        assert!(futures_lite::future::block_on(reopened.clear()));
        assert!(load(&reopened).is_none());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
        fs::remove_file(path).unwrap();
        fs::remove_dir(root.join("thumbs-v1")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
