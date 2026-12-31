use super::*;
use xfm_core::{GroupPosition, TabGroup};

// GPUI 先派发文件列表的清空选择命令, 按住组头期间只在原窗口提前处理 Esc
pub(super) fn cancel_on_escape(
    window: gpui::AnyWindowHandle,
    cx: &mut Context<Workspace>,
) -> gpui::Subscription {
    let owner = cx.weak_entity();
    cx.intercept_keystrokes(move |event, w, cx| {
        if w.window_handle() != window
            || event.keystroke.key != "escape"
            || event.keystroke.modifiers != Default::default()
        {
            return;
        }
        let _ = owner.update(cx, |ws, cx| {
            if ws
                .group_peek
                .as_ref()
                .is_some_and(|peek| peek.press.is_some())
            {
                ws.group_peek = None;
                cx.stop_propagation();
                w.prevent_default();
                cx.notify();
            }
        });
    })
}

pub(super) enum Press {
    Pending(Point<Pixels>),
    Members,
    Sorting(Box<Drag>),
}

pub(super) struct Drag {
    pub(super) cursor: Point<Pixels>,
    pub(super) position: GroupPosition,
    pub(super) pane: PaneId,
    pub(super) across: Option<transfer::Across>,
    // 拖动期间只记录本栏的组身份, 不复制组内标签或目录快照
    order: Vec<(usize, String)>,
    edge: Option<gpui::Task<()>>,
}

fn along_strip(delta: Point<Pixels>, vertical: bool) -> bool {
    let (along, across) = if vertical {
        (delta.y, delta.x)
    } else {
        (delta.x, delta.y)
    };
    along.abs() >= px(6.) && along.abs() > across.abs()
}

