use super::*;

const ARROW: Pixels = px(20.);
pub(super) const PLUS: Pixels = px(24.);
const TOLERANCE: Pixels = px(0.5);

#[derive(Clone, Copy)]
pub(super) enum Key {
    Group(usize),
    Tree(usize, usize, bool, bool),
    Stack(usize, usize),
    Tab(usize),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Overflow {
    pub show: bool,
    pub left: bool,
    pub right: bool,
}

#[derive(Default)]
pub(super) struct State {
    pub overflow: Overflow,
    focus: Option<(Pixels, Pixels, Pixels)>,
    pub(super) slots: usize,
    preview: Option<(usize, usize)>,
}

impl Overflow {
    // 比较的是去掉箭头,预留加号之后的宽度. 临界点处不能因箭头出现而反复改变判定.
    pub(super) fn measure(
        self,
        width: Pixels,
        content: Pixels,
        offset: Pixels,
        follow: bool,
    ) -> Self {
        let available = if self.show {
            width + ARROW * 2.
        } else if follow {
            width - PLUS
        } else {
            width
        };
        if content <= available + TOLERANCE {
            return Self::default();
        }
        Self {
            show: true,
            left: offset < -TOLERANCE,
            right: content + offset > available - ARROW * 2. + TOLERANCE,
        }
    }
}

// 标签比视口更宽时优先显示开头. 手动滚动后保留当前位置, 只在切换页或布局变化时定位.
pub(super) fn reveal(left: Pixels, right: Pixels, width: Pixels, offset: Pixels) -> Pixels {
    if left + offset < px(0.) || right - left > width {
        -left
    } else if right + offset > width {
        width - right
    } else {
        offset
    }
}

// 竖向所有组头与标签等高. 保留每行的布局位置和命中范围, 仅在可见区域附近构造完整控件
pub(super) fn tree_rows(count: usize, height: Pixels, offset: Pixels) -> std::ops::Range<usize> {
    if height <= px(0.) {
        return 0..count;
    }
    let max_scroll = (theme::TAB_HEIGHT * count as f32 - height).max(px(0.));
    let start = (-offset).clamp(px(0.), max_scroll);
    let first = (start / theme::TAB_HEIGHT).floor() as usize;
    let end = ((start + height) / theme::TAB_HEIGHT).ceil() as usize;
    first.saturating_sub(2)..(end + 2).min(count)
}

impl HitAreas {
    // 命中,滚动和排序共用标签排列方向上的坐标
    pub(super) fn axis(&self, point: Point<Pixels>) -> Pixels {
        if self.vertical { point.y } else { point.x }
    }
    fn offset(&self) -> Pixels {
        self.axis(self.scroll.offset())
    }
    fn shift(&self, point: &mut Point<Pixels>, delta: Pixels) {
        if self.vertical {
            point.y += delta
        } else {
            point.x += delta
        }
    }
    pub(super) fn measure(
        &mut self,
        keys: &[Key],
        current: usize,
        follow: bool,
        preview: Option<(usize, usize)>,
    ) -> bool {
        let bounds = self.scroll.bounds();
        let start = self.axis(bounds.origin);
        let width = self.axis(bounds.bottom_right()) - start;
        let offset = self.offset();
        self.tabs.clear();
        self.groups.clear();
        self.sticky = None;
        let mut members_end = 0;
        self.viewport.slots = keys.len();
        let mut content = px(0.);
        let mut focus = None;
        for (index, key) in keys.iter().enumerate() {
            // GPUI 的 ScrollHandle 保存滚动前的布局坐标. 命中测试和拖动插入线使用屏幕坐标.
            let Some(mut area) = self.scroll.bounds_for_item(index) else {
                continue;
            };
            content = self.axis(area.bottom_right()) - start;
            if matches!(key, Key::Tab(id) | Key::Stack(_,id) if *id == current) {
                let pad = if index < members_end && width >= theme::TAB_HEIGHT * 2. {
                    theme::TAB_HEIGHT
                } else {
                    px(0.)
                };
                focus = Some((
                    (self.axis(area.origin) - start - pad).max(px(0.)),
                    content,
                    width,
                ));
            }
            self.shift(&mut area.origin, offset);
            match *key {
                Key::Tree(group, n, folded, active) => {
                    if folded {
                        if active {
                            focus = Some((area.top() - offset - start, content, width));
                        }
                    } else {
                        members_end = index + 1 + n;
                    }
                    let hit = GroupHit {
                        index: group,
                        area,
                        expanded_members: if folded { 0 } else { n },
                    };
                    let visible = hit.bounds(bounds.top());
                    if visible.origin.y != area.origin.y {
                        self.sticky = Some((group, n, visible));
                    }
                    self.groups.push(hit);
                }
                Key::Group(index) | Key::Stack(index, _) => self.groups.push(GroupHit {
                    index,
                    area,
                    expanded_members: 0,
                }),
                Key::Tab(id) => self.tabs.push(TabEdges {
                    id,
                    left: self.axis(area.origin),
                    right: self.axis(area.bottom_right()),
                }),
            }
        }
        let previous = self.viewport.overflow;
        self.viewport.overflow = if self.vertical {
            Overflow {
                show: content > width + TOLERANCE,
                left: offset < -TOLERANCE,
                right: content + offset > width + TOLERANCE,
            }
        } else {
            previous.measure(width, content, offset, follow)
        };
        let moved = self.viewport.preview != preview;
        self.viewport.preview = preview;
        let changed = moved || self.active_tab != Some(current) || self.viewport.focus != focus;
        self.active_tab = Some(current);
        self.viewport.focus = focus;
        if let Some((first, last)) = preview {
            // 只有刚展开的一帧主动调整, 避免指针选择期间滚回原来的活动标签
            let adjusted = moved
                && self
                    .scroll
                    .bounds_for_item(first)
                    .zip(self.scroll.bounds_for_item(last))
                    .is_some_and(|(a, b)| {
                        let l = self.axis(a.origin) - start;
                        let r = self.axis(b.bottom_right()) - start;
                        self.scroll_by(reveal(l, r, width, offset) - offset)
                    });
            return adjusted || previous != self.viewport.overflow;
        }
        let reposition = changed
            && focus.is_some_and(|(left, right, _)| {
                self.scroll_by(reveal(left, right, width, offset) - offset)
            });
        reposition || previous != self.viewport.overflow
    }

