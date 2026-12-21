use super::*;
use std::collections::{BTreeSet, HashMap};
use xfm_core::TabGroup;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
    Group(usize, usize),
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
        color: crate::marks::COLORS[groups.len() % crate::marks::COLORS.len()].0,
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
    let mut slots = Vec::with_capacity(tabs.len() + groups.len());
    let mut members = HashMap::<&str, Vec<usize>>::new();
    for (i, tab) in tabs.iter().enumerate() {
        if !tab.group.is_empty() {
            members.entry(&tab.group).or_default().push(i);
        }
    }
    for (index, group) in groups.iter().enumerate() {
        let Some(indices) = members.remove(group.name.as_str()) else {
            // 新组接收当前标签后, 原组仅保留本面板的折叠入口, 展开时才恢复快照
            if collapsed.contains(&group.name) && !group.tabs.is_empty() {
                slots.push(Slot::Group(index, group.tabs.len()));
            }
            continue;
        };
        slots.push(Slot::Group(index, indices.len()));
        let folded = collapsed.contains(&group.name);
        for i in indices {
            if !folded || current == i {
                slots.push(Slot::Tab(i));
            }
        }
    }
    for (i, tab) in tabs.iter().enumerate() {
        if tab.group.is_empty() || members.contains_key(tab.group.as_str()) {
            slots.push(Slot::Tab(i));
        }
    }
    slots
}

pub(crate) fn cycle(workspace: &Workspace, forward: bool) -> usize {
    let pane = workspace.pane(workspace.active);
    let visible = slots(
        &pane.tabs,
        &workspace.tab_groups,
        &pane.collapsed_groups,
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

pub(super) fn chip(
    id: PaneId,
    index: usize,
    count: usize,
    workspace: &Workspace,
    cx: &Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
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
        .when(workspace.desktop.view.vertical_tabs, |d| {
            d.w_full().overflow_hidden()
        })
        .flex_none()
        .flex()
        .h(theme::TAB_HEIGHT)
        .items_center()
        .px(px(4.))
        .child(
            div()
                .h(theme::MENU)
                .when(workspace.desktop.view.vertical_tabs, |d| {
                    d.flex_1().min_w_0()
                })
                .px(px(5.))
                .border_2()
                .border_color(tint)
                .rounded(theme::RADIUS)
                .bg(tint)
                .when(receiving, |d| d.border_color(p.text))
                .text_color(p.canvas)
                .flex()
                .gap(px(4.))
                .items_center()
                .cursor_default()
                .child(
                    icon(if receiving {
                        "plus"
                    } else if folded {
                        "chevron"
                    } else {
                        "down"
                    })
                    .size(px(11.)),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(120.))
                        .truncate()
                        .child(name.clone()),
                )
                .child(div().text_size(theme::SMALL_TEXT).child(count.to_string())),
        )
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
    if !main.pane(id).tabs.iter().any(|tab| tab.group == name) {
        main.open_tab_group(id, name, w, cx);
        return;
    }
    let collapsed = &mut main.panes[id.index()].collapsed_groups;
    if !collapsed.remove(name) {
        collapsed.insert(name.to_owned());
    }
    main.activate_pane(id, w, cx);
    main.remember(w);
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;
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
