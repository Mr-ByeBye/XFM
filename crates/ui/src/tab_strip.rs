use std::{cell::RefCell, rc::Rc};
mod customize;
mod finder;
pub(crate) mod line;
pub(crate) use finder::Finder;
fn tab_symbol(tab: &DirectoryTab) -> &'static str {
    let root = crate::tab::volume_root(tab.path());
    if tab.locked_path.is_some() {
        path_lock_icon(tab.locked)
    } else if tab.split_pair.is_some() && !tab.locked {
        "dual"
    } else if tab.analysis.is_some() {
        "disk"
    } else if xfm_core::is_station(tab.path()) {
        "collection"
    } else if xfm_core::is_dashboard(tab.path()) {
        "dashboard"
    } else if xfm_core::is_network(tab.path()) && !tab.locked {
        "database"
    } else if xfm_core::is_bin(tab.path()) {
        "trash"
    } else if tab.computer() {
        #[cfg(windows)]
        let tablet = tab.device().is_some();
        #[cfg(not(windows))]
        let tablet = false;
        if tablet { "tablet" } else { "desktop" }
    } else if root {
        "disk"
    } else if tab.locked {
        "lock"
    } else {
        "folder"
    }
}
mod detach;
pub(crate) mod groups;
mod pair;
mod tree;
mod viewport;
use xfm_core::{TabButton, TabClose, TabColor, TabOutlines};

use crate::{
    icons::icon,
    tab::DirectoryTab,
    theme,
    window::{PaneId, Workspace, tool},
};
use gpui::{
    Bounds, ClickEvent, Context, MouseButton, Pixels, Point, ScrollHandle, Window, canvas, div,
    prelude::*, px,
};
use gpui_component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};

fn path_lock_icon(tab_locked: bool) -> &'static str {
    if tab_locked {
        "folder-path-lock"
    } else {
        "folder-path"
    }
}

#[derive(Default)]
pub(crate) struct HitAreas {
    vertical: bool,
    levels: Option<Box<groups::LevelRow>>,
    strip: Option<Bounds<Pixels>>,
    tree_button: Option<Bounds<Pixels>>,
    sticky: Option<(usize, usize, Bounds<Pixels>)>,
    open_menu: Option<gpui::Subscription>,
    tabs: Vec<TabEdges>,
    groups: Vec<GroupHit>,
    blocks: Vec<StripBlock>,
    grips: Vec<line::Grip>,
    scroll: ScrollHandle,
    active_tab: Option<usize>,
    viewport: viewport::State,
}

#[derive(Clone, Copy)]
struct StripBlock {
    first: usize,
    group: Option<usize>,
    tab: Option<usize>,
    position: xfm_core::GroupPosition,
}

struct GroupHit {
    index: usize,
    area: Bounds<Pixels>,
    expanded_members: usize,
}

impl GroupHit {
    fn bounds(&self, top: Pixels) -> Bounds<Pixels> {
        let mut area = self.area;
        if self.expanded_members > 0
            && let Some(y) = tree::sticky_y(
                area.top(),
                area.bottom() + theme::TAB_HEIGHT * self.expanded_members as f32,
                top,
            )
        {
            area.origin.y = y;
        }
        area
    }
}

struct TabEdges {
    id: usize,
    left: Pixels,
    right: Pixels,
}

pub(crate) type Targets = Rc<RefCell<HitAreas>>;

#[derive(Clone, Copy)]
struct Insertion {
    pane: PaneId,
    group: Option<usize>,
    before: Option<usize>,
}

pub(crate) struct TabDrag {
    source: PaneId,
    id: usize,
    origin: Point<Pixels>,
    cursor: Point<Pixels>,
    edge_scroll: Option<gpui::Task<()>>,
    moved: bool,
    push: line::Push,
    destination: Option<Insertion>,
}

impl HitAreas {
    // 双层的未分组入口也能在文件拖动时临时显示, 仅有组头的范围可触发
    pub(crate) fn file_group_at(&self, cursor: Point<Pixels>) -> Option<Option<usize>> {
        if let Some(row) = &self.levels {
            return row.item(cursor).map(|(key, _)| key);
        }
        if !self.scroll.bounds().contains(&cursor) {
            return None;
        }
        self.header_at(cursor).map(|(index, _)| Some(index))
    }

    fn group_at(&self, cursor: Point<Pixels>) -> Option<usize> {
        self.grips
            .iter()
            .find_map(|g| g.target(cursor))
            .or_else(|| self.header_at(cursor).map(|(index, _)| index))
    }
    // 边缘拖动会在重绘之前重新命中, 与吸顶绘制共用同一坐标计算
    fn header_at(&self, cursor: Point<Pixels>) -> Option<(usize, Bounds<Pixels>)> {
        let top = self.scroll.bounds().top();
        self.groups.iter().find_map(|group| {
            let b = group.bounds(top);
            b.contains(&cursor).then_some((group.index, b))
        })
    }

    fn insertion_edge(&self, before: Option<usize>) -> Option<Pixels> {
        let Some(id) = before else {
            return self.tabs.last().map(|tab| tab.right);
        };
        let index = self.tabs.iter().position(|tab| tab.id == id)?;
        let left = self.tabs[index].left;
        let previous = index.checked_sub(1).map(|index| self.tabs[index].right);
        // 两页之间可能隔着组名, 插入线不能画在组名中央
        Some(
            previous
                .filter(|right| left - *right <= px(20.))
                .map_or(left, |right| (right + left) * 0.5),
        )
    }
}

