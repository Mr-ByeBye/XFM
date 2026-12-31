use super::*;
use gpui::{DispatchPhase, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point, size};
use std::cell::Cell;
mod reorder;
mod transfer;
use reorder::Press;

#[derive(Clone, Copy)]
pub(in crate::tab_strip) struct Grip {
    index: Option<usize>,
    area: Bounds<Pixels>,
    bar: Bounds<Pixels>,
    tint: gpui::Hsla,
    stack: bool,
    plain: bool,
}

// 宽键只占组首的独立位置, 组员仍保留原有的顶部连线热区
const HIT_DEPTH: Pixels = px(4.);
const MASK: Pixels = px(16.);

impl Grip {
    fn marker(&self) -> Bounds<Pixels> {
        let center = self.area.center();
        Bounds::new(
            point(
                center.x.round() - MASK * 0.5,
                center.y.round() - MASK * 0.5 + px(1.),
            ),
            size(MASK, MASK),
        )
    }

    pub(in crate::tab_strip) fn target(&self, point: Point<Pixels>) -> Option<usize> {
        (!self.stack && (self.area.contains(&point) || self.bar.contains(&point)))
            .then_some(self.index)
            .flatten()
    }

    fn from_span(span: &Span, scroll: &ScrollHandle) -> Option<Self> {
        let view = scroll.bounds();
        let offset = scroll.offset().x;
        let first = scroll.bounds_for_item(span.first)?;
        let last = scroll.bounds_for_item(span.first + span.count - 1)?;
        let start = first.left() + offset;
        let x = start.max(view.left());
        let end = (last.right() + offset).min(view.right());
        let y = first.top();
        if end <= x {
            return None;
        }
        let right = if span.stack {
            start + px(32.)
        } else {
            first.right() + offset
        };
        // 横向滚动后不在第一个可见成员上补画宽键, 避免覆盖文字
        let area = Bounds::new(
            point(x, y),
            size((right.min(end) - x).max(px(0.)), theme::TAB_HEIGHT),
        );
        Some(Self {
            index: Some(span.index),
            area,
            bar: Bounds::new(point(x, y), size(end - x, HIT_DEPTH)),
            stack: span.stack,
            plain: false,
            tint: span.tint,
        })
    }

    fn paint(&self, w: &mut Window, cx: &gpui::App, receiving: bool) {
        if self.stack {
            return;
        }
        if receiving {
            w.paint_quad(gpui::fill(self.bar, self.tint));
        }
        if self.area.size.width < MASK {
            return;
        }
        if self.area.contains(&w.mouse_position()) {
            w.paint_quad(gpui::fill(self.area, self.tint.opacity(0.14)));
        }
        let bounds = self.marker();
        if w.paint_svg(
            bounds,
            crate::icons::LINE_GRIP.into(),
            gpui::TransformationMatrix::unit(),
            self.tint,
            cx,
        )
        .is_err()
        {
            w.paint_quad(
                gpui::fill(
                    Bounds::new(
                        point(bounds.center().x - px(6.), bounds.bottom() - px(5.)),
                        size(px(12.), px(5.)),
                    ),
                    self.tint,
                )
                .corner_radii(px(2.)),
            );
        }
    }
}

type PanelBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

pub(crate) struct Peek {
    pane: PaneId,
    layout: TabLayout,
    name: String,
    grip: Grip,
    press: Option<Press>,
    escape: Option<gpui::Subscription>,
    delay: Option<gpui::Task<()>>,
    panel: PanelBounds,
    other: Option<PanelBounds>,
    scroll: ScrollHandle,
}

