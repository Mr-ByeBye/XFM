//! 文件拖动时按栏和标签 ID 计时, 任务随本次拖动结束而取消
use super::*;
use xfm_core::TabLayout;

#[derive(Clone, PartialEq, Eq)]
struct Group {
    pane: PaneId,
    index: Option<usize>,
    name: String,
    layout: TabLayout,
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Member(PaneId, usize),
    Section(Group),
}

const TAB_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Default)]
pub(super) struct DragTabs {
    pending: Option<(Target, gpui::Task<()>)>,
    // 只影响本次文件拖动的显示映射, 不改会话中的折叠和固定状态
    expanded: Option<Group>,
    // 组展开时指针下可能出现新成员, 必须实际移动后才可投递给它
    origin: Option<Point<Pixels>>,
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

    pub(crate) fn drag_group(&self, pane: PaneId) -> Option<&str> {
        let g = self
            .file_drag
            .as_ref()?
            .active
            .as_ref()?
            .tabs
            .expanded
            .as_ref()?;
        if g.pane != pane || g.layout != self.desktop.view.tab_layout() {
            return None;
        }
        if let Some(i) = g.index
            && self
                .tab_groups
                .get(i)
                .is_none_or(|group| group.name != g.name)
        {
            return None;
        }
        self.pane(pane)
            .tabs
            .iter()
            .any(|t| t.group == g.name)
            .then_some(g.name.as_str())
    }

    fn group_target(&self, pos: Point<Pixels>) -> Option<Group> {
        if self.tools.maximized || self.privacy.active() || self.tab_groups.is_empty() {
            return None;
        }
        let layout = self.desktop.view.tab_layout();
        [PaneId::Left, PaneId::Right].into_iter().find_map(|pane| {
            if !self.dual_visible() && pane != self.active {
                return None;
            }
            let index = self.tab_targets[pane.index()]
                .try_borrow()
                .ok()?
                .file_group_at(pos)?;
            let name = match index {
                Some(i) => self.tab_groups.get(i)?.name.as_str(),
                None if layout == TabLayout::Levels => "",
                None => return None,
            };
            let p = self.pane(pane);
            let shown = self.drag_group(pane);
            if shown == Some(name)
                || !match layout {
                    TabLayout::Tree => p.collapsed_groups.contains(name),
                    TabLayout::Line => p.line.folded(name),
                    TabLayout::Levels => shown.unwrap_or(&p.tab().group) != name,
                }
                || !p.tabs.iter().any(|t| t.group == name)
            {
                return None;
            }
            Some(Group {
                pane,
                index,
                name: name.to_owned(),
                layout,
            })
        })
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
        let Some(active) = self.file_drag.as_ref().and_then(|d| d.active.as_ref()) else {
            return;
        };
        if active
            .tabs
            .origin
            .is_some_and(|start| !crossed_drag_threshold(start, cursor))
        {
            return;
        }
        let target = self
            .drag_tab_at(cursor)
            .map(|(p, i)| Target::Member(p, i))
            .or_else(|| self.group_target(cursor).map(Target::Section));
        let over = self.folder_tab_at(cursor);
        let Some(active) = self.file_drag.as_mut().and_then(|d| d.active.as_mut()) else {
            return;
        };
        active.tabs.origin = None;
        active.tabs.over = over;
        if active.tabs.pending.as_ref().map(|(key, _)| key) == target.as_ref() {
            return;
        }
        active.tabs.pending = target.map(|key| {
            let expected = key.clone();
            let timer = cx.background_executor().timer(TAB_DELAY);
            let task = cx.spawn_in(window, async move |weak, cx| {
                timer.await;
                let _ = weak.update_in(cx, |ws, win, cx| {
                    ws.fire_drag_target(expected, win, cx);
                });
            });
            (key, task)
        });
    }

    fn fire_drag_target(&mut self, key: Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.file_drag.as_ref() else {
            return;
        };
        let Some(active) = &drag.active else { return };
        let cursor = active.cursor;
        if active.tabs.pending.as_ref().map(|(k, _)| k) != Some(&key)
            || self.live_drag_source(drag).is_none()
        {
            return;
        }
        let (pane, id) = match key {
            Target::Section(group) => {
                if self.group_target(cursor).as_ref() != Some(&group) {
                    return;
                }
                if let Some(a) = self.file_drag.as_mut().and_then(|d| d.active.as_mut()) {
                    a.tabs.pending = None;
                    a.tabs.over = None;
                    a.tabs.origin = Some(cursor);
                    a.tabs.expanded = Some(group);
                    self.group_peek = None;
                    cx.notify();
                }
                return;
            }
            Target::Member(pane, id) if self.drag_tab_at(cursor) == Some((pane, id)) => (pane, id),
            _ => return,
        };
        let Some(index) = self.pane(pane).tabs.iter().position(|t| t.id == id) else {
            return;
        };
        // 避免单组展开把来源收起, 造成鼠标下的标签在松键前跳动
        let temporary = self.drag_group(pane) == Some(self.pane(pane).tabs[index].group.as_str());
        self.switch_group_member(pane, index, temporary, window, cx);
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
