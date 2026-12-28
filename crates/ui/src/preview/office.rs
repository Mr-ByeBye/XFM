//! 结构化文档和工作表共用入口, 搜索和定位由各自阅读器处理
use super::*;
use gpui::{Div, MouseButton};
use gpui_component::tooltip::Tooltip;
use xfm_core::tr;

#[derive(Copy, Clone)]
enum Action {
    Layout,
    Zoom(f32),
    Find,
    Jump,
    Open,
}

impl Preview {
    pub(super) fn office_bar(
        &self,
        p: theme::Palette,
        scale: f32,
        sheet: bool,
        cx: &Context<Self>,
    ) -> Div {
        let button = |id: &'static str, label: String, tip: &'static str, op: Action| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .min_w(px(22.))
                .px(px(4.))
                .h(px(22.))
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .hover(move |d| d.bg(p.hover).text_color(p.accent))
                .child(label)
                .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                .on_mouse_down(MouseButton::Left, |_, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation()
                })
                .on_click(cx.listener(move |v, _, w, cx| match op {
                    Action::Layout => {
                        if let Some(r) = &mut v.reader {
                            r.toggle_slide_layout();
                        }
                        v.focus.focus(w);
                        cx.notify();
                    }
                    Action::Zoom(delta) => {
                        v.focus.focus(w);
                        if sheet {
                            if let Some(table) = &mut v.table {
                                table.office_zoom(delta)
                            }
                        } else if let Some(r) = &mut v.reader {
                            r.office_zoom(delta)
                        }
                        cx.notify()
                    }
                    Action::Find | Action::Jump => {
                        let jump = matches!(op, Action::Jump);
                        if sheet {
                            v.table_prompt(jump, w, cx)
                        } else {
                            v.text_prompt(jump, w, cx)
                        }
                    }
                    Action::Open => v.open_office(w, cx),
                }))
        };
        div()
            .flex()
            .w_full()
            .flex_none()
            .items_center()
            .overflow_hidden()
            .gap(px(2.))
            .px(px(4.))
            .h(px(29.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .text_size(px(12.))
            .child(button(
                "office-minus",
                "-".into(),
                "缩小",
                Action::Zoom(-0.1),
            ))
            .child(button(
                "office-scale",
                format!("{:.0}%", 100. * scale),
                "重置缩放 (Ctrl+0)",
                Action::Zoom(0.),
            ))
            .child(button("office-plus", "+".into(), "放大", Action::Zoom(0.1)))
            .when_some(
                self.reader.as_ref().filter(|r| r.has_layouts()),
                |bar, r| {
                    bar.child(button(
                        "office-layout",
                        tr(if r.reading_slides || r.selected() {
                            "幻灯片"
                        } else {
                            "阅读"
                        })
                        .into(),
                        "切换幻灯片布局和文本阅读",
                        Action::Layout,
                    ))
                },
            )
            .child(div().w(px(1.)).h(px(14.)).bg(p.border).mx(px(2.)))
            .child(button(
                "office-find",
                tr("查找").into(),
                "查找 (Ctrl+F)",
                Action::Find,
            ))
            .child(button(
                "office-jump",
                tr("跳转").into(),
                "跳转 (Ctrl+G)",
                Action::Jump,
            ))
            .children(self.reader.as_ref().and_then(|r| r.outline(cx)))
            .child(div().flex_1().min_w_0())
            .when(!self.device_file() && self.entry.path.is_absolute(), |d| {
                d.child(button(
                    "office-open",
                    tr("打开").into(),
                    "使用默认程序打开",
                    Action::Open,
                ))
            })
    }
    fn open_office(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let path = self.entry.path.clone();
        if self.device_file() || !path.is_absolute() {
            return;
        }
        let owner = self.owner.clone();
        // 固定窗格已处在主窗口更新中, 避免嵌套更新同一窗口
        if self.pane.is_some() {
            let _ = owner.update(cx, |ws, cx| ws.open_entry(ws.active, path, w, cx));
        } else {
            let _ = self.parent.update(cx, |_, parent, cx| {
                let _ = owner.update(cx, |ws, cx| ws.open_entry(ws.active, path, parent, cx));
            });
        }
    }
}