    pub(super) fn scroll_by(&self, delta: Pixels) -> bool {
        let mut offset = self.scroll.offset();
        let max = self.scroll.max_offset();
        let pos = if self.vertical {
            &mut offset.y
        } else {
            &mut offset.x
        };
        let x = (*pos + delta).clamp(-if self.vertical { max.height } else { max.width }, px(0.));
        if x == *pos {
            return false;
        }
        *pos = x;
        self.scroll.set_offset(offset);
        true
    }

    fn step(&self, right: bool) -> bool {
        let bounds = self.scroll.bounds();
        let offset = self.offset();
        let slots = (0..self.viewport.slots).filter_map(|i| self.scroll.bounds_for_item(i));
        // 每次完整露出紧邻的被裁切项, 超宽标签单次最多移动一屏.
        let distance = if right {
            slots
                .map(|item| item.right() + offset - bounds.right())
                .find(|n| *n > TOLERANCE)
        } else {
            slots
                .rev()
                .map(|item| bounds.left() - item.left() - offset)
                .find(|n| *n > TOLERANCE)
        };
        distance.is_some_and(|n| {
            let delta = n.min(bounds.size.width);
            self.scroll_by(if right { -delta } else { delta })
        })
    }

    pub(super) fn edge_delta(&self, cursor: Point<Pixels>) -> Option<Pixels> {
        if let Some(delta) = self.levels.as_ref().and_then(|row| row.edge_delta(cursor)) {
            return Some(delta);
        }
        let area = self.scroll.bounds();
        let arrows = self.viewport.overflow;
        if !area.contains(&cursor) {
            return None;
        }
        let start = self.axis(area.origin);
        let end = self.axis(area.bottom_right());
        let zone = px(16.).min((end - start) * 0.25);
        if arrows.left && self.axis(cursor) - start < zone {
            Some(px(64.))
        } else if arrows.right && end - self.axis(cursor) < zone {
            Some(px(-64.))
        } else {
            None
        }
    }

