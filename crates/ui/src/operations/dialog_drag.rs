use gpui::{
    Div, MouseButton, MouseMoveEvent, Pixels, Point, Size, Stateful, Window, canvas, point,
    prelude::*, px,
};
use gpui_component::dialog::Dialog;
use std::{cell::Cell, rc::Rc};

type Saved = std::collections::BTreeMap<String, [i32; 2]>;
pub(crate) type Offsets = Rc<std::cell::RefCell<Saved>>;
struct Memory {
    offsets: Offsets,
    owner: gpui::WeakEntity<crate::window::Workspace>,
    parent: gpui::AnyWindowHandle,
}
impl gpui::Global for Memory {}
pub(crate) fn install(
    saved: Saved,
    w: &Window,
    cx: &mut gpui::Context<crate::window::Workspace>,
) -> Offsets {
    let offsets = Rc::new(std::cell::RefCell::new(saved));
    let memory = Memory {
        offsets: offsets.clone(),
        owner: cx.weak_entity(),
        parent: w.window_handle(),
    };
    cx.set_global(memory);
    offsets
}

#[derive(Default)]
pub(crate) struct DialogDrag {
    key: &'static str,
    centered: bool,
    right: Cell<bool>,
    dark: bool,
    offset: Cell<Point<Pixels>>,
    grab: Cell<Option<Point<Pixels>>>,
}

impl DialogDrag {
    pub(crate) fn named(key: &'static str, centered: bool, cx: &gpui::App) -> Rc<Self> {
        let [x, y] = cx
            .global::<Memory>()
            .offsets
            .borrow()
            .get(key)
            .copied()
            .unwrap_or_default();
        Rc::new(Self {
            key,
            centered,
            dark: gpui_component::Theme::global(cx).is_dark(),
            offset: Cell::new(point(px(x as f32), px(y as f32))),
            ..Default::default()
        })
    }

    pub(crate) fn layout(
        key: &'static str,
        side_key: &'static str,
        mode: xfm_core::TabLayout,
        cx: &gpui::App,
    ) -> Rc<Self> {
        if mode != xfm_core::TabLayout::Levels {
            return Self::named(key, true, cx);
        }
        let drag = Self::named(side_key, false, cx);
        drag.right.set(
            !cx.global::<Memory>()
                .offsets
                .borrow()
                .contains_key(side_key),
        );
        drag
    }

    #[cfg(test)]
    pub(crate) fn centered() -> Rc<Self> {
        Rc::new(Self {
            centered: true,
            ..Self::default()
        })
    }

    fn base_y(&self, height: Pixels, dialog_height: Pixels) -> Pixels {
        if self.centered {
            (height - dialog_height) / 2. - px(30.)
        } else {
            height / 10.
        }
    }

    // gpui-component 以窗口中心和 10% 高度为基准, 入场动画还会向下移动 30px
    fn clamped(&self, size: Size<Pixels>, width: Pixels, height: Pixels) -> Point<Pixels> {
        let limit = ((size.width - width) / 2. - px(16.)).max(px(0.));
        let top = self.base_y(size.height, height);
        let pos = self.offset.get();
        point(
            if self.right.get() {
                limit
            } else {
                pos.x.clamp(-limit, limit)
            },
            (top + pos.y).clamp(px(6.), (size.height - height - px(38.)).max(px(6.))),
        )
    }

    /// 普通浮窗与文件操作对话框使用相同的定位, 拖动和位置记忆.
    pub(crate) fn standard(
        self: &Rc<Self>,
        dialog: Dialog,
        window: &Window,
        title: &'static str,
        width: f32,
        height: f32,
    ) -> Dialog {
        let width = px(width);
        let header = gpui::div().id("dialog-heading").child(title);
        self.place(dialog, window, header, width, px(height))
    }

