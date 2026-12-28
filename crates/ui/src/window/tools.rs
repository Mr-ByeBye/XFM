mod layout;
use super::*;
use crate::{display::Display, search::Scope};
use layout::{Dock, Docks};
use xfm_core::{ToolKind, ToolPosition, ToolPositions};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ToolPage {
    #[default]
    Results,
    Collection,
    Terminal(usize),
}

impl ToolPage {
    fn kind(self) -> ToolKind {
        match self {
            Self::Results => ToolKind::Results,
            Self::Collection => ToolKind::Collection,
            Self::Terminal(_) => ToolKind::Terminal,
        }
    }
}

#[derive(Default)]
pub(crate) struct ToolPanel {
    // 排列顺序与激活顺序独立, 切换和拖动都不能改变另一项
    tabs: Vec<ToolPage>,
    preferred: Vec<ToolKind>,
    occupied: Vec<Option<ToolPage>>,
    recent: Vec<ToolPage>,
    positions: ToolPositions,
    auto: ToolPosition,
    pub visible: bool,
    pub maximized: bool,
    results_pinned: bool,
    pub focused: bool,
    detached_origin: Option<(PaneId, usize)>,
}

impl ToolPanel {
    pub(crate) fn restore_order(&mut self, order: &[ToolKind]) {
        self.preferred = order.iter().copied().take(64).collect();
        self.occupied = vec![None; self.preferred.len()];
    }

    // 会话 ID 只用于标记本次运行中的已占位置, 关闭标签不移动其他终端
    fn slot(&self, page: ToolPage) -> usize {
        self.occupied
            .iter()
            .position(|p| *p == Some(page))
            .unwrap_or(usize::MAX)
    }

    pub(super) fn save_order(&mut self, settings: &mut ToolbarSettings) {
        // 只改动当前打开的工具占据的槽位, 让暂时关闭的工具保留位置
        let mut ordered = self.tabs.iter().copied();
        for (slot, kind) in self.occupied.iter_mut().zip(&mut self.preferred) {
            if slot.is_some()
                && let Some(page) = ordered.next()
            {
                *kind = page.kind();
                *slot = Some(page);
            }
        }
        for page in ordered.take(64 - self.preferred.len()) {
            self.preferred.push(page.kind());
            self.occupied.push(Some(page));
        }
        settings.tool_tab_order.clone_from(&self.preferred);
    }

    fn current(&self) -> Option<ToolPage> {
        self.recent.last().copied()
    }

