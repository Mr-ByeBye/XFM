use super::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Wheel {
    pixels: f32,
    last: Option<Instant>,
}

impl Wheel {
    pub(super) fn turns(&mut self, delta: gpui::ScrollDelta) -> isize {
        let now = Instant::now();
        let y = f32::from(delta.pixel_delta(theme::ROW).y);
        if self
            .last
            .is_none_or(|last| now.duration_since(last) > Duration::from_millis(260))
            || self.pixels * y < 0.
        {
            self.pixels = 0.;
        }
        self.last = Some(now);
        // Windows 一个滚轮刻度的行数由系统配置. 精确滚动则合并触控板的小位移.
        if !delta.precise() && y.abs() >= f32::from(theme::ROW) {
            self.pixels = 0.;
            return -y.signum() as isize;
        }
        self.pixels += y;
        if self.pixels.abs() >= 48. {
            self.pixels = 0.;
            return -y.signum() as isize;
        }
        0
    }
}

pub(super) struct Leaving {
    image: Arc<RenderImage>,
    area: Bounds<Pixels>,
    _expire: Task<()>,
}

pub(super) const ICON_STRIP: f32 = 28.;

impl Preview {
    pub(super) fn flash(&mut self, label: &'static str, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(Duration::from_millis(1300));
        self.notice = Some((
            label,
            cx.spawn(async move |weak, cx| {
                wait.await;
                let _ = weak.update(cx, |this, cx| {
                    this.notice = None;
                    cx.notify();
                });
            }),
        ));
        cx.notify();
    }

    pub(super) fn forget_picture(&mut self, win: &mut Window) {
        if let Some(old) = self.leaving.take() {
            let _ = win.drop_image(old.image);
        }
    }

    pub(super) fn take_picture(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Leaving> {
        if self.pdf.is_some() || !xfm_preview::is_image(self.displayed_entry()) {
            return None;
        }
        let Some((w, h)) = self.source else {
            return self.leaving.take();
        };
        let k = self.scale(win);
        let view = self.picture_bounds(win).size;
        let image = self.image.take()?;
        let dims = size(px(w as f32 * k), px(h as f32 * k));
        let area = Bounds::new(
            point(
                (view.width - dims.width) / 2.,
                (view.height - dims.height) / 2.,
            ) + self.offset,
            dims,
        );
        let wait = cx.background_executor().timer(Duration::from_millis(230));
        let expire = cx.spawn_in(win, async move |weak, cx| {
            wait.await;
            let _ = weak.update_in(cx, |this, win, cx| {
                this.forget_picture(win);
                cx.notify();
            });
        });
        Some(Leaving {
            image,
            area,
            _expire: expire,
        })
    }

    fn zoom_at(
        &mut self,
        scale: Option<f32>,
        pos: Point<Pixels>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.scale(win);
        let pivot = pos - self.picture_bounds(win).center();
        let distance = pivot - self.offset;
        self.zoom_to(scale, win, cx);
        if scale.is_some() {
            self.offset = pivot - distance * (self.scale(win) / before);
        }
    }

    pub(super) fn picture_wheel(
        &mut self,
        e: &ScrollWheelEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dy = f32::from(e.delta.pixel_delta(theme::ROW).y);
        if dy == 0. || self.dock_confirm {
            return;
        }
        if e.modifiers.control == self.prefs.wheel_zoom && self.can_browse_photo(cx) {
            let delta = self.wheel.turns(e.delta);
            if delta != 0 {
                self.browse(delta, true, win, cx);
            }
        } else if self.source.is_some() {
            self.wheel = Wheel::default();
            self.zoom_at(
                Some(self.scale(win) * (dy / 440.).clamp(-0.22, 0.22).exp()),
                e.position,
                win,
                cx,
            );
        }
        cx.stop_propagation();
    }

    pub(super) fn picture_stage(
        &mut self,
        mut stage: gpui::Div,
        p: theme::Palette,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        stage = stage.on_scroll_wheel(cx.listener(Self::picture_wheel));
        let (Some(image), Some((w, h))) =
            (self.image.as_ref().or(self.draft.as_ref()), self.source)
        else {
            if let Some(old) = &self.leaving {
                let b = old.area;
                stage = stage.child(
                    img(old.image.clone())
                        .absolute()
                        .left(b.left())
                        .top(b.top())
                        .w(b.size.width)
                        .h(b.size.height)
                        .opacity(0.76),
                );
            }
            return stage;
        };

        if self.pdf.is_none() && xfm_preview::is_image(self.displayed_entry()) {
            stage = stage.child(Self::photo_menu(None, cx));
        }
        let k = self.scale(win);
        let view = self.picture_bounds(win).size;
        let (width, height) = (px(w as f32 * k), px(h as f32 * k));
        let dx = (view.width - width) / 2.;
        let dy = (view.height - height) / 2.;
        let limit = |v: Pixels, gap: Pixels| v.clamp(gap.min(px(0.)), (-gap).max(px(0.)));
        self.offset = point(limit(self.offset.x, dx), limit(self.offset.y, dy));
        let at = point(dx, dy) + self.offset;
        if self.prefs.checkerboard
            && self.pdf.is_none()
            && self
                .displayed_entry()
                .extension
                .as_deref()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| {
                    !matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "jpg" | "jpeg" | "jpe" | "bmp"
                    )
                })
        {
            stage = stage.child(
                checkerboard(p)
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .w(width)
                    .h(height),
            );
        }
        stage
            .cursor_move()
            .child(
                img(image.clone())
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .w(width)
                    .h(height),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, win, _| {
                    if this.pane.is_some() {
                        this.focus.focus(win);
                    }
                    this.grab = Some((e.position, e.position - this.offset));
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((_, start)) = this.grab
                    && e.pressed_button == Some(MouseButton::Left)
                {
                    this.offset = e.position - start;
                    this.compare_gesture.set(this.comparing);
                    cx.notify();
                } else {
                    this.grab = None;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseUpEvent, win, cx| {
                    if let Some((start, _)) = this.grab.take()
                        && this.pdf.is_none()
                        && (e.position.x - start.x).abs() < px(4.)
                        && (e.position.y - start.y).abs() < px(4.)
                    {
                        let factor = 1. / win.scale_factor();
                        let scale = if this.zoom.is_some_and(|z| (z - factor).abs() < 0.001) {
                            None
                        } else {
                            Some(factor)
                        };
                        this.zoom_at(scale, e.position, win, cx);
                    }
                }),
            )
    }

