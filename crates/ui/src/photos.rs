//! 照片视图只替换当前标签的可见顺序, 与其他视图共用选择, 剪贴板和文件操作.
mod layout;
mod tiles;
mod view;
use crate::{
    display::Display,
    tab::{DirectoryTab, Listing},
    window::{PaneId, Workspace},
};
use chrono::{DateTime, Datelike, Local, Timelike};
use gpui::{Context, Pixels, Task, Window, px};
pub(crate) use layout::{BAND, Wall};
use std::sync::Arc;
pub(crate) use view::{bar, rail, tile};
use xfm_core::{Entry, Kind};
use xfm_preview::album::Album;

#[derive(Clone, Copy)]
struct Info {
    photo: bool,
    time: u64,
    ratio: f32,
}
fn stamp(text: &str) -> Option<u64> {
    text.get(..19)?
        .bytes()
        .filter(u8::is_ascii_digit)
        .try_fold(0u64, |n, b| {
            n.checked_mul(10)?.checked_add(u64::from(b - b'0'))
        })
}
fn modified(entry: &Entry) -> u64 {
    let Some(time) = entry.modified else { return 0 };
    let secs = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(v) => v.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    let Some(t) = DateTime::from_timestamp(secs, 0) else {
        return 0;
    };
    let t = t.with_timezone(&Local);
    if !(1..=9999).contains(&t.year()) {
        return 0;
    }
    (t.year() as u64 * 10000 + u64::from(t.month() * 100 + t.day())) * 1_000_000
        + u64::from(t.hour() * 10000 + t.minute() * 100 + t.second())
}

#[derive(Default)]
pub(crate) struct Projection {
    pub(crate) base: Arc<[usize]>,
    visible: Arc<[usize]>,
    options: (bool, bool, u8),
    pub wall: Option<Arc<Wall>>,
    pub count: usize,
    pub(crate) restore: Option<std::path::PathBuf>,
}

impl Projection {
    fn restore_order(&self, list: &mut Listing) {
        // 排序,置顶或刷新可能已经替换了列表, 只撤销当前照片流自己的投影.
        if self.wall.is_some() && Arc::ptr_eq(&self.visible, &list.order) {
            list.order = self.base.clone();
        }
    }
}

#[derive(Default)]
pub(crate) struct Engine {
    snapshot: Option<Arc<()>>,
    policy: (bool, u32, u64),
    info: Vec<Info>,
    prepared: Option<Vec<Info>>,
    album: Option<Arc<Album>>,
    reader: Option<Task<()>>,
    failure: Option<&'static str>,
    refresh: bool,
    tiles: tiles::Frames,
}

impl DirectoryTab {
    pub(crate) fn hit_index(&self, x: Pixels, y: Pixels) -> usize {
        self.photos
            .wall
            .as_ref()
            .map_or_else(|| self.grid().index(x, y), |w| w.hit(x, y))
    }
    pub(crate) fn line_for(&self, row: usize) -> usize {
        self.photos
            .wall
            .as_ref()
            .map_or_else(|| row / self.grid().cols, |w| w.band(row))
    }
    pub(crate) fn leave_photos(&mut self) {
        if self.photos.wall.is_none() {
            return;
        }
        if let Some(list) = &mut self.listing {
            self.photos.restore_order(list);
        }
        self.photos = Projection::default();
    }

