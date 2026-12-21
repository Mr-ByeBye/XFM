use super::*;
use gpui_component::tooltip::Tooltip;
use xfm_core::tr;

#[derive(Clone, Copy)]
enum Action {
    Previous,
    Next,
    Page,
    Mode,
    Width,
    Fit,
    Original,
    Rotate,
    Smaller,
    Larger,
}

impl Pdf {
    pub(in crate::preview) fn cancel_input(&mut self) {
        self.input = None;
        self.invalid = false;
    }

    fn activate(&mut self, action: Action) {
        let entering_page = self.input.is_none();
        self.cancel_input();
        match action {
            Action::Previous => self.turn(false),
            Action::Next => self.turn(true),
            Action::Page => self.input = entering_page.then(String::new),
            Action::Mode => self.position.single = !self.position.single,
            Action::Rotate => {
                self.position.turns = (self.position.turns + 1) % 4;
                self.position.pan = 0.;
            }
            Action::Width | Action::Fit | Action::Original => {
                self.position.zoom = match action {
                    Action::Width => Zoom::Width,
                    Action::Fit => {
                        self.position.fraction = 0.;
                        Zoom::Fit
                    }
                    _ => Zoom::Exact(1.),
                };
                self.position.pan = 0.;
            }
            Action::Smaller | Action::Larger => {
                let factor = if matches!(action, Action::Smaller) {
                    1. / 1.2
                } else {
                    1.2
                };
                self.zoom_at(factor, (self.width - TRACK) * 0.5, self.height * 0.5);
            }
        }
    }

    fn type_page(&mut self, key: &str) {
        let Some(input) = self.input.as_mut() else {
            return;
        };
        self.invalid = false;
        match key {
            "escape" => self.cancel_input(),
            "backspace" => {
                input.pop();
            }
            "enter" if input.is_empty() => self.cancel_input(),
            "enter" => {
                if let Ok(number) = input.parse::<u32>()
                    && (1..=self.pages).contains(&number)
                {
                    self.jump(number - 1);
                } else {
                    self.invalid = true;
                }
            }
            digit
                if digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() && input.len() < 10 =>
            {
                input.push_str(digit);
            }
            _ => {}
        }
    }

    fn slider(&self) -> Option<(f32, f32, f64)> {
        let page = self.position.page;
        let single = self.position.single;
        let last = if single { page } else { self.pages - 1 };
        let max =
            if single { 0. } else { f64::from(last) } + f64::from(self.limit(self.slot(last)));
        if max <= 0. || self.height <= 26. {
            return None;
        }
        let proportion = if single || self.pages == 1 {
            1. - self.limit(self.slot(page))
        } else {
            1. / (max as f32 + 1.)
        };
        let thumb = (self.height * proportion).max(24.).min(self.height - 1.);
        let offset = if single { 0. } else { f64::from(page) } + f64::from(self.position.fraction);
        Some(((offset / max) as f32 * (self.height - thumb), thumb, max))
    }

    fn seek(&mut self, top: f32) {
        if let Some((_, thumb, max)) = self.slider() {
            let location = f64::from((top / (self.height - thumb)).clamp(0., 1.)) * max;
            if self.position.single {
                self.position.fraction = location as f32;
            } else {
                self.position.page = (location as u32).min(self.pages - 1);
                self.position.fraction = (location - f64::from(self.position.page)) as f32;
            }
        }
    }

