//! 两种预览按当前显示顺序浏览图片. 索引只保存可见行号, 目录或排序变化就失效
use super::*;
use crate::tab::Listing;
use std::sync::Weak;
use xfm_preview::is_image;

#[derive(Default)]
pub(super) struct Gallery {
    index: Option<Index>,
    building: Option<Task<()>>,
    pending: isize,
}

struct Index {
    snapshot: Weak<()>,
    order: Weak<[usize]>,
    rows: Vec<usize>,
    position: usize,
}

impl Index {
    fn build(list: &Listing, path: &std::path::Path) -> Option<Self> {
        let mut position = None;
        let mut rows = Vec::new();
        let fonts = xfm_preview::font::supports(path);
        for (row, &i) in list.order.iter().enumerate() {
            let entry = list.by_index(i);
            let eligible = if fonts {
                entry.kind == xfm_core::Kind::File
                    && !entry.symlink
                    && xfm_preview::font::supports(&entry.path)
            } else {
                is_image(entry)
            };
            if eligible {
                if entry.path == path {
                    position = Some(rows.len());
                }
                rows.push(row);
            }
        }
        Some(Self {
            snapshot: Arc::downgrade(&list.snapshot),
            order: Arc::downgrade(&list.order),
            rows,
            position: position?,
        })
    }

    fn matches(&self, list: &Listing, path: &std::path::Path) -> bool {
        self.snapshot.ptr_eq(&Arc::downgrade(&list.snapshot))
            && self.order.ptr_eq(&Arc::downgrade(&list.order))
            && list
                .entry(self.rows[self.position])
                .is_some_and(|f| f.path == path)
    }

    fn moved(&mut self, delta: isize) -> Option<usize> {
        let dest = self
            .position
            .saturating_add_signed(delta)
            .min(self.rows.len() - 1);
        if dest == self.position {
            return None;
        }
        self.position = dest;
        Some(self.rows[dest])
    }

    fn nearby(&self, list: &Listing) -> Vec<Entry> {
        [self.position.checked_add(1), self.position.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter_map(|i| list.entry(*self.rows.get(i)?).cloned())
            .collect()
    }
}

impl Preview {
    // 窗格只能带动它正在跟随的单选项, 不让旧画面改变其他标签或多选
    pub(crate) fn follows_photo(&self, owner: &Workspace) -> bool {
        let Origin::List(pane, id) = self.origin else {
            return false;
        };
        let tab = owner.pane(pane).tab();
        self.pane.is_some()
            && is_image(&self.entry)
            && !owner.keep_locked_preview()
            && !owner.privacy.active()
            && owner.file_drag.is_none()
            && owner.file_target() == pane
            && tab.id == id
            && tab.preview.is_none()
            && tab.navigation.pending().is_none()
            && tab.listing.is_some()
            && tab.selection.single_path() == Some(self.entry.path.as_path())
    }

    pub(super) fn can_browse_photo(&self, cx: &gpui::App) -> bool {
        if self.comparing {
            return false;
        }
        self.pane.is_none()
            || self.opened_folder.is_some()
            || self.album_single()
            || self
                .owner
                .read_with(cx, |owner, _| self.follows_photo(owner))
                .unwrap_or(false)
    }

    fn photo_list(&self, cx: &gpui::App) -> Option<Listing> {
        if self.opened_folder.is_some() {
            return None;
        }
        let Origin::List(pane, id) = self.origin else {
            return None;
        };
        if !is_image(&self.entry) && !xfm_preview::font::supports(&self.entry.path) {
            return None;
        }
        self.owner
            .read_with(cx, |owner, _| {
                let tab = owner.pane(pane).tab();
                if owner.privacy.active()
                    || tab.id != id
                    || tab.preview.is_some()
                    || tab.navigation.pending().is_some()
                {
                    return None;
                }
                tab.listing.clone()
            })
            .ok()
            .flatten()
    }

