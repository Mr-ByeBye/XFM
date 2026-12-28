use super::*;
mod photos;
mod slide;
mod word;
use gpui::{ObjectFit, img};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
pub(super) use photos::Photos;
use xfm_preview::document::Book;

use xfm_preview::{document::WordStyle, table::Align};

fn word_text(
    part: &str,
    pos: usize,
    book: &Book,
    selected: &Range<usize>,
    heading: bool,
    p: theme::Palette,
) -> Vec<(gpui::TextRun, Option<f32>)> {
    let mut runs = Vec::new();
    let mut at = pos;
    let end = pos + part.len();
    let mut index = book.runs.partition_point(|(r, _)| r.end <= pos);
    let default = WordStyle::default();
    while at < end {
        let (mut stop, s) = match book.runs.get(index) {
            Some((r, _)) if r.start > at => (end.min(r.start), &default),
            Some((r, s)) => (end.min(r.end), s),
            None => (end, &default),
        };
        for bound in [selected.start, selected.end] {
            if bound > at {
                stop = stop.min(bound)
            }
        }
        // 截断提示可能替换原文末尾, 样式边界仍需落在 UTF-8 字符之间
        stop = pos + part.ceil_char_boundary(stop - pos);
        let mut font = gpui::font(s.font.as_deref().unwrap_or(theme::FONT).to_owned());
        if s.bold.unwrap_or(heading) {
            font.weight = FontWeight::BOLD
        }
        if s.italic == Some(true) {
            font.style = FontStyle::Italic
        }
        let background = s.background.map(|v| gpui::Hsla::from(gpui::rgb(v)));
        let mut color = s
            .color
            .map(|v| gpui::Hsla::from(gpui::rgb(v)))
            .unwrap_or(if heading { p.accent } else { p.text });
        let bg = background.unwrap_or(p.canvas);
        if (bg.l - color.l).abs() < 0.14 {
            color = if bg.l < 0.5 {
                gpui::white()
            } else {
                gpui::black()
            };
        }
        let background_color = if selected.contains(&at) {
            color = p.text;
            Some(p.selected)
        } else {
            background
        };
        runs.push((
            gpui::TextRun {
                len: stop - at,
                font,
                color,
                background_color,
                underline: (s.underline == Some(true)).then_some(gpui::UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                strikethrough: (s.strike == Some(true)).then_some(gpui::StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
            },
            s.size,
        ));
        at = stop;
        while book.runs.get(index).is_some_and(|(r, _)| r.end <= at) {
            index += 1
        }
    }
    runs
}

impl Reader {
    pub(in crate::preview) fn outline(
        &self,
        cx: &Context<Preview>,
    ) -> Option<impl IntoElement + use<>> {
        let book = self.doc.book()?;
        if book.headings.is_empty() {
            return None;
        }
        let doc = self.doc.clone();
        let owner = cx.weak_entity();
        Some(
            Button::new("office-index")
                .xsmall()
                .ghost()
                .label(xfm_core::tr("目录"))
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    if let Some(book) = doc.book() {
                        for &(at, depth) in &book.headings {
                            let title = doc.text(false).body[at..]
                                .lines()
                                .next()
                                .unwrap_or_default()
                                .chars()
                                .take(48)
                                .collect::<String>();
                            if title.is_empty() {
                                continue;
                            }
                            let owner = owner.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!(
                                    "{}{}",
                                    "  ".repeat(depth.saturating_sub(1).into()),
                                    title
                                ))
                                .on_click(move |_, win, cx| {
                                    let _ = owner.update(cx, |v, cx| {
                                        if let Some(r) = &mut v.reader {
                                            r.source = false;
                                            r.clear_selection();
                                            r.page = r
                                                .text()
                                                .pages
                                                .partition_point(|p| p.range.start <= at)
                                                .saturating_sub(1);
                                            r.restore
                                                .set(Some(at - r.text().pages[r.page].range.start));
                                            r.scroll = ScrollHandle::new();
                                            v.focus.focus(win);
                                            cx.notify();
                                        }
                                    });
                                }),
                            );
                        }
                    }
                    menu
                }),
        )
    }
    pub(super) fn book_view(
        &self,
        book: &Book,
        continuous: bool,
        p: theme::Palette,
        cx: &mut Context<Preview>,
    ) -> impl IntoElement + use<> {
        let scale = self.zoom;
        let current = self.text().pages[self.page].range.clone();
        if !self.reading_slides
            && self.range().is_empty()
            && let Ok(i) = book.layouts.binary_search_by_key(&current.start, |v| v.0)
        {
            return self
                .slide(&book.layouts[i].1, book, current, p, cx)
                .into_any_element();
        }
        let mut page = current.clone();
        // 窄窗格连续显示相邻幻灯片. 保持每次排版的文字和图片数量有界.
        if !book.slides.is_empty() && continuous {
            for next in self.text().pages.iter().skip(self.page + 1).take(7) {
                if next.range.end - page.start > 12288 {
                    break;
                }
                page.end = next.range.end
            }
        }
        let body = &self.text().body;
        let selected = self.range();
        let mut layouts = Vec::new();
        let mut rows = Vec::new();
        let mut at = page.start;
        let mut anchor = 0;
        let mut starts = Vec::new();
        let pending = self.restore.take();
        for line in body[page.clone()].split_inclusive('\n') {
            let end = at + line.trim_end_matches('\n').len();
            let level = book
                .headings
                .binary_search_by_key(&at, |h| h.0)
                .ok()
                .map(|i| book.headings[i].1);
            let notes = book.notes.partition_point(|r| r.end <= at);
            let note = book.notes.get(notes).filter(|r| r.contains(&at));
            let mut row = div()
                .flex()
                .w_full()
                .flex_none()
                .gap(px(1.))
                .min_h(px(10.))
                .when_some(note, |d, r| {
                    d.bg(p.chrome)
                        .px(px(8.))
                        .border_l_2()
                        .border_color(p.accent)
                        .when(r.start == at, |d| {
                            d.mt(px(12.)).pt(px(5.)).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(r.end <= at + line.len(), |d| d.pb(px(5.)))
                })
                .when(
                    at > page.start && book.breaks.binary_search(&at).is_ok(),
                    |d| d.mt(px(14.)).border_t_1().border_color(p.border),
                )
                .when_some(level, |d, n| {
                    d.pt(px(8.))
                        .pb(px(4.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.accent)
                        .text_size(px(scale * if n == 1 { 19. } else { 16. }))
                });
            let i = book.cells.partition_point(|&c| c < at);
            let cells = &book.cells[i..book.cells.partition_point(|&c| c < end)];
            let cell_style = |pos| {
                book.cell_styles
                    .binary_search_by_key(&pos, |s| s.0)
                    .ok()
                    .map(|i| book.cell_styles[i])
            };
            let total = cells
                .iter()
                .map(|&pos| cell_style(pos).map_or(0., |s| s.1))
                .sum::<f32>();
            let all_sized = total > 0.
                && cells
                    .iter()
                    .all(|&pos| cell_style(pos).is_some_and(|s| s.1 > 0.));
            let mut start = at;
            for stop in cells
                .iter()
                .copied()
                .filter(|&c| c > at)
                .chain(std::iter::once(end))
            {
                let value = body[start..stop].trim_end();
                let mut cell = div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .when(!cells.is_empty(), |d| {
                        d.border_1().border_color(p.border).p(px(4.))
                    });
                let mut cell_palette = p;
                if let Some((_, weight, background)) = cell_style(start) {
                    if all_sized && cells.first() == Some(&at) {
                        cell = cell
                            .flex_none()
                            .flex_basis(gpui::relative(weight / total))
                            .flex_shrink();
                    }
                    if let Some(color) = background {
                        cell_palette.canvas = gpui::rgb(color).into();
                        cell = cell.bg(gpui::rgb(color));
                    }
                }
                let mut mixed = None;
                let para = book.paragraphs.partition_point(|(i, _)| *i <= start);
                if let Some((begin, format)) =
                    para.checked_sub(1).and_then(|i| book.paragraphs.get(i))
                {
                    let default_size = format.size.unwrap_or(match level {
                        Some(1) => 19.,
                        Some(_) => 16.,
                        None => 14.,
                    });
                    let first = book.runs.partition_point(|(r, _)| r.end <= start);
                    let size = book.runs[first..]
                        .iter()
                        .take_while(|(r, _)| r.start < stop)
                        .filter_map(|(_, s)| s.size)
                        .reduce(f32::max)
                        .or(format.size)
                        .unwrap_or(match level {
                            Some(1) => 19.,
                            Some(_) => 16.,
                            None => 14.,
                        });
                    let line = match format.line {
                        Some(v) if v < 0. => size * 1.25 * (-v),
                        Some(v) => v,
                        None => size * 1.45,
                    }
                    .max(size * 1.1);
                    let indent = if *begin == start {
                        format.first.unwrap_or_default()
                    } else {
                        0.
                    };
                    let left = format.left.unwrap_or_default().max(0.);
                    let indent = indent.max(-left);
                    if indent != 0.
                        || format.tabs.is_some()
                        || book.runs[first..]
                            .iter()
                            .take_while(|(r, _)| r.start < stop)
                            .any(|(_, s)| s.size.unwrap_or(default_size) != size)
                    {
                        mixed = Some((format, indent, default_size));
                    }
                    cell = cell
                        .text_size(px(size * scale))
                        .line_height(px(line * scale))
                        .min_h(px(line * scale))
                        .when(format.align == Some(Align::Center), |d| d.text_center())
                        .when(format.align == Some(Align::Right), |d| d.text_right())
                        .when_some(format.before.filter(|_| *begin == start), |d, v| {
                            d.mt(px(v.max(0.) * scale))
                        })
                        .when_some(format.after, |d, v| d.mb(px(v.max(0.) * scale)))
                        .ml(px(left.min(120.) * scale))
                        .mr(px(format.right.unwrap_or_default().max(0.) * scale));
                }
                let mut pos = start;
                for part in value.split('\u{fffc}') {
                    if pos > start
                        && let Ok(f) = book.figures.binary_search_by_key(&(pos - 3), |f| f.0)
                    {
                        let size = book
                            .figure_sizes
                            .binary_search_by_key(&(pos - 3), |v| v.0)
                            .ok()
                            .map(|i| book.figure_sizes[i].1);
                        cell = cell.child(
                            self.picture(book.figures[f].1, [false; 2], cx)
                                .w_full()
                                .h(px(200. * scale))
                                .when_some(size, |d, [w, h]| {
                                    d.w(px(w.min(1500.) * scale))
                                        .max_w_full()
                                        .h(px(h.min(1500.) * scale))
                                })
                                .object_fit(ObjectFit::Contain),
                        );
                    }
                    if !part.is_empty() {
                        let runs =
                            word_text(part, pos, book, &selected, level.is_some(), cell_palette);
                        if let Some((format, indent, size)) = mixed {
                            let text = word::Paragraph {
                                text: part.to_owned(),
                                runs: runs
                                    .into_iter()
                                    .map(|(r, s)| (r, s.unwrap_or(size)))
                                    .collect(),
                                align: format.align.unwrap_or_default(),
                                indent: px(if pos == start { indent * scale } else { 0. }),
                                spacing: format.line,
                                tabs: format.tabs.clone(),
                                scale,
                                layout: Default::default(),
                            };
                            layouts.push((pos, part.len(), word::Hit::Mixed(text.layout.clone())));
                            cell = cell.child(text);
                        } else {
                            let text = StyledText::new(part.to_owned())
                                .with_runs(runs.into_iter().map(|r| r.0).collect());
                            layouts.push((
                                pos,
                                part.len(),
                                word::Hit::Plain(text.layout().clone()),
                            ));
                            cell = cell.child(text);
                        }
                    }
                    pos += part.len() + 3;
                }
                row = row.child(cell);
                start = stop;
            }
            if pending.is_some_and(|t| t >= at - page.start) {
                anchor = rows.len()
            }
            starts.push(at - page.start);
            rows.push(row);
            at += line.len();
        }
        if pending.is_some() {
            self.scroll.scroll_to_top_of_item(anchor)
        }
        if let Some(&top) = starts.get(self.scroll.logical_scroll_top().0) {
            self.top.set(top)
        }
        let index = move |pos: gpui::Point<gpui::Pixels>| {
            for (start, len, layout) in &layouts {
                let bounds = layout.bounds();
                if pos.y < bounds.top() {
                    return *start;
                }
                if pos.y <= bounds.bottom() && pos.x <= bounds.right() {
                    return start + layout.index(pos).min(*len);
                }
            }
            page.end
        };
        let index = Rc::new(index);
        let down = index.clone();
        let reading = div()
            .id("office-reading")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(if book.slides.is_empty() { 18. } else { 14. }))
            .py(px(12.))
            .when_some(book.paper, |v, paper| {
                let [left, top, right, bottom] = paper.margins;
                let [width, _] = paper.size;
                v.pl(gpui::relative((left / width).min(0.2)))
                    .pr(gpui::relative((right / width).min(0.2)))
                    .pt(px((top * scale).min(96.)))
                    .pb(px((bottom * scale).min(96.)))
                    .bg(p.canvas)
                    .border_x_1()
                    .border_color(p.border)
            })
            .on_scroll_wheel(cx.listener(|v, e: &gpui::ScrollWheelEvent, _, cx| {
                if (e.modifiers.control || cfg!(target_os = "macos") && e.modifiers.platform)
                    && let Some(r) = &mut v.reader
                {
                    let delta = f32::from(e.delta.pixel_delta(theme::ROW).y);
                    if delta != 0. {
                        r.office_zoom(delta.signum() * 0.1);
                        cx.notify();
                    }
                    cx.stop_propagation()
                }
            }))
            .cursor_text()
            .line_height(px(23. * scale))
            .text_size(px(14. * scale))
            .children(rows)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    v.focus.focus(w);
                    if let Some(r) = &mut v.reader {
                        r.head = down(e.position);
                        r.tail = r.head;
                        r.drag = true;
                        cx.notify()
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                if let Some(r) = &mut v.reader
                    && r.drag
                {
                    r.drag = e.pressed_button == Some(MouseButton::Left);
                    if r.drag {
                        r.tail = index(e.position);
                        cx.notify()
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, _| {
                    if let Some(r) = &mut v.reader {
                        r.drag = false
                    }
                }),
            );
        let reading = Preview::content_menu(reading, false, cx);
        // 百分比内边距相对父容器计算. 先限制纸张宽度, 避免宽屏把正文挤成单字列.
        // 滚动容器仍直接包含段落, 保留查找定位和缩放时的行锚点.
        let reading = if let Some(paper) = book.paper {
            div()
                .size_full()
                .max_w(px(paper.size[0] * scale))
                .mx_auto()
                .child(reading)
                .into_any_element()
        } else {
            reading.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.controls(p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .when(book.paper.is_some(), |v| v.bg(p.chrome))
                    .child(reading)
                    .child(
                        div().absolute().inset_0().child(
                            gpui_component::scroll::Scrollbar::vertical(&self.scroll)
                                .scrollbar_show(gpui_component::scroll::ScrollbarShow::Always),
                        ),
                    ),
            )
            .into_any_element()
    }
}