    pub(super) fn tabs_on(&self, side: ToolPosition) -> impl Iterator<Item = ToolPage> + '_ {
        self.tabs
            .iter()
            .copied()
            .filter(move |&page| self.side(page) == side)
    }

    pub(super) fn reorder(&mut self, from: ToolPage, to: ToolPage) -> bool {
        if from == to || self.side(from) != self.side(to) {
            return false;
        }
        let Some(source) = self.tabs.iter().position(|&p| p == from) else {
            return false;
        };
        let Some(target) = self.tabs.iter().position(|&p| p == to) else {
            return false;
        };
        self.tabs.remove(source);
        self.tabs.insert(target, from);
        true
    }
    pub(crate) fn terminal(&self) -> Option<usize> {
        match self.page_on(self.side(ToolPage::Terminal(0))) {
            Some(ToolPage::Terminal(id)) => Some(id),
            _ => None,
        }
    }
    pub(crate) fn collection(&self) -> bool {
        self.page_on(self.side(ToolPage::Collection)) == Some(ToolPage::Collection)
    }
    pub(crate) fn results(&self) -> bool {
        self.page_on(self.side(ToolPage::Results)) == Some(ToolPage::Results)
    }

    pub(super) fn activate_list(&mut self, id: PaneId) -> bool {
        let results = id == PaneId::Results;
        std::mem::replace(&mut self.focused, results) != results
    }

    fn file_target(&self, active: PaneId) -> PaneId {
        if self.visible && self.results() && (self.focused || self.maximized) {
            PaneId::Results
        } else {
            active
        }
    }

    pub(super) fn show(&mut self, page: ToolPage) {
        if !self.visible {
            self.tabs.clear();
            self.occupied.fill(None);
            self.recent.clear();
        }
        if !self.tabs.contains(&page) {
            if let Some(index) = self
                .preferred
                .iter()
                .enumerate()
                .position(|(i, k)| *k == page.kind() && self.occupied[i].is_none())
            {
                self.occupied[index] = Some(page);
            }
            let slot = self.slot(page);
            let at = self
                .tabs
                .iter()
                .position(|p| self.slot(*p) > slot)
                .unwrap_or(self.tabs.len());
            self.tabs.insert(at, page);
        }
        self.recent.retain(|&p| p != page);
        self.recent.push(page);
        self.visible = true;
        self.focused &= page == ToolPage::Results;
    }

    pub(crate) fn clear_results(&mut self) {
        if !self.results_pinned && !self.maximized {
            self.forget(ToolPage::Results);
        }
    }

    pub(super) fn forget(&mut self, page: ToolPage) {
        if page == ToolPage::Results {
            self.results_pinned = false;
        }
        let side = self.side(page);
        let active = self.page_on(side) == Some(page);
        let index = self.slot(page);
        if let Some(slot) = self.occupied.get_mut(index) {
            *slot = None;
        }
        self.tabs.retain(|&p| p != page);
        self.recent.retain(|&p| p != page);
        if active {
            self.maximized = false;
            if let Some(index) = self.recent.iter().rposition(|&p| self.side(p) == side) {
                let restored = self.recent.remove(index);
                self.recent.push(restored);
            }
            self.focused = self.visible && self.page_on(side) == Some(ToolPage::Results);
        }
        self.visible &= !self.tabs.is_empty();
    }

    pub(super) fn clear_terminals(&mut self) {
        while let Some(page) = self
            .tabs
            .iter()
            .copied()
            .find(|p| matches!(p, ToolPage::Terminal(_)))
        {
            self.forget(page);
        }
    }
}
impl DirectoryTab {
    fn park_query(&mut self) {
        self.restore_listing();
        if self.search.scope == Scope::Tree
            && self.search.query.is_empty()
            && !self.search.regex
            && !self.search.case_sensitive
            && !self.search.exact
        {
            self.parked_search = None;
            return;
        }
        self.parked_search = Some(Box::new((
            self.path().to_owned(),
            std::mem::take(&mut self.search),
        )));
    }

    fn restore_query(&mut self) {
        if let Some(saved) = self.parked_search.take() {
            let (path, search) = *saved;
            if self.accept_query(&path) {
                self.search = search;
            }
        }
    }

    fn accept_query(&self, path: &Path) -> bool {
        self.path() == path && self.navigation.pending().is_none_or(|req| req.path == path)
    }
}

impl Workspace {
    pub(crate) fn file_target(&self) -> PaneId {
        self.tools.file_target(self.active)
    }
    pub(crate) fn search_target(&self) -> PaneId {
        if self.toolbar_settings.separate_results
            && self.pane(self.active).tab().analysis.is_none()
            && !xfm_core::is_bin(self.pane(self.active).tab().path())
        {
            PaneId::Results
        } else {
            self.active
        }
    }
    pub(crate) fn bind_result_root(&mut self) {
        let source = self.pane(self.active).tab();
        let (path, sort) = (source.path().to_owned(), source.sort);
        self.tools.detached_origin = Some((self.active, source.id));
        let tab = self.panes[PaneId::Results.index()].tab_mut();
        tab.navigation = Navigation::new(path);
        tab.sort = sort;
    }
    pub(crate) fn reveal_tools(&mut self, window: &Window) {
        let changed = !self.tools.visible || !self.tools.results();
        self.tools.show(ToolPage::Results);
        if changed {
            self.remember(window);
        }
    }

    pub(super) fn close_tool_tab(
        &mut self,
        page: ToolPage,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = self.tools.side(page);
        let active = self.tools.page_on(side) == Some(page);
        if page == ToolPage::Results {
            self.reset_search(PaneId::Results, w, cx);
        }
        self.tools.forget(page);
        if active {
            self.focus_after_close(side, w, cx);
        } else {
            self.remember(w);
            cx.notify();
        }
    }

