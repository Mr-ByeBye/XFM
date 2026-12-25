use super::*;

struct State {
    values: u16,
    known: u16,
    patch: Cell<ModePatch>,
    invalid: Cell<bool>,
    input: gpui::Entity<InputState>,
}
impl State {
    fn flags(&self) -> (u16, u16) {
        self.patch.get().flags(self.values, self.known)
    }
    fn text(&self) -> String {
        let (v, k) = self.flags();
        if k == 0o777 {
            format!("{v:04o}")
        } else {
            String::new()
        }
    }
    fn change(&self, patch: ModePatch, w: &mut Window, cx: &mut gpui::App) {
        self.patch.set(patch);
        self.invalid.set(false);
        let text = self.text();
        self.input.update(cx, |s, cx| s.set_value(text, w, cx));
        w.refresh()
    }
}

pub(super) struct Editor {
    state: Rc<State>,
    folder: bool,
    pub(super) count: usize,
    pub(super) unknown: bool,
    _watch: gpui::Subscription,
}

impl Editor {
    pub(super) fn new(
        folder: bool,
        items: &[Object],
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let mut count = 0;
        let mut on = 0o777;
        let mut off = 0o777;
        let mut unknown = false;
        for item in items.iter().filter(|v| v.folder == folder) {
            count += 1;
            if let Some(m) = item.rights.mode {
                on &= m;
                off &= !m;
            } else {
                unknown = true
            }
        }
        let known = if unknown || count == 0 { 0 } else { on | off };
        let values = on & known;
        let value = if known == 0o777 {
            format!("{values:04o}")
        } else {
            String::new()
        };
        let placeholder = tr(if count == 0 {
            "不变"
        } else if unknown {
            "未知"
        } else {
            "混合"
        });
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(placeholder)
                .default_value(value)
        });
        let state = Rc::new(State {
            input: input.clone(),
            values,
            known,
            patch: Cell::default(),
            invalid: Cell::default(),
        });
        let edit = state.clone();
        let watch = cx.subscribe_in(&input, w, move |_, input, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::Change) {
                let text = input.read(cx).value();
                // 程序回填时保留逐位掩码, 不把未改动的位复制到子目录
                if text.as_ref() != edit.text() || edit.invalid.get() {
                    let bits = object::parse_mode(&text);
                    edit.invalid.set(!text.is_empty() && bits.is_none());
                    edit.patch
                        .set(bits.map(ModePatch::exact).unwrap_or_default());
                }
                w.refresh()
            }
        });
        Self {
            folder,
            count,
            unknown,
            state,
            _watch: watch,
        }
    }
    pub(super) fn change(&self) -> ModePatch {
        self.state.patch.get()
    }
    pub(super) fn invalid(&self) -> bool {
        self.state.invalid.get()
    }
    pub(super) fn mixed(&self) -> bool {
        self.count > 1 && self.state.known != 0o777
    }
    pub(super) fn render(&self, p: theme::Palette) -> Div {
        let state = &self.state;
        let (values, known) = state.flags();
        let offset = if self.folder { 32usize } else { 0 };
        let caption = tr(if self.folder { "文件夹" } else { "文件" });
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(77.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(caption),
            )
            .child(div().w(px(78.)).child(Input::new(&state.input).small()))
            .child(
                div()
                    .flex_1()
                    .font(theme::numeric_font())
                    .text_color(p.muted)
                    .child(if known == 0o777 && !state.invalid.get() {
                        object::mode_text(values)
                    } else {
                        String::new()
                    }),
            );
        for value in [0o644u16, 0o755, 0o777] {
            let edit = state.clone();
            row = row.child(
                Button::new(("mode-preset", offset + usize::from(value)))
                    .small()
                    .outline()
                    .label(format!("{value:04o}"))
                    .on_click(move |_, w, cx| edit.change(ModePatch::exact(value), w, cx)),
            );
        }
        let mut group = div()
            .mt_2()
            .pt_2()
            .border_t_1()
            .border_color(p.border)
            .child(row);
        let label = |s| div().w(px(100.)).text_color(p.muted).child(tr(s));
        group = group.child(
            div()
                .flex()
                .mt_1()
                .child(div().w(px(133.)))
                .children(["读取", "写入", "执行权限"].into_iter().map(label)),
        );
        for (r, who) in ["所有者", "用户组", "其他用户"].into_iter().enumerate() {
            let mut row = div()
                .mt_1()
                .flex()
                .items_center()
                .child(div().w(px(140.)).child(tr(who)));
            for col in 0..3 {
                let bit = 1 << (8 - r * 3 - col);
                let checked = values & bit != 0;
                let mixed = known & bit == 0;
                let edit = state.clone();
                let check = Checkbox::new(("remote-mode", offset + r * 3 + col))
                    .checked(checked)
                    .tab_stop(true)
                    .on_click(move |v, w, cx| {
                        let mut patch = edit.patch.get();
                        patch.set_bit(bit, *v);
                        edit.change(patch, w, cx);
                    });
                row = row.child(div().w(px(100.)).child(
                    div().relative().w(px(18.)).child(check).when(mixed, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(4.))
                                .top(px(7.))
                                .w(px(8.))
                                .h(px(2.))
                                .bg(p.accent),
                        )
                    }),
                ));
            }
            group = group.child(row);
        }
        group
    }
}
