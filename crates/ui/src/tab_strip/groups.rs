use super::*;
use std::collections::{BTreeSet, HashMap};
use xfm_core::TabGroup;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
    Group(usize, usize),
    Stack(usize, usize, usize),
    Tab(usize),
}

pub(super) fn initial_selection(tabs: &[DirectoryTab], single: Option<usize>) -> BTreeSet<usize> {
    tabs.iter()
        .filter(|t| single.map_or_else(|| t.group.is_empty(), |id| t.id == id))
        .map(|t| t.id)
        .collect()
}

// 已保存的组是独立快照. 移动成员按组内编号识别, 旧配置没有编号时才匹配路径
fn detach(tab: &mut DirectoryTab, groups: &mut [TabGroup]) {
    let member = tab.group_member.take();
    let Some(group) = groups.iter_mut().find(|g| g.name == tab.group) else {
        return;
    };
    // 最后一页移走仍保留可从菜单重新打开的快照, 与关闭最后一页一致
    if group.tabs.len() <= 1 {
        return;
    }
    let index = if let Some(key) = member {
        group.tabs.iter().position(|t| t.group_member == Some(key))
    } else {
        group
            .tabs
            .iter()
            .position(|t| t.group_member.is_none() && t.path == tab.path() && t.alias == tab.alias)
            .or_else(|| {
                group
                    .tabs
                    .iter()
                    .position(|t| t.group_member.is_none() && t.path == tab.path())
            })
    };
    if let Some(i) = index {
        group.tabs.remove(i);
        if i < group.current {
            group.current -= 1;
        }
        group.current = group.current.min(group.tabs.len() - 1);
    }
}

// 同一快照可在两栏打开. 和整组跨栏一致, 后到的副本不能替换目标栏的快照身份
pub(super) fn protect_existing_member(tab: &mut DirectoryTab, target: &[DirectoryTab]) {
    if let Some(key) = tab.group_member
        && key != 0
        && !tab.group.is_empty()
        && target
            .iter()
            .any(|t| t.group == tab.group && t.group_member == Some(key))
    {
        tab.group_member = Some(0);
    }
}

pub(super) fn transfer(tab: &mut DirectoryTab, groups: &mut [TabGroup], name: &str) {
    if tab.group == name {
        return;
    }
    detach(tab, groups);
    tab.group = name.to_owned();
    if let Some(group) = groups.iter_mut().find(|g| g.name == name) {
        tab.group_member = Some(
            group
                .tabs
                .iter()
                .filter_map(|s| s.group_member)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
        // 单栏标签组不能持有跨面板配对身份, 仅完整工作区保存配对.
        let mut state = tab.snapshot();
        state.split_pair = None;
        group.tabs.push(state);
    }
}

pub(super) fn create(
    tabs: &mut [DirectoryTab],
    current: usize,
    collapsed: &mut BTreeSet<String>,
    groups: &mut Vec<TabGroup>,
    name: &str,
    selected: &BTreeSet<usize>,
) -> Result<(), &'static str> {
    if selected.is_empty() {
        return Err(xfm_core::tr("请至少选择一个标签页"));
    }
    if tabs.iter().filter(|t| selected.contains(&t.id)).count() != selected.len() {
        return Err(xfm_core::tr("标签页已变化, 请重新选择"));
    }
    let mut group = TabGroup {
        name: name.into(),
        // 先用紫色, 避免首组与默认蓝色的活动标签指示线混淆
        color: crate::marks::COLORS[(groups.len() + 1) % crate::marks::COLORS.len()].0,
        ..Default::default()
    };
    let mut previous = BTreeSet::new();
    for (index, tab) in tabs.iter_mut().enumerate() {
        if !selected.contains(&tab.id) {
            continue;
        }
        if index == current {
            group.current = group.tabs.len();
        }
        if !tab.group.is_empty() {
            previous.insert(tab.group.clone());
            detach(tab, groups);
        }
        tab.group = name.to_owned();
        tab.group_member = Some(group.tabs.len() as u64 + 1);
        // 单栏标签组不能持有跨面板配对身份, 仅完整工作区保存配对.
        let mut state = tab.snapshot();
        state.split_pair = None;
        group.tabs.push(state);
    }
    for old in previous {
        if !tabs.iter().any(|t| t.group == old) {
            collapsed.insert(old);
        }
    }
    collapsed.remove(name);
    groups.push(group);
    Ok(())
}