    pub(in crate::preview) fn bar(
        &self,
        p: theme::Palette,
        embedded: bool,
        cx: &Context<Preview>,
    ) -> gpui::Div {
        use Action::*;
        let room = self.width - if embedded { 14. } else { 128. };
        let narrow = room < 310.;
        let compact = room < 240. || (room < 420. && tr("连续").chars().count() > 3);
        let mut view = div()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(px(if narrow { 1. } else { 3. }))
            .text_size(px(12.));
        let mut actions = vec![Previous, Page, Next, Mode, Width, Fit, Original, Rotate];
        if room >= 402. {
            actions.extend([Smaller, Larger]);
        }
        let pos = self.position;
        for (i, action) in actions.into_iter().enumerate() {
            let (tip, selected) = match action {
                Previous => (tr("上页"), false),
                Next => (tr("下页"), false),
                Page => (tr("输入页码, 按 Enter 跳转"), self.input.is_some()),
                Mode => (
                    if pos.single {
                        tr("连续阅读")
                    } else {
                        tr("单页阅读")
                    },
                    false,
                ),
                Width => (tr("适应宽度"), pos.zoom == Zoom::Width),
                Fit => (tr("适应整页"), pos.zoom == Zoom::Fit),
                Original => (tr("原始大小"), pos.zoom == Zoom::Exact(1.)),
                Rotate => (tr("顺时针旋转 90 度"), false),
                Smaller => (tr("缩小"), false),
                Larger => (tr("放大"), false),
            };
            let mut button = div()
                .id(("pdf-action", i))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .h(px(21.))
                .px(px(if narrow { 2. } else { 4. }))
                .when(selected, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |s| s.bg(p.hover))
                .tooltip(move |win, cx| Tooltip::new(tip).build(win, cx))
                .on_click(cx.listener(move |this, _, win, cx| {
                    this.focus.focus(win);
                    if let Some(pdf) = &mut this.pdf {
                        pdf.activate(action);
                        cx.notify();
                    }
                }));
            button = match action {
                Page => {
                    let number = self
                        .input
                        .as_ref()
                        .map_or_else(|| (pos.page + 1).to_string(), |s| format!("{s}|"));
                    button
                        .min_w(px(36.))
                        .cursor_text()
                        .border_1()
                        .border_color(if selected { p.accent } else { p.border })
                        .child(div().truncate().child(format!("{number}/{}", self.pages)))
                }
                _ => button.flex_none().child(match action {
                    Previous => icon("tab-left").size(px(13.)).into_any_element(),
                    Next => icon("tab-right").size(px(13.)).into_any_element(),
                    Rotate => icon("refresh").size(px(14.)).into_any_element(),
                    Mode if compact => icon(if pos.single { "single" } else { "stacked" })
                        .size(px(14.))
                        .into_any_element(),
                    Width if compact => icon("swap").size(px(14.)).into_any_element(),
                    Fit if compact => icon("window-maximize").size(px(14.)).into_any_element(),
                    Mode if pos.single => tr("单页").into_any_element(),
                    Mode => tr("连续").into_any_element(),
                    Width => tr("适宽").into_any_element(),
                    Fit => tr("适页").into_any_element(),
                    Original => "1:1".into_any_element(),
                    Smaller => "-".into_any_element(),
                    _ => "+".into_any_element(),
                }),
            };
            view = view.child(button);
        }
        let percent = self.slot(pos.page).scale * 100.;
        view.when(room > 265., |d| {
            d.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate()
                    .text_color(p.muted)
                    .child(format!("{percent:.0}%")),
            )
        })
    }
}

