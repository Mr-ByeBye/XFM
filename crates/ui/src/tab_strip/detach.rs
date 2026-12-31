use super::*;
use xfm_core::tr;
use xfm_core::{TabTransfer, TransferPath};

impl TabDrag {
    pub(super) fn outside(&self, w: &Window) -> bool {
        let size = w.viewport_size();
        self.cursor.x < px(0.)
            || self.cursor.y < px(0.)
            || self.cursor.x >= size.width
            || self.cursor.y >= size.height
    }
}
impl Workspace {
    pub(crate) fn tab_drag_image(&self, w: &Window) -> Option<gpui::Div> {
        let drag = self.tab_drag.as_ref().filter(|d| d.moved)?;
        let source = self.pane(drag.source);
        let tab = source.tabs.iter().find(|t| t.id == drag.id)?;
        let label = if drag.push.captured() && !drag.outside(w) {
            if drag.push.ready() {
                tr("松开收起标签组")
            } else {
                tr("向上轻推收起标签组")
            }
        } else if drag.destination.is_some() {
            tr("移动标签页")
        } else if drag.outside(w) {
            tr("移动到新窗口")
        } else {
            tr("拖到窗口外新建窗口")
        };
        let p = self.palette;
        let at = drag.cursor;
        let size = w.viewport_size();
        let hint = if !drag.push.captured()
            && (tab.locked || tab.locked_path.is_some() || source.tabs.len() == 1)
        {
            tr("锁定页或最后一页会保留在原窗口")
        } else {
            label
        };
        Some(
            div()
                .absolute()
                .left((at.x + px(12.)).clamp(px(4.), (size.width - px(234.)).max(px(4.))))
                .top((at.y + px(14.)).clamp(px(4.), (size.height - px(64.)).max(px(4.))))
                .w(px(228.))
                .px_2()
                .py_1()
                .bg(p.chrome)
                .border_1()
                .border_color(p.accent)
                .rounded(theme::RADIUS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(if let Some(root) = self.browser.clouds.root(tab.path()) {
                            self.browser.clouds.glyph(root, 16.)
                        } else {
                            icon("folder")
                                .text_color(p.folder)
                                .size(px(16.))
                                .into_any_element()
                        })
                        .child(div().flex_1().truncate().child(self.tab_title(tab))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .truncate()
                        .child(hint),
                ),
        )
    }
    pub(crate) fn duplicate_window(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.active;
        self.transfer_window(id, self.pane(id).tab().id, true, w, cx);
    }
    pub(super) fn detach_tab(
        &mut self,
        id: PaneId,
        key: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.transfer_window(id, key, false, w, cx);
    }
    fn transfer_window(
        &mut self,
        id: PaneId,
        key: usize,
        keep: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let pane = &mut self.panes[id.index()];
        let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == key) else {
            return;
        };
        if !tab.can_detach() {
            self.shell_menu_feedback(tr("仅支持已加载的本地或网络目录标签页"), cx);
            return;
        }
        let Some((mode, icon_size)) = tab.base_display().saved() else {
            return;
        };
        let path = tab.path().to_owned();
        let prefs = &self.desktop.view;
        let columns = prefs
            .directory_view(&path)
            .map(|v| v.columns.clone())
            .unwrap_or_else(|| prefs.detail_columns[id.index()].clone());
        let view = xfm_core::DirectoryView {
            path: path.clone(),
            mode,
            icon_size,
            photo_group: tab.photo_group,
            key: tab.sort.key,
            descending: tab.sort.descending,
            extra: tab.sort.extra,
            columns,
        };
        let (history, cursor) = tab.navigation.history();
        let scroll = tab.scroll.0.borrow().base_handle.offset();
        let state = tab.snapshot();
        let mut next = state.clone();
        next.split_pair = None;
        next.group.clear();
        next.group_member = None;
        next.tree_override = Some(tab.tree_active());
        let selection = tab.selection.snapshot();
        let expanded = tab.tree.expanded.clone();
        let packet = TabTransfer {
            tab: next,
            view,
            history: history.iter().cloned().map(TransferPath).collect(),
            cursor,
            selection: vec![],
            focus: tab.selection.cursor().map(|p| TransferPath(p.to_owned())),
            scroll: [scroll.x.into(), scroll.y.into()],
            columns: tab.columns.as_ref().map(|c| c.transfer()),
            column_origin: tab
                .columns
                .as_ref()
                .map(|c| (TransferPath(c.origin.0.clone()), c.origin.1)),
            expanded: expanded.iter().cloned().map(TransferPath).collect(),
        };
        tab.detaching = true;
        let api = self.browser.platform.clone();
        let check = selection.clone();
        let task = cx.background_spawn(async move {
            let mut packet = packet;
            packet.selection = selection.iter().cloned().map(TransferPath).collect();
            api.detach_tab(&path, packet.encode()?)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                let pane = &mut ws.panes[id.index()];
                let Some(i) = pane.tabs.iter().position(|t| t.id == key) else {
                    return;
                };
                let t = &mut pane.tabs[i];
                t.detaching = false;
                if result.is_err() {
                    ws.shell_menu_feedback(tr("未确认新窗口已打开, 已保留原标签页"), cx)
                } else if keep {
                    cx.notify();
                    return;
                } else if t.locked || t.locked_path.is_some() || pane.tabs.len() == 1 {
                    ws.shell_menu_feedback(tr("已在新窗口打开, 锁定页或最后一页已保留"), cx)
                } else if !ws.privacy.active()
                    && pane.tabs[i].can_detach()
                    && pane.tabs[i].snapshot() == state
                    && pane.tabs[i].tree.expanded == expanded
                    && pane.tabs[i].selection.snapshot() == check
                {
                    ws.close_tab(id, i, w, cx)
                } else {
                    ws.shell_menu_feedback(tr("标签页状态已变化, 已保留原标签页"), cx)
                }
                cx.notify()
            });
        })
        .detach();
    }
}
impl DirectoryTab {
    pub(super) fn can_detach(&self) -> bool {
        !self.detaching
            && self.normal_listing().is_some()
            && !self.virtual_location()
            && !self.search.active()
            && self.navigation.pending().is_none()
    }
    pub(crate) fn restore_transfer(&mut self) -> bool {
        let Some(state) = self.incoming.take() else {
            return false;
        };
        if !self.navigation.restore_history(
            state.history.into_iter().map(|p| p.0).collect(),
            state.cursor,
        ) {
            return false;
        }
        if let Some(cols) = state.columns {
            self.columns = Some(crate::inspector::columns::Columns::transferred(
                cols,
                state.column_origin,
                crate::display::Display::restored(&state.view),
            ));
            self.display = crate::display::Display::Details;
            self.tree_override = Some(false);
        }
        if let Some(list) = &self.listing {
            if let Some(focus) = state.focus
                && let Some(row) = list.row_for(&focus.0)
                && state.selection.contains(&focus)
            {
                self.selection
                    .select(list.paths(), row, xfm_core::SelectionMode::Replace);
            }
            self.selection.add(
                state
                    .selection
                    .iter()
                    .map(|p| p.0.as_path())
                    .filter(|p| list.row_for(p).is_some()),
            );
        }
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(gpui::point(px(state.scroll[0]), px(state.scroll[1])));
        // 子分支失效时不通知源窗口关闭, 避免静默丢失深层选区
        self.selection.len() == state.selection.len()
            && state
                .expanded
                .iter()
                .all(|p| self.tree.expanded.contains(&p.0))
    }
}