    pub(crate) fn new_tab_listing(&self) -> Option<Listing> {
        // 只在副本上恢复根目录顺序, 不影响原标签的照片流,展开行和选区.
        let mut list = self.normal_listing()?.clone();
        self.photos.restore_order(&mut list);
        list.collapse_tree();
        Some(list)
    }
    fn arrange(&mut self, engine: &mut Engine, width: f32, options: (bool, bool, u8)) {
        let Some(list) = &mut self.listing else {
            return;
        };
        let state = &mut self.photos;
        let zoom = self.display.icon_size();
        let changed = !Arc::ptr_eq(&state.visible, &list.order);
        let rebuild = changed || engine.refresh || state.options != options;
        if !rebuild
            && state
                .wall
                .as_ref()
                .is_some_and(|w| w.width == width && w.zoom == zoom)
        {
            return;
        }
        let scroll = self.scroll.0.borrow().base_handle.clone();
        let top = -f32::from(scroll.offset().y);
        let pin = state
            .wall
            .as_ref()
            .filter(|_| !changed && top > 1.)
            .and_then(|wall| {
                let i = wall.anchor(top);
                Some((
                    *list.order.get(i)?,
                    f32::from(wall.tiles.get(i)?.top()) - top,
                ))
            });
        if changed {
            state.base = list.order.clone()
        }
        if rebuild {
            engine.refresh = false;
            state.options = options;
            state.count = 0;
            let mut order = Vec::with_capacity(state.base.len());
            for &i in state.base.iter() {
                let item = &list.directory.entries[i];
                let keep = if engine.info[i].photo {
                    state.count += 1;
                    true
                } else if item.kind == Kind::Directory {
                    options.0
                } else {
                    options.1
                };
                if keep {
                    order.push(i)
                }
            }
            if options.2 != 3 {
                order.sort_by_key(|&i| {
                    (
                        !engine.info[i].photo,
                        std::cmp::Reverse(engine.info[i].time),
                    )
                });
            }
            state.visible = order.into();
            list.order = state.visible.clone();
            if !self.selection.is_empty() {
                self.selection.retain_visible(list.paths())
            }
        }
        let wall = Wall::new(width, zoom, options.2, &list.order, &engine.info);
        if let Some((idx, delta)) = pin
            && let Some(i) = list.order.iter().position(|&n| n == idx)
        {
            let y = (f32::from(wall.tiles[i].top()) - delta).max(0.);
            scroll.set_offset(gpui::point(px(0.), px(-y)));
        }
        if let Some(path) = state.restore.take()
            && let Some(row) = list.row_for(&path)
        {
            self.scroll
                .scroll_to_item_strict(wall.band(row), gpui::ScrollStrategy::Top);
        }
        state.wall = Some(Arc::new(wall));
    }
}

impl Workspace {
    pub(crate) fn photo_horizontal(&mut self, right: bool, cx: &mut Context<Self>) -> bool {
        let n = self.file_target().index();
        let tab = self.panes[n].tab_mut();
        let Some(wall) = &tab.photos.wall else {
            return false;
        };
        let Some(list) = &tab.listing else {
            return true;
        };
        if list.order.is_empty() {
            return true;
        }
        let last = list.order.len() - 1;
        let current = tab.selection.cursor().and_then(|p| list.row_for(p));
        let next = current.map_or(if right { 0 } else { last }, |row| {
            let Some(tile) = wall.tiles.get(row) else {
                return 0;
            };
            let y = f32::from(tile.center().y);
            let x = tile.center().x + px((wall.cell + 5.) * if right { 1. } else { -1. });
            wall.range(y - wall.cell * 3., y + wall.cell * 3.)
                .filter(|&i| wall.tiles[i].left() <= x && wall.tiles[i].right() >= x)
                .min_by_key(|&i| {
                    f32::from(wall.tiles[i].center().y - tile.center().y).abs() as usize
                })
                .unwrap_or_else(|| {
                    if right {
                        (row + 1).min(last)
                    } else {
                        row.saturating_sub(1)
                    }
                })
        });
        tab.selection
            .select(list.paths(), next, xfm_core::SelectionMode::Replace);
        tab.scroll
            .scroll_to_item(wall.band(next), gpui::ScrollStrategy::Center);
        cx.notify();
        true
    }

