use super::*;

pub(super) const ROW: f32 = 31.;
pub(super) const GROUP: f32 = 24.;
const AUTO_MAX: f32 = 600.;
const DEFAULT_WIDTH: f32 = 536.;

#[derive(Clone, Copy)]
struct Resize {
    start: Point<Pixels>,
    initial: Size<Pixels>,
    horizontal: bool,
    vertical: bool,
}

#[derive(Default)]
pub(super) struct Sizing {
    manual: Option<Size<Pixels>>,
    resize: Option<Resize>,
}

fn bounded(view: Size<Pixels>, desired: Size<Pixels>, chrome: Pixels) -> Size<Pixels> {
    let max_w = (view.width - px(32.)).max(px(250.));
    let max_h = (view.height - px(48.)).max(chrome + px(30.));
    size(
        desired.width.clamp(px(420.).min(max_w), max_w),
        desired.height.clamp((chrome + px(94.)).min(max_h), max_h),
    )
}

fn auto_size(content: Pixels, chrome: Pixels) -> Size<Pixels> {
    size(px(DEFAULT_WIDTH), (content + chrome).min(px(AUTO_MAX)))
}

impl Properties {
    // 外框边线, 标题栏, 上下留白, 文件标题, 页签或分隔线, 三处间距和按钮栏.
    pub(super) fn chrome(&self) -> Pixels {
        px(2. + 40. + 28. + 50. + if self.paths.len() > 1 { 1. } else { 32. } + 3. * 8. + 37.)
    }
    fn preferred_height(&self) -> Pixels {
        let multi = self.paths.len() > 1;
        let lines = |section| {
            self.fields(section)
                .iter()
                .map(|(key, _)| if key.is_empty() { GROUP } else { ROW })
                .sum::<f32>()
        };
        let mut general = lines(Section::General);
        general += self.editor.height();
        if self.drive.as_ref().is_some_and(|d| d.space.is_some()) {
            general += ROW;
        }
        if self.busy {
            general += ROW;
        }
        let mut content = general.max(if multi { 3. * ROW } else { 6. * ROW });
        if !multi {
            content = content.max(lines(Section::Details));
        }
        if !self.error.is_empty() {
            content += ROW;
        }
        if self.checks.is_some() {
            content = content.max(248.);
        }
        px(content + 8.)
    }

    pub(in crate::inspector) fn dialog_size(&self, w: &Window) -> Size<Pixels> {
        let chrome = self.chrome();
        let target = self
            .sizing
            .manual
            .unwrap_or_else(|| auto_size(self.preferred_height(), chrome));
        bounded(w.viewport_size(), target, chrome)
    }

    fn change_size(&mut self, value: Option<Size<Pixels>>, w: &mut Window, cx: &mut Context<Self>) {
        let from = self.dialog_size(w);
        self.sizing.manual = value.map(|s| bounded(w.viewport_size(), s, self.chrome()));
        let to = self.dialog_size(w);
        self.drag.anchor_resize(w.viewport_size(), from, to);
        cx.notify();
        w.refresh();
    }

    fn handle(
        &self,
        id: &'static str,
        horizontal: bool,
        vertical: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .absolute()
            .tooltip(|w, cx| Tooltip::new(tr("拖动调整窗口大小, 双击恢复自动大小")).build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation();
                    if e.click_count == 2 {
                        v.sizing.resize = None;
                        v.change_size(None, w, cx);
                        return;
                    }
                    v.sizing.resize = Some(Resize {
                        start: e.position,
                        initial: v.dialog_size(w),
                        horizontal,
                        vertical,
                    });
                    cx.notify();
                }),
            )
    }

    pub(super) fn resize_edges(&self, root: Div, p: Palette, cx: &mut Context<Self>) -> Div {
        let right = self
            .handle("prop-right", true, false, cx)
            .top_0()
            .right_0()
            .bottom(px(16.))
            .w(px(7.))
            .cursor_col_resize();
        let bottom = self
            .handle("prop-bottom", false, true, cx)
            .left_0()
            .bottom_0()
            .right(px(16.))
            .h(px(8.))
            .cursor_row_resize();
        let mut grip = self
            .handle("prop-corner", true, true, cx)
            .right_0()
            .bottom_0()
            .size(px(17.))
            .cursor(CursorStyle::ResizeUpLeftDownRight);
        for i in 0..3 {
            for j in 0..(3 - i) {
                grip = grip.child(
                    div()
                        .absolute()
                        .right(px(4. + i as f32 * 4.))
                        .bottom(px(4. + j as f32 * 4.))
                        .size(px(2.))
                        .rounded_full()
                        .bg(p.muted),
                );
            }
        }
        let root = root.child(right).child(bottom).child(grip);
        let Some(drag) = self.sizing.resize else {
            return root;
        };
        let owner = cx.weak_entity();
        root.child(
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    // 光标离开窄边缘后仍要收到移动和松开事件.
                    let release = owner.clone();
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() && e.button == MouseButton::Left {
                            let _ = release.update(cx, |v, cx| {
                                v.sizing.resize = None;
                                cx.notify();
                            });
                        }
                    });
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                        if !phase.capture() {
                            return;
                        }
                        let _ = owner.update(cx, |v, cx| {
                            if e.pressed_button != Some(MouseButton::Left) {
                                v.sizing.resize = None;
                                cx.notify();
                                return;
                            }
                            let mut target = drag.initial;
                            if drag.horizontal {
                                target.width += e.position.x - drag.start.x;
                            }
                            if drag.vertical {
                                target.height += e.position.y - drag.start.y;
                            }
                            v.change_size(Some(target), w, cx);
                        });
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{AUTO_MAX, ROW, auto_size, bounded, px, size};

    #[test]
    fn media_fits_until_auto_cap_then_can_be_enlarged() {
        let chrome = px(213.);
        let view = size(px(1240.), px(900.));
        let ten = auto_size(px(10. * ROW + 8.), chrome);
        assert!(ten.height >= chrome + px(310.));
        let many = auto_size(px(20. * ROW), chrome);
        assert_eq!(many.height, px(AUTO_MAX));
        let dragged = bounded(view, size(px(740.), px(800.)), chrome);
        assert_eq!(dragged.height, px(800.));
        let small = bounded(size(px(390.), px(420.)), dragged, chrome);
        assert_eq!(small, size(px(358.), px(372.)));
    }
}
