use super::*;
use std::collections::BTreeSet;
use xfm_core::{LineGroup, TabGroup};

impl Peek {
    // 仅在按住组头时测量另一栏, 没有组头的分栏也能接收整组
    pub(crate) fn drop_panel(
        &self,
        id: PaneId,
        panel: gpui::Stateful<gpui::Div>,
        targets: &Targets,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(area) = self
            .other
            .as_ref()
            .filter(|_| id != self.pane && self.press.is_some())
        else {
            return panel;
        };
        let area = area.clone();
        let cursor = self
            .sorting()
            .filter(|d| d.pane == id)
            .map(|d| (d.cursor, d.position));
        let tint = self.grip.tint;
        let targets = targets.clone();
        panel.relative().child(
            canvas(
                move |b, _, _| area.set(Some(b)),
                move |b, _, w, _| {
                    if let Some((pos, position)) = cursor.filter(|(p, _)| b.contains(p)) {
                        let a = targets.borrow();
                        let append = !a.group_view().contains(&pos);
                        w.paint_quad(gpui::outline(
                            b,
                            tint.opacity(0.85),
                            gpui::BorderStyle::Solid,
                        ));
                        a.paint_group_slot(pos, tint, append, position, w);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

#[derive(Clone)]
pub(super) struct Across {
    from: PaneId,
    layout: TabLayout,
    name: String,
    members: BTreeSet<usize>,
    order: Vec<(usize, String)>,
}

impl reorder::Drag {
    pub(super) fn transfer(
        &self,
        ws: &mut Workspace,
        from: PaneId,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(plan) = self.across.as_ref().filter(|p| p.from == from) else {
            return;
        };
        let slot = {
            let a = ws.tab_targets[self.pane.index()].borrow();
            let Some(slot) = a.group_slot(
                self.cursor,
                !a.group_view().contains(&self.cursor),
                self.position,
            ) else {
                return;
            };
            slot
        };
        if ws.operations.rename_recognizes_click() {
            let plan = plan.clone();
            if ws.leave_rename_before(w, cx, move |ws, w, cx| plan.apply(ws, index, slot, w, cx)) {
                return;
            }
        }
        plan.apply(ws, index, slot, w, cx);
    }
}

impl Across {
    pub(super) fn new(ws: &Workspace, from: PaneId, name: &str) -> Self {
        let members = ws
            .pane(from)
            .tabs
            .iter()
            .filter(|t| t.group == name)
            .map(|t| t.id)
            .collect();
        let order = ws.tab_targets[from.other().index()]
            .borrow()
            .group_order()
            .filter_map(|i| ws.tab_groups.get(i).map(|g| (i, g.name.clone())))
            .collect();
        Self {
            from,
            layout: ws.desktop.view.tab_layout(),
            name: name.to_owned(),
            members,
            order,
        }
    }

    fn valid(&self, ws: &Workspace, index: usize, slot: usize) -> bool {
        let source = ws.pane(self.from);
        let dest = ws.tab_targets[self.from.other().index()].borrow();
        ws.dual_visible()
            && self.layout == ws.desktop.view.tab_layout()
            && ws
                .tab_groups
                .get(index)
                .is_some_and(|g| g.name == self.name)
            && slot <= self.order.len()
            && dest.group_order().eq(self.order.iter().map(|(i, _)| *i))
            && self
                .order
                .iter()
                .all(|(i, name)| ws.tab_groups.get(*i).is_some_and(|g| g.name == *name))
            && (!self.members.is_empty() || source.collapsed_groups.contains(&self.name))
            && source.tabs.iter().filter(|t| t.group == self.name).count() == self.members.len()
            && source
                .tabs
                .iter()
                .filter(|t| t.group == self.name)
                .all(|t| self.members.contains(&t.id) && !t.detaching && !t.search.busy())
    }

    fn apply(
        &self,
        ws: &mut Workspace,
        index: usize,
        slot: reorder::Destination,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if !self.valid(ws, index, slot.slot) {
            ws.show_file_error(tr("标签页状态已变化, 已保留原标签页").to_owned(), cx);
            return;
        }
        let from = self.from;
        let to = from.other();
        let name = self.name.as_str();
        if self.members.is_empty() {
            // 仅快照的折叠入口不触发目录读取
            ws.panes[from.index()].collapsed_groups.remove(name);
            if !ws.pane(to).tabs.iter().any(|t| t.group == name) {
                ws.panes[to.index()]
                    .collapsed_groups
                    .insert(self.name.clone());
            }
        } else {
            self.move_members(ws, index, w, cx);
        }
        let target = &mut ws.panes[to.index()];
        slot.arrange(&mut target.tabs, &mut target.current, &ws.tab_groups, index);
        place(&mut ws.tab_groups, index, &self.order, slot.slot);
        ws.tab_targets[to.index()].borrow_mut().active_tab = None;
        ws.remember(w);
        cx.notify();
    }

    fn move_members(
        &self,
        ws: &mut Workspace,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let from = self.from;
        let to = from.other();
        let name = self.name.as_str();
        let home = ws.home().to_path_buf();
        let pane = ws.pane(from);
        let was_current = pane.tab().group == name;
        let pick = if was_current {
            pane.current
        } else {
            pane.line
                .preferred(&pane.tabs, name, self.layout)
                .unwrap_or(pane.current)
        };
        let selected = pane.tabs[..pick].iter().filter(|t| t.group == name).count();
        let mut style = pane.line.groups.get(name).copied().unwrap_or(LineGroup {
            last: 0,
            folded: true,
            pinned: false,
        });
        let folded = pane.collapsed_groups.contains(name);
        let pinned = pane.line.tree_pins.contains(name);
        ws.cancel_batch_reads(from, &self.members);
        for i in 0..ws.pane(from).tabs.len() {
            let t = &ws.pane(from).tabs[i];
            if t.group == name && t.split_pair.is_some() {
                ws.unlink_pair(from, i);
            }
        }
        let source = &mut ws.panes[from.index()];
        let moved = extract(&mut source.tabs, &mut source.current, name);
        if source.tabs.is_empty() {
            source.tabs.push(DirectoryTab::new(source.next_id, home));
            source.next_id += 1;
        }
        source.forget_empty_group(name);
        if was_current {
            // 组在分栏中的位置与标签的存储下标无关, 往返移动时不能跟随末尾的存储位置跳走
            if let Some(group) = neighbor(&source.tabs, &ws.tab_groups, index)
                && let Some(i) = source.line.preferred(&source.tabs, group, self.layout)
            {
                source.current = i;
            }
            if self.layout == TabLayout::Line {
                let keep = source.line.folded(&source.tab().group);
                source.line.select(
                    &source.tabs[source.current],
                    ws.desktop.view.single_tab_group,
                    keep,
                );
            }
            source.sync_line(&ws.desktop.view);
            source.sync_address(w, cx);
            source.sync_filter(w, cx);
        }

        ws.reset_dual_tools();
        ws.pane(to).tab().network.cancel_reads_on_hide();
        ws.leave_locked_path(to);
        let target = &mut ws.panes[to.index()];
        let joined = target.tabs.iter().any(|t| t.group == name);
        if let Some(existing) = target.line.groups.get(name) {
            style.pinned |= existing.pinned;
            style.folded &= existing.folded;
        }
        style.folded &= !style.pinned;
        let keep_folded = folded
            && (!joined || target.collapsed_groups.contains(name))
            && !pinned
            && !target.line.tree_pins.contains(name);
        if keep_folded {
            target.collapsed_groups.insert(self.name.clone());
        } else {
            target.collapsed_groups.remove(name);
        }
        if pinned {
            target.line.tree_pins.insert(self.name.clone());
        }
        let start = target.tabs.len();
        let mut saved = BTreeSet::new();
        if joined {
            saved.extend(
                target
                    .tabs
                    .iter()
                    .filter(|t| t.group == name)
                    .filter_map(|t| t.group_member),
            );
        }
        for mut tab in moved {
            // 两栏可以同时恢复同一个快照. 保留两份浏览历史, 重叠编号的后到页按临时页处理
            if joined
                && tab
                    .group_member
                    .is_some_and(|key| key != 0 && !saved.insert(key))
            {
                tab.group_member = Some(0);
            }
            tab.id = target.next_id;
            target.next_id += 1;
            tab.error = None;
            tab.preview = None;
            tab.cancellation = None;
            tab.apply_tree_default(target.tree_default);
            target.tabs.push(tab);
        }
        target.current = start + selected;
        style.last = target.tab().id;
        target.line.groups.insert(self.name.clone(), style);
        if self.layout == TabLayout::Line {
            target.line.select(
                &target.tabs[target.current],
                ws.desktop.view.single_tab_group,
                style.folded,
            );
        } else {
            target.select_group_tab(&ws.desktop.view, keep_folded);
        }
        target.sync_address(w, cx);
        target.sync_filter(w, cx);
        ws.focus_directory_tab(to, w, cx);
        if was_current {
            ws.resume_moved_tab(from, w, cx);
            ws.sync_watch(from, w, cx);
        }
        ws.resume_moved_tab(to, w, cx);
        ws.resume_moved_background(to, start, w, cx);
        ws.sync_watch(to, w, cx);
    }
}

// 只在源栏仍有打开页的组中选择后继, 最后一组移走时向前找
fn neighbor<'a>(tabs: &[DirectoryTab], groups: &'a [TabGroup], index: usize) -> Option<&'a str> {
    let open: std::collections::HashSet<_> = tabs
        .iter()
        .map(|t| t.group.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    groups[index + 1..]
        .iter()
        .chain(groups[..index].iter().rev())
        .map(|g| g.name.as_str())
        .find(|name| open.contains(name))
}

// 按原相对顺序一次取走成员, 没有相邻组时回退到就近的普通页
fn extract(tabs: &mut Vec<DirectoryTab>, current: &mut usize, name: &str) -> Vec<DirectoryTab> {
    let before = tabs[..*current].iter().filter(|t| t.group != name).count();
    let moved = tabs.extract_if(.., |t| t.group == name).collect();
    *current = before.min(tabs.len().saturating_sub(1));
    moved
}

// 只移动源组, 保持两栏其余组的相对次序. 落在没有分组的栏时沿用原来的全局顺序
fn place(groups: &mut [TabGroup], index: usize, order: &[(usize, String)], slot: usize) {
    let Some((last, _)) = order.last() else {
        return;
    };
    let edge = order.get(slot).map_or(last + 1, |(i, _)| *i);
    let to = edge - usize::from(index < edge);
    if to < index {
        groups[to..=index].rotate_right(1);
    } else if to > index {
        groups[index..=to].rotate_left(1);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn tabs() -> Vec<DirectoryTab> {
        ["A", "B", "A", "C", "A"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let mut tab = DirectoryTab::new(i, "folder".into());
                tab.group = name.to_owned();
                tab.alias = format!("member-{i}");
                tab.locked = i == 2;
                tab
            })
            .collect()
    }

    #[test]
    fn interleaved_members_keep_order_and_source_selects_nearest_survivor() {
        for (mut current, expected) in [(0, 1), (1, 1), (2, 3), (3, 3), (4, 3)] {
            let mut source = tabs();
            let moved = extract(&mut source, &mut current, "A");
            assert_eq!(source[current].id, expected);
            assert_eq!(moved.iter().map(|t| t.id).collect::<Vec<_>>(), [0, 2, 4]);
            assert!(moved[1].locked);
            assert_eq!(moved[1].alias, "member-2");
        }
    }
    #[test]
    fn neighbor_follows_display_order_and_skips_the_other_pane() {
        let groups = ["A", "X", "B", "C"].map(|name| TabGroup {
            name: name.into(),
            ..Default::default()
        });
        let mut source = tabs();
        source.reverse();
        assert_eq!(neighbor(&source, &groups, 0), Some("B"));
        assert_eq!(neighbor(&source, &groups, 3), Some("B"));
        assert_eq!(neighbor(&[], &groups, 0), None);
    }

    #[test]
    fn last_group_leaves_slot_zero_for_new_source_tab() {
        let mut source = tabs();
        source.retain(|t| t.group == "A");
        let mut current = 2;
        assert_eq!(extract(&mut source, &mut current, "A").len(), 3);
        assert!(source.is_empty());
        assert_eq!(current, 0);
    }

    #[test]
    fn cross_pane_insertion_keeps_other_groups_in_order() {
        let order = [(1, "B".to_owned()), (3, "D".to_owned())];
        for (src, slot, want) in [
            (0, 1, "BCAD"),
            (0, 2, "BCDA"),
            (2, 0, "ACBD"),
            (1, 2, "ACDB"),
            (3, 0, "ADBC"),
        ] {
            let mut groups = ["A", "B", "C", "D"].map(|name| TabGroup {
                name: name.into(),
                ..Default::default()
            });
            place(&mut groups, src, &order, slot);
            assert_eq!(groups.map(|g| g.name).join(""), want);
        }
    }
}