    // 关闭独立区域时不要把后续键盘输入送到另一侧的终端
    pub(super) fn focus_after_close(
        &mut self,
        side: ToolPosition,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tools.visible && self.tools.page_on(side).is_none() {
            self.cancel_inline_rename(cx);
            self.tools.focused = false;
            self.pane(self.active).list_focus.focus(w);
            self.remember(w);
            cx.notify();
        } else {
            self.focus_after_tool_change(w, cx);
        }
    }

    pub(super) fn focus_after_tool_change(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.cancel_inline_rename(cx);
        if self.tools.visible && self.tools.current() == Some(ToolPage::Collection) {
            self.check_collection(None, false, w, cx);
            self.focus_station(w);
        } else if !(self.tools.visible
            && matches!(self.tools.current(), Some(ToolPage::Terminal(_)))
            && self.focus_console(w, cx))
        {
            self.pane(self.file_target()).list_focus.focus(w);
        }
        self.remember(w);
        cx.notify();
    }
    pub(super) fn toggle_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.tabs.is_empty() {
            return;
        }
        self.tools.visible = !self.tools.visible;
        self.tools.maximized = false;
        self.tools.focused = self.tools.visible && self.tools.current() == Some(ToolPage::Results);
        self.focus_after_tool_change(window, cx);
    }
    pub(crate) fn set_separate(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on == self.toolbar_settings.separate_results {
            return;
        }
        if self.leave_rename_before(window, cx, move |this, w, cx| this.set_separate(on, w, cx)) {
            return;
        }
        self.cancel_inline_rename(cx);
        let from = self.search_target();
        let old = self.pane(from).tab();
        let root = old.path().to_owned();
        let s = &old.search;
        let (q, scope, re, case, exact) =
            (s.query.clone(), s.scope, s.regex, s.case_sensitive, s.exact);
        self.reset_search(from, window, cx);
        self.toolbar_settings.separate_results = on;
        if on {
            self.bind_result_root();
            for id in [PaneId::Left, PaneId::Right] {
                let pane = &mut self.panes[id.index()];
                for tab in &mut pane.tabs {
                    tab.park_query();
                }
                pane.sync_filter(window, cx);
                if pane.tab().watch_dirty && pane.tab().navigation.pending().is_none() {
                    self.request_directory(id, xfm_core::Intent::Refresh, window, cx);
                }
            }
        } else {
            self.tools.forget(ToolPage::Results);
            for pane in &mut self.panes[..2] {
                for tab in &mut pane.tabs {
                    tab.restore_query();
                }
            }
        }
        let origin = if on {
            (PaneId::Results, self.pane(PaneId::Results).tab().id)
        } else {
            self.tools
                .detached_origin
                .take()
                .unwrap_or_else(|| (self.active, self.pane(self.active).tab().id))
        };
        // 结果归还给原来的标签, 不能覆盖切换期间另一页挂起的查询
        if let Some(tab) = self.panes[origin.0.index()]
            .tabs
            .iter_mut()
            .find(|t| t.id == origin.1)
            && tab.accept_query(&root)
            && !tab.search.active()
        {
            let state = &mut tab.search;
            state.scope = scope;
            state.regex = re;
            state.case_sensitive = case;
            state.exact = exact;
            state.query = q;
        }
        for id in [PaneId::Left, PaneId::Right, PaneId::Results] {
            if (id == PaneId::Results) == on {
                self.panes[id.index()].sync_filter(window, cx);
                if (on || self.dual || id == self.active) && self.pane(id).tab().search.active() {
                    self.start_search(id, window, cx);
                }
            }
        }
        self.focus_after_tool_change(window, cx);
    }
    pub(super) fn resolve_docks(&mut self) {
        self.tools.resolve(
            self.toolbar_settings.positions(),
            self.dual && self.stacked,
            self.sidebar_visible && self.sidebar_right(),
        );
    }

    pub(super) fn maximize_tools(
        &mut self,
        page: ToolPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tools.show(page);
        self.tools.maximized = !self.tools.maximized;
        if page == ToolPage::Collection {
            self.focus_station(window);
            cx.notify();
            return;
        }
        if matches!(page, ToolPage::Terminal(_)) && self.focus_console(window, cx) {
            cx.notify();
            return;
        }
        self.activate_pane(PaneId::Results, window, cx);
        self.pane(PaneId::Results).list_focus.focus(window);
        cx.notify();
    }
    pub(super) fn dock_tools(
        &mut self,
        mut files: Div,
        docks: Docks,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        for dock in docks.slots.into_iter().flatten() {
            files = self.wrap_dock(files, dock, width, window, cx);
        }
        files
    }
    pub(super) fn tool_position_menu(
        &self,
        page: ToolPage,
        sidebar: bool,
        glyph: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let side = page.position(self.toolbar_settings.positions());
        ToolbarMenuTrigger(
            tool(
                if sidebar {
                    "station-position"
                } else {
                    "tool-placement"
                },
                glyph,
                None,
            )
            .xsmall(),
            xfm_core::tr("停靠位置"),
        )
        .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
            menu = menu.min_w(px(132.)).check_side(Side::Right);
            for (position, label) in [
                (Some(ToolPosition::Auto), xfm_core::tr("自动")),
                (None, xfm_core::tr("侧边栏")),
                (Some(ToolPosition::Bottom), xfm_core::tr("停靠底部")),
                (Some(ToolPosition::Left), xfm_core::tr("停靠左侧")),
                (Some(ToolPosition::Right), xfm_core::tr("停靠右侧")),
            ] {
                if position.is_none() && page != ToolPage::Collection {
                    continue;
                }
                let view = view.clone();
                let selected = position == if sidebar { None } else { Some(side) };
                menu = menu.item(PopupMenuItem::new(label).checked(selected).on_click(
                    move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let Some(value) = position else {
                                this.return_collection_to_sidebar(w, cx);
                                return;
                            };
                            if page == ToolPage::Collection {
                                this.desktop.view.collection_in_tools = true;
                            }
                            page.place(&mut this.toolbar_settings, value);
                            this.tools.show(page);
                            this.resolve_docks();
                            this.tools.maximized = false;
                            this.tools.focused = page == ToolPage::Results;
                            this.focus_after_tool_change(w, cx);
                        });
                    },
                ));
            }
            menu
        })
    }
    fn wrap_dock(
        &mut self,
        files: Div,
        dock: Dock,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let full = self.tools.maximized;
        let page = dock.page;
        let bottom = dock.side == ToolPosition::Bottom;
        let left = dock.side == ToolPosition::Left;
        let list_width = if bottom || full { width } else { dock.extent };
        let id = PaneId::Results;
        if page == ToolPage::Results {
            self.panes[id.index()].tab_mut().display = if list_width < 540. {
                Display::Results
            } else {
                Display::Details
            };
        }
        let p = self.palette;
        let collection = page == ToolPage::Collection;
        let menu = self.tool_position_menu(
            page,
            false,
            if bottom {
                "stacked"
            } else if left {
                "sidebar"
            } else {
                "sidebar-right"
            },
            cx,
        );
        let queue = self.queue_button("tools-queue", cx);
        let tabs = self.tool_tabs(page, list_width, queue.is_some(), window, cx);

        let title = div()
            .flex()
            .items_center()
            .h(theme::ADDRESS)
            .px(theme::GAP)
            .flex_shrink_0()
            .bg(p.chrome)
            .child(tabs)
            .children(queue)
            .when(page == ToolPage::Results, |row| {
                let pinned = self.tools.results_pinned;
                row.child(
                    tool(
                        "results-pin",
                        crate::icons::pin_symbol(pinned),
                        Some(if pinned {
                            xfm_core::tr("取消固定搜索结果")
                        } else {
                            xfm_core::tr("固定搜索结果")
                        }),
                    )
                    .xsmall()
                    .selected(pinned)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tools.results_pinned = !this.tools.results_pinned;
                        cx.notify();
                    })),
                )
            })
            .child(menu)
            .child(
                tool(
                    "tools-max",
                    if full {
                        "window-restore"
                    } else {
                        "window-maximize"
                    },
                    Some(if full {
                        xfm_core::tr("还原")
                    } else {
                        xfm_core::tr("最大化")
                    }),
                )
                .xsmall()
                .on_click(
                    cx.listener(move |this, _, window, cx| this.maximize_tools(page, window, cx)),
                ),
            )
            .child(
                tool("tools-close", "close", Some(xfm_core::tr("关闭当前标签")))
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_tool_panel(page, window, cx);
                    })),
            );
        let results = div()
            .id(("tool-results", dock.side as usize))
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(p.canvas)
            .child(title);
        let results = if collection {
            if self.station_tab().is_some() {
                results.child(
                    Button::new("focus-station-tab")
                        .small()
                        .label(xfm_core::tr("在标签页中打开文件驿站"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_station_tab(w, cx))),
                )
            } else {
                results.child(self.collection_view(list_width, cx))
            }
        } else if matches!(page, ToolPage::Terminal(_)) {
            results.children(self.console_view(list_width, cx))
        } else {
            let tab = self.pane(id).tab();
            let status = {
                let count = tab.visible().map_or(0, |l| l.order.len());
                if let Some(e) = tab.search.error.as_ref().or_else(|| self.panel_error(id)) {
                    e.clone()
                } else if !tab.search.active() {
                    xfm_core::tr("在顶部输入搜索内容").into()
                } else {
                    let root = if tab.search.scope == Scope::Local {
                        Scope::Local
                            .label(self.pane(id).restricted_search, self.pane(id).remote_search)
                            .to_owned()
                    } else {
                        tab.path().display().to_string()
                    };
                    let state = if tab.search.busy() {
                        xfm_core::tr("搜索中")
                    } else if count == xfm_filesystem::search::LIMIT {
                        xfm_core::tr("已达上限")
                    } else {
                        xfm_core::tr("匹配")
                    };
                    let skipped = tab.visible().map_or(0, |l| l.directory.skipped);
                    let warning = if skipped > 0 {
                        xfm_core::i18n::render(" | 跳过 {skipped} 项", &[format!("{}", skipped)])
                    } else {
                        String::new()
                    };
                    xfm_core::i18n::render(
                        "{state} {count} 项 | 已选 {} 项{}{warning} | {root}",
                        &[
                            state.to_string(),
                            format!("{}", count),
                            format!("{}", self.selection_count_for_bar(id, cx)),
                            tab.search.drive_status().to_string(),
                            warning.to_string(),
                            root.to_string(),
                        ],
                    )
                }
            };
            results
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if !this.operations.rename_recognizes_click() {
                            this.activate_pane(id, window, cx);
                        }
                    }),
                )
                .child(file_list::render(id, self, list_width, cx))
                .child(
                    div()
                        .h(theme::FOOTER)
                        .flex_shrink_0()
                        .px(theme::GAP)
                        .flex()
                        .items_center()
                        .bg(p.header)
                        .text_size(theme::SMALL_TEXT)
                        .text_color(
                            if tab.search.error.is_some() || self.panel_error(id).is_some() {
                                p.error
                            } else {
                                p.muted
                            },
                        )
                        .gap(theme::INSET)
                        .child(self.panel_selection(id))
                        .child(
                            div()
                                .min_w_0()
                                .max_w(gpui::relative(if tab.selection_count() > 0 {
                                    0.55
                                } else {
                                    1.
                                }))
                                .truncate()
                                .child(status),
                        ),
                )
        };
        let wrap = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when(bottom, |v| v.flex_col());
        if full {
            return wrap.child(results.size_full());
        }
        let handle = self.resize_handle(
            ResizeDrag::Tools {
                side: dock.side,
                extent: dock.extent,
                min: dock.min,
                max: dock.max,
            },
            ("tools-resize", dock.side as usize),
            p.border,
            cx,
        );
        let results = results
            .flex_shrink_0()
            .when(!bottom, |v| v.w(px(dock.extent)).h_full())
            .when(bottom, |v| v.h(px(dock.extent)).w_full());
        let content = if left {
            wrap.child(results).child(files)
        } else {
            wrap.child(files).child(results)
        };
        content
            .relative()
            .child(split::dock(handle, dock.side, dock.extent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ToolPage::*;

    #[test]
    fn entering_reopened_results_targets_their_list_even_without_selection() {
        for active in [PaneId::Left, PaneId::Right] {
            let mut panel = ToolPanel::default();
            panel.show(Results);
            panel.activate_list(PaneId::Results);
            for _ in 0..2 {
                panel.clear_results();
                assert_eq!(panel.file_target(active), active);
                panel.show(Results);
                assert_eq!(panel.file_target(active), active);
                panel.activate_list(PaneId::Results);
                assert_eq!(panel.file_target(active), PaneId::Results);
            }
            panel.results_pinned = true;
            panel.clear_results();
            panel.activate_list(active);
            assert_eq!(panel.file_target(active), active);
            panel.maximized = true;
            assert_eq!(panel.file_target(active), PaneId::Results);
        }
    }

    #[test]
    fn clear_only_dismisses_unpinned_normal_results() {
        let mut p = ToolPanel::default();
        p.show(Results);
        p.maximized = true;
        p.clear_results();
        assert!(p.visible);
        p.maximized = false;
        p.results_pinned = true;
        p.clear_results();
        assert!(p.visible);
        p.forget(Results);
        p.show(Results);
        p.clear_results();
        assert!(!p.visible);
    }

    #[test]
    fn parked_queries_are_per_tab_and_do_not_survive_navigation() {
        let mut a = DirectoryTab::new(1, "folder".into());
        let mut b = DirectoryTab::new(2, "folder".into());
        a.search.query = "first".into();
        b.search.query = "second".into();
        b.search.scope = Scope::Local;
        b.search.case_sensitive = true;
        a.park_query();
        b.park_query();
        assert!(!a.search.active() && !b.search.active());
        b.restore_query();
        a.restore_query();
        assert_eq!(a.search.query, "first");
        assert_eq!(b.search.query, "second");
        assert!(b.search.scope == Scope::Local && b.search.case_sensitive);
        b.park_query();
        b.navigation.begin(Intent::Open("other".into())).unwrap();
        b.restore_query();
        assert!(!b.search.active());
        assert!(b.parked_search.is_none());
    }

    #[test]
    fn restored_slots_do_not_launch_tools_or_restore_terminal_ids() {
        let mut prefs = ToolbarSettings::default();
        let mut panel = ToolPanel::default();
        for tab in [Results, Terminal(7), Collection, Terminal(9)] {
            panel.show(tab);
        }
        assert!(panel.reorder(Terminal(9), Results));
        panel.save_order(&mut prefs);
        let mut next = ToolPanel::default();
        next.restore_order(&prefs.tool_tab_order);
        assert!(next.tabs.is_empty() && !next.visible);
        for tab in [Collection, Terminal(1), Results, Terminal(2)] {
            next.show(tab);
        }
        assert_eq!(next.tabs, [Terminal(1), Results, Terminal(2), Collection]);
        next.forget(Results);
        assert!(next.reorder(Collection, Terminal(1)));
        next.save_order(&mut prefs);
        next.show(Results);
        assert_eq!(next.tabs, [Collection, Results, Terminal(1), Terminal(2)]);
    }

    #[test]
    fn reopening_terminal_fills_vacant_slot_without_moving_other_terminals() {
        let mut panel = ToolPanel::default();
        panel.restore_order(&[ToolKind::Terminal, ToolKind::Results, ToolKind::Terminal]);
        for page in [Terminal(1), Results, Terminal(2)] {
            panel.show(page);
        }
        panel.forget(Terminal(1));
        panel.save_order(&mut ToolbarSettings::default());
        panel.show(Terminal(3));
        assert_eq!(panel.tabs, [Terminal(3), Results, Terminal(2)]);
        panel.forget(Terminal(2));
        panel.show(Terminal(4));
        assert_eq!(panel.tabs, [Terminal(3), Results, Terminal(4)]);
    }

    #[test]
    fn closing_search_and_terminal_unwinds_to_station_once() {
        let mut panel = ToolPanel::default();
        panel.show(Collection);
        panel.show(Terminal(1));
        panel.show(Results);
        panel.show(Results);
        panel.forget(Results);
        assert_eq!(panel.terminal(), Some(1));
        panel.forget(Terminal(1));
        assert!(panel.visible && panel.collection());
        panel.forget(Collection);
        assert!(!panel.visible);
    }

    #[test]
    fn revisiting_pages_and_closing_background_tabs_leaves_no_stale_targets() {
        let mut panel = ToolPanel::default();
        panel.show(Collection);
        panel.show(Terminal(1));
        panel.show(Results);
        panel.show(Collection);
        panel.forget(Terminal(1));
        panel.forget(Collection);
        assert!(panel.visible && panel.results());
        panel.forget(Results);
        assert!(!panel.visible);
    }

    #[test]
    fn moving_station_to_sidebar_or_disabling_results_removes_only_that_page() {
        let mut panel = ToolPanel::default();
        panel.show(Results);
        panel.show(Collection);
        panel.show(Terminal(1));
        panel.forget(Collection);
        assert_eq!(panel.terminal(), Some(1));
        panel.forget(Terminal(1));
        assert!(panel.visible && panel.results());
        panel.forget(Results);
        assert!(!panel.visible);
    }

    #[test]
    fn closing_one_terminal_keeps_other_tabs_until_they_are_closed() {
        let mut panel = ToolPanel::default();
        panel.show(Collection);
        panel.show(Terminal(1));
        panel.show(Terminal(2));
        panel.forget(Terminal(2));
        assert_eq!(panel.terminal(), Some(1));
        assert_eq!(panel.tabs, [Collection, Terminal(1)]);
        panel.show(Terminal(3));
        panel.clear_terminals();
        assert!(panel.visible && panel.collection());
        assert_eq!(panel.tabs, [Collection]);
        panel.forget(Collection);
        assert!(!panel.visible);
    }

    #[test]
    fn only_open_tabs_render_and_closing_background_tabs_preserves_selection() {
        let mut panel = ToolPanel::default();
        panel.resolve(ToolPositions::default(), false, false);
        panel.show(Collection);
        assert_eq!(
            panel.tabs_on(ToolPosition::Bottom).collect::<Vec<_>>(),
            [Collection]
        );
        panel.show(Results);
        panel.show(Terminal(4));
        panel.forget(Results);
        panel.forget(Collection);
        assert_eq!(
            panel.tabs_on(ToolPosition::Bottom).collect::<Vec<_>>(),
            [Terminal(4)]
        );
        assert_eq!(panel.terminal(), Some(4));
        panel.forget(Terminal(4));
        assert!(panel.tabs.is_empty() && panel.current().is_none() && !panel.visible);
    }

    #[test]
    fn dragging_both_directions_is_independent_of_activation_and_dock() {
        let mut panel = ToolPanel::default();
        for page in [Results, Collection, Terminal(2), Terminal(3), Collection] {
            panel.show(page);
        }
        assert_eq!(panel.tabs, [Results, Collection, Terminal(2), Terminal(3)]);
        assert!(panel.reorder(Terminal(3), Results));
        assert_eq!(panel.tabs, [Terminal(3), Results, Collection, Terminal(2)]);
        assert!(panel.reorder(Results, Terminal(2)));
        assert_eq!(panel.tabs, [Terminal(3), Collection, Terminal(2), Results]);
        assert_eq!(panel.current(), Some(Collection));
        panel.resolve(
            ToolPositions {
                results: ToolPosition::Left,
                ..Default::default()
            },
            false,
            false,
        );
        assert!(!panel.reorder(Collection, Results));
        panel.forget(Terminal(2));
        assert!(!panel.reorder(Terminal(2), Collection));
        panel.show(Terminal(3));
        assert_eq!(panel.tabs, [Terminal(3), Collection, Results]);
    }

    #[test]
    fn new_tool_does_not_revive_a_hidden_panel() {
        let mut panel = ToolPanel::default();
        panel.show(Results);
        panel.show(Collection);
        panel.visible = false;
        panel.show(Terminal(1));
        panel.forget(Terminal(1));
        assert!(!panel.visible);
    }

    #[test]
    fn moving_terminal_reveals_station_and_keeps_search_independent() {
        use ToolPosition::*;
        let mut opts = ToolbarSettings {
            results_right: Some(false),
            ..Default::default()
        };
        let mut p = ToolPanel::default();
        p.resolve(opts.positions(), false, false);
        p.show(Collection);
        p.show(Terminal(2));
        assert!(!p.collection());
        Terminal(2).place(&mut opts, Right);
        p.resolve(opts.positions(), false, false);
        assert!(p.collection());
        p.show(Results);
        Results.place(&mut opts, Left);
        p.resolve(opts.positions(), true, true);
        assert_eq!(p.page_on(Left), Some(Results));
        assert_eq!(p.page_on(Right), Some(Terminal(2)));
        assert_eq!(p.page_on(Bottom), Some(Collection));
        p.maximized = true;
        assert!(!p.collection() && p.terminal().is_none());
        assert_eq!(
            p.geometry(&opts, true, true, 1200., 800.)
                .slots
                .iter()
                .flatten()
                .count(),
            1
        );
        p.maximized = false;
        p.show(Terminal(2));
        p.forget(Terminal(2));
        assert!(p.results() && p.collection() && p.terminal().is_none());
        p.show(Collection);
        p.forget(Collection);
        assert!(p.results() && !p.collection());
    }

    #[test]
    fn shared_edge_restores_only_its_own_pages() {
        use ToolPosition::*;
        let mut p = ToolPanel::default();
        p.resolve(
            ToolPositions {
                results: Left,
                collection: Bottom,
                terminal: Bottom,
            },
            false,
            true,
        );
        p.show(Collection);
        p.show(Results);
        p.show(Terminal(7));
        p.forget(Terminal(7));
        assert_eq!(p.current(), Some(Collection));
        assert!(p.results());
        p.resolve(ToolPositions::default(), true, true);
        assert_eq!(p.page_on(Left), Some(Collection));
        assert!(!p.results());
        p.resolve(ToolPositions::default(), true, false);
        assert_eq!(p.page_on(Right), Some(Collection));
    }

    #[test]
    fn narrow_layout_preserves_file_space_without_overwriting_sizes() {
        use ToolPosition::*;
        let mut p = ToolPanel::default();
        p.resolve(
            ToolPositions {
                results: Left,
                collection: Bottom,
                terminal: Right,
            },
            false,
            true,
        );
        p.show(Results);
        p.show(Collection);
        p.show(Terminal(7));
        let opts = ToolbarSettings {
            tools_left_width: 340,
            results_width: 395,
            ..Default::default()
        };
        for width in [540., 900., 1200., 1800.] {
            let docks = p.geometry(&opts, true, false, width, 760.);
            assert!(docks.center >= (0.4 * width).min(620.));
            let [Some(l), Some(r), Some(b)] = docks.slots else {
                panic!("missing dock")
            };
            assert!((l.extent + r.extent + docks.center - width).abs() < 0.01);
            assert_eq!(b.extent, 260.);
            if width > 1600. {
                assert_eq!((l.extent, r.extent), (340., 395.));
            }
        }
    }

    #[test]
    fn dock_follows_layout_unless_overridden() {
        let mut opts = ToolbarSettings::default();
        assert!(!opts.separate_results);
        let geom = |o: &ToolbarSettings, dual, stacked| {
            let mut p = ToolPanel::default();
            p.show(Results);
            p.resolve(o.positions(), dual && stacked, false);
            p.geometry(o, dual, stacked, 1200., 890.)
                .slots
                .into_iter()
                .flatten()
                .next()
                .unwrap()
        };
        assert_eq!(geom(&opts, false, true).side, ToolPosition::Bottom);
        assert_eq!(geom(&opts, true, false).extent, 260.);
        assert_eq!(geom(&opts, true, true).side, ToolPosition::Right);
        opts.results_right = Some(false);
        opts.results_height = 324;
        assert_eq!(geom(&opts, true, true).extent, 324.);
        opts.results_right = Some(true);
        assert_eq!(geom(&opts, true, false).extent, 380.);
    }
}