impl Preview {
    pub(in crate::preview) fn pdf_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pdf) = &mut self.pdf else {
            return false;
        };
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if mods.control && !mods.alt && !mods.shift && key == "g" {
            if !event.is_held {
                pdf.activate(Action::Page);
            }
        } else if pdf.input.is_some() {
            if mods == Default::default() {
                pdf.type_page(key);
            }
        } else if mods == Default::default() {
            match key {
                "pageup" => pdf.turn(false),
                "pagedown" => pdf.turn(true),
                "up" => pdf.scroll(-48., true),
                "down" => pdf.scroll(48., true),
                "home" => pdf.jump(0),
                "end" => pdf.jump(pdf.pages - 1),
                "0" => pdf.activate(Action::Fit),
                "1" => pdf.activate(Action::Original),
                _ => return false,
            }
        } else {
            return false;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    fn pdf_wheel(&mut self, e: &ScrollWheelEvent, win: &mut Window, cx: &mut Context<Self>) {
        let at = e.position - self.stage_bounds(win).origin;
        let Some(doc) = &mut self.pdf else { return };
        if self.dock_confirm {
            return;
        }
        let delta = e.delta.pixel_delta(theme::ROW);
        let y = f32::from(delta.y);
        doc.cancel_input();
        if e.modifiers.control {
            doc.zoom_at(
                (y / 440.).clamp(-0.22, 0.22).exp(),
                at.x.into(),
                at.y.into(),
            );
        } else {
            doc.scroll(-y, true);
            if delta.x != px(0.) {
                doc.pan(delta.x.into());
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::preview) fn pdf_stage(
        &mut self,
        mut stage: gpui::Div,
        p: theme::Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let area = self.stage_bounds(window).size;
        let Some(doc) = &mut self.pdf else {
            return stage;
        };
        if area.width <= px(0.) || area.height <= px(0.) {
            return stage;
        }
        doc.width = area.width.into();
        doc.height = area.height.into();
        doc.dpi = window.scale_factor();
        // 等当前页真实尺寸确定后再钳制, 交接时不能让占位纸张改写阅读位置.
        if doc.page(doc.position.page).is_some() {
            doc.scroll(0., false);
        }
        let slots = doc.visible();
        doc.request(&slots);
        stage = stage.bg(p.sidebar).cursor_move();
        for slot in slots {
            let page = doc
                .page(slot.index)
                .filter(|p| p.request.turns == doc.position.turns);
            let mut sheet = div()
                .absolute()
                .left(px(slot.left))
                .top(px(slot.top))
                .w(px(slot.width))
                .h(px(slot.height))
                .overflow_hidden();
            if let Some(frame) = page.and_then(|p| p.image.clone()) {
                sheet = sheet.child(img(frame).size_full());
            } else {
                let hint = if page.is_some() {
                    tr("此页无法显示")
                } else {
                    tr("正在加载")
                };
                sheet = sheet
                    .bg(p.canvas)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.muted)
                    .child(format!("{}   {hint}", slot.index + 1));
            }
            stage = stage.child(sheet);
        }
        if let Some((top, thumb, _)) = doc.slider() {
            stage = stage.child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .h_full()
                    .w(px(TRACK))
                    .bg(p.sidebar)
                    .cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .top(px(top))
                            .left(px(2.))
                            .w(px(6.))
                            .h(px(thumb))
                            .rounded(theme::RADIUS)
                            .bg(p.muted.opacity(0.65)),
                    ),
            );
        }
        if doc.invalid {
            stage = stage.child(
                div()
                    .absolute()
                    .top(theme::GAP)
                    .max_w_full()
                    .whitespace_normal()
                    .px(theme::GAP)
                    .py(px(2.))
                    .bg(p.chrome)
                    .text_color(p.error)
                    .child(tr("页码超出范围")),
            );
        }
        stage
            .on_scroll_wheel(cx.listener(Self::pdf_wheel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, win, cx| {
                    let at = e.position - this.stage_bounds(win).origin;
                    let Some(doc) = &mut this.pdf else { return };
                    this.focus.focus(win);
                    win.prevent_default();
                    doc.cancel_input();
                    doc.drag = if f32::from(at.x) >= doc.width - TRACK
                        && let Some((top, thumb, _)) = doc.slider()
                    {
                        let y = f32::from(at.y);
                        let grab = if (top..=top + thumb).contains(&y) {
                            y - top
                        } else {
                            thumb * 0.5
                        };
                        doc.seek(y - grab);
                        Some(Drag::Thumb(grab))
                    } else {
                        Some(Drag::Page(e.position))
                    };
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, win, cx| {
                let at = e.position - this.stage_bounds(win).origin;
                let Some(doc) = &mut this.pdf else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    doc.drag = None;
                    return;
                }
                match doc.drag {
                    Some(Drag::Thumb(grab)) => doc.seek(f32::from(at.y) - grab),
                    Some(Drag::Page(last)) => {
                        let delta = e.position - last;
                        doc.scroll(-f32::from(delta.y), false);
                        doc.pan(delta.x.into());
                        doc.drag = Some(Drag::Page(e.position));
                    }
                    None => return,
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(pdf) = &mut this.pdf {
                        pdf.drag = None;
                    }
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_prompt_toggles_without_turning_or_retaining_errors() {
        let mut doc = Pdf::new(3, async_channel::bounded(1).0, Position::default());
        doc.jump(1);
        doc.activate(Action::Page);
        doc.type_page("9");
        doc.type_page("enter");
        assert!(doc.invalid);
        doc.activate(Action::Page);
        assert!(doc.input.is_none());
        assert!(!doc.invalid);
        assert_eq!(doc.position.page, 1);
        doc.activate(Action::Page);
        assert_eq!(doc.input.as_deref(), Some(""));
    }

    #[test]
    fn typed_page_validates_range_and_rotating_keeps_page() {
        let mut doc = Pdf::new(20, async_channel::bounded(1).0, Position::default());
        doc.activate(Action::Page);
        for key in ["2", "a", "1", "enter"] {
            doc.type_page(key);
        }
        assert!(doc.invalid);
        assert_eq!(doc.position.page, 0);
        for key in ["backspace", "0", "enter"] {
            doc.type_page(key);
        }
        assert_eq!(doc.position.page, 19);
        assert!(doc.input.is_none());
        assert!(!doc.invalid);
        for _ in 0..4 {
            doc.activate(Action::Rotate);
        }
        assert_eq!(doc.position.page, 19);
        assert_eq!(doc.position.turns, 0);
        doc.activate(Action::Page);
        doc.type_page("1");
        doc.type_page("escape");
        assert_eq!(doc.position.page, 19);
        assert!(doc.input.is_none());
    }

    #[test]
    fn thumb_seeks_to_start_and_end_without_leaking_to_next_page() {
        let mut doc = Pdf::new(512, async_channel::bounded(1).0, Position::default());
        doc.width = 800.;
        doc.height = 600.;
        doc.seek(800.);
        assert_eq!(doc.position.page, 511);
        assert!(doc.position.fraction > 0.);
        doc.activate(Action::Mode);
        doc.seek(-30.);
        assert_eq!(doc.position.page, 511);
        assert_eq!(doc.position.fraction, 0.);
        doc.activate(Action::Fit);
        assert!(doc.slider().is_none());
        doc.activate(Action::Mode);
        doc.seek(0.);
        assert_eq!(doc.position.page, 0);
        doc.activate(Action::Width);
        doc.scroll(360., true);
        assert!(doc.position.fraction > 0.);
        doc.activate(Action::Fit);
        assert_eq!(doc.position.fraction, 0.);
        assert!(doc.visible()[0].top + doc.visible()[0].height <= doc.height);
    }
}