    pub(super) fn prepare_gallery(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.photo_list(cx) else {
            self.gallery = Gallery::default();
            return;
        };
        if self
            .gallery
            .index
            .as_ref()
            .is_some_and(|idx| idx.matches(&list, &self.entry.path))
        {
            return;
        }
        if self.gallery.building.is_some() {
            return;
        }
        self.gallery.index = None;
        let path = self.entry.path.clone();
        self.gallery.building = Some(cx.spawn_in(win, async move |weak, cx| {
            let index = cx
                .background_spawn(async move { Index::build(&list, &path) })
                .await;
            let _ = weak.update_in(cx, |this, win, cx| {
                this.gallery.building = None;
                let pending = std::mem::take(&mut this.gallery.pending);
                this.gallery.index = index;
                if pending != 0 && this.gallery.index.is_some() {
                    this.browse(pending, true, win, cx);
                } else {
                    this.prefetch_neighbors(win, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn prefetch_neighbors(&self, win: &Window, cx: &gpui::App) {
        // 窗格已有独立的网络预读策略, 不按主窗口尺寸重复预读
        if self.pane.is_none()
            && self.source.is_some()
            && let Some(idx) = &self.gallery.index
            && let Some(provider) = &self.provider
            && let Some(list) = self.photo_list(cx)
            && idx.matches(&list, &self.entry.path)
        {
            // 按切到下一张时的显示区域预读, 不继承 ICO 或放大时的高分辨率请求.
            let mut area = self.sizing.automatic.unwrap_or_else(|| win.viewport_size());
            area.height -= px(FOOTER_HEIGHT);
            provider.prefetch_with(
                &self.entry,
                idx.nearby(&list),
                picture_edge(area, win.scale_factor()),
                self.prefs.network,
            );
        }
    }

    pub(super) fn photo_position(&self) -> Option<(usize, usize)> {
        self.gallery
            .index
            .as_ref()
            .map(|index| (index.position + 1, index.rows.len()))
    }

    pub(crate) fn browse(
        &mut self,
        delta: isize,
        images: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inside_folder() {
            self.folder_step(delta, window, cx);
            return;
        }
        if self.pane.is_none()
            && delta != 0
            && self.guard_leave(super::zip::Leave::Browse(delta, images), window, cx)
        {
            return;
        }
        if !self.dock_confirm && delta != 0 && self.photo_step(delta, window, cx) {
            return;
        }
        if self.dock_confirm || delta == 0 || !self.can_browse_photo(cx) {
            return;
        }
        let fonts = xfm_preview::font::supports(&self.entry.path);
        let images = images && (is_image(&self.entry) || fonts);
        #[cfg(windows)]
        if let Some(device) = &self.device.source {
            use xfm_filesystem::virtual_file::VirtualFile;
            if let Origin::List(pane, id) = self.origin
                && let Ok(Some(next)) = self.owner.update(cx, |owner, cx| {
                    if owner.privacy.active() {
                        return None;
                    }
                    let tab = owner.panes[pane.index()].tab_mut();
                    if tab.id != id {
                        return None;
                    }
                    let page = tab.device_mut()?;
                    if page.id() != device.device {
                        return None;
                    }
                    let item = page.preview_step(&device.object.id, delta, images)?;
                    cx.notify();
                    Some(item)
                })
            {
                let entry = next.descriptor();
                self.device.release(self.prefs.device.clear_close);
                self.device.source = Some(next);
                self.change_file(entry, self.origin.clone(), window, cx);
            }
            return;
        }
        let next = delta > 0;
        if images && matches!(self.origin, Origin::List(..)) {
            self.prepare_gallery(window, cx);
            if self.gallery.building.is_some() {
                self.gallery.pending = self.gallery.pending.saturating_add(delta);
                return;
            }
        }
        let file = self
            .owner
            .update(cx, |owner, cx| {
                if owner.privacy.active() {
                    return None;
                }
                let Origin::List(pane, id) = self.origin else {
                    if owner.desktop.view.hide_collection || owner.collection_busy() {
                        return None;
                    }
                    let (entry, source) =
                        owner
                            .collection
                            .step_preview_matching(&self.entry.path, next, images)?;
                    cx.notify();
                    return Some((entry, Origin::Station(source)));
                };
                let tab = owner.panes[pane.index()].tab_mut();
                if tab.id != id || tab.preview.is_some() || tab.navigation.pending().is_some() {
                    return None;
                }
                let list = tab.listing.as_ref()?;
                let row = if images {
                    let index = self.gallery.index.as_mut()?;
                    if !index.matches(list, &self.entry.path) {
                        return None;
                    }
                    index.moved(delta)?
                } else {
                    list.row_for(&self.entry.path)?.checked_add_signed(delta)?
                };
                let file = list.entry(row)?.clone();
                tab.selection
                    .select(list.paths(), row, SelectionMode::Replace);
                tab.scroll
                    .scroll_to_item(tab.line_for(row), ScrollStrategy::Center);
                cx.notify();
                Some((file, Origin::List(pane, id)))
            })
            .ok()
            .flatten();
        if let Some((file, origin)) = file {
            if !images {
                self.gallery = Gallery::default();
            }
            if let Some(pane) = &self.pane {
                let hidden = pane.show_hidden;
                let leaving = self.take_picture(window, cx);
                self.show_in_pane(origin, file, hidden, Bookmark::default(), window, cx);
                self.leaving = leaving;
                cx.notify();
            } else {
                self.change_file(file, origin, window, cx);
            }
        } else if images && !fonts {
            self.flash(
                if next {
                    xfm_core::tr("最后一张")
                } else {
                    xfm_core::tr("第一张")
                },
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::{Directory, Kind};
    fn entry(name: &str) -> Entry {
        let path = std::path::PathBuf::from(name);
        Entry {
            label: Default::default(),
            path,
            kind: Kind::File,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        }
    }
    #[test]
    fn wheel_steps_between_images_in_display_order_and_rejects_a_stale_position() {
        let mut list = Listing::new(
            Directory {
                entries: ["01.png", "02.txt", "03.png"].map(entry).into(),
                skipped: 0,
            },
            Default::default(),
        );
        list.order = vec![2, 1, 0].into();
        let mut gallery = Index::build(&list, "03.png".as_ref()).unwrap();
        let mut wheel = picture::Wheel::default();
        let down = wheel.turns(gpui::ScrollDelta::Lines(point(0., -3.)));
        assert_eq!(gallery.moved(down), Some(2));
        assert!(gallery.matches(&list, "01.png".as_ref()));
        assert!(!gallery.matches(&list, "03.png".as_ref()));
        assert_eq!(gallery.moved(down), None);
        let up = wheel.turns(gpui::ScrollDelta::Lines(point(0., 3.)));
        assert_eq!(gallery.moved(up), Some(0));
        list.snapshot = Arc::new(());
        assert!(!gallery.matches(&list, "03.png".as_ref()));
    }

    #[test]
    fn font_navigation_skips_links_and_non_fonts_in_visible_order() {
        let mut entries = ["A.ttf", "B.txt", "C.OTF", "D.jpg", "E.ttc", "F.ttf"].map(entry);
        entries[5].symlink = true;
        let mut list = Listing::new(
            Directory {
                entries: entries.into(),
                skipped: 0,
            },
            Default::default(),
        );
        list.order = vec![4, 5, 2, 1, 3, 0].into();
        let mut idx = Index::build(&list, "C.OTF".as_ref()).unwrap();
        assert_eq!(idx.moved(-1), Some(0));
        assert_eq!(idx.moved(-1), None);
        assert_eq!(idx.moved(2), Some(5));
        assert_eq!(idx.moved(1), None);
        assert!(idx.matches(&list, "A.ttf".as_ref()));
    }

    #[test]
    fn photo_order_follows_visible_rows_and_never_wraps() {
        let mut list = Listing::new(
            Directory {
                entries: ["A.JPG", "B.txt", "C.png", "D.pdf", "E.webp"]
                    .map(entry)
                    .into(),
                skipped: 0,
            },
            Default::default(),
        );
        let mut idx = Index::build(&list, "A.JPG".as_ref()).unwrap();
        assert_eq!(idx.moved(-1), None);
        assert_eq!(idx.moved(1), Some(2));
        assert_eq!(idx.nearby(&list).len(), 2);
        assert_eq!(idx.moved(1), Some(4));
        assert_eq!(idx.moved(1), None);
        list.order = vec![4, 3, 0].into();
        assert!(!idx.matches(&list, "E.webp".as_ref()));
        let mut idx = Index::build(&list, "E.webp".as_ref()).unwrap();
        assert_eq!(idx.moved(1), Some(2));
        assert_eq!(idx.moved(1), None);
    }
}
