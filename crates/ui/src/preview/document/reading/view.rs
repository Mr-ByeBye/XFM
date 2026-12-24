use super::*;
use gpui::{Div, Pixels, uniform_list};
use gpui_component::scroll::{Scrollbar, ScrollbarShow};
#[derive(Clone, Copy)]
enum Action {
    Panel(Panel),
    Back,
    Mark,
    Full,
    Step(bool),
    Zoom(f32),
    Font,
    Spacing,
    Paragraph,
    Width,
    Theme,
}
impl Preview {
    fn execute_reading(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(w);
        let (Some(s), Some(r)) = (&mut self.reading, &mut self.reader) else {
            return;
        };
        match action {
            Action::Panel(p) => return self.panel(p, w, cx),
            Action::Step(next) => return self.advance(next, true, cx),
            Action::Back => {
                if let Some(at) = s.history.pop() {
                    self.navigate(at, None, false, cx)
                }
                return;
            }
            Action::Full => return self.toggle_book_fullscreen(w, cx),
            Action::Mark => {
                let at = s.snapshot(r).at;
                if let Some(i) = s.state.marks.iter().position(|m| *m == at) {
                    s.state.marks.remove(i);
                } else if s.state.marks.len() < 512 {
                    s.state.marks.push(at);
                }
            }
            Action::Zoom(delta) => r.office_zoom(delta),
            Action::Font => s.state.font = (s.state.font + 1) % 6,
            Action::Spacing => s.state.spacing = (s.state.spacing + 1) % 3,
            Action::Paragraph => s.state.paragraph = (s.state.paragraph + 1) % 3,
            Action::Width => s.state.width = (s.state.width + 1) % 3,
            Action::Theme => s.state.theme = (s.state.theme + 1) % 4,
        }
        s.state.zoom = r.zoom;
        let top = r.abs_top();
        s.apply(r);
        r.goto(top);
        s.persist(r);
        cx.notify()
    }
}
impl State {
    fn nav_row(
        &self,
        i: usize,
        p: theme::Palette,
        narrow: bool,
        cx: &Context<Preview>,
    ) -> Option<impl IntoElement + use<>> {
        let mut depth = 0;
        let mut branch = None;
        let mut target = None;
        let mut place = None;
        let label = match self.panel {
            Panel::Contents => {
                let id = *self.visible.get(i)?;
                let toc = &self.book.index.toc;
                let e = toc.get(id)?;
                depth = e.depth;
                if toc.get(id + 1).is_some_and(|child| child.depth > depth) {
                    branch = Some(id)
                }
                target = e.target.clone();
                e.label.clone()
            }
            Panel::Marks => {
                let at = *self.state.marks.get(i)?;
                place = Some(at);
                format!("{}  +{}", self.label(at.index), at.offset)
            }
            Panel::Find => {
                let (at, text) = self.search.as_ref()?.hits.get(i)?;
                place = Some(*at);
                text.clone()
            }
            _ => return None,
        };
        let active = target.as_ref().map(|t| t.index).or(place.map(|t| t.index))
            == Some(self.state.at.index);
        let row =
            div()
                .id(("book-row", i))
                .flex()
                .w_full()
                .h(px(26.))
                .items_center()
                .pl(px(4. + depth.min(8) as f32 * 10.))
                .pr(px(12.))
                .cursor_pointer()
                .when(active, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |d| d.bg(p.hover))
                .when_some(branch, |d, id| {
                    d.child(
                        div()
                            .id(("book-fold", id))
                            .w(px(19.))
                            .flex_none()
                            .child(if self.folded.contains(&id) { "+" } else { "-" })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(s) = &mut v.reading {
                                    if !s.folded.insert(id) {
                                        s.folded.remove(&id);
                                    }
                                    s.rows();
                                    cx.notify()
                                }
                            })),
                    )
                })
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(self.panel == Panel::Marks, |d| {
                    d.child(div().id(("remove-mark", i)).px(px(5.)).child("x").on_click(
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            if let (Some(s), Some(r)) = (&mut v.reading, &v.reader)
                                && i < s.state.marks.len()
                            {
                                s.state.marks.remove(i);
                                s.persist(r);
                                cx.notify()
                            }
                        }),
                    ))
                })
                .on_click(cx.listener(move |v, _, w, cx| {
                    v.focus.focus(w);
                    if narrow && let Some(s) = &mut v.reading {
                        s.panel = Panel::None
                    }
                    if let Some(t) = &target {
                        v.target(t.clone(), cx)
                    } else if let Some(at) = place {
                        v.navigate(at, None, true, cx)
                    }
                }));
        Some(row)
    }
    fn sidebar(&self, p: theme::Palette, narrow: bool, cx: &Context<Preview>) -> Div {
        let count = match self.panel {
            Panel::Contents => self.visible.len(),
            Panel::Marks => self.state.marks.len(),
            Panel::Find => self.search.as_ref().map_or(0, |s| s.hits.len()),
            _ => 0,
        };
        let list = uniform_list(
            "book-nav",
            count,
            cx.processor(move |v, range: Range<usize>, _, cx| {
                range
                    .filter_map(|i| v.reading.as_ref()?.nav_row(i, p, narrow, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.list.clone())
        .size_full();
        div()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .flex_none()
            .text_size(px(12.))
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.line)
            .when_else(narrow, |d| d.w_full(), |d| d.w(px(224.)))
            .when_some(
                self.search.as_ref().filter(|_| self.panel == Panel::Find),
                |d, q| {
                    let text = if q.pending {
                        tr("正在加载").to_owned()
                    } else {
                        format!(
                            "{} {}{}   {} {}",
                            tr("匹配"),
                            count,
                            if count == 1000 { "+" } else { "" },
                            tr("跳过"),
                            q.skipped
                        )
                    };
                    d.child(div().p(px(4.)).child(Input::new(&q.field).small()))
                        .child(div().px(px(6.)).child(text))
                },
            )
            .when(count == 0 && self.panel == Panel::Marks, |d| {
                d.child(div().p(px(8.)).child(tr("暂无书签")))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(list)
                    .child(div().absolute().inset_0().child(
                        Scrollbar::vertical(&self.list).scrollbar_show(ScrollbarShow::Always),
                    )),
            )
    }
    pub(in crate::preview) fn view(
        &self,
        r: &Reader,
        p: theme::Palette,
        width: Pixels,
        cx: &mut Context<Preview>,
    ) -> impl IntoElement + use<> {
        self.persist(r);
        let narrow = width < px(570.);
        let side = matches!(self.panel, Panel::Contents | Panel::Marks | Panel::Find);
        let row = || {
            div()
                .flex()
                .w_full()
                .items_center()
                .flex_none()
                .h(px(28.))
                .px(px(4.))
                .gap(px(2.))
                .bg(p.chrome)
                .text_size(px(12.))
                .overflow_hidden()
        };
        let button =
            |id: &'static str, label: String, tip: &'static str, action: Action, active: bool| {
                div()
                    .id(id)
                    .flex()
                    .flex_none()
                    .justify_center()
                    .items_center()
                    .min_w(px(21.))
                    .px(px(4.))
                    .h(px(22.))
                    .rounded(theme::RADIUS)
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.selected).text_color(p.accent))
                    .hover(move |d| d.bg(p.hover).text_color(p.accent))
                    .child(label)
                    .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                    .on_click(cx.listener(move |v, _, w, cx| v.execute_reading(action, w, cx)))
            };
        let panel = |id, label: &'static str, kind| {
            button(
                id,
                tr(label).to_owned(),
                label,
                Action::Panel(kind),
                self.panel == kind,
            )
        };
        let info = &self.book.index;
        let header = row()
            .child(panel("book-toc", "目录", Panel::Contents))
            .child(div().flex_1().min_w_0().truncate().child(format!(
                "{}  {}",
                info.title,
                info.authors.join(", ")
            )))
            .child(panel("book-find", "查找", Panel::Find))
            .child(button(
                "book-style",
                "Aa".into(),
                "阅读设置",
                Action::Panel(Panel::Style),
                self.panel == Panel::Style,
            ))
            .child(panel("book-marks", "书签", Panel::Marks))
            .child(button(
                "book-add",
                if self.state.marks.contains(&self.snapshot(r).at) {
                    "-"
                } else {
                    "+"
                }
                .into(),
                "切换当前位置书签",
                Action::Mark,
                false,
            ))
            .child(button(
                "book-full",
                "F11".into(),
                "全屏",
                Action::Full,
                false,
            ));
        let mut paper = match self.state.theme {
            1 | 3 => theme::Palette::new(false),
            2 => theme::Palette::new(true),
            _ => p,
        };
        if self.state.theme == 3 {
            paper.canvas = gpui::rgb(0xeee6cb).into();
            paper.text = gpui::rgb(0x44392b).into()
        }
        let current = self.state.at.index;
        let progress = if current == info.count {
            tr("封面").to_owned()
        } else {
            format!("{} / {}", current + 1, info.count)
        };
        let footer = row()
            .when(!self.history.is_empty(), |d| {
                d.child(button(
                    "book-back",
                    tr("返回").into(),
                    "返回",
                    Action::Back,
                    false,
                ))
            })
            .child(button(
                "book-prev",
                tr("上一章").into(),
                "上一章",
                Action::Step(false),
                false,
            ))
            .child(div().flex_1().min_w_0().truncate().child(self.info(r)))
            .child(progress)
            .child(button(
                "book-next",
                tr("下一章").into(),
                "下一章",
                Action::Step(true),
                false,
            ));
        div()
            .flex()
            .flex_col()
            .size_full()
            .text_color(p.text)
            .child(header)
            .when(self.panel == Panel::Style, |d| {
                let font = super::super::book::reading_font(self.state.font).unwrap_or_default();
                let theme = ["跟随系统", "浅色", "深色", "护眼"][self.state.theme as usize];
                d.child(
                    row()
                        .flex_wrap()
                        .h_auto()
                        .child(button(
                            "book-minus",
                            "-".into(),
                            "缩小",
                            Action::Zoom(-0.1),
                            false,
                        ))
                        .child(button(
                            "book-reset",
                            format!("{:.0}%", r.zoom * 100.),
                            "重置缩放",
                            Action::Zoom(0.),
                            false,
                        ))
                        .child(button(
                            "book-plus",
                            "+".into(),
                            "放大",
                            Action::Zoom(0.1),
                            false,
                        ))
                        .child(button(
                            "book-font",
                            if self.state.font == 0 {
                                tr("系统字体")
                            } else {
                                font
                            }
                            .into(),
                            "字体",
                            Action::Font,
                            false,
                        ))
                        .child(button(
                            "book-line",
                            format!("{} {}", tr("行距"), self.state.spacing + 1),
                            "行距",
                            Action::Spacing,
                            false,
                        ))
                        .child(button(
                            "book-para",
                            format!("{} {}", tr("段距"), self.state.paragraph + 1),
                            "段距",
                            Action::Paragraph,
                            false,
                        ))
                        .child(button(
                            "book-width",
                            format!("{} {}", tr("阅读宽度"), self.state.width + 1),
                            "阅读宽度",
                            Action::Width,
                            false,
                        ))
                        .child(button(
                            "book-theme",
                            tr(theme).into(),
                            "阅读背景",
                            Action::Theme,
                            false,
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .when(side, |d| d.child(self.sidebar(p, narrow, cx)))
                    .when(!side || !narrow, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .bg(paper.canvas)
                                .text_color(paper.text)
                                .child(r.view(paper, false, (false, false), cx)),
                        )
                    }),
            )
            .child(footer)
    }
}
