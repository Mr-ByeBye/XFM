use super::*;
use xfm_preview::document::Slide;

impl Reader {
    pub(in crate::preview) fn toggle_slide_layout(&mut self) {
        self.reading_slides = !self.reading_slides;
        self.head = 0;
        self.tail = 0;
        self.scroll = ScrollHandle::new();
    }
    pub(super) fn slide(
        &self,
        page: &Slide,
        book: &Book,
        current: Range<usize>,
        p: theme::Palette,
        cx: &mut Context<Preview>,
    ) -> gpui::Div {
        let owner = cx.weak_entity();
        let measured = self.layout_width.clone();
        let [w, h] = page.size;
        let width = (measured.get() - 28.).max(150.) * self.zoom;
        let height = width * h / w;
        let mut stage = div()
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .bg(gpui::rgb(page.background));
        for item in &page.shapes {
            let [x, y, sx, sy] = item.rect;
            let size = (item.font_size * 12700. * width / w).clamp(5., 240.);
            let mut node = div()
                .absolute()
                .left(px(width * x))
                .top(px(height * y))
                .w(px(width * sx))
                .h(px(height * sy))
                .overflow_hidden()
                .flex()
                .flex_col()
                .when_some(item.background, |d, color| d.bg(gpui::rgb(color)))
                .when(item.middle, |d| d.justify_center());
            if let Some(pic) = item.picture.and_then(|idx| self.pictures.get(idx)) {
                node = node.child(img(pic.clone()).size_full().object_fit(ObjectFit::Contain));
            }
            if !item.text.is_empty() {
                node = node.child(
                    div()
                        .w_full()
                        .px(px((width * 0.007).min(14.)))
                        .text_size(px(size))
                        .line_height(px(size * 1.18))
                        .whitespace_normal()
                        .text_color(gpui::rgb(item.color))
                        .when(item.bold, |d| d.font_weight(FontWeight::BOLD))
                        .when(item.align == Align::Center, |d| d.text_center())
                        .when(item.align == Align::Right, |d| d.text_right())
                        .child(item.text.clone()),
                );
            }
            stage = stage.child(node);
        }
        let notes = book.notes.partition_point(|r| r.end <= current.start);
        let note = book
            .notes
            .get(notes)
            .filter(|r| current.contains(&r.start))
            .and_then(|r| self.text().body.get(r.clone()));
        let reading = div()
            .id("slide-sheet")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .p(px(12.))
            .bg(p.chrome)
            .on_scroll_wheel(cx.listener(|v, e: &gpui::ScrollWheelEvent, _, cx| {
                if (e.modifiers.control || cfg!(target_os = "macos") && e.modifiers.platform)
                    && let Some(r) = &mut v.reader
                {
                    let delta = f32::from(e.delta.pixel_delta(theme::ROW).y);
                    if delta != 0. {
                        r.office_zoom(delta.signum() * 0.1);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }))
            .child(stage)
            .when_some(note, |view, n| {
                view.child(
                    div()
                        .mt_2()
                        .p_2()
                        .bg(p.canvas)
                        .border_l_2()
                        .border_color(p.accent)
                        .whitespace_normal()
                        .child(n.to_owned()),
                )
            });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.controls(p, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        gpui::canvas(
                            move |b, _, _| b.size.width,
                            move |_, value, w, _| {
                                if (f32::from(value) - measured.get()).abs() >= 1. {
                                    measured.set(value.into());
                                    w.on_next_frame(move |_, cx| {
                                        let _ = owner.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(reading),
            )
    }
}
