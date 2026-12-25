use crate::theme;
use gpui::{Pixels, px};

#[cfg(any(target_os = "macos", test))]
mod swipe;
#[cfg(target_os = "macos")]
pub(crate) use swipe::HistorySwipe;
mod zoom;
pub(crate) use zoom::{ZoomWheel, zoom_percent};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Display {
    #[default]
    Details,
    List,
    Small,
    Medium,
    Large,
    Tiles,
    Thumbnails,
    Preview,
    Photos,
    Results,
    // 保留原视图. 相同尺寸的详情,列表,图标和缩略图绘制规则不同.
    Zoom(zoom::Scale),
}

impl Display {
    pub fn details(self) -> bool {
        matches!(self.preset(), Self::Details | Self::Preview)
    }
    pub fn stacked(self) -> bool {
        matches!(self.preset(), Self::Medium | Self::Large | Self::Thumbnails)
    }
    pub fn spaced(self) -> bool {
        self.stacked() || matches!(self.preset(), Self::Tiles | Self::Small)
    }

    pub fn cell_inset(self) -> gpui::Point<Pixels> {
        if self.spaced() {
            gpui::point(px(4.), px(2.))
        } else {
            gpui::point(px(0.), px(0.))
        }
    }
    pub fn icon_size(self) -> f32 {
        match self {
            Self::Zoom(scale) => f32::from(scale.size),
            Self::Medium => 36.,
            Self::Large => 52.,
            Self::Tiles => 36.,
            Self::Photos => 160.,
            Self::Thumbnails => 100.,
            Self::Preview => 48.,
            Self::Small => 20.,
            _ => 15.,
        }
    }
    pub const MODES: [Self; 8] = [
        Self::Details,
        Self::List,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::Tiles,
        Self::Thumbnails,
        Self::Preview,
    ];
    pub fn item(self) -> (&'static str, &'static str) {
        match self {
            Self::Details => ("view-details", xfm_core::tr("详情")),
            Self::List => ("view-list", xfm_core::tr("列表")),
            Self::Small => ("view-small", xfm_core::tr("小图标")),
            Self::Medium => ("view-medium", xfm_core::tr("中等图标")),
            Self::Large => ("view-large", xfm_core::tr("大图标")),
            Self::Tiles => ("view-tiles", xfm_core::tr("平铺")),
            Self::Thumbnails => ("image", xfm_core::tr("缩略图")),
            Self::Photos => ("image", xfm_core::tr("照片流")),
            Self::Results => ("view-list", xfm_core::tr("搜索结果")),
            Self::Preview => ("view-preview", xfm_core::tr("详情+缩略图")),
            Self::Zoom(_) => self.preset().item(),
        }
    }
    pub fn grid(self, width: f32) -> Grid {
        let icon = self.icon_size();
        let (min, height) = match self.preset() {
            Self::Details | Self::List => (width.max(1.), theme::ROW + px(icon - 15.)),
            Self::Small => (158. + icon, px(icon + 10.)),
            Self::Medium | Self::Large | Self::Thumbnails | Self::Zoom(_) => {
                // 保持大图标 115px,缩略图 142px 的原列宽. 中间档线性变化.
                let min = if icon <= 52. {
                    icon + 63.
                } else {
                    115. + (icon - 52.) * (142. - 115.) / (100. - 52.)
                };
                (min.max(icon + 24.), px(icon + 38.))
            }
            Self::Tiles => (189. + icon, px(60_f32.max(icon + 12.))),
            Self::Photos => (width.max(1.), px(46.)),
            Self::Results => (width.max(1.), px(46.)),
            Self::Preview => (width.max(1.), theme::ROW.max(px(icon + 8.))),
        };
        let width = (width - 12.).max(1.);
        let cols = (width / min).floor().max(1.) as usize;
        Grid {
            cols,
            height,
            cell: px(width / cols as f32),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grid {
    pub cols: usize,
    pub height: Pixels,
    pub cell: Pixels,
}
impl Grid {
    pub fn row(self, y: Pixels) -> usize {
        (f32::from(y) / f32::from(self.height)).floor() as usize
    }
    pub fn col(self, x: Pixels) -> usize {
        ((f32::from(x) / f32::from(self.cell)).floor() as usize).min(self.cols - 1)
    }
    pub fn index(self, x: Pixels, y: Pixels) -> usize {
        self.row(y) * self.cols + self.col(x)
    }
}

impl crate::window::Workspace {
    pub(crate) fn store_directory_view(
        &mut self,
        id: crate::window::PaneId,
        columns: Option<Vec<xfm_core::DetailColumn>>,
    ) {
        let tab = self.panes[id.index()].tab();
        if id == crate::window::PaneId::Results || tab.search.active() {
            return;
        }
        let Some((mode, icon_size)) = tab.base_display().saved() else {
            return;
        };
        let prefs = &mut self.desktop.view;
        let columns = if tab.virtual_location() {
            // 此电脑的列按面板宽度自动排布, 不复制文件目录的列设置.
            Vec::new()
        } else {
            columns.unwrap_or_else(|| {
                prefs
                    .directory_view(tab.path())
                    .map(|v| v.columns.clone())
                    .unwrap_or_else(|| prefs.detail_columns[id.index()].clone())
            })
        };
        prefs.save_directory_view(xfm_core::DirectoryView {
            path: tab.path().to_owned(),
            mode,
            photo_group: tab.photo_group,
            icon_size,
            key: tab.sort.key,
            descending: tab.sort.descending,
            extra: tab.sort.extra,
            columns,
        });
    }

    pub(crate) fn reset_directory_view(
        &mut self,
        id: crate::window::PaneId,
        w: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if id == crate::window::PaneId::Results
            || self.pane(id).tab().search.active()
            || (self.pane(id).tab().tree.enabled() && !self.pane(id).tab().tree_available())
        {
            return;
        }
        self.activate_pane(id, w, cx);
        self.pane(id).list_focus.focus(w);

        self.prepare_object_display(id, Display::Details, w, cx);
        let pane = &mut self.panes[id.index()];
        pane.column_scroll.set_offset(Default::default());
        let tab = pane.tab_mut();
        self.desktop
            .view
            .directory_views
            .retain(|v| v.path != tab.path());
        self.desktop
            .view
            .folders
            .rules
            .retain(|r| r.scope != xfm_core::ViewScope::Here || r.view.path != tab.path());
        if tab.tree.enabled() {
            tab.tree_override = Some(false);
            tab.leave_tree();
        }
        tab.photo_group = 0;
        tab.display = Display::Details;
        tab.zoom_wheel = Default::default();
        tab.sort.key = xfm_core::SortKey::Name;
        tab.sort.descending = false;
        tab.sort.extra = Default::default();
        tab.scroll = Default::default();
        if self.desktop.view.folders.rule(tab.path()).is_some() {
            let path = tab.path().to_owned();
            self.refresh_folders(Some(&path), None, w, cx);
            return;
        }
        if !xfm_core::is_network(tab.path()) {
            self.change_view(id, w, cx);
        }
        self.remember(w);
        cx.notify();
    }

    pub(crate) fn photos_available(&self, id: crate::window::PaneId) -> bool {
        let tab = self.pane(id).tab();
        id != crate::window::PaneId::Results && !tab.virtual_location() && !tab.search.recursive()
    }

    pub(crate) fn set_display(
        &mut self,
        id: crate::window::PaneId,
        mode: Display,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if xfm_core::is_bin(self.pane(id).tab().path())
            || (mode.preset() == Display::Photos && !self.photos_available(id))
        {
            return;
        }
        self.panes[id.index()].tab_mut().leave_columns();
        cx.notify();
        self.panes[id.index()].tab_mut().zoom_wheel = Default::default();
        self.apply_display(id, mode, true, window, cx);
    }

    fn apply_display(
        &mut self,
        id: crate::window::PaneId,
        mode: Display,
        switch_view: bool,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if id == crate::window::PaneId::Results
            || (self.pane(id).tab().tree.enabled() && !self.pane(id).tab().tree_available())
            || self.file_drag.is_some()
            || self
                .operations
                .inline_rename(id, self.pane(id).tab().id)
                .is_some()
        {
            return;
        }
        self.activate_pane(id, window, cx);
        self.pane(id).list_focus.focus(window);
        let tab = self.panes[id.index()].tab_mut();
        if switch_view && tab.tree_active() {
            tab.tree_override = Some(false);
            tab.leave_tree();
            if tab.pending_cached {
                self.change_view(id, window, cx);
            }
            self.sync_watch(id, window, cx);
            self.remember(window);
            cx.notify();
        }

        self.prepare_object_display(id, mode, window, cx);
        let tab = self.panes[id.index()].tab_mut();
        if tab.display == mode {
            return;
        }
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        if tab.virtual_location() {
            #[cfg(windows)]
            if tab.computer() {
                self.browser.drives.restore_anchor(
                    tab,
                    &scroll,
                    mode,
                    scroll.bounds().size.width.into(),
                );
            }
        } else if mode.preset() != Display::Photos && tab.display.preset() != Display::Photos {
            zoom::restore_anchor(tab, &scroll, mode);
        }
        if (mode.preset() == Display::Photos) != (tab.display.preset() == Display::Photos) {
            tab.scroll = Default::default();
        }
        tab.update_display(mode);
        tab.preview_scroll = gpui::UniformListScrollHandle::new();
        self.marquee = None;
        if switch_view {
            self.store_directory_view(id, None);
            self.remember(window);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_and_hits_agree_on_every_view() {
        for mode in Display::MODES {
            for width in [350., 517., 1024.] {
                let grid = mode.grid(width);
                for i in 0..100 {
                    let x = grid.cell * ((i % grid.cols) as f32 + 0.5);
                    let y = grid.height * ((i / grid.cols) as f32 + 0.5);
                    assert_eq!(grid.index(x, y), i);
                }
            }
        }
    }
}