impl Peek {
    pub(crate) fn valid(&self, ws: &Workspace) -> bool {
        self.layout == ws.desktop.view.tab_layout()
            && match self.grip.index {
                Some(i) => ws.tab_groups.get(i).is_some_and(|g| g.name == self.name),
                None => self.layout == TabLayout::Levels && self.name.is_empty(),
            }
            && (self.grip.plain || ws.pane(self.pane).tabs.iter().any(|t| t.group == self.name))
    }
    pub(crate) fn visible(&self) -> bool {
        self.delay.is_none()
    }
    fn contains(&self, pos: Point<Pixels>) -> bool {
        if self.grip.area.contains(&pos) || self.grip.target(pos).is_some() {
            return true;
        }
        if self.delay.is_some() {
            return false;
        }
        if self.panel.get().is_some_and(|b| b.contains(&pos)) {
            return true;
        }
        if self.layout == TabLayout::Tree {
            let b = self.grip.bar;
            return pos.y >= b.top()
                && pos.y <= b.bottom()
                && pos.x >= b.left() - px(4.)
                && pos.x <= b.right() + px(4.);
        }
        let a = self.grip.area;
        pos.y >= a.top()
            && pos.y <= self.grip.bar.top() + theme::TAB_HEIGHT + px(5.)
            && pos.x >= a.left() - px(9.)
            && pos.x <= a.right() + px(9.)
    }
}

fn show(
    ws: &mut Workspace,
    id: PaneId,
    mut grip: Grip,
    pressed: Option<(Point<Pixels>, gpui::AnyWindowHandle)>,
    cx: &mut Context<Workspace>,
) {
    let layout = ws.desktop.view.tab_layout();
    let name = if let Some(index) = grip.index {
        let Some(group) = ws.tab_groups.get(index) else {
            return;
        };
        grip.tint = groups::color(ws.palette, group.color);
        group.name.clone()
    } else {
        grip.tint = ws.palette.muted;
        String::new()
    };
    let pane = ws.pane(id);
    if layout == TabLayout::Levels && pressed.is_none() && pane.tab().group == name {
        return;
    }
    if layout == TabLayout::Tree {
        grip.stack = pane.collapsed_groups.contains(&name);
    }
    let delay = pressed.is_none().then(|| {
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(320));
        cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |ws, cx| {
                if let Some(peek) = &mut ws.group_peek {
                    peek.delay = None;
                    cx.notify();
                }
            });
        })
    });
    ws.group_peek = Some(Box::new(Peek {
        pane: id,
        layout,
        name,
        grip,
        press: pressed.map(|(pos, _)| Press::Pending(pos)),
        escape: pressed.map(|(_, window)| reorder::cancel_on_escape(window, cx)),
        delay,
        panel: Default::default(),
        other: (pressed.is_some() && grip.index.is_some() && ws.dual_visible())
            .then(Default::default),
        scroll: Default::default(),
    }));
    if pressed.is_some() {
        cx.notify();
    }
}

fn release(ws: &mut Workspace, pos: Point<Pixels>, w: &mut Window, cx: &mut Context<Workspace>) {
    let Some(mut peek) = ws.group_peek.take() else {
        return;
    };
    let id = peek.pane;
    cx.stop_propagation();
    cx.notify();
    if !peek.valid(ws) {
        return;
    }
    peek.track(pos, ws, cx);
    if let Some(drag) = peek.sorting() {
        if let Some(i) = peek.grip.index {
            if drag.pane != id {
                drag.transfer(ws, id, i, w, cx);
            } else if drag.commit(ws, id, i) {
                ws.remember(w);
            }
        }
        return;
    }
    if matches!(peek.press, Some(Press::Pending(_)))
        && (peek.grip.area.contains(&pos) || peek.grip.target(pos).is_some())
    {
        if peek.layout == TabLayout::Tree && !peek.grip.plain {
            peek.press = None;
            peek.escape = None;
            ws.group_peek = Some(peek);
        } else {
            groups::toggle(ws, id, &peek.name, w, cx);
        }
    } else if !peek.grip.plain && peek.scroll.bounds().contains(&pos) {
        let local = pos - peek.scroll.offset();
        let target = ws
            .pane(id)
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.group == peek.name)
            .enumerate()
            .find_map(|(row, (i, _))| {
                peek.scroll
                    .bounds_for_item(row)
                    .filter(|r| r.contains(&local))
                    .map(|_| i)
            });
        if let Some(i) = target {
            ws.switch_group_member(id, i, peek.grip.stack, w, cx);
        }
    }
}

