use super::{Workspace, shortcuts, views};
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::{
    WindowExt,
    input::{Input, InputEvent, InputState},
};

struct Choice {
    title: &'static str,
    keys: String,
    text: String,
    enabled: bool,
    action: Box<dyn Action>,
}
struct Panel {
    field: Entity<InputState>,
    choices: Vec<Choice>,
    cursor: usize,
    focus: FocusHandle,
    _watch: Subscription,
}

impl Workspace {
    pub(crate) fn command_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_active_dialog(cx) {
            return;
        }
        let specs = shortcuts::catalog();
        let resolved = views::resolve(
            &specs,
            &self.desktop,
            &self.workspaces,
            cx.keyboard_mapper().as_ref(),
        );
        let choices = specs
            .iter()
            .filter(|s| {
                !s.id.contains(".alternate")
                    && !matches!(s.id.as_str(), "CommandPalette" | "CancelFileDrag")
                    && s.enabled(
                        self.desktop.quick_preview,
                        !self.desktop.view.hide_collection,
                    )
            })
            .map(|s| {
                let keys = shortcuts::display(s.value(&resolved.keys));
                Choice {
                    enabled: self.menu_state(s.binding.action()).0,
                    title: s.title,
                    text: format!("{} {} {}", s.title, s.id, keys).to_lowercase(),
                    keys,
                    action: s.binding.action().boxed_clone(),
                }
            })
            .collect();
        let focus = self.pane(self.file_target()).list_focus.clone();
        let field =
            cx.new(|cx| InputState::new(w, cx).placeholder(xfm_core::tr("搜索命令或快捷键")));
        let panel = cx.new(|cx| {
            let watch = cx.subscribe(&field, |this: &mut Panel, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.cursor = 0;
                    cx.notify()
                }
            });
            Panel {
                field: field.clone(),
                choices,
                cursor: 0,
                focus,
                _watch: watch,
            }
        });
        let drag = crate::operations::dialog_drag::DialogDrag::named("palette", true, cx);
        w.open_dialog(cx, move |d, win, _| {
            drag.standard(d, win, xfm_core::tr("命令面板"), 490., 455.)
                .child(panel.clone())
        });
        field.update(cx, |i, cx| i.focus(w, cx));
    }
}
impl Panel {
    fn run(&self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.choices[index].enabled {
            return;
        }
        let action = self.choices[index].action.boxed_clone();
        let focus = self.focus.clone();
        w.close_dialog(cx);
        w.defer(cx, move |w, cx| {
            focus.focus(w);
            w.dispatch_action(action, cx)
        });
    }
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let q = self.field.read(cx).value().to_lowercase();
        let ids: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, c)| q.split_whitespace().all(|t| c.text.contains(t)))
            .map(|(i, _)| i)
            .collect();
        let n = ids.len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        let start = self.cursor / 9 * 9;
        let selected = ids.get(self.cursor).copied();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(&self.field))
            .capture_action(
                cx.listener(move |this, _: &gpui_component::input::MoveUp, _, cx| {
                    cx.stop_propagation();
                    if n > 0 {
                        this.cursor = (this.cursor + n - 1) % n;
                        cx.notify()
                    }
                }),
            )
            .capture_action(
                cx.listener(move |this, _: &gpui_component::input::MoveDown, _, cx| {
                    cx.stop_propagation();
                    if n > 0 {
                        this.cursor = (this.cursor + 1) % n;
                        cx.notify()
                    }
                }),
            )
            .capture_action(
                cx.listener(move |this, _: &gpui_component::input::Enter, w, cx| {
                    cx.stop_propagation();
                    if let Some(index) = selected {
                        this.run(index, w, cx)
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                if e.delta.pixel_delta(px(24.)).y < px(0.) {
                    this.cursor = (this.cursor + 9).min(n.saturating_sub(1))
                } else {
                    this.cursor = this.cursor.saturating_sub(9)
                }
                cx.notify()
            }))
            .children(ids.into_iter().skip(start).take(9).map(|i| {
                let c = &self.choices[i];
                div()
                    .id(i)
                    .flex()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(c.enabled, |d| d.cursor_pointer())
                    .when(!c.enabled, |d| d.opacity(0.48))
                    .when(Some(i) == selected, |d| d.bg(p.selected))
                    .hover(move |d| d.bg(p.hover))
                    .child(c.title)
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_size(px(12.))
                            .child(if c.enabled {
                                c.keys.clone()
                            } else {
                                xfm_core::tr("当前不可用").into()
                            }),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| this.run(i, w, cx)))
            }))
            .child(
                div()
                    .border_t_1()
                    .border_color(p.border)
                    .pt_1()
                    .text_right()
                    .text_color(p.muted)
                    .text_size(px(12.))
                    .child(format!(
                        "{} / {}",
                        selected.map_or(0, |_| self.cursor + 1),
                        n
                    )),
            )
    }
}
