mod book;
mod live;
mod markdown;
use super::{Preview, theme};
use gpui::{
    ClipboardItem, Context, FontStyle, FontWeight, HighlightStyle, MouseButton, MouseDownEvent,
    MouseMoveEvent, ScrollHandle, SharedString, StyledText, div, prelude::*, px,
};
use std::{cell::Cell, ops::Range, rc::Rc};

#[derive(Default, Clone, Copy)]
pub(crate) struct Position {
    zoom: f32,
    source: bool,
    page: usize,
    top: usize,
    live: live::Resume,
}
use xfm_preview::document::{Document, Ink, Text};

pub(super) struct Reader {
    layout_width: Rc<Cell<f32>>,
    pub(super) reading_slides: bool,
    zoom: f32,
    doc: Document,
    pictures: book::Photos,
    live: Option<live::Live>,
    prompt: Option<live::Prompt>,
    note: Option<&'static str>,
    source: bool,
    page: usize,
    head: usize,
    tail: usize,
    drag: bool,
    scroll: ScrollHandle,
    top: Rc<Cell<usize>>,
    restore: Rc<Cell<Option<usize>>>,
    flat_width: Rc<Cell<Option<gpui::Pixels>>>,
}
impl Reader {
    pub(super) fn new(doc: Document) -> Self {
        Self {
            layout_width: Default::default(),
            reading_slides: false,
            zoom: 1.,
            pictures: Default::default(),
            doc,
            live: None,
            prompt: None,
            note: None,
            source: false,
            page: 0,
            head: 0,
            tail: 0,
            drag: false,
            scroll: ScrollHandle::new(),
            top: Default::default(),
            restore: Default::default(),
            flat_width: Default::default(),
        }
    }
    #[cfg(all(test, windows))]
    pub(super) fn probe_body(&self) -> &str {
        &self.text().body
    }

    pub(super) fn position(&self) -> Position {
        Position {
            zoom: self.zoom,
            source: self.source,
            page: self.page,
            top: self.live.as_ref().map_or(0, |s| s.start)
                + self
                    .restore
                    .get()
                    .filter(|at| *at != usize::MAX)
                    .unwrap_or_else(|| self.top.get()),
            live: self.live.as_ref().map_or_else(Default::default, |s| s.mode),
        }
    }
    pub(super) fn restore(&mut self, pos: Position) {
        if pos.zoom > 0. {
            self.zoom = pos.zoom;
        }
        self.source = pos.source && self.doc.has_formatted();
        self.page = pos.page.min(self.text().pages.len().saturating_sub(1));
        self.restore.set((pos.top > 0).then_some(pos.top));
        self.clear_selection();
        self.scroll = ScrollHandle::new();
    }
    pub(super) fn compare_doc(&self) -> Document {
        self.doc.clone()
    }
    pub(super) fn comparison(&self) -> (usize, f32, ScrollHandle) {
        (self.page, self.zoom, self.scroll.clone())
    }
    pub(super) fn follow(&mut self, page: usize, zoom: f32) {
        let page = page.min(self.text().pages.len().saturating_sub(1));
        if self.page != page {
            self.page = page;
            self.scroll = ScrollHandle::new();
            self.head = 0;
            self.tail = 0;
            self.drag = false;
            self.top.set(0);
            self.restore.set(None);
        }
        self.zoom = zoom;
    }
    fn text(&self) -> &Text {
        self.doc.text(self.source)
    }
    pub(super) fn clear_selection(&mut self) {
        self.drag = false;
        self.tail = self.head;
        if let Some(s) = &mut self.live {
            s.clear();
        }
    }