    pub(crate) fn place(
        self: &Rc<Self>,
        mut dialog: Dialog,
        window: &Window,
        header: Stateful<Div>,
        width: Pixels,
        height: Pixels,
    ) -> Dialog {
        let width = width.min((window.viewport_size().width - px(24.)).max(px(250.)));
        let size = window.viewport_size();
        let pos = self.clamped(size, width, height);
        let drag = self.clone();
        let tracking = self.clone();
        let p = crate::theme::Palette::new(self.dark);
        // 标题栏覆盖整个上边缘. 已自定义通栏布局的对话框由调用方提供内容留白.
        let inset = dialog.style().padding.left.is_none();
        let header = header
            .w(width - px(2.))
            .h(px(40.))
            .pl(px(18.))
            .pr(px(42.))
            .overflow_hidden()
            .whitespace_nowrap()
            .when(inset, |h| h.mx(-px(18.)).mt(-px(12.)))
            .rounded_tl(px(6.))
            .rounded_tr(px(6.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .flex()
            .items_center()
            .text_size(px(15.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .cursor_move()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                drag.right.set(false);
                drag.offset
                    .set(point(pos.x, pos.y - drag.base_y(size.height, height)));
                drag.grab.set(Some(
                    event.position - point(pos.x, pos.y - drag.base_y(size.height, height)),
                ));
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        // 在窗口层接收移出标题栏后的移动和松开事件, 避免鼠标快移时丢失拖动
                        let release = tracking.clone();
                        window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase.capture()
                                && e.button == MouseButton::Left
                                && release.grab.take().is_some()
                            {
                                let memory = cx.global::<Memory>();
                                let pos = release.clamped(size, width, height);
                                let delta = [
                                    f32::from(pos.x).round() as i32,
                                    f32::from(pos.y - release.base_y(size.height, height)).round()
                                        as i32,
                                ];
                                memory
                                    .offsets
                                    .borrow_mut()
                                    .insert(release.key.into(), delta);
                                let parent = memory.parent;
                                let owner = memory.owner.clone();
                                cx.defer(move |cx| {
                                    let _ = parent.update(cx, |_, main, cx| {
                                        if let Some(view) = owner.upgrade() {
                                            view.read(cx).remember(main);
                                        }
                                    });
                                });
                            }
                        });
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
                            if phase.capture()
                                && let Some(grab) = tracking.grab.get()
                            {
                                if e.pressed_button == Some(MouseButton::Left) {
                                    tracking.offset.set(e.position - grab);
                                    window.refresh();
                                } else {
                                    tracking.grab.set(None);
                                }
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            );
        dialog
            .w(width)
            .when(inset, |d| d.px(px(18.)).pt(px(12.)).pb(px(16.)))
            .max_h((size.height - pos.y - px(54.)).max(px(128.)))
            .text_size(crate::theme::BODY_TEXT)
            .rounded(px(7.))
            .ml(pos.x)
            .margin_top(pos.y)
            .title(header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn centered_dialog_tracks_drag_and_clamps_to_window() {
        let drag = DialogDrag::centered();
        let viewport = gpui::size(px(1240.), px(760.));
        let pos = || drag.clamped(viewport, px(450.), px(122.));
        assert_eq!(pos().y + px(30.), px(319.));
        drag.offset.set(point(px(110.), px(90.)));
        assert_eq!(pos(), point(px(110.), px(379.)));
        drag.offset.set(point(px(-600.), px(900.)));
        assert_eq!(pos(), point(px(-379.), px(600.)));
    }

    #[test]
    fn growing_the_form_keeps_the_footer_visible_and_restores_the_drag_offset() {
        let drag = DialogDrag::default();
        let viewport = gpui::size(px(1240.), px(760.));
        drag.offset.set(point(px(700.), px(375.)));
        let pos = |h| drag.clamped(viewport, px(554.), px(h));
        assert_eq!(pos(220.), point(px(327.), px(451.)));
        assert_eq!(pos(420.).y, px(302.));
        assert_eq!(pos(220.).y, px(451.));
        drag.offset.set(point(px(-900.), px(-900.)));
        assert_eq!(pos(220.), point(px(-327.), px(6.)));
    }
}