    pub(super) fn icon_strip(
        &self,
        p: theme::Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let current = self.source.map(|(w, h)| w.max(h)).unwrap_or(0);
        div()
            .id("icon-sizes")
            .flex()
            .flex_none()
            .h(px(ICON_STRIP))
            .w_full()
            .overflow_x_scroll()
            .gap(px(3.))
            .px(theme::GAP)
            .items_center()
            .text_size(px(12.))
            .bg(p.chrome)
            .children(self.icon_sizes.iter().copied().map(|edge| {
                let chip = div()
                    .id(("ico-size", edge as usize))
                    .flex_none()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(theme::RADIUS)
                    .cursor_pointer()
                    .when(current == edge, |d| d.bg(p.selected).text_color(p.accent))
                    .hover(move |d| d.bg(p.hover))
                    .child(edge.to_string())
                    .on_click(cx.listener(move |this, _, win, cx| {
                        if this.icon_size != edge {
                            if !this.album_single() {
                                this.network.manual |= this.network.remote;
                            }
                            this.icon_size = edge;
                            this.resume = Default::default();
                            this.load(false, win, cx);
                        }
                    }));

                let chip = Self::draggable(chip, super::export::Part::Icon(edge), cx);
                Self::icon_menu(chip, edge, cx)
            }))
    }
}

// 仅绘制图片可见部分, 放大后不按原图面积创建元素.
fn checkerboard(p: theme::Palette) -> impl IntoElement + Styled {
    gpui::canvas(
        |_, _, _| (),
        move |area, _, w, _| {
            let clip = area.intersect(&w.content_mask().bounds);
            if clip.size.width <= px(0.) || clip.size.height <= px(0.) {
                return;
            }
            let tile = (f32::from(clip.size.width.max(clip.size.height)) / 112.)
                .ceil()
                .max(9.);
            let mut y = 0;
            while px(y as f32 * tile) < clip.size.height {
                let mut x = y % 2;
                while px(x as f32 * tile) < clip.size.width {
                    let at = clip.origin + point(px(x as f32 * tile), px(y as f32 * tile));
                    let rect = Bounds::new(at, size(px(tile), px(tile))).intersect(&clip);
                    w.paint_quad(gpui::fill(rect, p.line));
                    x += 2;
                }
                y += 1;
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precise_scroll_accumulates_and_reversal_drops_old_delta() {
        let mut wheel = Wheel::default();
        let motion = |dy| gpui::ScrollDelta::Pixels(point(px(0.), px(dy)));
        assert_eq!(wheel.turns(motion(-30.)), 0);
        assert_eq!(wheel.turns(motion(28.)), 0);
        assert_eq!(wheel.turns(motion(26.)), -1);
        assert_eq!(wheel.turns(gpui::ScrollDelta::Lines(point(0., -3.))), 1);
    }
}
