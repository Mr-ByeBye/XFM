//! 每个标签从开启分栏的目录向下展开. 左侧保留已经浏览过的目录快照,
//! 操作其中的文件时将该列交回标准文件列表, 复用选区, 菜单和文件操作检查.
use super::*;
use crate::{
    display::Display,
    icons::icon,
    tab::{DirectoryTab, Listing},
    theme,
    window::ResizeDrag,
};
use gpui_component::scroll::{Scrollbar, ScrollbarShow};
use std::path::Path;
use xfm_core::{Kind, Sort};

pub(crate) struct Columns {
    // 横向展开的根可随地址跳转改变, 退出位置固定在启用分栏的那一刻
    pub(crate) origin: (PathBuf, usize),
    root: PathBuf,
    pub(crate) location: Option<(PathBuf, Sort)>,
    pub(crate) previous: Display,
    pub(crate) previous_tree: Option<bool>,
    stop: Arc<AtomicBool>,
    parents: Vec<Column>,
    widths: Vec<f32>,
    horizontal: ScrollHandle,
}
struct Column {
    failed: bool,
    dir: PathBuf,
    list: Option<Listing>,
    scroll: UniformListScrollHandle,
}
// 手柄覆盖在列边界上, 不参与分配宽度. 当前目录默认填满余下空间.
fn layout_widths(viewport: f32, parents: usize, custom: &[f32]) -> Vec<f32> {
    let mut widths = Vec::with_capacity(parents + 1);
    let mut used = 0.;
    for index in 0..=parents {
        let size = custom
            .get(index)
            .copied()
            .filter(|n| *n > 0.)
            .unwrap_or_else(|| {
                if index == parents {
                    (viewport - used).max(viewport.clamp(130., 230.))
                } else {
                    (viewport / 3.).clamp(160., 258.)
                }
            });
        widths.push(size);
        used += size;
    }
    widths
}

impl Drop for Columns {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed)
    }
}
impl Columns {
    pub(crate) fn transfer(&self) -> (xfm_core::TransferPath, Vec<f32>, Option<bool>) {
        (
            xfm_core::TransferPath(self.root.clone()),
            self.widths.clone(),
            self.previous_tree,
        )
    }
    pub(crate) fn transferred(
        data: (xfm_core::TransferPath, Vec<f32>, Option<bool>),
        origin: Option<(xfm_core::TransferPath, usize)>,
        previous: Display,
    ) -> Self {
        Self {
            origin: origin.map_or_else(|| (data.0.0.clone(), 0), |(p, i)| (p.0, i)),
            root: data.0.0,
            previous,
            previous_tree: data.2,
            stop: Default::default(),
            location: None,
            parents: Vec::new(),
            widths: data.1,
            horizontal: Default::default(),
        }
    }

    fn parents_for(&mut self, path: &Path) -> Vec<PathBuf> {
        if !path.starts_with(&self.root) {
            self.root = path.into();
            self.widths.clear()
        }
        let mut dirs = path
            .ancestors()
            .skip(1)
            .take_while(|p| p.starts_with(&self.root))
            .map(Path::to_owned)
            .collect::<Vec<_>>();
        dirs.reverse();
        dirs
    }
    pub(crate) fn resize(&mut self, index: usize, width: f32) {
        if index <= self.parents.len() {
            if index >= self.widths.len() {
                self.widths.resize(index + 1, 0.);
            }
            self.widths[index] = width.clamp(132., 680.);
        }
    }
    pub(crate) fn drop_path(&self, pos: Point<Pixels>) -> Option<PathBuf> {
        if !self.horizontal.bounds().contains(&pos) {
            return None;
        }
        for col in &self.parents {
            let scroll = col.scroll.0.borrow().base_handle.clone();
            let bounds = scroll.bounds();
            if bounds.contains(&pos) && pos.x < bounds.right() - px(12.) {
                let list = col.list.as_ref()?;
                let i = ((pos.y - bounds.top() - scroll.offset().y) / theme::ROW).floor() as usize;
                return Some(
                    list.entry(i)
                        .filter(|e| crate::tree::expandable(e))
                        .map_or_else(|| col.dir.clone(), |e| e.path.clone()),
                );
            }
        }
        None
    }
}

