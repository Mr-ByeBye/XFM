use super::*;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};

fn row(p: theme::Palette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .flex_none()
        .w_full()
        .h(px(28.))
        .px(px(4.))
        .gap(px(3.))
        .overflow_hidden()
        .text_size(px(12.))
        .bg(p.chrome)
        .border_b_1()
        .border_color(p.border)
}

fn button(id: &'static str, tip: &'static str, p: theme::Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(px(22.))
        .px(px(4.))
        .cursor_pointer()
        .rounded(theme::RADIUS)
        .hover(move |d| d.bg(p.hover))
        .tooltip(move |win, cx| Tooltip::new(tr(tip)).build(win, cx))
}

// 很长或有大量换行的单元格按段排版, 复制仍以原有完整内容为准
fn segments(mut text: &str) -> Vec<&str> {
    let mut pages = Vec::new();
    while !text.is_empty() {
        let mut end = text.floor_char_boundary(text.len().min(8192));
        if let Some((n, _)) = text[..end].match_indices('\n').nth(127) {
            end = n + 1;
        }
        pages.push(&text[..end]);
        text = &text[end..];
    }
    pages
}

impl Table {
    pub(in crate::preview) fn view(
        &mut self,
        p: theme::Palette,
        height: f32,
        cx: &mut Context<Preview>,
    ) -> gpui::Div {
        let view = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden();
        let Some(g) = &mut self.grid else {
            return view
                .justify_center()
                .items_center()
                .px(theme::INSET)
                .text_center()
                .text_color(p.muted)
                .child(tr(if self.loading.is_some() {
                    "正在加载"
                } else {
                    "无法读取此工作表, 内容可能损坏或超出预览限制"
                }));
        };
        let cursor = g.state.cursor;
        let (a, b) = selection(&g.sheet, &g.state);
        let label = if a == b {
            address(a)
        } else {
            format!("{}:{}", address(a), address(b))
        };
        let value = g.sheet.formulas.get(&cursor).map_or_else(
            || g.sheet.cells.get(&cursor).map_or("", |c| c.text.as_str()),
            String::as_str,
        );
        let line = value.lines().next().unwrap_or_default();
        let cutoff = line.floor_char_boundary(line.len().min(512));
        let short = format!(
            "{}{}",
            &line[..cutoff],
            if cutoff < value.len() { "..." } else { "" }
        );
        let toggle = cx.listener(|this: &mut Preview, _: &gpui::ClickEvent, win, cx| {
            if let Some(t) = &mut this.table {
                t.pos.expanded = !t.pos.expanded;
                this.focus.focus(win);
                cx.notify();
            }
        });
        let header = row(p)
            .child(
                button("cell-address", "跳到单元格 (Ctrl+G)", p)
                    .text_color(p.accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .max_w(px(115.))
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(|this, _, win, cx| this.table_prompt(true, win, cx))),
            )
            .child(div().w(px(1.)).h(px(15.)).flex_none().bg(p.border))
            .child(
                div()
                    .id("cell-text")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .h_full()
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .tooltip(|win, cx| {
                        Tooltip::new(tr("展开或收起单元格内容 (Enter)")).build(win, cx)
                    })
                    .child(div().flex_1().min_w_0().truncate().child(short))
                    .child(
                        icon(if self.pos.expanded { "up" } else { "down" })
                            .size(px(12.))
                            .text_color(p.muted),
                    )
                    .on_click(toggle),
            )
            .when(self.book.is_none(), |d| {
                d.child(
                    button("cell-find", "在当前表中查找 (Ctrl+F)", p)
                        .child(icon("search").size(px(14.)))
                        .on_click(
                            cx.listener(|this, _, win, cx| this.table_prompt(false, win, cx)),
                        ),
                )
            })
            .child(
                button("cell-copy", "复制选区 (Ctrl+C)", p)
                    .child(icon("copy").size(px(14.)))
                    .on_click(cx.listener(|this, _, win, cx| {
                        this.focus.focus(win);
                        this.copy_cells(win, cx);
                    })),
            );
        let tight = height < 132. && self.prompt.is_some();
        let mut view = view.when(!tight, |d| d.child(header));
        if self.pos.expanded && !value.is_empty() && !tight {
            let pages = segments(value);
            let index = self.pos.index;
            let page = self
                .pos
                .page
                .filter(|&(i, c, _)| i == index && c == cursor)
                .map_or(0, |(_, _, n)| n.min(pages.len() - 1));
            if pages.len() > 1 {
                let go = |id: &'static str, label: &'static str, n: usize| {
                    button(id, label, p).child(tr(label)).on_click(cx.listener(
                        move |this, _, win, cx| {
                            if let Some(t) = &mut this.table {
                                t.pos.page = Some((index, cursor, n));
                                this.focus.focus(win);
                                cx.notify();
                            }
                        },
                    ))
                };
                view = view.child(
                    row(p)
                        .child(go("cell-part-prev", "上段", page.saturating_sub(1)))
                        .child(format!("{}/{}", page + 1, pages.len()))
                        .child(go(
                            "cell-part-next",
                            "下段",
                            (page + 1).min(pages.len() - 1),
                        )),
                );
            }
            view = view.child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "cell-{index}-{}-{}-{page}",
                        cursor.0, cursor.1
                    )))
                    .w_full()
                    .flex_shrink_0()
                    .max_h(px((height * 0.35).clamp(40., 150.)))
                    .overflow_y_scroll()
                    .bg(p.canvas)
                    .border_b_1()
                    .border_color(p.border)
                    .px(theme::GAP)
                    .py(px(4.))
                    .line_height(px(18.))
                    .whitespace_normal()
                    .child(pages[page].to_owned()),
            );
        }
        if let Some(prompt) = &self.prompt {
            let jump = prompt.jump;
            let multi = !jump && self.book.as_ref().is_some_and(|b| b.names().len() > 1);
            let partial = prompt.matches.as_ref().is_some_and(|m| m.partial);
            let prev = button("table-prev", "上一个匹配项", p)
                .child("↑")
                .on_click(cx.listener(|this, _, w, cx| this.table_submit(true, w, cx)));
            let next = button("table-next", if jump { "跳转" } else { "下一个匹配项" }, p)
                .child(if jump { tr("跳转") } else { "↓" })
                .on_click(cx.listener(|this, _, w, cx| this.table_submit(false, w, cx)));
            view = view.child(
                row(p)
                    .when(multi, |d| {
                        let label = if prompt.workbook {
                            "工作簿"
                        } else {
                            "当前表"
                        };
                        d.child(
                            button(
                                "sheet-find-scope",
                                "切换查找范围, 仅查找可见单元格, 按当前表计数",
                                p,
                            )
                            .when(prompt.workbook, |b| b.bg(p.selected).text_color(p.accent))
                            .child(tr(label))
                            .on_click(cx.listener(|this, _, w, cx| this.table_scope(w, cx))),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .capture_action(cx.listener(
                                |this, _: &gpui_component::input::Search, w, cx| {
                                    this.table_prompt(false, w, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .child(Input::new(&prompt.field).small()),
                    )
                    .when(!jump, |d| {
                        d.child(
                            div()
                                .id("sheet-find-count")
                                .text_color(if partial { p.error } else { p.muted })
                                .child(prompt.count())
                                .tooltip(move |win, cx| {
                                    Tooltip::new(tr(if partial {
                                        "当前表匹配数, 部分内容无法读取或超出预览范围"
                                    } else {
                                        "当前表匹配数"
                                    }))
                                    .build(win, cx)
                                }),
                        )
                        .child(prev)
                    })
                    .child(next)
                    .child(button("cell-dismiss", "关闭", p).child("×").on_click(
                        cx.listener(move |this, _, w, cx| this.table_prompt(jump, w, cx)),
                    )),
            );
        }
        view.child(g.render(p, cx))
    }

    pub(in crate::preview) fn bar(
        &self,
        p: theme::Palette,
        width: f32,
        cx: &mut Context<Preview>,
    ) -> gpui::Div {
        let mut bar = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .overflow_hidden()
            .text_size(px(12.));
        let compact = width < 450.;
        let partial = self.grid.as_ref().is_some_and(|g| g.sheet.partial);
        if let Some(book) = &self.book {
            let index = self.pos.index;
            let count = book.names().len();
            let button_count = if compact {
                0
            } else {
                ((width - 225.) / 102.).floor() as usize
            };
            let show_dropdown = count > button_count;
            if show_dropdown {
                let owner = cx.weak_entity();
                let source = Arc::downgrade(book);
                let current = book.names().get(index).map_or("", String::as_str);
                let mut text = format!("{}/{}", index + 1, count);
                if compact {
                    let n = if width < 255. || partial { 3 } else { 6 };
                    text = format!(
                        "{}{}  {text}",
                        current.chars().take(n).collect::<String>(),
                        if current.chars().count() > n {
                            "..."
                        } else {
                            ""
                        }
                    );
                }
                let drop = Button::new("table-sheets")
                    .xsmall()
                    .ghost()
                    .label(text)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu.max_h(px(290.)).max_w(px(340.)).scrollable(true);
                        if let Some(book) = source.upgrade() {
                            for (i, name) in book.names().iter().enumerate() {
                                let view = owner.clone();
                                let weak = source.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(name.clone())
                                        .checked(i == index)
                                        .on_click(move |_, win, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                if let Some(t) = &mut this.table
                                                    && t.book.as_ref().is_some_and(|b| {
                                                        std::ptr::eq(weak.as_ptr(), Arc::as_ptr(b))
                                                    })
                                                {
                                                    this.focus.focus(win);
                                                    if i != t.pos.index || t.grid.is_none() {
                                                        t.switch(i, cx);
                                                    }
                                                }
                                            });
                                        }),
                                );
                            }
                        }
                        menu
                    });
                bar = bar.child(drop);
            }
            if !compact {
                let limit = button_count
                    .saturating_sub(usize::from(show_dropdown))
                    .max(1);
                let start = index
                    .saturating_sub(limit / 2)
                    .min(count.saturating_sub(limit));
                for (i, name) in book.names().iter().enumerate().skip(start).take(limit) {
                    let tip = name.clone();
                    bar = bar.child(
                        div()
                            .id(("sheet-tab", i))
                            .cursor_pointer()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .max_w(px(94.))
                            .h(px(25.))
                            .px(theme::GAP)
                            .border_b_2()
                            .border_color(if i == index { p.accent } else { p.chrome })
                            .when(i == index, |d| {
                                d.bg(p.canvas)
                                    .text_color(p.accent)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .hover(move |d| d.bg(p.hover))
                            .child(div().truncate().child(name.clone()))
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.focus.focus(w);
                                if let Some(t) = &mut this.table
                                    && (i != t.pos.index || t.grid.is_none())
                                {
                                    t.switch(i, cx);
                                }
                            })),
                    );
                }
            }
        } else {
            bar = bar.child(
                button("table-raw", "切换到原文", p)
                    .child(tr("原文"))
                    .text_color(p.accent)
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_raw(w, cx))),
            );
            if width >= 320. && !partial {
                bar = bar.child(div().text_color(p.muted).child(self.codec.clone()));
            }
        }
        if let Some(grid) = &self.grid {
            let s = &grid.sheet;
            let caption = if s.partial {
                tr("部分预览").to_owned()
            } else if s.rows == 0 || s.cols == 0 {
                tr("空表").to_owned()
            } else {
                format!("{} × {}", s.rows, s.cols)
            };
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px(px(3.))
                    .text_right()
                    .text_color(if partial { p.error } else { p.muted })
                    .child(caption)
                    .id("table-count")
                    .tooltip(move |w, cx| {
                        Tooltip::new(tr(if partial {
                            "文件不完整, 格式异常或超出预览范围"
                        } else {
                            "行数 × 列数"
                        }))
                        .build(w, cx)
                    }),
            );
            if self.book.is_some() {
                return bar;
            }
            let zoom = |id: &'static str, tip: &'static str, label: String, change: f32| {
                button(id, tip, p)
                    .child(label)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.focus.focus(w);
                        if let Some(g) = this.table.as_mut().and_then(|t| t.grid.as_mut()) {
                            g.zoom(if change == 0. {
                                1.
                            } else {
                                g.state.zoom + change
                            });
                            cx.notify();
                        }
                    }))
            };
            bar = bar
                .when(width >= 300., |d| {
                    d.child(zoom("sheet-minus", "缩小", "-".into(), -0.1))
                })
                .child(zoom(
                    "sheet-reset",
                    "重置缩放 (Ctrl+0)",
                    format!("{:.0}%", grid.state.zoom * 100.),
                    0.,
                ))
                .when(width >= 300., |d| {
                    d.child(zoom("sheet-plus", "放大", "+".into(), 0.1))
                });
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expanded_multiline_cells_have_bounded_pages_without_cutting_utf8() {
        let value = format!("{}{}", "中".repeat(10_000), "\n".repeat(90_000));
        let pages = segments(&value);
        assert_eq!(pages.concat(), value);
        assert!(
            pages
                .iter()
                .all(|s| s.len() <= 8192 && s.lines().count() <= 128)
        );
    }
}
