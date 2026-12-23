use super::*;
use std::{collections::HashMap, ops::Range};
use xfm_platform::{FileIconKind, PreviewImage};

#[derive(Default)]
pub(super) struct Tiles {
    pending: Option<Range<usize>>,
    keys: HashMap<usize, Option<FileIconKind>>,
    jobs: HashMap<usize, Arc<Progress>>,
}
impl Tiles {
    pub(super) fn cancel(&self) {
        for p in self.jobs.values() {
            p.cancel();
        }
    }
    pub(super) fn reset(&mut self, _w: &mut Window) {
        self.cancel();
        *self = Self::default();
    }
}
impl Drop for Tiles {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn eligible(o: &Object) -> bool {
    !o.folder
        && o.downloadable()
        && !o.requires_mapping()
        && o.size > 0
        && o.size <= 8 * 1024 * 1024
        && access::picture(Path::new(&o.name))
        && access::allowed(Path::new(&o.name))
}

impl Workspace {
    pub(super) fn object_icon(
        &self,
        panel: &Panel,
        i: usize,
        display: Display,
    ) -> Option<FileIconKind> {
        let item = panel.rows.get(i)?;
        if matches!(display.preset(), Display::Thumbnails | Display::Preview)
            && let Some(Some(key)) = panel.tiles.keys.get(&i)
        {
            return Some(key.clone());
        }
        if item.folder {
            return self.system_file_icons().then_some(FileIconKind::Folder);
        }
        let ext = Path::new(&item.name)
            .extension()
            .and_then(|v| v.to_str())
            .filter(|e| e.len() <= 32)
            .map(str::to_ascii_lowercase);
        if !self.system_file_icons()
            && !ext.as_ref().is_some_and(|e| {
                self.desktop
                    .view
                    .native_icon_extensions
                    .contains(e.as_ref())
            })
        {
            return None;
        }
        Some(FileIconKind::File(ext.map(Into::into)))
    }
    pub(super) fn object_viewport(
        &mut self,
        id: PaneId,
        range: Range<usize>,
        cols: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.bucket_mut(id) else {
            return;
        };
        panel.cols = cols;
        // uniform_list 也会请求一行来测量高度. 同一帧仅处理最后一次实际可见范围.
        if panel.tiles.pending.replace(range).is_none() {
            cx.defer_in(w, move |ws, w, cx| ws.load_visible_objects(id, w, cx));
        }
    }

    fn load_visible_objects(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        let policy = self.cache_policy();
        let display = self.pane(id).tab().display;
        let pixels = if display.icon_size() > 24. { 144 } else { 48 };
        let locked = self.privacy.active();
        let Some(panel) = self.bucket_mut(id) else {
            return;
        };
        let Some(range) = panel.tiles.pending.take() else {
            return;
        };
        if !panel.ready() || locked {
            return;
        }
        panel.tiles.jobs.retain(|i, p| {
            if !range.contains(i) {
                p.cancel();
            }
            true
        });
        panel.tiles.keys.retain(|i, _| range.contains(i));
        if matches!(display.preset(), Display::Thumbnails | Display::Preview) {
            for i in range.clone() {
                if panel.tiles.jobs.len() >= 2 {
                    break;
                }
                let Some(o) = panel.rows.get(i) else { continue };
                if panel.tiles.jobs.contains_key(&i)
                    || panel.tiles.keys.contains_key(&i)
                    || !eligible(o)
                {
                    continue;
                }
                let item = o.clone();
                let conn = panel.connection.clone();
                let job = Arc::new(Progress::thumbnail());
                panel.tiles.jobs.insert(i, job.clone());
                let signal = job.clone();
                cx.spawn(async move |weak, cx| {
                    gpui::Timer::after(Duration::from_millis(135)).await;
                    let result = if signal.is_cancelled() || !conn.connected() {
                        Err(io::ErrorKind::Interrupted.into())
                    } else {
                        cx.background_spawn(async move {
                            let cached =
                                object::cache::local()?.get(&conn, &item, policy, &signal)?;
                            Ok::<_, io::Error>(FileIconKind::Preview {
                                path: cached.file.path,
                                bytes: Some(item.size),
                                modified: cached.file.modified,
                                pixels,
                                image: PreviewImage::ThumbnailOnly,
                            })
                        })
                        .await
                    };
                    let retry = result
                        .as_ref()
                        .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock);
                    if retry {
                        gpui::Timer::after(Duration::from_millis(350)).await;
                    }
                    let _ = weak.update(cx, |ws, cx| {
                        let Some(panel) = ws
                            .panes
                            .iter_mut()
                            .flat_map(|p| p.tabs.iter_mut())
                            .filter_map(|t| t.network.bucket.as_mut())
                            .find(|b| b.tiles.jobs.get(&i).is_some_and(|p| Arc::ptr_eq(p, &job)))
                        else {
                            return;
                        };
                        panel.tiles.jobs.remove(&i);
                        if !job.is_cancelled() && !retry {
                            panel.tiles.keys.insert(i, result.ok());
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let Some(panel) = &self.pane(id).tab().network.bucket else {
            return;
        };
        let icons = range
            .filter_map(|i| self.object_icon(panel, i, display))
            .collect();
        self.load_shell_icons(icons, w, cx);
    }
}
