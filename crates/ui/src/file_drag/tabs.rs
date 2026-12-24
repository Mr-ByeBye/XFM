//! 文件拖动时按栏和标签 ID 计时, 任务随本次拖动结束而取消
use super::*;

const TAB_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Default)]
pub(super) struct DragTabs {
    pending: Option<((PaneId, usize), gpui::Task<()>)>,
    // 同栏切页时保留原来的来源和另一栏目标, 单独记录用户停留过的同栏目标
    pub(super) sibling: Option<Location>,
}

impl Workspace {
    fn drag_tab_at(&self, cursor: Point<Pixels>) -> Option<(PaneId, usize)> {
        if self.tools.maximized || self.privacy.active() {
            return None;
        }
        [PaneId::Left, PaneId::Right].into_iter().find_map(|id| {
            if !self.dual_visible() && self.active != id {
                return None;
            }
            let tab = self.tab_at(id, cursor)?;
            (self.pane(id).tab().id != tab).then_some((id, tab))
        })
    }

    pub(super) fn track_drag_tab(
        &mut self,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.drag_tab_at(cursor);
        let Some(active) = self.file_drag.as_mut().and_then(|d| d.active.as_mut()) else {
            return;
        };
        if active.tabs.pending.as_ref().map(|(key, _)| *key) == target {
            return;
        }
        active.tabs.pending = target.map(|key| {
            let timer = cx.background_executor().timer(TAB_DELAY);
            let task = cx.spawn_in(window, async move |weak, cx| {
                timer.await;
                let _ = weak.update_in(cx, |ws, win, cx| {
                    ws.switch_drag_tab(key, win, cx);
                });
            });
            (key, task)
        });
    }

    fn switch_drag_tab(
        &mut self,
        key: (PaneId, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.file_drag.as_ref() else {
            return;
        };
        let Some(active) = &drag.active else { return };
        let cursor = active.cursor;
        let (pane, id) = key;
        if active.tabs.pending.as_ref().map(|(k, _)| *k) != Some(key)
            || self.drag_tab_at(cursor) != Some(key)
            || self.live_drag_source(drag).is_none()
        {
            return;
        }
        let Some(index) = self.pane(pane).tabs.iter().position(|t| t.id == id) else {
            return;
        };
        self.switch_tab(pane, index, window, cx);
        if self.pane(pane).tab().id != id {
            return;
        }
        let target = self.tab_location(pane);
        if let Some(drag) = &mut self.file_drag
            && let Some(active) = &mut drag.active
        {
            active.tabs.pending = None;
            if pane == drag.source.pane {
                active.tabs.sibling = (target != drag.source).then_some(target);
            } else {
                drag.target = target;
            }
        }
        self.probe_drop(cursor, window, cx);
        cx.notify();
    }

    pub(super) fn live_drag_source<'a>(&self, drag: &'a FileDrag) -> Option<&'a Location> {
        let source = &drag.source;
        let pane = self.pane(source.pane);
        let current = pane.tab();
        let tab = if current.id == source.tab {
            current
        } else {
            let sibling = drag.active.as_ref()?.tabs.sibling.as_ref()?;
            if current.id != sibling.tab || current.path() != sibling.path {
                return None;
            }
            pane.tabs.iter().find(|t| t.id == source.tab)?
        };
        (tab.path() == source.path
            && tab.listing.is_some()
            && tab.preview.is_none()
            && tab.navigation.pending().is_none())
        .then_some(source)
    }
}