    pub(crate) fn sync_photos(
        &mut self,
        widths: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dual = self.dual_visible();
        let prefs = &self.desktop.preview;
        let policy = (
            prefs.network_folders,
            prefs.network.limit_mib,
            self.thumbnails.generation(),
        );
        for id in [PaneId::Left, PaneId::Right] {
            let n = id.index();
            let tab = self.panes[n].tab_mut();
            let engine = &mut self.photo_engines[n];
            let enabled = tab.display.preset() == Display::Photos
                && !tab.virtual_location()
                && !tab.search.recursive()
                && tab.preview.is_none()
                && tab.listing.as_ref().is_some_and(|l| l.branches.is_none());
            if !enabled
                || (!dual && self.active != id)
                || (self.tools.visible && self.tools.maximized)
            {
                if !enabled {
                    tab.leave_photos()
                }
                engine.release(window);
                continue;
            }
            let Some(list) = &tab.listing else { continue };
            if !engine
                .snapshot
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(s, &list.snapshot))
                || engine.policy != policy
            {
                engine.release(window);
                engine.policy = policy;
                engine.snapshot = Some(list.snapshot.clone());
                let entries = list.directory.entries.clone();
                let hidden = list.sort.show_hidden;
                engine.info = entries
                    .iter()
                    .map(|e| Info {
                        photo: xfm_preview::is_image(e),
                        ratio: 1.,
                        time: 0,
                    })
                    .collect();
                engine.refresh = true;
                let path = tab.path().to_owned();
                let platform = self.browser.platform.clone();
                let info = engine.info.clone();
                engine.reader = Some(cx.spawn(async move |weak, cx| {
                    let alive = Arc::new(());
                    let token = Arc::downgrade(&alive);
                    let api = platform.clone();
                    let initial = cx
                        .background_executor()
                        .spawn(async move {
                            let cancel = || token.upgrade().is_none();
                            let mut data = info;

                            for (i, e) in entries.iter().enumerate() {
                                if i % 128 == 0 && cancel() {
                                    return None;
                                }
                                if data[i].photo {
                                    data[i].time = modified(e);
                                }
                            }
                            let album = Album::from_listing(
                                &*api, &path, entries, hidden, policy.0, cancel,
                            );
                            Some((data, album))
                        })
                        .await;
                    let Some((mut data, result)) = initial else {
                        return;
                    };
                    let album = result.map(Arc::new);
                    let ok = weak.update(cx, |this, cx| {
                        let engine = &mut this.photo_engines[n];
                        engine.prepared = Some(data.clone());
                        match &album {
                            Ok(a) => engine.album = Some(a.clone()),
                            Err(e) => {
                                engine.failure = Some(*e);
                                engine.reader = None;
                            }
                        }
                        cx.notify();
                    });
                    let Ok(album) = album else { return };
                    if ok.is_err() {
                        return;
                    }
                    let token = Arc::downgrade(&alive);
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let cancel = || token.upgrade().is_none();
                            for (i, meta) in data.iter_mut().enumerate() {
                                if cancel() {
                                    return None;
                                }
                                if !meta.photo || (!hidden && album.images[i].hidden) {
                                    continue;
                                }
                                if let Some((date, dims)) = xfm_preview::album::photo_header(
                                    &*platform, &album, i, policy.1, cancel,
                                ) {
                                    if let Some(t) = date.as_deref().and_then(stamp) {
                                        meta.time = t;
                                    }
                                    if let Some((w, h)) = dims {
                                        meta.ratio = h as f32 / w as f32;
                                    }
                                }
                            }
                            Some(data)
                        })
                        .await;
                    drop(alive);
                    let _ = weak.update(cx, |this, cx| {
                        let engine = &mut this.photo_engines[n];
                        engine.prepared = result;
                        engine.reader = None;
                        cx.notify();
                    });
                }));
            }
            // 在鼠标按下与松开之间不应用 EXIF 导致的重排, 避免错选或拖错文件
            let busy = self.marquee.is_some()
                || self.file_drag.is_some()
                || self.operations.inline_rename(id, tab.id).is_some();
            if !busy && let Some(data) = engine.prepared.take() {
                engine.info = data;
                engine.refresh = true;
            }
            tab.arrange(
                engine,
                widths[n],
                (
                    self.desktop.view.photo_folders,
                    self.desktop.view.photo_others,
                    tab.photo_group,
                ),
            );
        }
    }
}
impl Engine {
    pub(crate) fn release(&mut self, win: &mut Window) {
        if self.snapshot.is_some() {
            self.tiles.release(win);
            *self = Self::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::Directory;

    fn album() -> (DirectoryTab, Engine) {
        let entries = [
            ("folder", Kind::Directory),
            ("a.jpg", Kind::File),
            ("b.png", Kind::File),
            ("c.txt", Kind::File),
            ("hidden.jpg", Kind::File),
        ]
        .map(|(name, kind)| Entry {
            path: name.into(),
            name: name.into(),
            extension: std::path::Path::new(name)
                .extension()
                .map(ToOwned::to_owned),
            kind,
            hidden: name == "hidden.jpg",
            symlink: false,
            modified: None,
            size: None,
            details: Default::default(),
        });
        let engine = Engine {
            info: entries
                .iter()
                .enumerate()
                .map(|(i, e)| Info {
                    photo: xfm_preview::is_image(e),
                    ratio: 1.,
                    time: if i == 2 {
                        20260102000000
                    } else {
                        20241203000000
                    },
                })
                .collect(),
            ..Default::default()
        };
        let mut tab = DirectoryTab::new(1, "album".into());
        tab.display = Display::Photos;
        tab.install(
            Listing::new(
                Directory {
                    entries: entries.into(),
                    skipped: 0,
                },
                Default::default(),
            ),
            false,
        );
        (tab, engine)
    }

    #[test]
    fn inline_search_and_new_tabs_keep_directory_order_outside_the_photo_projection() {
        let (mut tab, mut engine) = album();
        let directory = tab.listing.as_ref().unwrap().directory.clone();
        tab.sort.descending = true;
        let list = Listing::new(directory.clone(), tab.sort)
            .pinned(&std::collections::HashSet::from(["a.jpg".into()]));
        let original = list.order.clone();
        assert_eq!(original.len(), 4);
        assert_eq!(original[0], 1);
        tab.install(list, false);
        tab.arrange(&mut engine, 750., (false, false, 0));
        assert_eq!(&*tab.new_tab_listing().unwrap().order, &*original);
        assert_eq!(&*tab.visible().unwrap().order, &[2, 1]);
        tab.selection.add(tab.listing.as_ref().unwrap().paths());
        tab.search.query = "png".into();
        tab.begin_results();
        assert!(tab.photos.wall.is_none());
        assert_eq!(&*tab.new_tab_listing().unwrap().order, &*original);
        tab.install(Listing::filtered(directory, tab.sort, "png"), false);
        tab.search.query.clear();
        tab.restore_listing();
        tab.arrange(&mut engine, 750., (false, false, 0));
        tab.display = Display::Details;
        tab.leave_photos();
        assert!(Arc::ptr_eq(&tab.visible().unwrap().order, &original));
        assert_eq!(tab.hidden_count(), 1);
        assert_eq!(tab.selection_count(), 2);
        tab.selection.add(tab.listing.as_ref().unwrap().paths());
        assert_eq!(tab.selection_count(), 4);
    }

    #[test]
    fn leaving_photos_cannot_replace_a_refreshed_directory_with_stale_rows() {
        let (mut tab, mut engine) = album();
        tab.arrange(&mut engine, 750., (false, false, 0));
        tab.install(Listing::new(Directory::default(), tab.sort), true);
        assert!(tab.new_tab_listing().unwrap().order.is_empty());
        tab.leave_photos();
        assert!(tab.visible().unwrap().order.is_empty());
    }

    #[test]
    fn filtered_order_never_selects_excluded_files_and_restores_sort() {
        let (mut tab, mut engine) = album();
        tab.selection.add(tab.listing.as_ref().unwrap().paths());
        let order = |t: &DirectoryTab| t.visible().unwrap().order.to_vec();
        let original = order(&tab);
        tab.arrange(&mut engine, 750., (false, false, 0));
        assert_eq!(order(&tab), [2, 1]);
        assert_eq!(tab.selection_count(), 2);
        assert_eq!(tab.hidden_count(), 1);
        assert_eq!(tab.photos.wall.as_ref().unwrap().groups[0].label, "2026-01");
        tab.arrange(&mut engine, 750., (true, false, 1));
        assert_eq!(order(&tab), [2, 1, 0]);
        tab.arrange(&mut engine, 750., (false, true, 2));
        assert_eq!(order(&tab), [2, 1, 3]);
        assert_eq!(
            tab.photos.wall.as_ref().unwrap().groups[0].label,
            "2026-01-02"
        );
        tab.arrange(&mut engine, 750., (true, true, 3));
        assert_eq!(order(&tab), original);
        tab.arrange(&mut engine, 750., (false, false, 0));
        tab.leave_photos();
        assert_eq!(order(&tab), original);
        assert_eq!(tab.selection_count(), 2);
        assert_eq!(stamp("2026-12-18 13:01:02 +08:00"), Some(20261218130102));
    }
}