// 分组是显示映射, 保留原始标签索引, 折叠不销毁目录缓存或正在执行的任务
pub(super) fn slots(
    tabs: &[DirectoryTab],
    groups: &[TabGroup],
    collapsed: &BTreeSet<String>,
    current: usize,
) -> Vec<Slot> {
    mapped(tabs, groups, collapsed, current, None, None)
}

pub(super) fn mapped(
    tabs: &[DirectoryTab],
    groups: &[TabGroup],
    collapsed: &BTreeSet<String>,
    current: usize,
    line: Option<&line::State>,
    preview: Option<&str>,
) -> Vec<Slot> {
    // 大多分栏没有分组, 不为另一栏的已保存组创建映射或预留空间
    if groups.is_empty() || (collapsed.is_empty() && tabs.iter().all(|tab| tab.group.is_empty())) {
        return (0..tabs.len()).map(Slot::Tab).collect();
    }
    let mut slots = Vec::with_capacity(tabs.len() + groups.len());
    let mut members = HashMap::<&str, Vec<usize>>::new();
    for (i, tab) in tabs.iter().enumerate() {
        if !tab.group.is_empty() {
            members.entry(&tab.group).or_default().push(i);
        }
    }
    // 自由组按本栏首个成员定位, 无需移动标签或更改当前页. 两端固定组保留组间顺序
    use xfm_core::GroupPosition;
    let mut order = Vec::with_capacity(groups.len().min(tabs.len()));
    for (index, group) in groups.iter().enumerate() {
        let ids = members.remove(group.name.as_str()).unwrap_or_default();
        let first = ids.first().copied();
        if first.is_some() || collapsed.contains(&group.name) && !group.tabs.is_empty() {
            let at = match group.position {
                GroupPosition::Start => 0,
                GroupPosition::End => tabs.len(),
                GroupPosition::Free => first.unwrap_or(0),
            };
            order.push((at, group.position, index, ids));
        }
    }
    order.sort_unstable_by_key(|&(at, position, index, _)| (at, position, index));
    let plain = |i: usize| tabs[i].group.is_empty() || members.contains_key(tabs[i].group.as_str());
    // 未注册组名按普通标签处理
    let mut next = 0;
    for (at, _, index, indices) in order {
        let group = &groups[index];
        slots.extend((next..at).filter(|&i| plain(i)).map(Slot::Tab));
        next = at;
        if indices.is_empty() {
            // 新组接收当前标签后, 原组仅保留本面板的折叠入口, 展开时才恢复快照
            if collapsed.contains(&group.name) && !group.tabs.is_empty() {
                slots.push(Slot::Group(index, group.tabs.len()));
            }
            continue;
        };
        if let Some(state) = line {
            if state.folded(&group.name) && preview != Some(group.name.as_str()) {
                let last = state.groups.get(&group.name).map(|g| g.last);
                let representative = indices
                    .iter()
                    .copied()
                    .find(|&i| i == current || Some(tabs[i].id) == last)
                    .unwrap_or(indices[0]);
                slots.push(Slot::Stack(index, indices.len(), representative));
            } else {
                slots.push(Slot::Group(index, indices.len()));
                slots.extend(indices.into_iter().map(Slot::Tab));
            }
            continue;
        }
        slots.push(Slot::Group(index, indices.len()));
        let folded = collapsed.contains(&group.name) && preview != Some(group.name.as_str());
        for i in indices {
            if !folded || current == i {
                slots.push(Slot::Tab(i));
            }
        }
    }
    slots.extend((next..tabs.len()).filter(|&i| plain(i)).map(Slot::Tab));
    slots
}

// 双层模式只看当前栏的实际组, 不看其他栏或尚未恢复的快照
pub(super) fn has_group(slots: &[Slot]) -> bool {
    slots
        .iter()
        .any(|s| matches!(s, Slot::Group(..) | Slot::Stack(..)))
}

