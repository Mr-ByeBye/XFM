//! 表格的两个容器使用相同的画布,命中算法和滚动状态.
mod layout;
mod paint;
#[cfg(test)]
mod tests;

use super::super::{Preview, picture::Wheel};
use crate::theme;
use gpui::{
    Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollWheelEvent, div, point, prelude::*, px, size,
};
use layout::{Frame, Layout, Viewport};
use std::{cell::Cell, rc::Rc, sync::Arc};
use xfm_preview::table::{Pos, Sheet};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct View {
    pub anchor: Pos,
    pub cursor: Pos,
    // 从行号或列标选择时, 不扩大到相邻的合并单元格
    pub headers: bool,
    pub zoom: f32,
    pub x: f64,
    pub y: f64,
    // 手动滚动后即使光标已离开视口,切表和停靠也优先恢复阅读位置.
    pub scrolled: bool,
}
impl Default for View {
    fn default() -> Self {
        Self {
            anchor: (1, 1),
            cursor: (1, 1),
            headers: false,
            zoom: 1.,
            x: 0.,
            y: 0.,
            scrolled: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Drag {
    Cells,
    Rows,
    Columns,
    Horizontal(f32),
    Vertical(f32),
}

pub(super) struct Grid {
    pub state: View,
    pub sheet: Arc<Sheet>,
    layout: Rc<Layout>,
    area: Rc<Cell<Bounds<Pixels>>>,
    drag: Rc<Cell<Option<Drag>>>,
    wheel: Wheel,
}

fn active(preview: &mut Preview) -> Option<&mut Grid> {
    preview.table.as_mut()?.grid.as_mut()
}

fn grab(v: Viewport, at: f32) -> Option<f32> {
    let (start, size) = v.thumb()?;
    Some(if (start..start + size).contains(&at) {
        at - start
    } else {
        size / 2.
    })
}

impl Grid {
    pub fn new(sheet: Arc<Sheet>, mut state: View) -> Self {
        let layout = Rc::new(Layout::new(&sheet));
        let initial = (layout.y.at(0.).unwrap_or(1), layout.x.at(0.).unwrap_or(1));
        for pos in [&mut state.anchor, &mut state.cursor] {
            if !sheet.visible(*pos) {
                *pos = initial;
            } else if !state.headers {
                *pos = sheet.anchor(*pos);
            }
        }
        state.zoom = state.zoom.clamp(0.5, 3.);
        Self {
            layout,
            state,
            sheet,
            area: Default::default(),
            drag: Default::default(),
            wheel: Wheel::default(),
        }
    }
    fn frame(&self) -> Frame {
        Frame::new(self.area.get(), &self.layout, &self.state)
    }

    fn cursor_bounds(&self) -> (Pos, Pos) {
        let pos = self.state.cursor;
        self.sheet.merged(pos).unwrap_or((pos, pos))
    }

    // 停靠,切表和调节窗口大小时,只有原本可见的光标才跟随窗口.
    fn remember_scroll(&mut self) {
        let f = self.frame();
        let (a, b) = self.cursor_bounds();
        self.state.scrolled = !f.rect(&self.layout, a, b).intersects(&f.body);
    }

    pub fn ensure_visible(&mut self) {
        let f = self.frame();
        self.state.scrolled = false;
        if !f.body.is_empty() {
            let (a, b) = self.cursor_bounds();
            self.state.x =
                f.x.reveal(self.layout.x.start(a.1), self.layout.x.start(b.1 + 1));
            self.state.y =
                f.y.reveal(self.layout.y.start(a.0), self.layout.y.start(b.0 + 1));
        }
    }
    fn resized(&mut self) {
        if !self.state.scrolled {
            self.ensure_visible();
        } else {
            let f = self.frame();
            self.state.x = f.x.offset;
            self.state.y = f.y.offset;
            self.remember_scroll();
        }
    }
    pub fn zoom(&mut self, scale: f32) {
        self.zoom_at(scale, self.frame().body.center());
    }
    fn zoom_at(&mut self, scale: f32, at: Point<Pixels>) {
        let old = self.frame();
        self.state.zoom = (scale.clamp(0.5, 3.) * 100.).round() / 100.;
        let new = self.frame();
        let anchor = |a: Viewport, b: Viewport, at: f32| {
            let delta = a.logical(at) - b.logical(at);
            b.pan((delta * b.scale) as f32)
        };
        self.state.x = anchor(old.x, new.x, at.x.into());
        self.state.y = anchor(old.y, new.y, at.y.into());
        self.remember_scroll();
    }
    fn scroll(&mut self, event: &ScrollWheelEvent) {
        if event.modifiers.control {
            let turns = self.wheel.turns(event.delta);
            if turns != 0 {
                let scale = ((self.state.zoom * 10.).round() - turns as f32) / 10.;
                self.zoom_at(scale, event.position);
            }
            return;
        }
        self.wheel = Wheel::default();
        let f = self.frame();
        let d = event.delta.pixel_delta(theme::ROW);
        if event.modifiers.shift {
            self.state.x =
                f.x.pan(-f32::from(if d.x.abs() > d.y.abs() { d.x } else { d.y }));
        } else {
            self.state.x = f.x.pan(-f32::from(d.x));
            self.state.y = f.y.pan(-f32::from(d.y));
        }
        self.remember_scroll();
    }
    pub fn visible_bounds(&self) -> Option<(Pos, Pos)> {
        Some((
            (self.layout.y.at(0.)?, self.layout.x.at(0.)?),
            (
                self.layout.y.at(f64::INFINITY)?,
                self.layout.x.at(f64::INFINITY)?,
            ),
        ))
    }
    fn down(&mut self, at: Point<Pixels>, shift: bool) {
        self.drag.set(None);
        let f = self.frame();
        if f.body.is_empty() {
            return;
        }
        if at.x >= f.body.right() {
            if at.y >= f.body.top()
                && at.y < f.body.bottom()
                && let Some(grab) = grab(f.y, at.y.into())
            {
                self.drag.set(Some(Drag::Vertical(grab)));
                self.state.y = f.y.seek(f32::from(at.y) - grab);
                self.remember_scroll();
            }
            return;
        }
        if at.y >= f.body.bottom() {
            if at.x >= f.body.left()
                && let Some(grab) = grab(f.x, at.x.into())
            {
                self.drag.set(Some(Drag::Horizontal(grab)));
                self.state.x = f.x.seek(f32::from(at.x) - grab);
                self.remember_scroll();
            }
            return;
        }
        let Some(pos) = f.cell(&self.layout, at) else {
            return;
        };
        if f.x.logical(at.x.into()) >= self.layout.x.end
            || f.y.logical(at.y.into()) >= self.layout.y.end
        {
            return;
        }
        let first_row = if shift { self.state.anchor.0 } else { pos.0 };
        let first_col = if shift { self.state.anchor.1 } else { pos.1 };
        let Some(((top, left), (bottom, right))) = self.visible_bounds() else {
            return;
        };
        self.state.scrolled = true;
        self.state.headers = at.x < f.body.left() || at.y < f.body.top();
        match (at.x < f.body.left(), at.y < f.body.top()) {
            (true, true) => {
                self.state.anchor = (top, left);
                self.state.cursor = (bottom, right);
            }
            (true, false) => {
                self.state.anchor = (first_row, left);
                self.state.cursor = (pos.0, right);
                self.drag.set(Some(Drag::Rows));
            }
            (false, true) => {
                self.state.anchor = (top, first_col);
                self.state.cursor = (bottom, pos.1);
                self.drag.set(Some(Drag::Columns));
            }
            _ => {
                self.state.scrolled = false;
                self.state.cursor = self.sheet.anchor(pos);
                if !shift {
                    self.state.anchor = self.state.cursor;
                }
                self.drag.set(Some(Drag::Cells));
            }
        }
    }
    fn motion(&mut self, drag: Drag, at: Point<Pixels>) {
        let f = self.frame();
        match drag {
            Drag::Vertical(grab) => self.state.y = f.y.seek(f32::from(at.y) - grab),
            Drag::Horizontal(grab) => self.state.x = f.x.seek(f32::from(at.x) - grab),
            _ => {
                let pan = |v: Viewport, coord: f32| {
                    let distance = coord - coord.clamp(v.origin, v.origin + v.span);
                    v.pan(distance.clamp(-32., 32.))
                };
                if !matches!(drag, Drag::Rows) {
                    self.state.x = pan(f.x, at.x.into());
                }
                if !matches!(drag, Drag::Columns) {
                    self.state.y = pan(f.y, at.y.into());
                }
                if let Some(pos) = self.frame().cell(&self.layout, at) {
                    match drag {
                        Drag::Rows => self.state.cursor.0 = pos.0,
                        Drag::Columns => self.state.cursor.1 = pos.1,
                        _ => self.state.cursor = self.sheet.anchor(pos),
                    }
                }
            }
        }
        if matches!(drag, Drag::Vertical(_) | Drag::Horizontal(_)) {
            self.remember_scroll();
        }
    }
    pub fn render(
        &mut self,
        p: theme::Palette,
        cx: &mut Context<Preview>,
    ) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        let (state, sheet, layout) = (self.state.clone(), self.sheet.clone(), self.layout.clone());
        let area = self.area.clone();
        let drag = self.drag.clone();
        let canvas = gpui::canvas(
            |_, _, _| (),
            move |bounds, (), win, cx| {
                if area.replace(bounds).size != bounds.size {
                    let owner = owner.clone();
                    win.on_next_frame(move |_, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if let Some(grid) = active(this).filter(|g| Rc::ptr_eq(&g.area, &area))
                            {
                                grid.resized();
                                cx.notify();
                            }
                        });
                    });
                }
                // 窗口层跟踪拖动.拖出画布后松开也能清除状态,不接管其它手势.
                let reset = drag.clone();
                win.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                    if phase.capture() {
                        reset.set(None);
                    }
                });
                let release = drag.clone();
                win.on_mouse_event(move |e: &MouseUpEvent, phase, _, _| {
                    if phase.capture() && e.button == MouseButton::Left {
                        release.set(None);
                    }
                });
                win.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture()
                        && let Some(kind) = drag.get()
                    {
                        if e.pressed_button != Some(MouseButton::Left) {
                            drag.set(None);
                            return;
                        }
                        let _ = owner.update(cx, |this, cx| {
                            if let Some(grid) = active(this).filter(|g| Rc::ptr_eq(&g.drag, &drag))
                            {
                                grid.motion(kind, e.position);
                                cx.notify();
                                cx.stop_propagation();
                            }
                        });
                    }
                });
                let frame = Frame::new(bounds, &layout, &state);
                paint::draw(frame, &layout, &sheet, &state, p, win, cx);
            },
        )
        .size_full();
        let grid = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(p.canvas)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, win, cx| {
                    win.prevent_default();
                    this.focus.focus(win);
                    if let Some(grid) = active(this) {
                        grid.down(e.position, e.modifiers.shift);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, win, cx| {
                    if let Some(g) = active(this)
                        && let Some(pos) = g.frame().cell(&g.layout, e.position)
                    {
                        let (a, b) = xfm_preview::table::ordered(g.state.anchor, g.state.cursor);
                        if !(a.0..=b.0).contains(&pos.0) || !(a.1..=b.1).contains(&pos.1) {
                            g.down(e.position, false);
                            g.drag.set(None);
                        }
                        this.focus.focus(win);
                        cx.notify()
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                if let Some(grid) = active(this) {
                    grid.scroll(e);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .child(canvas);

        Preview::content_menu(grid, true, cx)
    }
}
