use super::*;
use gpui::{Div, Stateful};
use gpui_component::tooltip::Tooltip;
fn button(id: &'static str, text: &'static str, active: bool, p: theme::Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(7.))
        .py(px(4.))
        .rounded(theme::RADIUS)
        .cursor_pointer()
        .when(active, |d| d.bg(p.selected).text_color(p.accent))
        .hover(move |d| d.bg(p.hover).text_color(p.accent))
        .child(tr(text))
}
const ROW_HEIGHT: f32 = 22.;
const BYTE_WIDTH: f32 = 25.;
const CHAR_WIDTH: f32 = 9.;

#[derive(Clone, Copy)]
pub(super) struct Grid {
    cols: usize,
    gutter: f32,
    address: f32,
}

impl Grid {
    fn fit(width: f32, bytes: u64, numbers: bool) -> Self {
        let mut grid = Self {
            cols: hex::STRIDE,
            gutter: 0.,
            address: if bytes > u32::MAX as u64 { 136. } else { 86. },
        };
        // 每行字节数始终整除分页大小, 跨页查找也按同一个绝对偏移编号
        loop {
            if numbers {
                let last = bytes.div_ceil(grid.cols as u64).max(1);
                grid.gutter = ((last.ilog10() + 1) as f32 * 8.).max(40.) + 12.;
            }
            if grid.cols <= 2 || grid.min_width() <= width {
                return grid;
            }
            grid.cols /= 2;
        }
    }

    fn min_width(self) -> f32 {
        let columns = self.cols as f32;
        // 两侧边距, ASCII 分隔线及内边距, 8 字节分组间隔
        24. + self.gutter
            + self.address
            + columns * BYTE_WIDTH
            + 25.
            + (columns * CHAR_WIDTH).max(40.)
            + if self.cols > 8 { 8. } else { 0. }
    }

    pub(super) fn hit(self, x: f32, y: f32, len: usize, drag: bool) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let row = (y.max(0.) / ROW_HEIGHT) as usize;
        let x = x - 12. - self.gutter - self.address;
        let gap = if self.cols > 8 { 8. } else { 0. };
        let right = self.cols as f32 * BYTE_WIDTH + gap;
        let ascii = right + 25.;
        let end = ascii + CHAR_WIDTH * self.cols as f32;
        if !drag && (y < 0. || x < 0. || x >= end || (right..ascii).contains(&x)) {
            return None;
        }
        let col = if x >= ascii {
            ((x - ascii) / CHAR_WIDTH) as usize
        } else {
            let gap = if x >= 8. * BYTE_WIDTH + gap / 2. {
                gap
            } else {
                0.
            };
            ((x - gap).max(0.) / BYTE_WIDTH) as usize
        };
        let index = row * self.cols + col.min(self.cols - 1);
        (drag || index < len).then_some(index.min(len - 1))
    }

    fn number(self, offset: u64) -> u64 {
        offset / self.cols as u64 + 1
    }
}