impl DirectoryTab {
    pub(crate) fn columns_active(&self) -> bool {
        self.columns.is_some()
            && !self.virtual_location()
            && !self.search.active()
            && !self.tree_active()
            && self.display.details()
    }
    pub(crate) fn can_columns(&self) -> bool {
        self.columns_active()
            || (!self.virtual_location()
                && !self.search.active()
                && self.navigation.pending().is_none()
                && self.listing.as_ref().is_some_and(|l| l.has_folders))
    }
    pub(crate) fn columns_tip(&self, cx: &gpui::App) -> String {
        let label = tr(if self.columns_active() {
            "退出分栏浏览"
        } else if self.can_columns() {
            "分栏浏览"
        } else if !self.virtual_location()
            && !self.search.active()
            && self.navigation.pending().is_none()
            && self.listing.is_some()
        {
            "当前目录没有可浏览的子文件夹"
        } else {
            "当前不可用"
        });
        if self.can_columns()
            && let Some(key) = crate::commands::views::command_hint("ColumnBrowser", cx)
        {
            format!("{label} ({key})")
        } else {
            label.into()
        }
    }
    pub(crate) fn retain_column(&mut self, previous: &Path) {
        let child = self.path().parent() == Some(previous);
        if let Some(state) = &mut self.columns
            && child
            && let Some(list) = self.listing.as_ref()
        {
            state.parents.retain(|c| c.dir != previous);
            state.parents.push(Column {
                failed: false,
                dir: previous.into(),
                list: Some(list.clone()),
                scroll: self.scroll.clone(),
            });
        }
    }
    fn column_return(&self) -> Option<(xfm_core::Intent, Option<PathBuf>)> {
        let (path, cursor) = &self.columns.as_ref()?.origin;
        if self.path() == path && self.navigation.pending().is_none_or(|r| r.path == *path) {
            return None;
        }
        let child = self
            .path()
            .ancestors()
            .find(|p| p.parent() == Some(path))
            .map(Path::to_owned);
        Some((
            xfm_core::Intent::ReturnTo {
                path: path.clone(),
                cursor: *cursor,
            },
            child,
        ))
    }
    pub(crate) fn leave_columns(&mut self) {
        if let Some(cols) = self.columns.take() {
            self.display = cols.previous;
            self.tree_override = cols.previous_tree;
        }
    }
}
impl Workspace {
    pub(crate) fn toggle_columns(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if id == PaneId::Results || !self.pane(id).tab().can_columns() || self.file_drag.is_some() {
            return;
        }
        self.cancel_inline_rename(cx);
        self.activate_pane(id, w, cx);
        let pane = &mut self.panes[id.index()];
        let default = pane.tree_default;
        pane.column_scroll.set_offset(Default::default());
        let tab = pane.tab_mut();
        if tab.columns.is_some() {
            let returning = tab.column_return();
            tab.leave_columns();
            tab.apply_tree_default(default);
            if let Some((intent, child)) = returning {
                self.request_directory(id, intent, w, cx);
                self.panes[id.index()].tab_mut().reveal = child;
            }
        } else {
            tab.leave_tree();
            tab.columns = Some(Columns {
                origin: (tab.path().to_owned(), tab.navigation.history().1),
                root: tab.path().to_owned(),
                previous: tab.display,
                previous_tree: tab.tree_override,
                stop: Arc::default(),
                location: None,
                parents: vec![],
                widths: vec![],
                horizontal: Default::default(),
            });
            tab.tree_override = Some(false);
            tab.display = Display::Details;
        }
        self.sync_watch(id, w, cx);
        self.pane(id).list_focus.focus(w);
        cx.notify()
    }
    pub(crate) fn column_left(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = self.file_target();
        let tab = self.pane(id).tab();
        if !tab.columns_active() {
            return false;
        }
        if let Some(dest) = tab.path().parent()
            && tab.columns.as_ref().is_some_and(|c| c.root != tab.path())
        {
            let path = tab.path().to_owned();
            self.navigate(id, dest.into(), w, cx);
            self.panes[id.index()].tab_mut().reveal = Some(path);
        }
        true
    }
    pub(crate) fn sync_columns(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let tab = self.panes[id.index()].tab_mut();
        if !tab.columns_active() {
            return;
        }
        let path = tab.path().to_owned();
        let sort = tab.sort;
        let key = tab.id;
        let Some(state) = &mut tab.columns else {
            return;
        };
        if state
            .location
            .as_ref()
            .is_some_and(|(p, s)| *p == path && *s == sort)
        {
            return;
        }
        let refresh = state.location.as_ref().is_none_or(|(_, s)| *s != sort);
        state.stop.store(true, Ordering::Relaxed);
        state.location = Some((path.clone(), sort));
        state.stop = Arc::default();
        let dirs = state.parents_for(&path);
        let mut old = std::mem::take(&mut state.parents);
        let mut load = Vec::new();
        for dir in dirs {
            let existing = old
                .iter()
                .position(|c| c.dir == dir)
                .map(|i| old.swap_remove(i));
            if refresh || existing.as_ref().is_none_or(|c| c.list.is_none()) {
                load.push(dir.clone());
            }
            state.parents.push(existing.unwrap_or(Column {
                failed: false,
                dir,
                list: None,
                scroll: Default::default(),
            }))
        }
        if !old.is_empty() {
            let retired = old.into_iter().filter_map(|c| c.list).collect::<Vec<_>>();
            cx.background_spawn(async move { drop(retired) }).detach()
        }
        state.horizontal.scroll_to_item(state.parents.len());
        if load.is_empty() {
            return;
        }
        let stop = state.stop.clone();
        let ticket = stop.clone();
        let api = self.browser.platform.clone();
        let task = cx.background_spawn(async move {
            let mut parents = Vec::new();
            for dir in load.into_iter().rev() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let list = xfm_filesystem::read_directory(api.as_ref(), &dir, &stop, |_| {})
                    .ok()
                    .map(|d| Listing::new(d, sort));
                parents.push((dir, list));
            }
            parents
        });
        cx.spawn(async move |weak, cx| {
            let parents = task.await;
            if ticket.load(Ordering::Relaxed) {
                return;
            }
            let _ = weak.update(cx, |ws, cx| {
                if let Some(tab) = ws.panes[id.index()].tabs.iter_mut().find(|t| t.id == key)
                    && let Some(cols) = &mut tab.columns
                    && Arc::ptr_eq(&ticket, &cols.stop)
                {
                    for (dir, list) in parents {
                        if let Some(c) = cols.parents.iter_mut().find(|c| c.dir == dir) {
                            if c.list.is_none()
                                && let Some(pos) = list
                                    .as_ref()
                                    .and_then(|l| l.paths().position(|e| path.starts_with(e)))
                            {
                                c.scroll.scroll_to_item(pos, ScrollStrategy::Center);
                            }
                            c.failed = list.is_none();
                            c.list = list;
                        }
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn activate_column(
        &mut self,
        id: PaneId,
        index: usize,
        path: &Path,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = self.pane(id).tab();
        if tab.navigation.pending().is_some() || self.operations.inline_rename(id, tab.id).is_some()
        {
            return false;
        }
        let Some(col) = tab.columns.as_ref().and_then(|v| v.parents.get(index)) else {
            return false;
        };
        let Some(list) = col.list.clone() else {
            return false;
        };
        if path.parent() != Some(&col.dir) || list.row_for(path).is_none() {
            return false;
        }
        let dir = col.dir.clone();
        let scroll = col.scroll.clone();
        self.activate_pane(id, w, cx);
        self.pane(id).list_focus.focus(w);
        self.use_column_listing(id, dir, list, w, cx);
        self.panes[id.index()].tab_mut().scroll = scroll;
        true
    }
    pub(crate) fn column_view(&self, id: PaneId, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let tab = self.pane(id).tab();
        let Some(state) = &tab.columns else {
            return div();
        };
        let scroll = state.horizontal.clone();
        let mut row = div()
            .id(("columns", id.index()))
            .relative()
            .flex()
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&scroll);
        // 列表滚轮只上下翻页, 不把同一次纵向滚动再转换为整组分栏的横移
        row.style().restrict_scroll_to_axis = Some(true);
        let widths = layout_widths(width, state.parents.len(), &state.widths);
        for (index, c) in state.parents.iter().enumerate() {
            let size = widths[index];
            let parent = c.dir.clone();
            let label = crate::tab::path_title(&parent);
            let list = uniform_list(
                ("ancestor", index),
                c.list.as_ref().map_or(0, |l| l.order.len()),
                cx.processor(move |ws, range: std::ops::Range<usize>, _, cx| {
                    let tab = ws.pane(id).tab();
                    let Some(c) = tab.columns.as_ref().and_then(|v| v.parents.get(index)) else {
                        return Vec::new();
                    };
                    let drop_target = ws.file_drop_target(id);
                    range
                        .filter_map(|i| {
                            let entry = c.list.as_ref()?.entry(i)?.clone();
                            let folder = entry.kind == Kind::Directory;
                            let drag = entry.clone();
                            let menu = entry.clone();
                            Some(
                                div()
                                    .id(i)
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(theme::GAP)
                                    .h(theme::ROW)
                                    .px(theme::INSET)
                                    .cursor_pointer()
                                    .when(
                                        tab.path().starts_with(&entry.path)
                                            || drop_target.as_ref() == Some(&entry.path),
                                        |d| d.bg(p.selected),
                                    )
                                    .hover(move |d| d.bg(p.hover))
                                    .child(
                                        icon(if folder { "folder" } else { "file" })
                                            .size(px(15.))
                                            .text_color(if folder { p.folder } else { p.muted }),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().child(
                                        crate::file_list::display_name(&entry, &ws.desktop.view),
                                    ))
                                    .when(folder, |d| {
                                        d.child(icon("chevron").size(px(12.)).text_color(p.muted))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |ws, e: &MouseDownEvent, w, cx| {
                                            ws.activate_pane(id, w, cx);
                                            ws.pane(id).list_focus.focus(w);
                                            if e.modifiers == Default::default() {
                                                ws.start_file_drag(id, drag.clone(), e.position);
                                            }
                                        }),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |ws, e: &MouseDownEvent, w, cx| {
                                            if ws.activate_column(id, index, &menu.path, w, cx) {
                                                ws.panes[id.index()]
                                                    .tab_mut()
                                                    .select_context_target(&menu.path);
                                                ws.open_platform_context_menu(
                                                    id,
                                                    e.position,
                                                    Some(&menu),
                                                    w,
                                                    cx,
                                                );
                                            }
                                            cx.stop_propagation()
                                        }),
                                    )
                                    .on_click(cx.listener(move |ws, ev: &ClickEvent, w, cx| {
                                        if folder && ev.modifiers() == Default::default() {
                                            ws.navigate(id, entry.path.clone(), w, cx)
                                        } else if ws.activate_column(id, index, &entry.path, w, cx)
                                        {
                                            ws.select_row(id, &entry.path, ev, w, cx);
                                        }
                                    })),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(c.scroll.clone())
            .flex_1()
            .w_full();
            row = row.child(
                div()
                    .w(px(size))
                    .h_full()
                    .min_h_0()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(("parent", index))
                            .h(theme::ROW)
                            .bg(p.header)
                            .px(theme::INSET)
                            .flex()
                            .items_center()
                            .flex_none()
                            .cursor_pointer()
                            .child(div().min_w_0().truncate().child(label))
                            .on_click(cx.listener(move |ws, _, w, cx| {
                                ws.navigate(id, parent.clone(), w, cx)
                            })),
                    )
                    .when(c.list.is_none(), |d| {
                        d.child(tr(if c.failed {
                            "无法读取目录"
                        } else {
                            "正在读取..."
                        }))
                    })
                    .child(list),
            );
        }
        let last = widths[state.parents.len()];
        row = row.child(
            div()
                .flex()
                .flex_col()
                .h_full()
                .w(px(last))
                .flex_none()
                .child(crate::file_list::render(id, self, last, cx)),
        );
        // 最后叠加所有手柄, 避免右侧列表盖住命中区. 裁掉末列外的半个手柄,
        // 防止仅有一个目录时也出现额外的水平滚动范围.
        let mut edge = px(0.);
        let mut handles = div().absolute().left_0().top_0().h_full().overflow_hidden();
        for (index, size) in widths.into_iter().enumerate() {
            edge += px(size);
            handles = handles.child(
                Self::resize_handle(
                    ResizeDrag::BrowserColumn {
                        pane: id,
                        index,
                        width: size,
                    },
                    ("column-resize", index),
                    p.border,
                    cx,
                )
                .absolute()
                .top_0()
                .left(edge - theme::DIVIDER * 0.5),
            );
        }
        row = row.child(handles.w(edge.max(px(width))));
        let overflow = edge > px(width);
        div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .w_full()
            .when(overflow, |d| d.pb(px(10.)))
            .child(row)
            .when(overflow, |d| {
                d.child(Scrollbar::horizontal(&scroll).scrollbar_show(ScrollbarShow::Always))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Columns, DirectoryTab, Display, Listing, Path};
    fn state(root: &Path) -> Columns {
        Columns {
            origin: (root.into(), 0),
            root: root.into(),
            previous: Display::List,
            previous_tree: None,
            stop: Arc::default(),
            location: None,
            parents: vec![],
            widths: vec![],
            horizontal: Default::default(),
        }
    }
    #[test]
    fn dividers_do_not_reserve_space_or_trigger_horizontal_scroll() {
        assert_eq!(super::layout_widths(900., 0, &[]), [900.]);
        assert_eq!(super::layout_widths(900., 2, &[]), [258., 258., 384.]);
        assert_eq!(
            super::layout_widths(730.5, 2, &[220., 280.5]),
            [220., 280.5, 230.]
        );
        assert_eq!(
            super::layout_widths(730., 2, &[220., 280.5]),
            [220., 280.5, 230.]
        );
        assert_eq!(super::layout_widths(900., 1, &[250., 302.]), [250., 302.]);
    }
    #[test]
    fn starts_here_and_only_expands_descendants() {
        let base = Path::new("home/downloads");
        let mut c = state(base);
        assert!(c.parents_for(base).is_empty());
        let dirs = c.parents_for(&base.join("a/b/c/d"));
        assert_eq!(dirs.len(), 4);
        assert_eq!(dirs[0], base);
        assert_eq!(
            c.parents_for(&base.join("a/other")),
            vec![base.to_owned(), base.join("a")]
        );
        assert!(c.parents_for(Path::new("elsewhere")).is_empty());
    }
    #[test]
    fn closing_columns_returns_to_entry_after_drill_down_or_a_different_root() {
        let root = Path::new("start");
        let mut tab = DirectoryTab::new(1, root.into());
        tab.columns = Some(state(root));
        tab.tree_override = Some(false);
        assert_eq!(tab.snapshot().tree_override, None);
        assert!(tab.column_return().is_none());
        let req = tab
            .navigation
            .begin(xfm_core::Intent::Open(root.join("a/b")))
            .unwrap();
        assert!(tab.column_return().is_some());
        tab.navigation.complete(req.id, true);
        let (_, child) = tab.column_return().unwrap();
        assert_eq!(child, Some(root.join("a")));
        let req = tab
            .navigation
            .begin(xfm_core::Intent::Open("elsewhere".into()))
            .unwrap();
        tab.navigation.complete(req.id, true);
        tab.columns
            .as_mut()
            .unwrap()
            .parents_for(Path::new("elsewhere"));
        let (intent, child) = tab.column_return().unwrap();
        assert!(child.is_none());
        let req = tab.navigation.begin(intent).unwrap();
        assert_eq!(req.path, root);
    }

    #[test]
    fn empty_folder_allows_exit_but_not_entry() {
        let mut tab = DirectoryTab::new(1, "empty".into());
        tab.listing = Some(Listing::new(xfm_core::Directory::default(), tab.sort));
        assert!(!tab.can_columns());
        tab.display = Display::Details;
        tab.columns = Some(state(tab.path()));
        assert!(tab.can_columns());
        tab.leave_columns();
        assert_eq!(tab.display, Display::List);
    }
}