pub(crate) fn cycle(workspace: &Workspace, forward: bool) -> usize {
    let pane = workspace.pane(workspace.active);
    let expanded = BTreeSet::new();
    let visible = slots(
        &pane.tabs,
        &workspace.tab_groups,
        if workspace.desktop.view.tab_layout() != xfm_core::TabLayout::Tree {
            &expanded
        } else {
            &pane.collapsed_groups
        },
        pane.current,
    )
    .into_iter()
    .filter_map(|s| match s {
        Slot::Tab(i) => Some(i),
        _ => None,
    })
    .collect::<Vec<_>>();
    let Some(pos) = visible.iter().position(|&i| i == pane.current) else {
        return pane.current;
    };
    visible[(pos + if forward { 1 } else { visible.len() - 1 }) % visible.len()]
}

pub(super) fn color(p: theme::Palette, value: TabColor) -> gpui::Hsla {
    if value == TabColor::Default {
        p.accent
    } else {
        p.tab_color(value)
    }
}

pub(super) fn member_count(count: usize, tint: gpui::Hsla) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(18.))
        .h(px(16.))
        .px(px(4.))
        .rounded(px(5.))
        .bg(tint.opacity(0.13))
        .text_color(tint)
        .font(theme::numeric_font())
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_size(theme::SMALL_TEXT)
        .line_height(px(14.))
        .child(count.to_string())
}

pub(super) fn chip(
    id: PaneId,
    index: usize,
    count: usize,
    workspace: &Workspace,
    cx: &Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    if workspace.desktop.view.vertical_tabs {
        return tree::header(id, index, count, workspace, cx.weak_entity(), false);
    }
    let targets = workspace.tab_targets[id.index()].clone();
    let show_tip = targets.borrow().open_menu.is_none();
    let group = &workspace.tab_groups[index];
    let name = group.name.clone();
    let folded = workspace.pane(id).collapsed_groups.contains(&name);
    let p = workspace.palette;
    let tint = color(p, group.color);
    let receiving = workspace
        .tab_drag
        .as_ref()
        .and_then(|d| d.destination)
        .is_some_and(|to| to.pane == id && to.group == Some(index));
    let tip = xfm_core::i18n::render(
        "{} | 点击{}, 拖入标签页加入",
        &[
            name.to_string(),
            (if folded {
                xfm_core::tr("展开")
            } else {
                xfm_core::tr("折叠")
            })
            .to_string(),
        ],
    );
    div()
        .id(("tab-group", index))
        .relative()
        .flex()
        .flex_none()
        .h(theme::TAB_HEIGHT)
        .items_center()
        .px(px(8.))
        .gap(px(6.))
        .cursor_default()
        .when(receiving, |d| d.bg(tint.opacity(0.26)))
        .text_color(p.text)
        .hover(move |s| s.bg(p.hover))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(2.))
                .bg(tint),
        )
        .child(
            icon(if receiving {
                "plus"
            } else if folded {
                "chevron"
            } else {
                "down"
            })
            .size(px(12.))
            .text_color(tint),
        )
        .child(
            div()
                .min_w_0()
                .max_w(px(136.))
                .truncate()
                .child(name.clone()),
        )
        .child(member_count(count, tint))
        .when(show_tip, |tab| {
            tab.tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
            })
        })
        .on_click(cx.listener(move |this, _, w, cx| {
            toggle(this, id, &name, w, cx);
        }))
}

pub(super) fn toggle(
    main: &mut Workspace,
    id: PaneId,
    name: &str,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    main.group_peek = None;
    let layout = main.desktop.view.tab_layout();
    let pane = main.pane(id);
    let Some(i) = (if pane.tab().group == name {
        Some(pane.current)
    } else {
        pane.line.preferred(&pane.tabs, name, layout)
    }) else {
        if !name.is_empty() {
            main.open_tab_group(id, name, w, cx)
        }
        return;
    };
    if layout == xfm_core::TabLayout::Line {
        line::toggle(main, id, name, w, cx);
        return;
    }
    if main.desktop.view.level_tabs || pane.collapsed_groups.contains(name) {
        main.switch_tab(id, i, w, cx);
        return;
    }
    let pane = &mut main.panes[id.index()];
    pane.line.tree_pins.remove(name);
    pane.collapsed_groups.insert(name.to_owned());
    main.activate_pane(id, w, cx);
    main.remember(w);
    cx.notify();
}