impl HitAreas {
    pub(crate) fn tab_at(&self, cursor: Point<Pixels>) -> Option<usize> {
        self.strip.filter(|strip| strip.contains(&cursor))?;
        if !self.scroll.bounds().contains(&cursor)
            || (self.vertical && self.group_at(cursor).is_some())
        {
            return None;
        }
        let offset = self.axis(cursor);
        self.tabs
            .iter()
            .find(|tab| offset >= tab.left && offset < tab.right)
            .map(|tab| tab.id)
    }
}

impl Workspace {
    pub(crate) fn tab_at(&self, pane: PaneId, cursor: Point<Pixels>) -> Option<usize> {
        self.tab_targets[pane.index()]
            .try_borrow()
            .ok()?
            .tab_at(cursor)
    }

    pub(crate) fn move_tab_drag(&mut self, cursor: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.tab_drag else {
            return;
        };
        drag.moved |= (cursor.x - drag.origin.x).abs() >= px(5.)
            || (cursor.y - drag.origin.y).abs() >= px(5.);
        if !drag.moved {
            return;
        }
        drag.cursor = cursor;
        if drag.push.track(drag.origin, cursor) {
            drag.destination = None;
            drag.track_edge(false, cx);
            cx.notify();
            return;
        }
        drag.destination = [PaneId::Left, PaneId::Right]
            .into_iter()
            .filter(|pane| self.dual || *pane == self.active)
            .find_map(|pane| {
                let areas = self.tab_targets[pane.index()].borrow();
                if let Some(target) = areas
                    .levels
                    .as_ref()
                    .and_then(|row| row.drop_at(pane, cursor))
                {
                    return Some(target);
                }
                areas.strip.filter(|bounds| bounds.contains(&cursor))?;
                let viewport = areas.scroll.bounds();
                if !viewport.contains(&cursor) {
                    return None;
                }
                if let Some(group) = areas.group_at(cursor) {
                    return Some(Insertion {
                        pane,
                        group: Some(group),
                        before: None,
                    });
                }
                let before = areas
                    .tabs
                    .iter()
                    .filter(|tab| tab.right > areas.axis(viewport.origin))
                    .find(|tab| areas.axis(cursor) < (tab.left + tab.right) * 0.5)
                    .map(|tab| tab.id);
                Some(Insertion {
                    pane,
                    before,
                    group: None,
                })
            });
        let edge = drag.destination.is_some_and(|to| {
            self.tab_targets[to.pane.index()]
                .borrow()
                .edge_delta(cursor)
                .is_some()
        });
        drag.track_edge(edge, cx);
        cx.notify();
    }

    pub(crate) fn finish_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.take() else {
            return;
        };
        if drag.moved {
            if drag.push.captured() && !drag.outside(window) {
                if drag.push.ready()
                    && self.desktop.view.tab_layout() == xfm_core::TabLayout::Line
                    && let Some(name) = self
                        .pane(drag.source)
                        .tabs
                        .iter()
                        .find(|t| t.id == drag.id)
                        .map(|t| t.group.clone())
                    && !self.pane(drag.source).line.folded(&name)
                {
                    line::toggle(self, drag.source, &name, window, cx);
                }
            } else if let Some(to) = drag.destination {
                self.move_directory_tab(drag.source, drag.id, to, window, cx);
            } else if drag.outside(window) {
                self.detach_tab(drag.source, drag.id, window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        if self.tab_drag.take().is_some_and(|drag| drag.moved) {
            cx.notify();
        }
    }

    fn move_directory_tab(
        &mut self,
        from: PaneId,
        tab_id: usize,
        to: Insertion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.pane(from).tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if to.pane == from && to.before == Some(tab_id) {
            return;
        }
        if to.pane != from && self.pane(from).tabs[index].detaching {
            // 拆窗回执依赖原面板和标签 ID, 等待期间不能更换身份
            return;
        }
        if self.leave_rename_before(window, cx, move |this, w, cx| {
            this.move_directory_tab(from, tab_id, to, w, cx)
        }) {
            return;
        }
        self.cancel_inline_rename(cx);
        let former_current = self.pane(from).tab().id;
        let destination_group = if let Some(group) = to.group {
            let Some(name) = self.tab_groups.get(group).map(|g| g.name.clone()) else {
                return;
            };
            if from == to.pane && self.pane(from).tabs[index].group == name {
                return;
            }
            // 未展开且只有快照的组先恢复原有成员, 再接收拖入页
            self.restore_group_if_closed(to.pane, &name);
            self.tab_targets[to.pane.index()].borrow_mut().active_tab = None;
            Some(name)
        } else {
            to.before
                .and_then(|key| self.pane(to.pane).tabs.iter().find(|t| t.id == key))
                .map(|t| t.group.clone())
        };
        if to.pane == from {
            if let Some(group) = destination_group
                && self.pane(from).tabs[index].group != group
            {
                self.assign_group(from, tab_id, &group);
            }
            let pane = &mut self.panes[from.index()];
            let tab = pane.tabs.remove(index);
            let insert = to
                .before
                .and_then(|id| pane.tabs.iter().position(|tab| tab.id == id))
                .unwrap_or(pane.tabs.len());
            pane.tabs.insert(insert, tab);
            if let Some(current) = pane.tabs.iter().position(|tab| tab.id == former_current) {
                pane.current = current;
            }
        } else {
            self.unlink_pair(from, index);
            self.cancel_tab(from, tab_id);
            let home = self.home().to_path_buf();
            let source = &mut self.panes[from.index()];
            let mut tab = source.tabs.remove(index);
            source.forget_empty_group(&tab.group);
            if source.tabs.is_empty() {
                source.tabs.push(DirectoryTab::new(source.next_id, home));
                source.next_id += 1;
            }
            source.current = source
                .tabs
                .iter()
                .position(|tab| tab.id == former_current)
                .unwrap_or_else(|| index.min(source.tabs.len() - 1));
            source.sync_address(window, cx);
            source.sync_filter(window, cx);

            self.dual = true;
            self.active = to.pane;
            self.leave_locked_path(to.pane);
            let target = &mut self.panes[to.pane.index()];
            if let Some(group) = destination_group {
                groups::transfer(&mut tab, &mut self.tab_groups, &group);
                target.collapsed_groups.remove(&group);
            }
            groups::protect_existing_member(&mut tab, &target.tabs);
            let insert = to
                .before
                .and_then(|id| target.tabs.iter().position(|tab| tab.id == id))
                .unwrap_or(target.tabs.len());
            // 短提示计时器属于原面板和原标签 ID
            tab.error = None;
            tab.id = target.next_id;
            target.next_id += 1;
            tab.cancellation = None;
            tab.preview = None;
            tab.apply_tree_default(target.tree_default);
            target.tabs.insert(insert, tab);
            target.current = insert;
            target.sync_address(window, cx);
            target.sync_filter(window, cx);
            target.list_focus.focus(window);
            if tab_id == former_current {
                self.resume_moved_tab(from, window, cx);
            }
            self.resume_moved_tab(to.pane, window, cx);
            self.sync_watch(from, window, cx);
            self.sync_watch(to.pane, window, cx);
        }
        self.remember(window);
        cx.notify();
    }
}

fn strip_button(
    id: &'static str,
    symbol: &'static str,
    size: f32,
    cx: &Context<Workspace>,
) -> Button {
    if crate::icons::color_enabled(cx) {
        Button::new(id)
            .ghost()
            .small()
            .compact()
            .w(px(24.))
            .px_0()
            .child(icon(symbol).size(px(size)))
    } else {
        tool(id, symbol, None)
    }
}

fn tree_button(
    id: PaneId,
    tab: &DirectoryTab,
    targets: Targets,
    cx: &Context<Workspace>,
) -> gpui::Div {
    // 与标签条共用同一个右键菜单入口,避免在一个位置同时弹出两份菜单.
    let show_tip = targets.borrow().open_menu.is_none();
    div()
        .flex()
        .flex_none()
        .child(
            strip_button("tree-view", "tree", 17., cx)
                .when(show_tip, |b| {
                    b.tooltip(xfm_core::tr("树形列表, 单击切换当前标签页, 右键设置范围"))
                })
                .selected(tab.tree_active())
                .disabled(!tab.tree_available())
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_tree(id, window, cx))),
        )
        .on_children_prepainted(move |children, _, _| {
            targets.borrow_mut().tree_button = children.first().copied();
        })
}