    pub(super) fn selected(&self) -> bool {
        !self.range().is_empty()
    }
    fn range(&self) -> Range<usize> {
        self.head.min(self.tail)..self.head.max(self.tail)
    }
    pub(super) fn info(&self) -> String {
        if let Some(s) = &self.live {
            return s.status();
        }
        if let Some(note) = self.note {
            return xfm_core::tr(note).to_owned();
        }
        let mut s = self.doc.label().to_owned();
        if self.text().pages.len() > 1 {
            s.push_str(&format!("  {}/{}", self.page + 1, self.text().pages.len()));
        }
        if self.text().body.is_empty() {
            s.push_str(xfm_core::tr("  空文件"));
        }
        s
    }
    pub(super) fn actions(&self) -> Vec<&'static str> {
        let mut labels = vec![];
        if let Some(s) = &self.live
            && s.mode.flat
        {
            if s.start > 0 {
                labels.push("上段");
            }
            if !s.last {
                labels.push("下段");
            }
        }
        if self.text().pages.len() > 1 {
            labels.extend(["上页", "下页"]);
        }
        if self.doc.has_formatted() {
            labels.push(if self.source {
                "排版"
            } else if self.doc.book().is_some() {
                "文本"
            } else {
                "源码"
            });
        }
        labels.push("复制");
        labels
    }
    pub(super) fn action(&mut self, label: &str, cx: &mut Context<Preview>) {
        if self.live.is_some() {
            self.live_action(label, cx);
            return;
        }
        match label {
            "复制" => {
                let body = &self.text().body;
                let range = self.range();
                if !body.is_empty() {
                    let copied: String = if range.is_empty() {
                        body.clone()
                    } else {
                        body[range].into()
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        if self.doc.book().is_some() {
                            copied.replace('\u{fffc}', "")
                        } else {
                            copied
                        },
                    ));
                }
                return;
            }
            "全选" => {
                self.head = 0;
                self.tail = self.text().body.len();
                cx.notify();
                return;
            }
            "首页" => self.page = 0,
            "末页" => self.page = self.text().pages.len() - 1,
            "上页" => self.page = self.page.saturating_sub(1),
            "下页" => self.page = (self.page + 1).min(self.text().pages.len() - 1),
            "文本" | "源码" | "排版" => {
                self.source = !self.source;
                self.page = 0;
            }
            _ => return,
        }
        self.drag = false;
        self.head = 0;
        self.tail = 0;
        self.top.set(0);
        self.note = None;
        self.restore.set((label == "末页").then_some(usize::MAX));
        self.scroll = ScrollHandle::new();
        cx.notify();
    }
    pub(super) fn office_scale(&self) -> Option<f32> {
        (!self.source && self.doc.book().is_some()).then_some(self.zoom)
    }
    pub(super) fn office_zoom(&mut self, delta: f32) {
        self.zoom = if delta == 0. {
            1.
        } else {
            ((self.zoom + delta).clamp(0.5, 3.) * 100.).round() / 100.
        };
        self.restore.set(Some(self.top.get()));
    }
    pub(super) fn has_layouts(&self) -> bool {
        !self.source && self.doc.book().is_some_and(|b| !b.layouts.is_empty())
    }
    fn slides(&self) -> bool {
        !self.source && self.doc.book().is_some_and(|b| !b.slides.is_empty())
    }
    fn is_source(&self) -> bool {
        self.doc.is_source(self.source)
    }
    fn selectable(
        reading: gpui::Stateful<gpui::Div>,
        index: impl Fn(gpui::Point<gpui::Pixels>) -> usize + Clone + 'static,
        cx: &mut Context<Preview>,
    ) -> gpui::Stateful<gpui::Div> {
        let down = index.clone();
        reading
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, win, cx| {
                    if this.live_text() || cfg!(windows) {
                        win.prevent_default();
                        this.focus.focus(win);
                    } else if this.pane.is_some() {
                        win.prevent_default();
                        this.return_to_list(win, cx);
                    }
                    if let Some(r) = &mut this.reader {
                        r.clear_selection();
                        r.head = down(e.position);
                        r.tail = r.head;
                        r.drag = true;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, win, cx| {
                if let Some(r) = &mut this.reader
                    && r.drag
                {
                    r.drag = e.pressed_button == Some(MouseButton::Left);
                    if r.drag {
                        r.tail = index(e.position);
                        if this.pane.is_some() && r.head != r.tail {
                            this.focus.focus(win);
                        }
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(r) = &mut this.reader {
                        r.drag = false;
                    }
                }),
            )
    }
    pub(super) fn view(
        &self,
        p: theme::Palette,
        continuous: bool,
        numbers: super::LineNumbers,
        cx: &mut Context<Preview>,
    ) -> impl IntoElement + use<> {
        if !self.source
            && let Some(book) = self.doc.book()
        {
            return self.book_view(book, continuous, p, cx).into_any_element();
        }
        let page = self.text().pages[self.page].range.clone();

        let numbered = if self.is_source() {
            numbers.code
        } else {
            numbers.document
        };
        let mut styles = Vec::new();
        let base = self.live.as_ref().map_or(0, |s| s.start);
        let flat = self.live.as_ref().is_some_and(|s| s.mode.flat);
        let selected = self.range();
        let selection = selected.start.saturating_sub(base)..selected.end.saturating_sub(base);
        let mut add = |range: Range<usize>, ink: Ink| {
            let mut style = HighlightStyle::default();
            match ink {
                Ink::Heading | Ink::Strong => {
                    style.font_weight = Some(FontWeight::BOLD);
                    if matches!(ink, Ink::Heading) {
                        style.color = Some(p.accent);
                    }
                }
                Ink::Italic => style.font_style = Some(FontStyle::Italic),
                Ink::Code => {
                    style.background_color = Some(p.hover);
                    style.color = Some(p.accent);
                }
                Ink::Comment => style.color = Some(p.muted),
                Ink::Value => style.color = Some(p.folder),
                Ink::String => style.color = Some(p.image),
                Ink::Keyword => style.color = Some(p.accent),
                _ => {}
            }
            let mut start = range.start.max(page.start);
            let end = range.end.min(page.end);
            for boundary in [selection.start.min(end), selection.end.min(end), end] {
                if boundary <= start {
                    continue;
                }
                let selected = selection.contains(&start);
                if selected || !matches!(ink, Ink::Plain) {
                    let mut mark = style;
                    if selected {
                        mark.background_color = Some(p.selected);
                    }
                    styles.push((start - page.start..boundary - page.start, mark));
                }
                start = boundary;
            }
        };
        let text = self.text();
        let first = text
            .runs
            .partition_point(|run| run.range().end <= page.start);
        let mut last = page.start;
        for run in &text.runs[first..] {
            let r = run.range();
            if r.start >= page.end {
                break;
            }
            add(last..r.start, Ink::Plain);
            add(r.clone(), run.ink);
            last = r.end;
        }
        add(last..page.end, Ink::Plain);
        let body: SharedString = text.body[page.clone()].to_owned().into();
        if markdown::structured(text, &page) {
            return self
                .markdown_page(p, numbered, &styles, cx)
                .into_any_element();
        }
        let styled = StyledText::new(body.clone()).with_highlights(styles);
        let layout = styled.layout().clone();
        // 两个视口的折行不同. 用首行的字节位置换算新滚动偏移, 不复制原像素值.
        let anchor = {
            let lines = layout.clone();
            let top = self.top.clone();
            let restore = self.restore.clone();
            let flat_width = self.flat_width.clone();
            let owner = cx.weak_entity();
            let scroll = self.scroll.clone();
            let value = body.clone();
            gpui::canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if value.is_empty() {
                        restore.take();
                        return;
                    }
                    let bounds = lines.bounds();
                    let mask = window.content_mask().bounds;
                    if flat && flat_width.get().is_none() {
                        // 禁用换行时 GPUI 允许字形溢出元素. 用排版后的实际字宽确定
                        // 可滚动范围, 下一帧再定位查找结果. 每段仅测量一次.
                        let width = std::iter::once(0)
                            .chain(value.match_indices('\n').map(|(at, _)| at + 1))
                            .filter_map(|at| {
                                lines.line_layout_for_index(at).map(|line| line.width())
                            })
                            .max()
                            .unwrap_or_default();
                        flat_width.set(Some(width));
                        window.on_next_frame(move |_, cx| {
                            let _ = owner.update(cx, |_, cx| cx.notify());
                        });
                        return;
                    }
                    if let Some(idx) = restore.take() {
                        let pos = lines
                            .position_for_index(value.floor_char_boundary(idx.min(value.len())))
                            .unwrap_or_else(|| gpui::point(bounds.left(), bounds.bottom()));
                        let x = if flat && pos.x - bounds.left() > mask.size.width - px(90.) {
                            (bounds.left() - pos.x + px(40.)).min(px(0.))
                        } else {
                            scroll.offset().x
                        };
                        let y = if idx == usize::MAX {
                            -scroll.max_offset().height
                        } else {
                            bounds.top() - pos.y - if idx == 0 { px(0.) } else { px(16.) }
                        };
                        scroll.set_offset(gpui::point(x, y));
                        window.on_next_frame(|win, _| win.refresh());
                        top.set(idx.min(value.len()));
                    } else {
                        let pos = gpui::point(
                            if flat {
                                bounds.left().max(mask.left())
                            } else {
                                bounds.left()
                            },
                            mask.top() + px(16.),
                        );
                        let at = lines
                            .index_for_position(pos)
                            .unwrap_or_else(|i| i)
                            .min(value.len());
                        top.set(value.floor_char_boundary(at));
                    }
                },
            )
            .absolute()
            .size_full()
        };
        let first = self.text().pages[self.page].first_line;
        let width = if numbered {
            let digits = (first + body.matches('\n').count())
                .to_string()
                .len()
                .max(3);
            px((digits * 8 + 14) as f32)
        } else {
            px(0.)
        };
        let gutter = numbered.then(|| {
            let text = body.clone();
            let lines = layout.clone();
            // 使用正文的实际折行布局, 行号不进入选区或剪贴板. 仅绘制视口内的逻辑行
            let layer = gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    if text.is_empty() {
                        return;
                    }
                    let mask = window.content_mask().bounds;
                    let height = lines.line_height();
                    let top = gpui::point(lines.bounds().left(), mask.top());
                    let offset = lines
                        .index_for_position(top)
                        .unwrap_or_else(|i| i)
                        .min(text.len());
                    let offset = text.floor_char_boundary(offset);
                    let start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
                    let initial = first + text[..start].matches('\n').count();
                    let mut byte = start;
                    let mut style = window.text_style();
                    style.color = p.muted;
                    for (number, line) in (initial..).zip(text[start..].split_inclusive('\n')) {
                        let Some(pos) = lines.position_for_index(byte) else {
                            break;
                        };
                        if pos.y >= mask.bottom() {
                            break;
                        }
                        if pos.y + height > mask.top() {
                            let label = number.to_string();
                            let run = style.to_run(label.len());
                            let glyphs = window.text_system().shape_line(
                                label.into(),
                                px(12.),
                                &[run],
                                None,
                            );
                            let origin = gpui::point(bounds.right() - px(9.) - glyphs.width, pos.y);
                            if let Err(err) = glyphs.paint(origin, height, window, cx) {
                                eprintln!("预览行号绘制失败: {err}");
                                break;
                            }
                        }
                        byte += line.len();
                    }
                },
            )
            .size_full();
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(width)
                .border_r_1()
                .border_color(p.border)
                .font_family(if cfg!(target_os = "macos") {
                    "Menlo"
                } else {
                    "Consolas"
                })
                .child(layer)
        });
        let index = move |pos| {
            base + page.start
                + body.floor_char_boundary(
                    layout
                        .index_for_position(pos)
                        .unwrap_or_else(|i| i)
                        .min(body.len()),
                )
        };

        let reading = div()
            .id("preview-reading")
            .size_full()
            .when_else(flat, |d| d.overflow_scroll(), |d| d.overflow_y_scroll())
            .when(self.live.is_some(), |d| {
                d.on_scroll_wheel(cx.listener(|this, _, win, cx| this.after_text_scroll(win, cx)))
            })
            .track_scroll(&self.scroll)
            .p(px(16.))
            .cursor_text()
            .line_height(px(22.))
            .text_size(px(14.))
            .when(self.is_source(), |d| {
                d.font_family(if cfg!(target_os = "macos") {
                    "Menlo"
                } else {
                    "Consolas"
                })
            });
        let reading = Self::selectable(reading, index, cx).child(
            div()
                .relative()
                .when_else(
                    flat,
                    |d| {
                        d.min_w_full()
                            .whitespace_nowrap()
                            .when_some(self.flat_width.get(), |d, w| d.w(w + width + px(16.)))
                    },
                    |d| d.w_full().whitespace_normal(),
                )
                .when(numbered, |d| d.pl(width + px(12.)))
                .child(styled)
                .child(anchor)
                .children(gutter),
        );

        let reading = Preview::content_menu(reading, false, cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.controls(p, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(reading)
                    .child(
                        div().absolute().inset_0().child(
                            gpui_component::scroll::Scrollbar::vertical(&self.scroll)
                                .scrollbar_show(gpui_component::scroll::ScrollbarShow::Always),
                        ),
                    ),
            )
            .when(flat, |d| {
                use gpui_component::scroll::{Scrollbar, ScrollbarShow};
                d.child(div().relative().w_full().h(px(12.)).flex_none().child(
                    Scrollbar::horizontal(&self.scroll).scrollbar_show(ScrollbarShow::Always),
                ))
            })
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn office_scale_is_bounded_resettable_and_preserved() {
        let mut r = Reader::new(Document::parse("txt", b"hello").unwrap());
        r.office_zoom(2.5);
        assert_eq!(r.zoom, 3.);
        let saved = r.position();
        r.office_zoom(-3.);
        assert_eq!(r.zoom, 0.5);
        r.restore(saved);
        assert_eq!(r.zoom, 3.);
        r.office_zoom(0.);
        assert_eq!(r.zoom, 1.);
        assert_eq!(r.office_scale(), None);
    }
    #[test]
    fn numbering_follows_document_mode_without_changing_contents() {
        let body = "# 测试\n\n正文";
        let mut md = Reader::new(Document::parse("md", body.as_bytes()).unwrap());
        assert!(!md.is_source());
        md.source = true;
        assert!(md.is_source());
        assert_eq!(md.text().body, body);
        assert!(Reader::new(Document::parse("rs", b"fn hello() {}").unwrap()).is_source());
        assert!(!Reader::new(Document::parse("txt", b"abc").unwrap()).is_source());
        assert!(Reader::new(Document::parse("md", &vec![b'x'; 129 * 1024]).unwrap()).is_source());
    }
}