// 独立滚动的上层只记录组索引, 命中时从当前布局读取坐标
#[derive(Default)]
pub(super) struct LevelRow {
    pub(super) scroll: ScrollHandle,
    overflow: viewport::Overflow,
    pub(super) keys: Vec<Option<usize>>,
    focus: Option<(usize, Pixels, Pixels, Pixels)>,
    pub(super) ungrouped: Option<usize>,
}
impl LevelRow {
    // 组宽和两侧滚动按钮要到布局结束时才确定, 手动浏览时不反复拉回选中组
    fn reveal(&mut self, selected: Option<usize>) -> bool {
        let view = self.scroll.bounds();
        let focus = selected.and_then(|i| {
            let item = self.scroll.bounds_for_item(i)?;
            Some((
                i,
                item.left() - view.left(),
                item.right() - view.left(),
                view.size.width,
            ))
        });
        if self.focus == focus {
            return false;
        }
        self.focus = focus;
        let Some((_, left, right, width)) = focus else {
            return false;
        };
        let old = self.scroll.offset().x;
        self.shift(viewport::reveal(left, right, width, old) - old);
        old != self.scroll.offset().x
    }

    pub(super) fn edge_delta(&self, cursor: Point<Pixels>) -> Option<Pixels> {
        let area = self.scroll.bounds();
        if !area.contains(&cursor) {
            return None;
        }
        let zone = px(16.).min(area.size.width * 0.25);
        let x = self.scroll.offset().x;
        if x < px(0.) && cursor.x - area.left() < zone {
            Some(px(64.))
        } else if x > -self.scroll.max_offset().width && area.right() - cursor.x < zone {
            Some(-px(64.))
        } else {
            None
        }
    }
    pub(super) fn shift(&self, delta: Pixels) {
        let mut off = self.scroll.offset();
        off.x = (off.x + delta).clamp(-self.scroll.max_offset().width, px(0.));
        self.scroll.set_offset(off);
    }
    pub(super) fn item(&self, cursor: Point<Pixels>) -> Option<(Option<usize>, Bounds<Pixels>)> {
        if !self.scroll.bounds().contains(&cursor) {
            return None;
        }
        let offset = self.scroll.offset();
        self.keys.iter().enumerate().find_map(|(i, key)| {
            let mut b = self.scroll.bounds_for_item(i)?;
            b.origin += offset;
            b.contains(&cursor).then_some((*key, b))
        })
    }
    pub(super) fn drop_at(&self, pane: PaneId, cursor: Point<Pixels>) -> Option<Insertion> {
        let (group, _) = self.item(cursor)?;
        Some(Insertion {
            pane,
            group,
            before: if group.is_none() {
                self.ungrouped
            } else {
                None
            },
        })
    }
}