impl Peek {
    pub(super) fn sorting(&self) -> Option<&Drag> {
        match &self.press {
            Some(Press::Sorting(drag)) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn track(
        &mut self,
        cursor: Point<Pixels>,
        ws: &Workspace,
        cx: &mut Context<Workspace>,
    ) {
        let a = ws.tab_targets[self.pane.index()].borrow();
        let other = self.pane.other();
        // 跨栏可以垂直于标签条起拖. 从数字划向预览时, 预览内仍然优先选页
        let cross = self.other.as_ref().is_some_and(|area| {
            ws.dual_visible()
                && !self.panel.get().is_some_and(|b| b.contains(&cursor))
                && (area.get().is_some_and(|b| b.contains(&cursor))
                    || ws.tab_targets[other.index()]
                        .borrow()
                        .group_view()
                        .contains(&cursor))
        });
        let along = matches!(self.press,Some(Press::Pending(origin)) if along_strip(cursor - origin, a.vertical));
        if self.sorting().is_none() && self.grip.index.is_some() && (cross || along) {
            let Some(order) = a
                .group_order()
                .map(|i| ws.tab_groups.get(i).map(|g| (i, g.name.clone())))
                .collect::<Option<_>>()
            else {
                return;
            };
            let Some(group) = self.grip.index.and_then(|i| ws.tab_groups.get(i)) else {
                return;
            };
            self.press = Some(Press::Sorting(Box::new(Drag {
                position: group.position,
                cursor,
                pane: self.pane,
                across: None,
                order,
                edge: None,
            })));
            self.panel.set(None);
        } else if let Some(Press::Pending(origin)) = self.press
            && !self.grip.plain
            && !self.grip.area.contains(&cursor)
            && self.grip.target(cursor).is_none()
            && (cursor.x - origin.x).abs().max((cursor.y - origin.y).abs()) >= px(6.)
        {
            self.press = Some(Press::Members);
        }
        if let Some(Press::Sorting(drag)) = &mut self.press {
            drag.cursor = cursor;
            let pane = if cross { other } else { self.pane };
            if drag.pane != pane {
                drag.edge = None;
                drag.pane = pane;
            }
            if cross {
                drag.across
                    .get_or_insert_with(|| transfer::Across::new(ws, self.pane, &self.name));
                drag.track_edge(&ws.tab_targets[other.index()].borrow(), cx);
            } else {
                drag.track_edge(&a, cx);
            }
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Drag {
    fn track_edge(&mut self, a: &HitAreas, cx: &mut Context<Workspace>) {
        if !a.group_view().contains(&self.cursor) || a.edge_delta(self.cursor).is_none() {
            self.edge = None;
        } else if self.edge.is_none() {
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(200));
            self.edge = Some(cx.spawn(async move |owner, cx| {
                timer.await;
                let _ = owner.update(cx, |ws, cx| {
                    let Some(peek) = &mut ws.group_peek else {
                        return;
                    };
                    let Some(Press::Sorting(drag)) = &mut peek.press else {
                        return;
                    };
                    drag.edge = None;
                    let mut a = ws.tab_targets[drag.pane.index()].borrow_mut();
                    if a.group_view().contains(&drag.cursor) && a.drag_scroll(drag.cursor) {
                        drag.track_edge(&a, cx);
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn commit(&self, ws: &mut Workspace, id: PaneId, source: usize) -> bool {
        let mut a = ws.tab_targets[id.index()].borrow_mut();
        let Some(drop) = a.group_slot(self.cursor, false, self.position) else {
            return false;
        };
        if !a.group_order().eq(self.order.iter().map(|(i, _)| *i))
            || self
                .order
                .iter()
                .any(|(i, name)| ws.tab_groups.get(*i).is_none_or(|g| g.name != *name))
            || ws
                .tab_groups
                .get(source)
                .is_none_or(|g| g.position != self.position)
        {
            return false;
        }
        let pane = &mut ws.panes[id.index()];
        let moved = drop.arrange(&mut pane.tabs, &mut pane.current, &ws.tab_groups, source);
        if reorder(&mut ws.tab_groups, &self.order, source, drop.slot) || moved {
            a.active_tab = None;
            return true;
        }
        false
    }
}

#[derive(Clone, Copy)]
pub(super) struct Destination {
    pub(super) slot: usize,
    before: Option<StripBlock>,
    edge: Pixels,
}

impl Destination {
    // 以完整组为单位插入, 按标签身份恢复活动页, 不重建目录和浏览历史
    pub(super) fn arrange(
        self,
        tabs: &mut Vec<DirectoryTab>,
        current: &mut usize,
        groups: &[TabGroup],
        source: usize,
    ) -> bool {
        let group = &groups[source];
        if group.position != GroupPosition::Free || tabs.is_empty() {
            return false;
        }
        let before = self.before.filter(|b| b.position == GroupPosition::Free);
        let anchor = if let Some(block) = before {
            if block.group == Some(source) {
                return false;
            }
            let Some(t) = tabs.iter().find(|t| {
                block.tab == Some(t.id) || block.group.is_some_and(|i| t.group == groups[i].name)
            }) else {
                return false;
            };
            Some(t.id)
        } else {
            None
        };
        let active = tabs[*current].id;
        let moved: Vec<_> = tabs.extract_if(.., |tab| tab.group == group.name).collect();
        if moved.is_empty() {
            return false;
        }
        let at = tabs
            .iter()
            .position(|t| Some(t.id) == anchor)
            .unwrap_or(tabs.len());
        tabs.splice(at..at, moved);
        if let Some(i) = tabs.iter().position(|t| t.id == active) {
            *current = i
        }
        true
    }
}

// 只交换本栏组占用的位置, 另一栏独有的组和未打开的组不被挤走
fn reorder(groups: &mut [TabGroup], order: &[(usize, String)], source: usize, slot: usize) -> bool {
    let Some(from) = order.iter().position(|(i, _)| *i == source) else {
        return false;
    };
    if slot > order.len()
        || order
            .iter()
            .any(|(i, name)| groups.get(*i).is_none_or(|g| g.name != *name))
    {
        return false;
    }
    let to = slot - usize::from(slot > from);
    if from < to {
        for pair in order[from..=to].windows(2) {
            groups.swap(pair[0].0, pair[1].0);
        }
    } else if from > to {
        for pair in order[to..=from].windows(2).rev() {
            groups.swap(pair[0].0, pair[1].0);
        }
    }
    from != to
}

impl HitAreas {
    pub(super) fn group_view(&self) -> Bounds<Pixels> {
        self.levels
            .as_ref()
            .map_or_else(|| self.scroll.bounds(), |row| row.scroll.bounds())
    }

    pub(super) fn group_order(&self) -> impl Iterator<Item = usize> + '_ {
        self.groups.iter().map(|g| g.index).chain(
            self.levels
                .iter()
                .flat_map(|row| row.keys.iter().flatten().copied()),
        )
    }

    // 以整组或普通标签的中点命中. 两端固定组只能在同一区域内重排
    pub(super) fn group_slot(
        &self,
        cursor: Point<Pixels>,
        append: bool,
        position: GroupPosition,
    ) -> Option<Destination> {
        let view = self.group_view();
        if !append && !view.contains(&cursor) {
            return None;
        }
        let scroll = self.levels.as_ref().map_or(&self.scroll, |row| &row.scroll);
        let offset = self.axis(scroll.offset());
        let at = self.axis(cursor);
        let mut slot = 0;
        let mut edge = self.axis(view.origin);
        for (i, block) in self.blocks.iter().enumerate() {
            let start = self.axis(scroll.bounds_for_item(block.first)?.origin) + offset;
            let last = self.blocks.get(i + 1).map_or_else(
                || {
                    if self.levels.is_some() {
                        self.blocks.len()
                    } else {
                        self.viewport.slots
                    }
                },
                |b| b.first,
            );
            let finish =
                self.axis(scroll.bounds_for_item(last.checked_sub(1)?)?.bottom_right()) + offset;
            if block.position > position
                || (block.position == position && !append && at < (start + finish) * 0.5)
            {
                return Some(Destination {
                    slot,
                    before: Some(*block),
                    edge: start,
                });
            }
            slot += usize::from(block.group.is_some());
            edge = finish;
        }
        Some(Destination {
            slot,
            before: None,
            edge,
        })
    }

    pub(super) fn paint_group_slot(
        &self,
        cursor: Point<Pixels>,
        tint: gpui::Hsla,
        append: bool,
        position: GroupPosition,
        w: &mut Window,
    ) {
        let Some(Destination { edge, .. }) = self.group_slot(cursor, append, position) else {
            return;
        };
        let view = self.group_view();
        let start = self.axis(view.origin);
        let end = self.axis(view.bottom_right());
        let line = px(2.);
        let at = (edge.round() - px(1.))
            .max(start)
            .min((end - line).max(start));
        let b = if self.vertical {
            Bounds::new(point(view.left(), at), size(view.size.width, line))
        } else {
            Bounds::new(point(at, view.top()), size(line, view.size.height))
        };
        w.paint_quad(gpui::fill(b, tint));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups() -> [TabGroup; 5] {
        ["A", "X", "B", "Y", "C"].map(|name| TabGroup {
            name: name.into(),
            ..Default::default()
        })
    }

    fn order() -> [(usize, String); 3] {
        [(0, "A".into()), (2, "B".into()), (4, "C".into())]
    }

    #[test]
    fn moving_a_group_past_plain_tabs_preserves_active_id_and_member_order() {
        let mut tabs = ["A", "", "A", ""]
            .into_iter()
            .enumerate()
            .map(|(id, name)| {
                let mut t = DirectoryTab::new(id, "same".into());
                t.group = name.into();
                t
            })
            .collect::<Vec<_>>();
        let mut current = 2;
        let drop = Destination {
            slot: 1,
            edge: px(0.),
            before: Some(StripBlock {
                first: 4,
                group: None,
                tab: Some(3),
                position: GroupPosition::Free,
            }),
        };
        assert!(drop.arrange(&mut tabs, &mut current, &groups(), 0));
        assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 0, 2, 3]);
        assert_eq!(tabs[current].id, 2);
        assert!(
            Destination {
                before: None,
                ..drop
            }
            .arrange(&mut tabs, &mut current, &groups(), 0)
        );
        assert_eq!(tabs[current].id, 2);
        assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 3, 0, 2]);
    }

    #[test]
    fn group_drag_ignores_click_jitter_and_popup_direction() {
        for vertical in [true, false] {
            assert!(!along_strip(point(px(5.), px(3.)), vertical));
            assert!(!along_strip(point(px(8.), px(-8.)), vertical));
            assert_eq!(along_strip(point(px(-6.), px(1.)), vertical), !vertical);
            assert_eq!(along_strip(point(px(-3.), px(18.)), vertical), vertical);
        }
    }

    #[test]
    fn group_drag_moves_both_ways_without_moving_other_pane_slots() {
        for (source, slot, names) in [
            (0, 3, ["B", "X", "C", "Y", "A"]),
            (4, 0, ["C", "X", "A", "Y", "B"]),
            (0, 2, ["B", "X", "A", "Y", "C"]),
            (4, 1, ["A", "X", "C", "Y", "B"]),
        ] {
            let mut g = groups();
            assert!(reorder(&mut g, &order(), source, slot));
            assert_eq!(g.map(|g| g.name), names);
        }
    }

    #[test]
    fn group_drag_rejects_stale_identity_and_empty_moves() {
        let mut g = groups();
        for (source, slot) in [(2, 1), (2, 2), (0, 4), (3, 0)] {
            assert!(!reorder(&mut g, &order(), source, slot));
        }
        g[2].name = "changed".into();
        assert!(!reorder(&mut g, &order(), 0, 3));
        assert!(!reorder(&mut g[..2], &order(), 0, 3));
        assert_eq!(g.map(|g| g.name), ["A", "X", "changed", "Y", "C"]);
    }
}