pub(crate) fn tree_menu(
    menu: PopupMenu,
    id: PaneId,
    tab: &DirectoryTab,
    view: &gpui::WeakEntity<Workspace>,
) -> PopupMenu {
    let current = tab.id;
    let owner = view.clone();
    let mut menu = menu.item(
        PopupMenuItem::new(xfm_core::tr("当前标签页启用树形列表"))
            .checked(tab.tree_active())
            .disabled(!tab.tree_available())
            .on_click(move |_, w, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if this.pane(id).tab().id == current {
                        this.toggle_tree(id, w, cx);
                    }
                });
            }),
    );
    for (both, enable, disable) in [
        (
            false,
            xfm_core::tr("本栏所有标签页开启"),
            xfm_core::tr("本栏所有标签页关闭"),
        ),
        (
            true,
            xfm_core::tr("两栏所有标签页开启"),
            xfm_core::tr("两栏所有标签页关闭"),
        ),
    ] {
        menu = menu.separator();
        for (enabled, label) in [(true, enable), (false, disable)] {
            let owner = view.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, w, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.set_tree_default(id, both, enabled, w, cx)
                });
            }));
        }
    }
    let owner = view.clone();
    menu.separator().item(
        PopupMenuItem::new(xfm_core::tr("恢复跟随本栏默认设置"))
            .disabled(tab.tree_override.is_none() || !tab.tree_available())
            .on_click(move |_, w, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if this.pane(id).tab().id == current {
                        this.inherit_tree(id, w, cx);
                    }
                });
            }),
    )
}

// 相邻页共用一条分隔线, 选中页的两条边线由自己绘制.
fn outlines_for_tab(
    style: TabOutlines,
    selected: bool,
    first: bool,
    before_selected: bool,
) -> (bool, bool) {
    match style {
        TabOutlines::All => (first || selected, !before_selected),
        TabOutlines::Selected => (selected, selected),
        TabOutlines::Off => (false, false),
    }
}