fn line(page: Option<&hex::Page>, row: Option<usize>, grid: Grid, p: theme::Palette) -> Div {
    let cols = grid.cols;
    let base = row.unwrap_or(0) * cols;
    let offset = page.map(|s| s.start + base as u64).unwrap_or_default();
    let data = page.and_then(|s| s.data.get(base..)).unwrap_or_default();
    let wide = page.is_some_and(|s| s.stamp.bytes > u32::MAX as u64);
    let addr = if row.is_none() {
        tr("偏移地址").to_owned()
    } else if wide {
        format!("{offset:016X}")
    } else {
        format!("{offset:08X}")
    };
    let mut line = div()
        .w_full()
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT))
        .px(px(12.))
        .flex_none()
        .font_family(if cfg!(windows) { "Consolas" } else { "Menlo" })
        .text_size(px(13.))
        .when(row.is_none(), |d| d.bg(p.chrome).text_color(p.muted))
        .when(row.is_some_and(|i| i % 2 == 1), |d| d.bg(p.alternate))
        .when(grid.gutter > 0., |d| {
            d.child(
                div()
                    .flex_none()
                    .w(px(grid.gutter))
                    .pr(px(12.))
                    .text_right()
                    .text_color(p.muted)
                    .child(if row.is_some() {
                        grid.number(offset).to_string()
                    } else {
                        tr("行号").to_owned()
                    }),
            )
        })
        .child(
            div()
                .text_color(p.muted)
                .w(px(grid.address))
                .flex_none()
                .child(addr),
        );
    let mut ascii = div()
        .ml(px(12.))
        .flex()
        .items_center()
        .border_l_1()
        .border_color(p.border)
        .pl(px(12.));
    for col in 0..cols {
        let byte = data.get(col);
        let at = offset.saturating_add(col as u64);
        let selected =
            row.is_some() && page.is_some_and(|s| at >= s.cursor && at - s.cursor < s.count as u64);
        let value = if row.is_none() {
            format!("{col:02X}")
        } else {
            byte.map(|b| format!("{b:02X}")).unwrap_or_default()
        };
        let cell = |w| {
            div()
                .flex_none()
                .w(px(w))
                .text_center()
                .when(selected, |d| {
                    d.bg(p.selected)
                        .text_color(p.accent)
                        .font_weight(gpui::FontWeight::BOLD)
                })
        };
        line = line.child(
            cell(BYTE_WIDTH)
                .when(col == 8, |d| d.ml(px(8.)))
                .child(value),
        );
        if let Some(b) = byte
            && row.is_some()
        {
            let visible = (32..=126).contains(b);
            ascii = ascii.child(
                cell(CHAR_WIDTH)
                    .when(!visible && !selected, |d| d.text_color(p.muted))
                    .child(selection::printable(*b).to_string()),
            );
        }
    }
    line.child(ascii.when(row.is_none(), |d| d.child("ASCII")))
}
impl Preview {
    pub(in crate::preview) fn inspector_view(
        &mut self,
        p: theme::Palette,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let root = div()
            .relative()
            .when_some(self.pane.as_ref(), |d, pane| d.child(pane.measure(cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .font_family(theme::FONT)
            .text_color(p.text)
            .text_size(theme::BODY_TEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::inspector_key))
            .children(self.folder_bar(p, cx));
        let album = self.album_single();
        let pos = if album {
            self.wall
                .as_ref()
                .and_then(|w| w.single.map(|i| (i + 1, w.album.images.len())))
        } else {
            self.photo_position()
        };
        let width = f32::from(self.stage_bounds(w).size.width);
        let Some(s) = &mut self.inspector else {
            return root;
        };
        let mut bar = div()
            .flex()
            .items_center()
            .flex_none()
            .w_full()
            .h(px(38.))
            .px(px(9.))
            .gap(px(3.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border);
        let mut footer = div()
            .flex()
            .items_center()
            .w_full()
            .h(px(32.))
            .px(px(12.))
            .gap(px(8.))
            .flex_none()
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.border)
            .text_color(p.muted)
            .text_size(px(12.));
        let input = div()
            .flex_1()
            .min_w(px(70.))
            .mx(px(4.))
            .child(Input::new(&s.field).small());
        let status = div().text_color(p.accent).truncate().child(s.message);
        let mut body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, w, _| v.focus.focus(w)),
            );
        if s.mode == Mode::Font {
            bar = bar
                .child(input)
                .child(
                    button("smaller", "-", false, p)
                        .on_click(cx.listener(|v, _, w, cx| v.adjust_font(false, w, cx))),
                )
                .child(
                    div()
                        .text_center()
                        .w(px(50.))
                        .child(format!("{} px", font::SIZES[s.size])),
                )
                .child(
                    button("larger", "+", false, p)
                        .on_click(cx.listener(|v, _, w, cx| v.adjust_font(true, w, cx))),
                )
                .child(
                    button("sample-reset", "重置", false, p).on_click(cx.listener(
                        |v, _, w, cx| {
                            if let Some(s) = &mut v.inspector {
                                s.size = if v.pane.is_some() { 3 } else { 5 };
                                s.field.update(cx, |f, cx| f.set_value("", w, cx));
                            }
                            v.render_font(false, w, cx);
                        },
                    )),
                );
            body =
                body.items_center()
                    .justify_center()
                    .px(px(12.))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(768.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(s.about.clone()),
                            )
                            .when(s.total > 1, |d| {
                                d.child(
                                    div()
                                        .id("face")
                                        .text_color(p.accent)
                                        .cursor_pointer()
                                        .child(format!(
                                            "{} {}/{}",
                                            tr("切换字体"),
                                            s.index + 1,
                                            s.total
                                        ))
                                        .on_click(cx.listener(|v, _, w, cx| {
                                            if let Some(s) = &mut v.inspector {
                                                s.index = (s.index + 1) % s.total.max(1);
                                            }
                                            v.render_font(false, w, cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(px(768.))
                            .mt(px(12.))
                            .border_t_1()
                            .border_color(p.border),
                    )
                    .when_some(self.image.clone(), |d, image| {
                        d.child(
                            img(image)
                                .w_full()
                                .max_w(px(if self.pane.is_some() { 340. } else { 768. }))
                                .h(px(s.height))
                                .object_fit(gpui::ObjectFit::Contain),
                        )
                    })
                    .when(self.image.is_none(), |d| {
                        d.child(div().mt(px(16.)).text_color(p.muted).child(
                            if s.pending.is_some() {
                                tr("正在加载")
                            } else {
                                s.message
                            },
                        ))
                    });
            footer = footer
                .when(album, |d| {
                    d.child(
                        div()
                            .id("font-grid")
                            .cursor_pointer()
                            .p(px(4.))
                            .rounded(theme::RADIUS)
                            .hover(move |d| d.bg(p.hover))
                            .child(icon("view-medium").size(px(15.)))
                            .tooltip(|w, cx| Tooltip::new(tr("返回瀑布流")).build(w, cx))
                            .on_click(cx.listener(|v, _, w, cx| v.back_to_wall(w, cx))),
                    )
                })
                .when_some(pos, |d, (i, total)| d.child(format!("{i} / {total}")))
                .child(div().flex_1().min_w_0().truncate().child(s.glyphs.clone()))
                .child(status)
                .when(self.pane.is_none(), |d| d.child(Self::hex_button(p, cx)))
                .when(self.pane.is_none() || album, |mut d| {
                    for (key, glyph, tip, delta) in [
                        ("font-prev", "back", "上一项", -1),
                        ("font-next", "forward", "下一项", 1),
                    ] {
                        d = d.child(
                            div()
                                .id(key)
                                .flex_none()
                                .px(px(5.))
                                .py(px(4.))
                                .cursor_pointer()
                                .rounded(theme::RADIUS)
                                .hover(move |d| d.bg(p.hover))
                                .child(icon(glyph).size(px(15.)))
                                .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                                .on_click(
                                    cx.listener(move |v, _, w, cx| v.browse(delta, true, w, cx)),
                                ),
                        );
                    }
                    d
                })
                .when(self.pane.is_none(), |d| d.child(Self::dock_button(p, cx)));
        } else {
            if s.binary.is_none() {
                bar = bar.child(
                    button("restore-view", "返回", false, p).on_click(cx.listener(
                        |v, _, w, cx| {
                            v.focus.focus(w);
                            v.load(false, w, cx);
                        },
                    )),
                );
            }
            for (id, label, mode) in [
                ("hex-pattern", "HEX", Mode::Hex),
                ("utf8-pattern", "UTF-8", Mode::Utf8),
                ("go-offset", "跳转", Mode::Jump),
            ] {
                bar = bar.child(
                    button(id, label, s.mode == mode, p)
                        .on_click(cx.listener(move |v, _, w, cx| v.choose_mode(mode, w, cx))),
                );
            }
            bar = bar.child(input).child(
                button(
                    "find-next",
                    if s.mode == Mode::Jump {
                        "定位"
                    } else {
                        "查找下一个"
                    },
                    true,
                    p,
                )
                .on_click(cx.listener(|v, _, w, cx| v.submit_inspector(w, cx))),
            );
            if let Some(page) = &s.page {
                if width >= 480. && !page.data.is_empty() {
                    bar = bar.child(
                        button("hex-copy", "复制", false, p)
                            .tooltip(|w, cx| Tooltip::new(tr("复制为 HEX")).build(w, cx))
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.focus.focus(w);
                                v.copy_hex(false, cx);
                            })),
                    );
                }
                let grid = Grid::fit(width, page.stamp.bytes, self.numbers.hex);
                let cols = grid.cols;
                let rows = page.data.len().div_ceil(cols);
                if s.reveal && rows > 0 {
                    s.scroll.scroll_to_item(
                        ((page.cursor - page.start) as usize / cols).min(rows - 1),
                        ScrollStrategy::Center,
                    );
                    s.reveal = false;
                } else if rows > 0 && s.columns != 0 && cols != s.columns {
                    // 改变窗口大小或开关行号时, 让原首行字节留在视口顶部
                    let y = s.scroll.0.borrow().base_handle.offset().y;
                    let first = (-f32::from(y) / ROW_HEIGHT).max(0.) as usize;
                    s.scroll.scroll_to_item_strict(
                        (first * s.columns / cols).min(rows - 1),
                        ScrollStrategy::Top,
                    );
                }
                s.columns = cols;
                let table = gpui::uniform_list(
                    "hex-rows",
                    rows,
                    cx.processor(move |v, range: std::ops::Range<usize>, _, _| {
                        let page = v.inspector.as_ref().and_then(|s| s.page.as_ref());
                        range
                            .map(|idx| line(page, Some(idx), grid, p))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(s.scroll.clone())
                .size_full();
                let min = grid.min_width();
                body = body.child(
                    div().id("hex-wide").size_full().overflow_x_scroll().child(
                        div()
                            .w_full()
                            .h_full()
                            .min_w(px(min))
                            .flex()
                            .flex_col()
                            .child(line(Some(page), None, grid, p))
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(Self::selectable_hex(table, grid, cx)),
                            ),
                    ),
                );
                footer = footer
                    .child(div().flex_none().child(format!(
                        "0x{:08X}  /  {}",
                        page.cursor,
                        if page.count > 1 {
                            format!("{} {}", page.count, tr("字节"))
                        } else {
                            format_size(page.stamp.bytes)
                        }
                    )))
                    .child(div().flex_1().min_w_0().child(status))
                    .when(page.stamp.bytes > hex::PAGE, |d| {
                        d.child(
                            button("prev", "上页", false, p)
                                .on_click(cx.listener(|v, _, _, cx| v.turn_hex(false, cx))),
                        )
                        .child(format!(
                            "{} / {}",
                            page.start / hex::PAGE + 1,
                            page.stamp.bytes.div_ceil(hex::PAGE)
                        ))
                        .child(
                            button("next", "下页", false, p)
                                .on_click(cx.listener(|v, _, _, cx| v.turn_hex(true, cx))),
                        )
                    });
            } else {
                body = body.justify_center().items_center().child(status);
            }
            if s.binary.is_some() && self.pane.is_none() {
                for (id, glyph, tip, delta) in [
                    ("bin-prev", "back", "上一项", -1),
                    ("bin-next", "forward", "下一项", 1),
                ] {
                    footer = footer.child(
                        div()
                            .id(id)
                            .flex_none()
                            .p(px(4.))
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.hover))
                            .child(icon(glyph).size(px(15.)))
                            .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                            .on_click(
                                cx.listener(move |v, _, w, cx| v.browse(delta, false, w, cx)),
                            ),
                    );
                }
                footer = footer.child(Self::dock_button(p, cx));
            }
        }
        root.child(bar)
            .child(body)
            .child(footer)
            .when(self.dock_confirm, |d| d.child(self.dock_message(p, cx)))
    }
    fn adjust_font(&mut self, up: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.inspector {
            s.size = if up {
                (s.size + 1).min(font::SIZES.len() - 1)
            } else {
                s.size.saturating_sub(1)
            };
            self.render_font(false, w, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Grid, hex};

    #[test]
    fn hex_numbers_continue_across_pages_at_every_width() {
        for (width, columns) in [(290., 2), (360., 4), (560., 8), (820., 16)] {
            let grid = Grid::fit(width, 128 * 1024, true);
            assert_eq!(grid.cols, columns);
            assert!(grid.min_width() <= width);
            assert_eq!(grid.number(0), 1);
            assert_eq!(grid.number(hex::PAGE - 1), hex::PAGE / columns as u64);
            assert_eq!(grid.number(hex::PAGE), hex::PAGE / columns as u64 + 1);
            assert_eq!(
                grid.number(2 * hex::PAGE + 1),
                2 * hex::PAGE / columns as u64 + 1
            );
        }
    }

    #[test]
    fn hex_hits_match_both_columns_and_stop_at_the_last_byte() {
        for (width, numbers) in [(360., true), (600., false), (1024., true)] {
            let grid = Grid::fit(width, 100, numbers);
            let origin = 12. + grid.gutter + grid.address;
            let ascii = origin + grid.cols as f32 * 25. + if grid.cols > 8 { 8. } else { 0. } + 25.;
            for i in 0..100 {
                let y = (i / grid.cols) as f32 * 22. + 11.;
                let col = i % grid.cols;
                let x = origin + col as f32 * 25. + if col >= 8 { 8. } else { 0. } + 12.;
                assert_eq!(grid.hit(x, y, 100, false), Some(i));
                assert_eq!(
                    grid.hit(ascii + col as f32 * 9. + 4., y, 100, false),
                    Some(i)
                );
            }
            assert_eq!(grid.hit(0., 5., 100, false), None);
            assert_eq!(grid.hit(origin + 4., 3000., 100, false), None);
            assert_eq!(grid.hit(origin + 4., 3000., 100, true), Some(99));
            assert_eq!(grid.hit(origin + 4., 5., 0, true), None);
        }
    }
    #[test]
    fn hex_gutter_is_optional_and_accounts_for_large_offsets() {
        let plain = Grid::fit(440., 0, false);
        assert_eq!(plain.gutter, 0.);
        assert_eq!(plain.cols, 8);
        let large = Grid::fit(460., u64::MAX, true);
        assert!(large.gutter >= 19. * 8.);
        assert!(large.min_width() <= 460.);
        assert!(large.number(u64::MAX - 1) > u32::MAX as u64);
        assert!(Grid::fit(360., 0, true).gutter > 0.);
    }
}