    pub(super) fn drag_scroll(&mut self, cursor: Point<Pixels>) -> bool {
        if let Some(row) = &self.levels
            && let Some(delta) = row.edge_delta(cursor)
        {
            row.shift(delta);
            return true;
        }
        let before = self.offset();
        if !self
            .edge_delta(cursor)
            .is_some_and(|delta| self.scroll_by(delta))
        {
            return false;
        }
        // 静止拖动时不会收到新的鼠标事件. 在下一次绘制之前按新位置重新判定目标.
        let delta = self.offset() - before;
        for tab in &mut self.tabs {
            tab.left += delta;
            tab.right += delta;
        }
        for group in &mut self.groups {
            if self.vertical {
                group.area.origin.y += delta
            } else {
                group.area.origin.x += delta;
            }
        }
        true
    }
}

impl TabDrag {
    pub(super) fn track_edge(&mut self, edge: bool, cx: &mut Context<Workspace>) {
        // 仅在边缘停留时计时, 离开边缘,放下或取消拖动都会丢弃任务.
        if !edge {
            self.edge_scroll = None;
        } else if self.edge_scroll.is_none() {
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(200));
            self.edge_scroll = Some(cx.spawn(async move |weak, cx| {
                timer.await;
                let _ = weak.update(cx, |this, cx| {
                    let Some(drag) = &mut this.tab_drag else {
                        return;
                    };
                    drag.edge_scroll = None;
                    let cursor = drag.cursor;
                    let shifted = drag.destination.is_some_and(|to| {
                        this.tab_targets[to.pane.index()]
                            .borrow_mut()
                            .drag_scroll(cursor)
                    });
                    if shifted {
                        this.move_tab_drag(cursor, cx);
                    }
                });
            }));
        }
    }
}

pub(super) fn arrow(
    id: PaneId,
    right: bool,
    enabled: bool,
    tips: bool,
    cx: &Context<Workspace>,
) -> impl IntoElement + use<> {
    let (name, symbol, tooltip) = if right {
        ("tabs-forward", "tab-right", xfm_core::tr("向右滚动标签栏"))
    } else {
        ("tabs-back", "tab-left", xfm_core::tr("向左滚动标签栏"))
    };
    div().flex_none().w(ARROW).child(
        strip_button(name, symbol, 14., cx)
            .xsmall()
            .w(ARROW)
            .when(!enabled && crate::icons::color_enabled(cx), |b| {
                b.opacity(0.35)
            })
            .when(tips, |b| b.tooltip(tooltip))
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.tab_targets[id.index()].borrow().step(right) {
                    cx.notify();
                }
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_render_window_preserves_partial_rows_and_clamps_after_folding() {
        let h = theme::TAB_HEIGHT;
        assert_eq!(tree_rows(100, px(0.), px(0.)), 0..100);
        assert_eq!(tree_rows(100, h * 10., -h * 20. - px(1.)), 18..33);
        assert_eq!(tree_rows(5, h * 8., -h * 50.), 0..5);
        assert_eq!(tree_rows(20, h * 10., -h * 50.), 8..20);
        assert_eq!(tree_rows(100, h * 10., px(8.)), 0..12);
    }

    #[test]
    fn overflow_threshold_is_stable_in_both_plus_modes() {
        let empty = Overflow::default();
        assert_eq!(empty.measure(px(324.), px(300.), px(0.), true), empty);
        let start = empty.measure(px(324.), px(301.), px(0.), true);
        assert_eq!(start, empty.measure(px(300.), px(301.), px(0.), false));
        assert!(start.show && !start.left && start.right);
        assert_eq!(start.measure(px(260.), px(301.), px(0.), false), start);
        let end = start.measure(px(260.), px(301.), px(-41.), false);
        assert!(end.show && end.left && !end.right);
        assert_eq!(end.measure(px(261.), px(301.), px(-40.), false), empty);
    }

    #[test]
    fn vertical_hit_testing_uses_y_and_leaves_x_unchanged() {
        let mut areas = HitAreas::default();
        let mut pos = gpui::point(px(410.), px(150.));
        assert_eq!(areas.axis(pos), px(410.));
        areas.vertical = true;
        areas.shift(&mut pos, px(-30.));
        assert_eq!(areas.axis(pos), px(120.));
        assert_eq!(pos.x, px(410.));
    }

    #[test]
    fn reveal_minimally_moves_partial_tabs_and_handles_oversized_tabs() {
        assert_eq!(reveal(px(210.), px(310.), px(250.), px(0.)), px(-60.));
        assert_eq!(reveal(px(20.), px(100.), px(250.), px(-50.)), px(-20.));
        assert_eq!(reveal(px(60.), px(120.), px(250.), px(-30.)), px(-30.));
        assert_eq!(reveal(px(40.), px(310.), px(180.), px(0.)), px(-40.));
    }
}