pub(crate) fn render(
    id: PaneId,
    workspace: &Workspace,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let pane = workspace.pane(id);
    let p = workspace.palette;
    let targets = workspace.tab_targets[id.index()].clone();
    let show_tips = targets.borrow().open_menu.is_none();
    let strip_targets = targets.clone();
    let marker_targets = targets.clone();
    let vertical = workspace.desktop.view.vertical_tabs;
    if targets.borrow().vertical != vertical {
        *targets.borrow_mut() = HitAreas {
            vertical,
            ..Default::default()
        };
    }
    let scroll = targets.borrow().scroll.clone();
    let file_target = workspace.highlight_drop_tab(id);
    let drop = workspace
        .tab_drag
        .as_ref()
        .and_then(|drag| drag.destination)
        .filter(|target| target.pane == id);
    let close_enabled = pane.tabs.len() > 1;
    let close_mode = workspace.desktop.view.tab_close;
    let layout = workspace.desktop.view.tab_layout();
    let levels = layout == xfm_core::TabLayout::Levels;
    let expanded = std::collections::BTreeSet::new();
    let linked = layout == xfm_core::TabLayout::Line;
    let preview = workspace.drag_group(id);
    let folded = |name: &str| pane.collapsed_groups.contains(name) && preview != Some(name);
    let mut slots = groups::mapped(
        &pane.tabs,
        &workspace.tab_groups,
        if levels {
            &expanded
        } else {
            &pane.collapsed_groups
        },
        pane.current,
        linked.then_some(&pane.line),
        preview,
    );
    let tree_groups = vertical && groups::has_group(&slots);
    if tree_groups && folded(&pane.tab().group) {
        slots.retain(|s| *s != groups::Slot::Tab(pane.current));
    }
    let mut spans = Vec::new();
    if linked && groups::has_group(&slots) {
        line::collect(id, &slots, workspace, &mut spans);
    }
    targets.borrow_mut().grips.clear();
    let mut sections = spans.iter().filter(|s| !s.stack).peekable();
    let level_bar = if levels && groups::has_group(&slots) {
        let shown = preview.unwrap_or(&pane.tab().group);
        let bar = groups::level_row(id, workspace, &slots, shown, cx);
        slots.retain(|s| matches!(*s,groups::Slot::Tab(i) if pane.tabs[i].group==shown));
        Some(bar)
    } else {
        targets.borrow_mut().levels = None;
        None
    };
    // 每个组只生成一个排序目标, 展开成员不形成额外插入点
    {
        let mut a = targets.borrow_mut();
        let a = &mut *a;
        a.blocks.clear();
        if !workspace.tab_groups.is_empty() {
            if let Some(row) = &a.levels {
                for (first, &group) in row.keys.iter().enumerate() {
                    a.blocks.push(StripBlock {
                        first,
                        group,
                        tab: group.is_none().then_some(row.ungrouped).flatten(),
                        position: group
                            .map(|i| workspace.tab_groups[i].position)
                            .unwrap_or_default(),
                    });
                }
            } else {
                for (first, s) in slots.iter().enumerate() {
                    let (group, tab) = match *s {
                        groups::Slot::Group(i, _) | groups::Slot::Stack(i, ..) => (Some(i), None),
                        groups::Slot::Tab(i) if pane.tabs[i].group.is_empty() => {
                            (None, Some(pane.tabs[i].id))
                        }
                        _ => continue,
                    };
                    a.blocks.push(StripBlock {
                        first,
                        group,
                        tab,
                        position: group
                            .map(|i| workspace.tab_groups[i].position)
                            .unwrap_or_default(),
                    });
                }
            }
        }
    }
    let outlines = workspace.desktop.view.tab_outlines;
    let active = workspace.active == id;
    let joined = workspace.united_pane(id);
    let indicator = joined.map_or_else(
        || {
            gpui::Background::from(if active {
                p.accent
            } else {
                p.muted.opacity(0.72)
            })
        },
        |colors| colors.indicator(vertical),
    );
    let selected_bg = joined.map_or_else(
        || gpui::Background::from(p.selected_tab_background(vertical, active)),
        |colors| colors.tab(),
    );
    let overflow = targets.borrow().viewport.overflow;
    let follow = !vertical && workspace.desktop.view.tab_plus_at_end && !overflow.show;
    let rendered = if vertical {
        viewport::tree_rows(slots.len(), scroll.bounds().size.height, scroll.offset().y)
    } else {
        0..slots.len()
    };
    // 悬停展开后尽量露出整组, 超出视口时从第一个成员开始
    let reveal = preview.and_then(|name| {
        if levels {
            return Some((0, slots.len().checked_sub(1)?));
        }
        slots
            .iter()
            .enumerate()
            .find_map(|(first, slot)| match *slot {
                groups::Slot::Group(i, n) if workspace.tab_groups[i].name == name => {
                    Some((first, first + n))
                }
                _ => None,
            })
    });
    let mut keys = Vec::with_capacity(slots.len());
    // 同组标签在显示序列中一定连续, 每组只解析一次颜色
    // 双层模式已经移除了组头, 成员标签使用普通标签样式
    let mut section = None;
    let items = slots.iter().copied().enumerate().map(|(position, slot)| {
        let spacer=|| div().id(("tree-spacer",position)).flex_none().w_full().h(theme::TAB_HEIGHT);
        if let Some(span) = sections.next_if(|s| s.first == position) {
            section = Some((workspace.tab_groups[span.index].name.as_str(), span.tint));
            keys.push(viewport::Key::Group(span.index));
            return line::handle(span);
        }
        let index = match slot {
            groups::Slot::Stack(i, count, representative) => {
                let tab = &pane.tabs[representative];
                keys.push(viewport::Key::Stack(i, tab.id));
                let adjacent = matches!(slots[..position].last(), Some(groups::Slot::Stack(..)));
                return line::stack(id, i, count, representative, adjacent, workspace, cx);
            }
            groups::Slot::Group(i, count) => {
                section = workspace.tab_groups.get(i)
                    .map(|g| (g.name.as_str(), groups::color(p, g.color)));
                keys.push(if vertical {
                    let name=&workspace.tab_groups[i].name;
                    viewport::Key::Tree(i,count,folded(name),&pane.tab().group==name)
                }else{viewport::Key::Group(i)});
                if !rendered.contains(&position){return spacer()}
                return groups::chip(id, i, count, workspace, cx);
            }
            groups::Slot::Tab(i) => i,
        };
        let tab = &pane.tabs[index];
        let tab_id = tab.id;
        keys.push(viewport::Key::Tab(tab_id));
        if !rendered.contains(&position){return spacer()}
        let selected = index == pane.current;
        let same_group = |slot: Option<&groups::Slot>| {
            matches!(slot, Some(groups::Slot::Tab(i)) if pane.tabs[*i].group == tab.group)
        };
        let first = position == 0 || !same_group(slots.get(position - 1));
        let last = !same_group(slots.get(position + 1));
        let group_color = section
            .filter(|(name, _)| !tab.group.is_empty() && *name == tab.group)
            .map(|(_, tint)| tint);
        let group_stripe = !vertical && group_color.is_some();
        let color = p.tab_color(tab.color);
        let can_close = close_enabled && !tab.locked;
        let hover_close = close_mode == TabClose::Hover && can_close;
        let close = |cx: &Context<Workspace>| {
            tool(
                ("close-tab", tab_id),
                "close",
                show_tips.then(|| xfm_core::tr("关闭标签页")),
            )
            .xsmall()
            .disabled(!can_close)
            .on_click(cx.listener(move |this, _, window, cx| {
                // 悬停关闭键占用文件夹图标, 从这里起拖再回到原处时不能按单击关页
                if this.tab_drag.as_ref().is_some_and(|drag| drag.moved) {
                    return;
                }
                cx.stop_propagation();
                if let Some(i) = this.pane(id).tabs.iter().position(|t| t.id == tab_id) {
                    this.close_tab(id, i, window, cx);
                }
            }))
        };
        let clouds = &workspace.browser.clouds;
        let root = crate::tab::volume_root(tab.path());
        let symbol = tab_symbol(tab);
        let tip = tab.address();
        let tip = match &tab.locked_path {
            Some(path) => format!("{tip}\n{}: {}", xfm_core::tr("锁定路径"), path.display()),
            None => tip,
        };
        #[cfg(windows)]
        let tip = tab.device().map_or(tip, |page| page.breadcrumb());
        let (left, right) = outlines_for_tab(
            outlines,
            selected,
            first,
            slots.get(position + 1) == Some(&groups::Slot::Tab(pane.current)),
        );
        let outlined = outlines == TabOutlines::All || left;
        // 常显的关闭按钮自带留白. 边线占用内边距, 切换选中页时内容保持原位.
        let end_padding = if close_mode == TabClose::Always {
            4.
        } else {
            8.
        };
        let item = div().id(("directory-tab", tab_id));
        #[cfg(target_os = "macos")]
        let item = item.when_some(tab.drop_folder(), |d, path| {
            let directory = path.to_owned();
            d.drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(p.selected))
                .on_drop(cx.listener(move |ws, files: &gpui::ExternalPaths, w, cx| {
                    ws.drop_finder_files(id, tab_id, Some(&directory), files.paths(), w, cx);
                }))
        });
        item.when(
            tab.path().is_absolute()
                && !tab.virtual_location()
                && !tab.search.active()
                && tab.preview.is_none(),
            |d| {
                d.drag_over::<crate::window::network::ObjectDrag>(move |s, _, _, _| {
                    s.bg(p.selected)
                })
                .on_drop(cx.listener(
                    move |ws, drag: &crate::window::network::ObjectDrag, _, cx| {
                        ws.drop_objects(drag, id, tab_id, cx)
                    },
                ))
            },
        )
        .when(vertical, |d| d.w_full().min_w_0().overflow_hidden())
        .when(hover_close, |d| d.group("directory-tab"))
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(theme::TAB_HEIGHT)
        .pl(px(if left { 7. } else { 8. }))
        .pr(px(end_padding - if right { 1. } else { 0. }))
        // 横排组线代替上边框, 用等高内边距保持标签内容的位置
        .map(|d| if group_stripe { d.pt(px(1.)) } else { d.border_t_1() })
        .pb(px(1.))
        .border_color(if outlined {
            joined
                .filter(|_| selected)
                .map_or(p.border, |colors| colors.stroke)
        } else {
            p.border.opacity(0.)
        })
        .when(left, |d| d.border_l_1())
        .when(right, |d| d.border_r_1())
        .when(
            group_color.is_none() && outlined
                && (first || outlines == TabOutlines::Selected || (selected && joined.is_some())),
            |d| d.rounded_tl(theme::RADIUS),
        )
        .when(
            group_color.is_none() && outlined
                && (last || outlines == TabOutlines::Selected || (selected && joined.is_some())),
            |d| d.rounded_tr(theme::RADIUS),
        )
        .when(vertical, |d| {
            d.rounded_none()
                .border_0()
                .when(outlined, |b| b.border_b_1())
                .pl(px(if group_color.is_some() { 24. } else { 8. }))
                .pr(px(end_padding))
        })
        .text_color(if selected { p.text } else { p.muted })
        .cursor_default()
        .when(!selected && file_target != Some(tab_id), |d| {
            d.hover(|h| h.bg(p.hover))
        })
        .when_some(group_color, |d, tint| {
            let line = div().absolute().bg(tint);
            d.child(if vertical {
                line.left(px(14.)).top_0().bottom(-px(1.)).w(px(2.))
            } else {
                line.top_0()
                    .left(if left { -px(1.) } else { px(0.) })
                    .right(if right { -px(1.) } else { px(0.) })
                    .h(line::stripe_height(selected))
            })
        })
        .when(selected, |d| d.bg(selected_bg))
        // 横排组内的选中标记已合入组线, 单层和双层的标签底边均留给地址栏衔接
        .when(selected && !group_stripe, |d| {
            let line = div().absolute().left_0().bg(indicator);
            d.child(if vertical {
                line.top_0().bottom_0().w(px(3.))
            } else {
                line.top_0().right_0().h(px(2.))
            })
        })
        .when(file_target == Some(tab_id), |d| {
            d.bg(p.selected).border_color(p.accent)
        })
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .when(hover_close, |b| {
                                    b.group_hover("directory-tab", |s| s.opacity(0.))
                                })
                                .child(
                                    if matches!(symbol, "folder" | "disk")
                                        && tab.analysis.is_none()
                                        && !tab.locked
                                        && let Some(row) = clouds.root(tab.path())
                                    {
                                        clouds.glyph(row, 16.)
                                    } else {
                                        icon(symbol)
                                            .monochrome(tab.color != TabColor::Default)
                                            .text_color(
                                                if tab.locked_path.is_some()
                                                    && tab.color == TabColor::Default
                                                {
                                                    p.accent
                                                } else if root && tab.color == TabColor::Default {
                                                    p.muted
                                                } else {
                                                    color
                                                },
                                            )
                                            .into_any_element()
                                    },
                                ),
                        )
                        .when(hover_close, |b| {
                            b.child(
                                div()
                                    .absolute()
                                    .opacity(0.)
                                    .group_hover("directory-tab", |s| s.opacity(1.))
                                    .child(close(cx)),
                            )
                        }),
                )
                .when(root && tab.locked_path.is_none() && tab.locked, |b| {
                    b.child(
                        icon("lock")
                            .monochrome(tab.color != TabColor::Default)
                            .size(px(11.))
                            .text_color(color),
                    )
                }),
        )
        .child(
            div()
                .map(|d| {
                    if vertical {
                        d.flex_1().min_w_0()
                    } else {
                        d.max_w(px(232.))
                    }
                })
                .truncate()
                .when(tab.color != TabColor::Default, |label| {
                    label.text_color(color)
                })
                .child(workspace.tab_title(tab)),
        )
        .when(show_tips, |tab| {
            tab.tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
            })
        })
        .when(close_mode == TabClose::Always, |d| d.child(close(cx)))
        .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
            if this.tab_drag.as_ref().is_some_and(|drag| drag.moved) {
                return;
            }
            let Some(index) = this.pane(id).tabs.iter().position(|tab| tab.id == tab_id) else {
                return;
            };
            if click.click_count() == 2 && this.desktop.view.double_click_close {
                this.close_tab(id, index, window, cx);
            } else {
                this.switch_tab(id, index, window, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |this, _, w, cx| {
                cx.stop_propagation();
                if can_close
                    && let Some(index) = this.pane(id).tabs.iter().position(|tab| tab.id == tab_id)
                {
                    this.close_tab(id, index, w, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                this.tab_drag = Some(TabDrag {
                    source: id,
                    id: tab_id,
                    origin: event.position,
                    cursor: event.position,
                    edge_scroll: None,
                    moved: false,
                    push: line::Push::start(group_stripe),
                    destination: None,
                });
            }),
        )
    });
    let view = cx.weak_entity();
    let switcher = view.clone();
    let row = div().children(items);
    let plus = || {
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(theme::TAB_HEIGHT)
            .w(viewport::PLUS)
            .child(
                strip_button("new-tab", "plus", 16., cx)
                    .when(show_tips, |b| b.tooltip(xfm_core::tr("新建标签页")))
                    .on_click(cx.listener(move |this, _, window, cx| this.new_tab(id, window, cx))),
            )
    };
    let owner = cx.entity_id();
    let current = pane.tab().id;
    let row = row
        .when(follow, |d| d.child(plus()))
        .child(
            div()
                .id("empty-tab-strip")
                .when(vertical, |d| d.w_full().min_h_0())
                .flex_1()
                .min_w_0()
                .h_full()
                .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                    if click.click_count() == 2 {
                        this.new_tab_from(id, true, window, cx);
                    }
                })),
        )
        .id("directory-tabs")
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .map(|d| {
            if vertical {
                d.flex_col().min_h_0().w_full().overflow_y_scroll()
            } else {
                d.items_end().overflow_x_scroll()
            }
        })
        .track_scroll(&scroll)
        .on_scroll_wheel(cx.listener(move |this, e: &gpui::ScrollWheelEvent, _, cx| {
            let delta = e.delta.pixel_delta(px(38.));
            if !vertical
                && delta.x == px(0.)
                && this.tab_targets[id.index()].borrow().scroll_by(delta.y)
            {
                cx.stop_propagation();
                cx.notify();
            }
        }));
    let more = div()
        .child(
            strip_button("tab-list", "tab-list", 14., cx)
                .xsmall()
                .w(px(20.))
                .when(show_tips && workspace.tab_finder.is_none(), |b| {
                    b.tooltip(xfm_core::tr("查找标签页"))
                })
                .on_click(cx.listener(move |this, _, w, cx| this.find_tab(id, w, cx))),
        )
        .context_menu(move |menu, w, cx| customize::groups(menu, id, None, &switcher, w, cx));
    let strip = div()
        .id(("tab-strip", id.index()))
        .relative()
        .map(|d| {
            if vertical {
                d.flex_col_reverse().size_full().min_h_0()
            } else {
                d.h(theme::TAB_BAR).items_end()
            }
        })
        .flex_shrink_0()
        .flex()
        .bg(p.chrome)
        .overflow_hidden()
        // 竖排底边由相邻面板或底栏统一绘制, 横排分隔线放在标签后面以连通地址栏
        .when(!vertical, |d| {
            d.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(joined.map_or(p.border, |colors| colors.stroke)),
            )
        })
        .child(row)
        .when(linked && groups::has_group(&slots), |d| {
            d.child(line::overlay(id, spans, workspace, cx))
        })
        .child(
            canvas(
                move |bounds, window, _| {
                    // 先布局滚动区, 再复用 ScrollHandle 的子项边界, 避免重复测量.
                    let mut areas = strip_targets.borrow_mut();
                    areas.strip = Some(bounds);
                    areas.tree_button = None;
                    let view = areas.scroll.bounds();
                    let resized = vertical && !rendered.is_empty() && {
                        let now = viewport::tree_rows(
                            keys.len(),
                            view.size.height,
                            areas.scroll.offset().y,
                        );
                        now.start < rendered.start || now.end > rendered.end
                    };
                    if areas.measure(&keys, current, follow, reveal) || resized {
                        window.on_next_frame(move |_, cx| cx.notify(owner));
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .when(tree_groups, |d| {
            d.child(tree::sticky(id, targets.clone(), cx.weak_entity()))
                .child(line::overlay(id, Vec::new(), workspace, cx))
        })
        .child(
            div()
                .flex_none()
                .flex()
                .h(theme::TAB_HEIGHT)
                .items_center()
                .pr(theme::GAP)
                .when(vertical, |d| {
                    d.w_full()
                        .justify_center()
                        .border_b_1()
                        .border_color(p.border)
                })
                .when(!vertical && overflow.show, |d| {
                    d.child(viewport::arrow(id, false, overflow.left, show_tips, cx))
                        .child(viewport::arrow(id, true, overflow.right, show_tips, cx))
                })
                .child(more)
                .children(
                    workspace
                        .toolbar_settings
                        .tab_buttons()
                        .into_iter()
                        .filter_map(|button| {
                            let tab = pane.tab();
                            let view = &workspace.desktop.view;
                            match button {
                                TabButton::Display if view.tab_display => {
                                    use gpui_component::menu::DropdownMenu;
                                    let symbol = if tab.columns_active() {
                                        "columns"
                                    } else {
                                        tab.display.item().0
                                    };
                                    Some(
                                        strip_button("tab-display", symbol, 17., cx)
                                            .disabled(
                                                tab.analysis.is_some()
                                                    || xfm_core::is_bin(tab.path()),
                                            )
                                            .when(show_tips, |b| {
                                                b.tooltip(xfm_core::tr("切换显示方式"))
                                            })
                                            .dropdown_menu_with_anchor(
                                                gpui::Corner::TopRight,
                                                workspace.display_menu(id, cx),
                                            )
                                            .into_any_element(),
                                    )
                                }
                                TabButton::Columns if !view.hide_column_button => {
                                    let disabled = !tab.can_columns();
                                    Some(
                                        strip_button("tab-columns", "columns", 17., cx)
                                            .when(show_tips, |b| b.tooltip(tab.columns_tip(cx)))
                                            .selected(tab.columns_active())
                                            .disabled(disabled)
                                            .when(disabled, |b| b.opacity(0.42))
                                            .on_click(cx.listener(move |ws, _, w, cx| {
                                                ws.toggle_columns(id, w, cx)
                                            }))
                                            .into_any_element(),
                                    )
                                }
                                TabButton::Tree if !view.hide_tree_button => Some(
                                    tree_button(id, tab, targets.clone(), cx).into_any_element(),
                                ),
                                _ => None,
                            }
                        }),
                )
                .when(!follow, |d| d.child(plus())),
        )
        .when_some(
            drop.filter(|target| target.group.is_none()),
            |strip, target| {
                // 通过标签栏自己的画布绘制,避免 Tab 的内容容器将竖线定位在图标与标题之间.
                strip.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            let areas = marker_targets.borrow();
                            let viewport = areas.scroll.bounds();
                            if let Some(edge) = areas.insertion_edge(target.before)
                                && viewport.size.width >= px(2.)
                                && viewport.size.height >= px(2.)
                            {
                                if vertical {
                                    let y = (edge - px(1.))
                                        .clamp(viewport.top(), viewport.bottom() - px(2.));
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(
                                            gpui::point(bounds.left() + px(4.), y),
                                            gpui::size(
                                                px(0.).max(bounds.size.width - px(8.)),
                                                px(2.),
                                            ),
                                        ),
                                        p.accent,
                                    ));
                                    return;
                                }
                                let x = (edge - px(1.))
                                    .clamp(viewport.left(), viewport.right() - px(2.));
                                let line = Bounds::new(
                                    gpui::point(x, bounds.top() + px(4.)),
                                    gpui::size(px(2.), bounds.size.height - px(8.)),
                                );
                                window.paint_quad(gpui::fill(line, p.accent));
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            },
        )
        .context_menu(move |menu, window, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let hit = {
                let targets = entity.read(cx).tab_targets[id.index()].clone();
                let mut areas = targets.borrow_mut();
                let point = window.mouse_position();
                // 右键后鼠标静止时, 延迟出现的悬浮提示会遮住菜单首项.
                let weak = Rc::downgrade(&targets);
                areas.open_menu = Some(window.subscribe(
                    &cx.entity(),
                    cx,
                    move |_, _: &gpui::DismissEvent, _, _| {
                        if let Some(targets) = weak.upgrade() {
                            targets.borrow_mut().open_menu = None;
                        }
                    },
                ));
                if areas.tree_button.is_some_and(|b| b.contains(&point)) {
                    return tree_menu(menu, id, entity.read(cx).pane(id).tab(), &view);
                }
                areas
                    .group_at(point)
                    .filter(|_| areas.scroll.bounds().contains(&point))
            };
            if let Some(index) = hit {
                return customize::group_menu(menu, id, index, &view, window, cx);
            }
            let tab_id = entity.read(cx).tab_at(id, window.mouse_position());
            let menu = if tab_id.is_none() {
                menu.item(customize::new_group_action(id, None, &view))
            } else {
                menu
            };
            let menu = customize::groups(menu, id, tab_id, &view, window, cx);
            let workspace = entity.read(cx);
            let scope = tab_id
                .and_then(|key| workspace.pane(id).tabs.iter().find(|t| t.id == key))
                .map(|t| t.group.as_str())
                .filter(|name| !name.is_empty());
            let menu = crate::window::batch::actions(menu, id, scope, workspace, &view);
            let Some(tab_id) = tab_id else {
                let menu = menu.submenu(xfm_core::tr("标签页布局"), window, cx, {
                    let owner = view.clone();
                    move |mut menu, _, _| {
                        for (v, label) in [
                            (xfm_core::TabLayout::Line, xfm_core::tr("横排连线")),
                            (xfm_core::TabLayout::Tree, xfm_core::tr("竖向树形")),
                            (xfm_core::TabLayout::Levels, xfm_core::tr("双层分组")),
                        ] {
                            let owner = owner.clone();
                            menu =
                                menu.item(PopupMenuItem::new(label).checked(layout == v).on_click(
                                    move |_, w, cx| {
                                        let _ =
                                            owner.update(cx, |ws, cx| ws.set_tab_layout(v, w, cx));
                                    },
                                ));
                        }
                        menu
                    }
                });
                if !entity.read(cx).tab_groups.is_empty() {
                    return menu.item(customize::manager_action(id, &view));
                }
                return menu;
            };
            let Some(tab) = workspace.pane(id).tabs.iter().find(|tab| tab.id == tab_id) else {
                return menu;
            };
            let lock_view = view.clone();
            let move_view = view.clone();
            let close_view = view.clone();
            let disabled = tab.locked || workspace.pane(id).tabs.len() == 1;
            let locked = tab.locked;
            let color = tab.color;
            let menu = customize::membership(menu, id, tab_id, &view, window, cx);
            let menu =
                customize::tab_menu(menu.separator(), id, (tab_id, color), &view, window, cx)
                    .separator();
            let Some(tab) = entity
                .read(cx)
                .pane(id)
                .tabs
                .iter()
                .find(|tab| tab.id == tab_id)
            else {
                return menu;
            };
            let menu = menu.item(
                PopupMenuItem::new(if locked {
                    xfm_core::tr("解锁标签页")
                } else {
                    xfm_core::tr("锁定标签页")
                })
                .on_click(move |_, window, cx| {
                    let _ = lock_view.update(cx, |this, cx| {
                        if let Some(tab) = this.panes[id.index()]
                            .tabs
                            .iter_mut()
                            .find(|tab| tab.id == tab_id)
                        {
                            tab.locked = !tab.locked;
                            this.remember(window);
                            cx.notify();
                        }
                    });
                }),
            );
            let menu = customize::path_menu(menu, id, tab, &view).separator();
            let pair_view = view.clone();
            let paired = entity.read(cx).pair_index(id, tab).is_some();
            let menu = menu.item(
                PopupMenuItem::new(if paired {
                    xfm_core::tr("合并分栏为标签页")
                } else {
                    xfm_core::tr("拆分此标签页")
                })
                .disabled(
                    !paired
                        && (tab.listing.is_none()
                            || tab.virtual_location()
                            || tab.navigation.pending().is_some()),
                )
                .on_click(move |_, w, cx| {
                    let _ = pair_view.update(cx, |ws, cx| ws.toggle_tab_pair(id, tab_id, w, cx));
                }),
            );
            let menu = {
                let owner = view.clone();
                menu.item(
                    PopupMenuItem::new(xfm_core::tr("移动到新窗口"))
                        .disabled(!tab.can_detach())
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |ws, cx| ws.detach_tab(id, tab_id, w, cx));
                        }),
                )
            };
            menu.item(PopupMenuItem::new(xfm_core::tr("移动到另一面板")).on_click(
                move |_, window, cx| {
                    let _ = move_view.update(cx, |this, cx| {
                        this.move_directory_tab(
                            id,
                            tab_id,
                            Insertion {
                                pane: id.other(),
                                group: None,
                                before: None,
                            },
                            window,
                            cx,
                        );
                    });
                },
            ))
            .separator()
            .item(
                PopupMenuItem::new(xfm_core::tr("关闭标签页"))
                    .disabled(disabled)
                    .on_click(move |_, w, cx| {
                        let _ = close_view.update(cx, |this, cx| {
                            if let Some(index) =
                                this.pane(id).tabs.iter().position(|tab| tab.id == tab_id)
                            {
                                this.close_tab(id, index, w, cx);
                            }
                        });
                    }),
            )
        });
    if let Some(bar) = level_bar {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .relative()
            .child(bar)
            .child(strip)
            .child(line::overlay(id, Vec::new(), workspace, cx))
            .into_any_element()
    } else {
        strip.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_tabs_share_one_edge_and_selected_outlines_stay_independent() {
        for current in 0..5 {
            let all =
                |i| outlines_for_tab(TabOutlines::All, current == i, i == 0, current == i + 1);
            assert!(all(0).0 && all(4).1);
            assert_eq!(all(current), (true, true));
            for i in 0..4 {
                assert_ne!(all(i).1, all(i + 1).0);
            }
        }
        assert_eq!(
            outlines_for_tab(TabOutlines::Selected, true, false, false),
            (true, true)
        );
        assert_eq!(
            outlines_for_tab(TabOutlines::Selected, false, true, true),
            (false, false)
        );
        assert_eq!(
            outlines_for_tab(TabOutlines::Off, true, true, false),
            (false, false)
        );
    }

    #[test]
    fn insertion_marker_is_in_the_gap_between_complete_tabs() {
        let areas = HitAreas {
            tabs: vec![
                TabEdges {
                    id: 3,
                    left: px(200.),
                    right: px(296.),
                },
                TabEdges {
                    id: 5,
                    left: px(308.),
                    right: px(460.),
                },
            ],
            ..HitAreas::default()
        };
        assert_eq!(areas.insertion_edge(Some(3)), Some(px(200.)));
        assert_eq!(areas.insertion_edge(Some(5)), Some(px(302.)));
        assert_eq!(areas.insertion_edge(None), Some(px(460.)));
    }
}
