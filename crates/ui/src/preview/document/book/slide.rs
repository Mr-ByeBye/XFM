use super::*;
use xfm_preview::document::Slide;
mod drawing;
mod text;

impl Reader {
    pub(in crate::preview) fn toggle_slide_layout(&mut self) {
        self.reading_slides = !(self.reading_slides || self.selected());
        self.top.set(0);
        self.restore.set(None);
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
        // 滑片图片按 OOXML 源裁切比例绘制, 图片框和舞台分别裁剪溢出部分
        let photo = |pic: gpui::Img, [l, t, r, b]: [f32; 4], w: f32, h: f32| {
            let (sw, sh) = (w / (1. - l - r), h / (1. - t - b));
            pic.absolute()
                .left(px(-l * sw))
                .top(px(-t * sh))
                .w(px(sw))
                .h(px(sh))
                .object_fit(ObjectFit::Fill)
        };
        if let Some(i) = page.image {
            stage = stage.child(photo(
                self.picture(i, [false; 2], cx),
                page.crop,
                width,
                height,
            ));
        }
        let layout_index = book.layouts.partition_point(|(at, _)| *at < current.start);
        let scale = 12700. * width / w;
        for (index, item) in page.shapes.iter().enumerate() {
            let [x, y, sx, sy] = item.rect;
            let (sw, sh) = (width * sx, height * sy);
            let vector =
                item.picture.is_none() && (!item.outline.is_empty() || item.rotation != 0.);
            let mut node = div()
                .absolute()
                .left(px(width * x))
                .top(px(height * y))
                .w(px(sw))
                .h(px(sh))
                .when(!vector, |d| {
                    d.overflow_hidden()
                        .when_some(drawing::background(item), |d, bg| d.bg(bg))
                        .when_some(item.border, |d, (color, weight)| {
                            d.border(px((weight * scale).max(0.5)))
                                .border_color(gpui::rgb(color))
                        })
                        .when(item.ellipse, |d| d.rounded_full())
                        .when(item.rounded, |d| {
                            let radius = px(sw.min(sh) * item.radius);
                            if item.diagonal_corners {
                                d.rounded_tl(radius).rounded_br(radius)
                            } else {
                                d.rounded(radius)
                            }
                        })
                });
            if let Some(i) = item.picture {
                let mut crop = item.crop;
                if item.flip[0] {
                    crop.swap(0, 2);
                }
                if item.flip[1] {
                    crop.swap(1, 3);
                }
                node = node.child(photo(self.picture(i, item.flip, cx), crop, sw, sh));
            }
            if vector || !item.text.is_empty() {
                let doc = self.doc.clone();
                node = node.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let Some(shape) = doc
                                .book()
                                .and_then(|b| b.layouts.get(layout_index))
                                .and_then(|(_, page)| page.shapes.get(index))
                            else {
                                return;
                            };
                            if vector {
                                drawing::path(shape, bounds, scale, window);
                            }
                            if !shape.text.is_empty() {
                                text::paint(shape, bounds, scale, window, cx);
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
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
            // 点击画面后由预览接收查找和翻页键, 避免固定窗格将查询输入到主窗口筛选框
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, win, _| {
                    win.prevent_default();
                    v.focus.focus(win);
                }),
            )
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