// 只给存在组的面板注册事件, 普通标签的拖放和中键行为由原控件处理
pub(in crate::tab_strip) fn overlay(
    id: PaneId,
    spans: Vec<Span>,
    ws: &Workspace,
    cx: &Context<Workspace>,
) -> impl IntoElement + use<> {
    let targets = ws.tab_targets[id.index()].clone();
    let areas = targets.clone();
    let view = cx.weak_entity();
    let sorting = ws
        .group_peek
        .as_ref()
        .filter(|peek| peek.pane == id)
        .and_then(|peek| {
            peek.sorting()
                .map(|drag| (drag.cursor, peek.grip.tint, drag.position))
        });
    let receiving = ws
        .tab_drag
        .as_ref()
        .and_then(|d| d.destination)
        .filter(|to| to.pane == id)
        .and_then(|to| to.group);
    canvas(
        move |_, w, _| {
            let mut a = areas.borrow_mut();
            let scroll = a.scroll.clone();
            a.grips.clear();
            a.grips
                .extend(spans.iter().filter_map(|s| Grip::from_span(s, &scroll)));
            let bounds = a
                .levels
                .as_ref()
                .map_or_else(|| scroll.bounds(), |row| row.scroll.bounds());
            // 连线和宽键覆盖下方的路径提示, 保留滚轮横向滚动
            for grip in &a.grips {
                if !grip.stack {
                    w.insert_hitbox(grip.bar, gpui::HitboxBehavior::BlockMouseExceptScroll);
                    w.insert_hitbox(grip.area, gpui::HitboxBehavior::BlockMouseExceptScroll);
                }
            }
            w.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
        },
        move |_, hit, w, cx| {
            for grip in &targets.borrow().grips {
                grip.paint(w, cx, receiving == grip.index);
            }
            if let Some((cursor, tint, position)) = sorting {
                targets
                    .borrow()
                    .paint_group_slot(cursor, tint, false, position, w);
                w.set_cursor_style(gpui::CursorStyle::ClosedHand, &hit);
            } else if targets
                .borrow()
                .grips
                .iter()
                .any(|g| g.target(w.mouse_position()).is_some())
            {
                w.set_cursor_style(gpui::CursorStyle::PointingHand, &hit);
            }
            let hit = hit.id;
            let lookup = move |pos: Point<Pixels>, w: &Window, pressed: bool| {
                if !hit.is_hovered(w) {
                    return None;
                }
                let a = targets.borrow();
                if a.open_menu.is_some() {
                    return None;
                }
                if a.vertical {
                    let (index, bar) = a.header_at(pos)?;
                    let area = Bounds::new(
                        point(bar.right() - tree::BADGE, bar.top()),
                        size(tree::BADGE, bar.size.height),
                    );
                    let plain = !area.contains(&pos);
                    return (pressed || !plain).then_some(Grip {
                        index: Some(index),
                        plain,
                        area: if plain { bar } else { area },
                        bar,
                        tint: Default::default(),
                        stack: true,
                    });
                }
                if let Some(row) = &a.levels {
                    let (index, area) = row.item(pos)?;
                    return Some(Grip {
                        index,
                        area,
                        bar: area,
                        plain: false,
                        tint: Default::default(),
                        stack: false,
                    });
                }
                a.grips
                    .iter()
                    .copied()
                    .find(|g| g.area.contains(&pos) || g.target(pos).is_some())
                    .or_else(|| {
                        if !pressed {
                            return None;
                        }
                        let (index, bar) = a.header_at(pos)?;
                        Some(Grip {
                            index: Some(index),
                            area: bar,
                            bar,
                            plain: true,
                            stack: true,
                            tint: Default::default(),
                        })
                    })
            };
            let owner = view.clone();
            let find = lookup.clone();
            w.on_mouse_event(move |e: &gpui::ScrollWheelEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && let Some(entity) = owner.upgrade()
                    && let Some(peek) = entity.read(cx).group_peek.as_ref()
                    && peek.pane == id
                    && !peek.panel.get().is_some_and(|r| r.contains(&e.position))
                {
                    entity.update(cx, |ws, cx| {
                        ws.group_peek = None;
                        cx.notify();
                    });
                }
            });
            let owner = view.clone();
            w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let Some(entity) = owner.upgrade() else {
                    return;
                };
                let ws = entity.read(cx);
                if ws.tab_drag.is_some() || ws.file_drag.is_some() || ws.tab_finder.is_some() {
                    return;
                }
                if let Some(peek) = &ws.group_peek {
                    if peek.pane != id {
                        return;
                    }
                    if peek.press.is_some() && e.pressed_button == Some(MouseButton::Left) {
                        entity.update(cx, |ws, cx| {
                            if let Some(mut peek) = ws.group_peek.take() {
                                peek.track(e.position, ws, cx);
                                ws.group_peek = Some(peek);
                            }
                        });
                        return;
                    }
                    if peek.press.is_none() && peek.contains(e.position) {
                        return;
                    }
                }
                let next = if e.pressed_button.is_none() {
                    find(e.position, w, false).filter(|g| g.area.contains(&e.position))
                } else {
                    None
                };
                if next.is_some() || ws.group_peek.is_some() {
                    entity.update(cx, |ws, cx| {
                        if ws.group_peek.take().is_some_and(|s| s.delay.is_none()) {
                            cx.notify();
                        }
                        if let Some(grip) = next {
                            show(ws, id, grip, None, cx);
                        }
                    });
                }
            });
            let owner = view.clone();
            w.on_mouse_event(move |e: &MouseDownEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let Some(entity) = owner.upgrade() else {
                    return;
                };
                let ws = entity.read(cx);
                if let Some(peek) = &ws.group_peek
                    && peek.panel.get().is_some_and(|r| r.contains(&e.position))
                {
                    return;
                }
                let grip = if e.button == MouseButton::Left {
                    lookup(e.position, w, true).map(|mut g| {
                        // 仅有快照的组可以排序和恢复, 没有可预览的成员
                        if ws.desktop.view.vertical_tabs
                            && !g.plain
                            && g.index
                                .and_then(|i| ws.tab_groups.get(i))
                                .is_some_and(|group| {
                                    !ws.pane(id).tabs.iter().any(|t| t.group == group.name)
                                })
                        {
                            g.plain = true;
                            g.area = g.bar;
                        }
                        g
                    })
                } else {
                    None
                };
                if grip.is_some() || ws.group_peek.as_ref().is_some_and(|s| s.pane == id) {
                    entity.update(cx, |ws, cx| {
                        if ws.group_peek.take().is_some_and(|s| s.delay.is_none()) {
                            cx.notify();
                        }
                        if let Some(grip) = grip {
                            cx.stop_propagation();
                            show(ws, id, grip, Some((e.position, w.window_handle())), cx);
                        }
                    });
                }
            });
            w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                if phase == DispatchPhase::Capture
                    && e.button == MouseButton::Left
                    && let Some(entity) = view.upgrade()
                    && entity
                        .read(cx)
                        .group_peek
                        .as_ref()
                        .is_some_and(|s| s.pane == id && s.press.is_some())
                {
                    entity.update(cx, |ws, cx| release(ws, e.position, w, cx));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub(crate) fn popup(ws: &Workspace, w: &Window, cx: &Context<Workspace>) -> Option<gpui::Div> {
    let peek = ws.group_peek.as_ref()?;
    if peek.delay.is_some() || peek.grip.plain || peek.sorting().is_some() || !peek.valid(ws) {
        return None;
    }
    let id = peek.pane;
    let pane = ws.pane(id);
    let p = ws.palette;
    let stack = peek.grip.stack;
    let recent = (peek.layout != TabLayout::Line)
        .then(|| pane.line.finder_target(&peek.name, peek.layout))
        .flatten();
    let tint = peek.grip.tint;
    let screen = w.viewport_size();
    let width = px(244.).min((screen.width - px(12.)).max(px(0.)));
    let x = match peek.layout {
        TabLayout::Tree if ws.tabs_on_right(id) => peek.grip.bar.left() - width,
        TabLayout::Tree => peek.grip.bar.right(),
        _ => peek.grip.area.center().x - width * 0.5,
    }
    .clamp(px(4.), (screen.width - width - px(4.)).max(px(4.)));
    let y = match peek.layout {
        TabLayout::Tree => {
            let n = pane
                .tabs
                .iter()
                .filter(|t| t.group == peek.name)
                .take(12)
                .count();
            peek.grip
                .bar
                .top()
                .min(screen.height - px(48. + 26. * n as f32))
                .max(px(4.))
        }
        TabLayout::Levels => peek.grip.bar.bottom() + px(1.),
        TabLayout::Line => peek.grip.bar.top() + theme::TAB_HEIGHT + px(2.),
    };
    let height = (screen.height - y - px(48.)).clamp(px(26.), px(312.));
    let panel = peek.panel.clone();
    let mut list = div()
        .id("line-members")
        .flex()
        .flex_col()
        .w_full()
        .max_h(height)
        .overflow_y_scroll()
        .track_scroll(&peek.scroll);
    let mut count = 0;
    for t in pane.tabs.iter().filter(|t| t.group == peek.name) {
        count += 1;
        let selected = pane.tab().id == t.id;
        let key = t.id;
        let expected = peek.name.clone();
        list = list.child(
            div()
                .id(("line-member", key))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(7.))
                .h(px(26.))
                .flex_none()
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .when(selected, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |s| s.bg(tint.opacity(0.18)))
                .child(icon(tab_symbol(t)).size(px(15.)).text_color(p.folder))
                .child(div().flex_1().min_w_0().truncate().child(ws.tab_title(t)))
                .when(selected || recent == Some(key), |d| {
                    d.child(icon("check").size(px(13.)).text_color(if selected {
                        p.accent
                    } else {
                        tint
                    }))
                })
                .when(!selected && recent != Some(key), |d| {
                    d.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(count.to_string()),
                    )
                })
                .on_click(cx.listener(move |ws, _, w, cx| {
                    ws.group_peek = None;
                    if let Some(i) = ws
                        .pane(id)
                        .tabs
                        .iter()
                        .position(|t| t.id == key && t.group == expected)
                    {
                        ws.switch_group_member(id, i, stack, w, cx);
                    }
                    cx.notify();
                })),
        );
    }
    if count == 0 {
        return None;
    }
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(28.))
        .px(px(6.))
        .gap(px(6.))
        .mb(px(4.))
        .border_b_1()
        .border_color(p.border)
        .child(div().size(px(7.)).rounded_full().bg(tint))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(if peek.name.is_empty() {
                    tr("未分组").to_owned()
                } else {
                    peek.name.clone()
                }),
        )
        .child(groups::member_count(count, tint));
    Some(
        div()
            .absolute()
            .left(x)
            .top(y)
            .w(width)
            .flex()
            .flex_col()
            .bg(p.canvas)
            .shadow_md()
            .text_color(p.text)
            .border_1()
            .border_color(p.border)
            .rounded(px(6.))
            .p(px(4.))
            .occlude()
            .child(
                canvas(move |b, _, _| panel.set(Some(b)), |_, (), _, _| {})
                    .absolute()
                    .size_full()
                    .left_0()
                    .top_0(),
            )
            .child(head)
            .child(list),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_hits_full_height_and_preserves_the_top_line_without_covering_members() {
        let top = px(75.);
        let grip = Grip {
            index: Some(1),
            area: Bounds::new(point(px(200.), top), size(px(27.), theme::TAB_HEIGHT)),
            bar: Bounds::new(point(px(200.), top), size(px(120.), HIT_DEPTH)),
            tint: gpui::Hsla::default(),
            plain: false,
            stack: false,
        };
        let marker = grip.marker();
        assert_eq!(stripe_height(false), px(2.));
        assert_eq!(stripe_height(true), HIT_DEPTH);
        assert!(grip.area.contains(&marker.origin) && grip.area.contains(&marker.bottom_right()));
        assert_eq!(
            grip.target(point(px(201.), top + theme::TAB_HEIGHT - px(1.))),
            Some(1)
        );
        assert_eq!(grip.target(point(px(226.), top + px(5.))), Some(1));
        assert_eq!(grip.target(point(px(228.), top + px(5.))), None);
        assert_eq!(grip.target(point(px(250.), top + px(1.))), Some(1));
        assert_eq!(grip.target(point(px(250.), top - px(1.))), None);
    }
}