pub(super) fn level_row(
    id: PaneId,
    ws: &Workspace,
    slots: &[Slot],
    shown: &str,
    cx: &Context<Workspace>,
) -> impl IntoElement + use<> {
    let pane = ws.pane(id);
    let p = ws.palette;
    let mut areas = ws.tab_targets[id.index()].borrow_mut();
    let row = areas.levels.get_or_insert_with(Default::default);
    row.keys.clear();
    row.ungrouped = None;
    let mut plain = None;
    let mut items = Vec::new();
    for slot in slots {
        match *slot {
            Slot::Group(i, n) => items.push((Some(i), n)),
            Slot::Tab(i) if pane.tabs[i].group.is_empty() => {
                row.ungrouped.get_or_insert(pane.tabs[i].id);
                let pos = *plain.get_or_insert_with(|| {
                    items.push((None, 0));
                    items.len() - 1
                });
                items[pos].1 += 1;
            }
            _ => {}
        }
    }
    let scroll = row.scroll.clone();
    let bar = div()
        .id(("tab-level", id.index()))
        .flex()
        .min_w_0()
        .flex_1()
        .h_full()
        .items_center()
        .bg(p.chrome)
        .border_b_1()
        .border_color(p.border)
        .overflow_x_scroll()
        .track_scroll(&scroll)
        .on_scroll_wheel(cx.listener(move |_, e: &gpui::ScrollWheelEvent, _, cx| {
            let delta = e.delta.pixel_delta(px(40.));
            if delta.x == px(0.) {
                let mut off = scroll.offset();
                off.x = (off.x + delta.y).clamp(-scroll.max_offset().width, px(0.));
                scroll.set_offset(off);
                cx.stop_propagation();
                cx.notify()
            }
        }));
    let mut current = None;
    let bar = bar.children(items.into_iter().enumerate().map(|(i, (key, n))| {
        row.keys.push(key);
        let group = key.map(|k| &ws.tab_groups[k]);
        let tint = group.map_or(p.muted, |g| color(p, g.color));
        let name = group.map_or("", |g| g.name.as_str()).to_owned();
        let selected = name == shown;
        if selected {
            current = Some(i)
        }
        let receiving = ws
            .tab_drag
            .as_ref()
            .and_then(|d| d.destination)
            .is_some_and(|to| to.pane == id && key.is_some() && to.group == key);
        let owner = cx.weak_entity();
        div()
            .id(("level-selector", i))
            .flex()
            .flex_none()
            .h_full()
            .items_center()
            .relative()
            .px(px(9.))
            .gap(px(5.))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(if selected { p.text } else { p.muted })
            .hover(move |s| s.bg(p.hover))
            .when(receiving, |s| s.bg(tint.opacity(0.24)))
            .when(selected, |s| s.font_weight(gpui::FontWeight::SEMIBOLD))
            .when(selected || receiving, |s| {
                s.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.))
                        .bg(tint),
                )
            })
            .child(div().size(px(7.)).rounded_full().bg(tint))
            .child(div().max_w(px(140.)).truncate().child(if name.is_empty() {
                xfm_core::tr("未分组").to_owned()
            } else {
                name.clone()
            }))
            .child(member_count(n, tint))
            .on_click(cx.listener(move |this, _, w, cx| toggle(this, id, &name, w, cx)))
            .context_menu(move |menu, w, cx| match key {
                Some(k) => customize::group_menu(menu, id, k, &owner, w, cx),
                None => customize::groups(menu, id, None, &owner, w, cx),
            })
    }));
    let arrows = row.overflow;
    let arrow = |right: bool, enabled: bool| {
        let (key, symbol) = if right {
            ("levels-right", "tab-right")
        } else {
            ("levels-left", "tab-left")
        };
        strip_button(key, symbol, 14., cx)
            .xsmall()
            .w(px(20.))
            .disabled(!enabled)
            .when(!enabled, |b| b.opacity(0.35))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.group_peek = None;
                if let Some(row) = &ws.tab_targets[id.index()].borrow().levels {
                    let delta = (row.scroll.bounds().size.width * 0.75).min(px(180.));
                    row.shift(if right { -delta } else { delta });
                }
                cx.notify();
            }))
    };
    let targets = ws.tab_targets[id.index()].clone();
    let owner = cx.entity().entity_id();
    div()
        .relative()
        .flex()
        .items_center()
        .w_full()
        .flex_none()
        .h(px(24.))
        .bg(p.chrome)
        .child(bar)
        .when(arrows.show, |d| {
            d.child(arrow(false, arrows.left))
                .child(arrow(true, arrows.right))
        })
        .child(
            canvas(
                move |_, w, _| {
                    if let Some(row) = &mut targets.borrow_mut().levels {
                        let moved = row.reveal(current);
                        let width = row.scroll.bounds().size.width;
                        let next = arrows.measure(
                            width,
                            width + row.scroll.max_offset().width,
                            row.scroll.offset().x,
                            false,
                        );
                        if moved || arrows != next {
                            row.overflow = next;
                            w.on_next_frame(move |_, cx| cx.notify(owner));
                        }
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn free_groups_follow_first_member_and_pins_surround_plain_tabs() {
        use Slot::*;
        use xfm_core::GroupPosition::*;
        let tabs = ["", "B", "A", "", "B", "C", ""]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let mut tab = DirectoryTab::new(i, "test".into());
                tab.group = name.into();
                tab
            })
            .collect::<Vec<_>>();
        let mut groups = ["A", "B", "C"].map(|name| TabGroup {
            name: name.into(),
            ..Default::default()
        });
        let expanded = BTreeSet::new();
        let mixed = slots(&tabs, &groups, &expanded, 0);
        assert!(has_group(&mixed));
        assert_eq!(
            mixed,
            [
                Tab(0),
                Group(1, 2),
                Tab(1),
                Tab(4),
                Group(0, 1),
                Tab(2),
                Tab(3),
                Group(2, 1),
                Tab(5),
                Tab(6)
            ]
        );
        groups[0].position = End;
        groups[2].position = Start;
        let folded = BTreeSet::from(["B".to_owned()]);
        assert_eq!(
            slots(&tabs, &groups, &folded, 0),
            [
                Group(2, 1),
                Tab(5),
                Tab(0),
                Group(1, 2),
                Tab(3),
                Tab(6),
                Group(0, 1),
                Tab(2)
            ]
        );
        assert_eq!(groups[1].position, Free);
    }

    #[test]
    fn levels_require_open_members_in_this_pane() {
        let mut left = vec![
            DirectoryTab::new(0, "a".into()),
            DirectoryTab::new(1, "b".into()),
        ];
        let mut right = vec![DirectoryTab::new(2, "c".into())];
        let mut groups = Vec::new();
        let mut folded = BTreeSet::new();
        create(
            &mut left,
            0,
            &mut folded,
            &mut groups,
            "A",
            &BTreeSet::from([0]),
        )
        .unwrap();
        let expanded = BTreeSet::new();
        assert!(has_group(&slots(&left, &groups, &expanded, 0)));
        assert!(!has_group(&slots(&right, &groups, &expanded, 0)));
        right[0].group = "missing".into();
        assert!(!has_group(&slots(&right, &groups, &expanded, 0)));
        left.remove(0);
        assert_eq!(slots(&left, &groups, &expanded, 0), [Slot::Tab(0)]);
        assert!(!has_group(&slots(&left, &groups, &expanded, 0)));
    }

    #[test]
    fn first_group_uses_purple_without_recoloring_existing_groups() {
        let mut tabs = vec![
            DirectoryTab::new(0, "a".into()),
            DirectoryTab::new(1, "b".into()),
        ];
        let mut groups = Vec::new();
        let mut folded = BTreeSet::new();
        create(
            &mut tabs,
            0,
            &mut folded,
            &mut groups,
            "A",
            &BTreeSet::from([0]),
        )
        .unwrap();
        assert_eq!(groups[0].color, TabColor::Purple);
        create(
            &mut tabs,
            1,
            &mut folded,
            &mut groups,
            "B",
            &BTreeSet::from([1]),
        )
        .unwrap();
        assert_eq!(groups[0].color, TabColor::Purple);
        assert_ne!(groups[1].color, groups[0].color);
    }

    #[test]
    fn creating_a_second_group_leaves_existing_members_alone() {
        let mut tabs = (0..6)
            .map(|i| DirectoryTab::new(i, "same".into()))
            .collect::<Vec<_>>();
        for tab in &mut tabs[..3] {
            tab.group = "123".into();
        }
        let mut folded = BTreeSet::new();
        let mut groups = vec![TabGroup {
            name: "123".into(),
            ..Default::default()
        }];
        let selected = initial_selection(&tabs, None);
        assert_eq!(selected, BTreeSet::from([3, 4, 5]));
        tabs[5].split_pair = Some((9, true));
        create(&mut tabs, 5, &mut folded, &mut groups, "333", &selected).unwrap();
        assert_eq!(
            tabs.iter().map(|t| t.group.as_str()).collect::<Vec<_>>(),
            ["123", "123", "123", "333", "333", "333"]
        );
        assert_eq!(groups[1].current, 2);
        assert_eq!(groups[1].tabs.len(), 3);
        assert_eq!(tabs[5].split_pair, Some((9, true)));
        assert_eq!(groups[1].tabs[2].split_pair, None);
        assert!(initial_selection(&tabs, None).is_empty());
        assert_eq!(initial_selection(&tabs, Some(2)), BTreeSet::from([2]));
        assert!(folded.is_empty());
    }

    #[test]
    fn subset_and_later_transfer_distinguish_duplicate_paths() {
        let mut tabs = (0..3)
            .map(|i| DirectoryTab::new(i, "same".into()))
            .collect::<Vec<_>>();
        let mut groups = Vec::new();
        let mut folded = BTreeSet::new();
        for bad in [BTreeSet::new(), BTreeSet::from([0, 99])] {
            assert!(create(&mut tabs, 1, &mut folded, &mut groups, "A", &bad).is_err());
            assert!(groups.is_empty() && tabs.iter().all(|tab| tab.group.is_empty()));
        }
        create(
            &mut tabs,
            2,
            &mut folded,
            &mut groups,
            "A",
            &BTreeSet::from([0, 2]),
        )
        .unwrap();
        assert_eq!(groups[0].current, 1);
        assert_eq!(tabs[1].group, "");
        transfer(&mut tabs[1], &mut groups, "A");
        assert_eq!(groups[0].tabs.len(), 3);
        let second = tabs[2].group_member;
        transfer(&mut tabs[2], &mut groups, "");
        assert_eq!(groups[0].tabs.len(), 2);
        assert!(!groups[0].tabs.iter().any(|t| t.group_member == second));
        assert!(tabs[2].group_member.is_none());
    }

    #[test]
    fn crossing_panes_keeps_existing_snapshot_member_when_a_duplicate_is_detached() {
        let mut target = [
            DirectoryTab::new(1, "file".into()),
            DirectoryTab::new(2, "other".into()),
        ];
        let mut groups = Vec::new();
        create(
            &mut target,
            0,
            &mut BTreeSet::new(),
            &mut groups,
            "A",
            &BTreeSet::from([1, 2]),
        )
        .unwrap();
        let mut moved = DirectoryTab::new(3, "file".into());
        moved.group = "B".into();
        moved.group_member = Some(1);
        protect_existing_member(&mut moved, &target);
        assert_eq!(moved.group_member, Some(1));
        moved.group = "A".into();
        protect_existing_member(&mut moved, &target);
        assert_eq!(moved.group_member, Some(0));
        transfer(&mut moved, &mut groups, "");
        assert_eq!(groups[0].tabs.len(), 2);
        assert_eq!(groups[0].tabs[0].group_member, Some(1));
        assert_eq!(target[0].group_member, Some(1));
    }

    #[test]
    fn saved_group_remains_visible_after_explicitly_moving_its_last_tab() {
        let mut tabs = [DirectoryTab::new(0, "path".into())];
        let mut folded = BTreeSet::new();
        let mut groups = Vec::new();
        for name in ["A", "B"] {
            create(
                &mut tabs,
                0,
                &mut folded,
                &mut groups,
                name,
                &BTreeSet::from([0]),
            )
            .unwrap();
        }
        use Slot::*;
        assert_eq!(
            slots(&tabs, &groups, &folded, 0),
            [Group(0, 1), Group(1, 1), Tab(0)]
        );
    }

    #[test]
    fn folded_group_keeps_current_until_switching_away() {
        let tabs = ["Games", "", "Games", "其他"]
            .into_iter()
            .enumerate()
            .map(|(id, group)| {
                let mut tab = DirectoryTab::new(id, "path".into());
                tab.group = group.into();
                tab
            })
            .collect::<Vec<_>>();
        let groups = [TabGroup {
            name: "Games".into(),
            ..Default::default()
        }];
        let mut folded = BTreeSet::from(["Games".to_string()]);
        use Slot::*;
        assert_eq!(
            slots(&tabs, &groups, &folded, 2),
            [Group(0, 2), Tab(2), Tab(1), Tab(3)]
        );
        assert_eq!(
            slots(&tabs, &groups, &folded, 1),
            [Group(0, 2), Tab(1), Tab(3)]
        );
        folded.clear();
        assert_eq!(
            slots(&tabs, &groups, &folded, 1),
            [Group(0, 2), Tab(0), Tab(2), Tab(1), Tab(3)]
        );
    }
}
