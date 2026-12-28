//! 文件拖动时按栏和标签 ID 计时, 任务随本次拖动结束而取消
use super::*;

const TAB_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Default)]
pub(super) struct DragTabs {
    pending: Option<((PaneId, usize), gpui::Task<()>)>,
    // 直接在标签上松手也要核对上次鼠标移动时命中的目录, 不依赖切页计时器
    pub(super) over: Option<Location>,
    // 同栏切页时保留原来的来源和另一栏目标, 单独记录用户停留过的同栏目标
    pub(super) sibling: Option<Location>,
}

impl DirectoryTab {
    pub(crate) fn drop_folder(&self) -> Option<&Path> {
        // 会话恢复的后台标签可以尚未加载列表, 只接受已确定的普通目录路径
        (self.path().is_absolute()
            && !self.virtual_location()
            && !self.search.active()
            && self.error.is_none()
            && self.preview.is_none()
            && self.navigation.pending().is_none())
        .then(|| self.path())
    }
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct ShellTabs {
    entries: Vec<(usize, PathBuf)>,
}

#[cfg(windows)]
impl ShellTabs {
    // 仅布局更新时同步, 复用未变化的路径. OLE 回调不借用工作区或访问磁盘
    pub(super) fn sync(&mut self, tabs: &[DirectoryTab]) {
        let mut count = 0;
        for tab in tabs {
            let Some(path) = tab.drop_folder() else {
                continue;
            };
            if let Some((id, dir)) = self.entries.get_mut(count) {
                *id = tab.id;
                if dir != path {
                    path.clone_into(dir);
                }
            } else {
                self.entries.push((tab.id, path.to_owned()));
            }
            count += 1;
        }
        self.entries.truncate(count);
    }

    pub(super) fn path(&self, tab: usize) -> Option<&Path> {
        self.entries
            .iter()
            .find(|(id, _)| *id == tab)
            .map(|(_, path)| path.as_path())
    }
}

impl Workspace {
    fn visible_tab_at(&self, cursor: Point<Pixels>) -> Option<(PaneId, usize)> {
        if self.tools.maximized || self.privacy.active() {
            return None;
        }
        [PaneId::Left, PaneId::Right].into_iter().find_map(|id| {
            if !self.dual_visible() && self.active != id {
                return None;
            }
            let tab = self.tab_at(id, cursor)?;
            Some((id, tab))
        })
    }

    fn drag_tab_at(&self, cursor: Point<Pixels>) -> Option<(PaneId, usize)> {
        self.visible_tab_at(cursor)
            .filter(|&(pane, tab)| self.pane(pane).tab().id != tab)
    }

    pub(super) fn folder_tab_at(&self, cursor: Point<Pixels>) -> Option<Location> {
        let (pane, tab) = self.visible_tab_at(cursor)?;
        let directory = self
            .pane(pane)
            .tabs
            .iter()
            .find(|t| t.id == tab)?
            .drop_folder()?;
        Some(Location {
            pane,
            tab,
            path: directory.to_owned(),
        })
    }

    pub(crate) fn highlight_drop_tab(&self, pane: PaneId) -> Option<usize> {
        #[cfg(windows)]
        if let Some((id, tab)) = self.incoming.hover {
            return (id == pane).then_some(tab).flatten();
        }
        let drag = self.file_drag.as_ref()?;
        let active = drag.active.as_ref()?;
        let target = active.tabs.over.as_ref().filter(|t| t.pane == pane)?;
        (self.operations.can_transfer() && self.drop_directory(drag, active.cursor).is_some())
            .then_some(target.tab)
    }

    pub(super) fn track_drag_tab(
        &mut self,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.drag_tab_at(cursor);
        let over = self.folder_tab_at(cursor);
        let Some(active) = self.file_drag.as_mut().and_then(|d| d.active.as_mut()) else {
            return;
        };
        active.tabs.over = over;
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
