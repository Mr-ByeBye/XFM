use super::*;
use gpui::{Pixels, Point, TextLayout};
use xfm_preview::document::{AlignKind, RowKind};

pub(super) fn structured(text: &Text, page: &Range<usize>) -> bool {
    let i = text.rows.partition_point(|r| r.start < page.start);
    text.rows.get(i).is_some_and(|r| r.start < page.end)
        && text.body[page.clone()].lines().take(513).count() <= 512
}

struct Fragment {
    offset: usize,
    text: SharedString,
    layout: TextLayout,
}
fn hit(cells: &[Fragment], point: Point<Pixels>) -> usize {
    // 选区仍以完整排版文本的字节为单位, 空单元格和格间留白映射到最近的字形
    let Some(cell) = cells.iter().min_by_key(|c| {
        let b = c.layout.bounds();
        let dy = (b.top() - point.y).max(point.y - b.bottom()).max(px(0.));
        let dx = (b.left() - point.x).max(point.x - b.right()).max(px(0.));
        ((f32::from(dy) * 10.) as u32, (f32::from(dx) * 10.) as u32)
    }) else {
        return 0;
    };
    let at = cell.layout.index_for_position(point).unwrap_or_else(|i| i);
    cell.offset + cell.text.floor_char_boundary(at.min(cell.text.len()))
}

impl Reader {
    pub(super) fn markdown_page(
        &self,
        p: theme::Palette,
        numbered: bool,
        styles: &[(Range<usize>, HighlightStyle)],
        cx: &mut Context<Preview>,
    ) -> gpui::Div {
        let text = self.text();
        let page = &text.pages[self.page];
        let base = page.range.start;
        let mut cells = Vec::new();
        let mut fragment = |range: Range<usize>| {
            let body: SharedString = text.body[range.clone()].to_owned().into();
            let start = range.start - base;
            let end = range.end - base;
            let first = styles.partition_point(|(r, _)| r.end <= start);
            let marks = styles[first..]
                .iter()
                .take_while(|(r, _)| r.start < end)
                .map(|(r, style)| {
                    (
                        r.start.saturating_sub(start)..r.end.min(end) - start,
                        *style,
                    )
                });
            let styled = StyledText::new(body.clone()).with_highlights(marks);
            if !body.is_empty() {
                cells.push(Fragment {
                    offset: range.start,
                    text: body,
                    layout: styled.layout().clone(),
                });
            }
            styled
        };
        let mut rows = div().relative().flex().flex_col().w_full();
        let mut at = base;
        let mut min_width = 0.;
        for (i, line) in text.body[page.range.clone()]
            .split_inclusive('\n')
            .enumerate()
        {
            let end = at + line.trim_end_matches('\n').len();
            let kind = text
                .rows
                .binary_search_by_key(&at, |row| row.start)
                .ok()
                .map(|n| &text.rows[n].kind);
            let mut row = div().flex().w_full().min_h(px(22.)).flex_none();
            if numbered {
                row = row.child(
                    div()
                        .w(px(50.))
                        .flex_none()
                        .pr_2()
                        .text_right()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .border_r_1()
                        .border_color(p.border)
                        .mr_2()
                        .child((page.first_line + i).to_string()),
                );
            }
            match kind {
                Some(RowKind::Task(done)) if end >= at + 4 => {
                    let checkbox = div()
                        .size(px(14.))
                        .flex_none()
                        .mt(px(4.))
                        .mr_2()
                        .rounded(px(3.))
                        .border_1()
                        .border_color(p.muted)
                        .when(*done, |d| {
                            d.bg(p.accent).border_color(p.accent).child(
                                crate::icons::icon("check")
                                    .size(px(12.))
                                    .text_color(p.canvas),
                            )
                        });
                    row = row
                        .child(checkbox)
                        .child(div().flex_1().min_w_0().child(fragment(at + 4..end)));
                }
                Some(RowKind::Table {
                    header,
                    align,
                    cells,
                }) if cells.last().is_none_or(|r| r.end <= end) => {
                    min_width = f32::max(min_width, align.len() as f32 * 80.);
                    let mut grid = div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .border_l_1()
                        .border_b_1()
                        .border_color(p.border)
                        .when(*header, |d| {
                            d.bg(p.header)
                                .border_t_1()
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!header && i % 2 == 0, |d| d.bg(p.alternate));
                    for (col, a) in align.iter().enumerate() {
                        grid = grid.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .border_r_1()
                                .border_color(p.border)
                                .px_2()
                                .py_1()
                                .when(*a == AlignKind::Right, |d| d.text_right())
                                .when(*a == AlignKind::Center, |d| d.text_center())
                                .when_some(cells.get(col), |d, r| d.child(fragment(r.clone()))),
                        );
                    }
                    row = row.child(grid);
                }
                _ => row = row.child(div().flex_1().min_w_0().child(fragment(at..end))),
            }
            rows = rows.child(row);
            at += line.len();
        }
        let cells = Rc::new(cells);
        let lookup = cells.clone();
        let scroll = self.scroll.clone();
        let restore = self.restore.clone();
        let top = self.top.clone();
        let anchor = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, win, _| {
                let mask = win.content_mask().bounds;
                if let Some(index) = restore.take() {
                    let target = base.saturating_add(index);
                    let offset = if index == usize::MAX {
                        -scroll.max_offset().height
                    } else if let Some(cell) =
                        cells.iter().find(|c| c.offset + c.text.len() >= target)
                    {
                        let pos = cell
                            .layout
                            .position_for_index(target.saturating_sub(cell.offset))
                            .unwrap_or_else(|| cell.layout.bounds().origin);
                        bounds.top() - pos.y
                    } else {
                        px(0.)
                    };
                    scroll.set_offset(gpui::point(px(0.), offset));
                    win.on_next_frame(|win, _| win.refresh());
                } else {
                    top.set(
                        hit(&cells, gpui::point(mask.left(), mask.top() + px(16.)))
                            .saturating_sub(base),
                    );
                }
            },
        )
        .absolute()
        .size_full();
        let reading = div()
            .id("preview-reading")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .p(px(12.))
            .cursor_text()
            .line_height(px(22.))
            .text_size(px(14.))
            .child(
                rows.min_w(px(min_width + if numbered { 58. } else { 0. }))
                    .child(anchor),
            );
        let reading = Self::selectable(reading, move |point| hit(&lookup, point), cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.controls(p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Preview::content_menu(reading, false, cx)),
            )
            .child(
                div()
                    .relative()
                    .h(px(10.))
                    .flex_none()
                    .child(gpui_component::scroll::Scrollbar::horizontal(&self.scroll)),
            )
    }
}
