use super::*;
use crate::icons::icon;
struct Ghost(SortKey, theme::Palette);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().bg(self.1.header).p_1().child(column_label(self.0))
    }
}
#[derive(Clone)]
struct Move(SortKey);
impl Form {
    fn toggle(&mut self, k: SortKey, w: &mut Window, cx: &mut Context<Self>) {
        if k == Name {
            return;
        }
        let cols = &mut self.rule.view.columns;
        let old = cols.iter().any(|c| c.key == k);
        if old {
            cols.retain(|c| c.key != k)
        } else {
            cols.push(DetailColumn {
                key: k,
                width: None,
            })
        }
        if k == Tags {
            self.rule.options.tag_column = Some(!old)
        }
        self.choose(if old { Name } else { k }, w, cx)
    }
    pub(super) fn columns(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let list = |id, i: usize| {
            div()
                .id(id)
                .size_full()
                .pr(px(10.))
                .track_scroll(&self.scroll[i])
                .overflow_y_scroll()
        };
        let wrap = |d: gpui::Stateful<Div>, i: usize| {
            div()
                .relative()
                .min_w_0()
                .flex_1()
                .min_h_0()
                .h_full()
                .bg(p.canvas)
                .rounded(theme::RADIUS)
                .border_1()
                .border_color(p.line)
                .child(d)
                .child(
                    div().absolute().inset_0().child(
                        gpui_component::scroll::Scrollbar::vertical(&self.scroll[i])
                            .scrollbar_show(gpui_component::scroll::ScrollbarShow::Always),
                    ),
                )
        };
        let query = self.value(0, cx).trim().to_lowercase();
        let mut available = list("available-cols", 0);
        for k in column_choices(column_groups()[self.group], &query, self.tags) {
            let text = column_label(k);
            if self.rule.view.columns.iter().any(|c| c.key == k) {
                continue;
            }
            available = available.child(
                row()
                    .id(("field", k as usize))
                    .px_2()
                    .h(px(25.))
                    .hover(move |s| s.bg(p.hover))
                    .when(k == self.chosen, |d| d.bg(p.selected))
                    .child(div().flex_1().truncate().child(text))
                    .child(
                        div()
                            .id(("add-field", k as usize))
                            .px_1()
                            .hover(move |s| s.bg(p.selected))
                            .child(icon("plus").size(px(13.)).text_color(p.accent))
                            .on_click(cx.listener(move |f, _, w, cx| {
                                cx.stop_propagation();
                                f.toggle(k, w, cx)
                            })),
                    )
                    .on_click(cx.listener(move |f, e: &gpui::ClickEvent, w, cx| {
                        if e.click_count() == 2 {
                            f.toggle(k, w, cx)
                        } else {
                            f.choose(k, w, cx)
                        }
                    })),
            )
        }
        let mut active = list("visible-cols", 1);
        for (i, c) in self.rule.view.columns.iter().enumerate() {
            let k = c.key;
            active = active.child(
                row()
                    .id(("displayed", i))
                    .px_2()
                    .h(px(25.))
                    .hover(move |s| s.bg(p.hover))
                    .when(k == self.chosen, |d| d.bg(p.selected))
                    .child(
                        div()
                            .text_color(p.muted)
                            .w(px(20.))
                            .child((i + 1).to_string()),
                    )
                    .child(div().flex_1().truncate().child(column_label(k)))
                    .when_some(c.width, |d, n| {
                        d.child(div().text_color(p.muted).child(format!("{n} px")))
                    })
                    .when(k != Name, |d| {
                        d.child(
                            div()
                                .id(("remove-field", k as usize))
                                .px_1()
                                .hover(move |s| s.bg(p.hover))
                                .child(
                                    crate::icons::line_icon("close")
                                        .size(px(12.))
                                        .text_color(p.muted),
                                )
                                .on_click(cx.listener(move |f, _, w, cx| {
                                    cx.stop_propagation();
                                    f.toggle(k, w, cx)
                                })),
                        )
                    })
                    .on_click(cx.listener(move |f, e: &gpui::ClickEvent, w, cx| {
                        if e.click_count() == 2 {
                            f.toggle(k, w, cx)
                        } else {
                            f.choose(k, w, cx)
                        }
                    }))
                    .on_drag(Move(k), move |_, _, _, cx| cx.new(|_| Ghost(k, p)))
                    .drag_over::<Move>(move |s, _, _, _| s.bg(p.selected))
                    .on_drop(cx.listener(move |f, m: &Move, w, cx| {
                        let cols = &mut f.rule.view.columns;
                        if let Some(j) = cols.iter().position(|c| c.key == m.0)
                            && i < cols.len()
                        {
                            let c = cols.remove(j);
                            cols.insert(i, c);
                            f.choose(m.0, w, cx)
                        }
                    })),
            )
        }
        let chosen = self.chosen;
        let on = self.rule.view.columns.iter().any(|c| c.key == chosen);
        let align = self
            .rule
            .options
            .align
            .iter()
            .find(|v| v.0 == chosen)
            .map_or(0, |v| v.1.min(3));
        let labels = ["自动对齐", "左对齐", "居中", "右对齐"].map(tr);
        let mut actions = row().gap_1();
        let pos = self.rule.view.columns.iter().position(|c| c.key == chosen);
        for (i, (symbol, title)) in [("up", "上移"), ("move-down", "下移")]
            .into_iter()
            .enumerate()
        {
            let to = pos
                .and_then(|n| {
                    if i == 0 {
                        n.checked_sub(1)
                    } else {
                        Some(n + 1)
                    }
                })
                .filter(|&n| n < self.rule.view.columns.len());
            actions = actions.child(
                Button::new(("shift-column", i))
                    .small()
                    .outline()
                    .child(icon(symbol))
                    .tooltip(tr(title))
                    .disabled(to.is_none())
                    .on_click(cx.listener(move |f, _, _, cx| {
                        if let (Some(a), Some(b)) = (pos, to) {
                            f.rule.view.columns.swap(a, b);
                            cx.notify()
                        }
                    })),
            )
        }
        let top = row()
            .flex_1()
            .min_w_0()
            .child(div().text_color(p.muted).child(tr("可用列")))
            .child(self.menu(
                "category",
                tr(column_groups()[self.group]).into(),
                column_groups().iter().map(|g| tr(g).to_owned()).collect(),
                |f, i, w, cx| {
                    f.group = i;
                    f.scroll[0].set_offset(Default::default());
                    f.set(0, String::new(), w, cx)
                },
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&self.fields[0]).small()),
            );
        let right = row()
            .flex_1()
            .min_w_0()
            .child(div().flex_1().text_color(p.muted).child(format!(
                "{} ({})",
                tr("已显示"),
                self.rule.view.columns.len()
            )))
            .child(actions);
        let tools = row()
            .flex_wrap()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(column_label(chosen)),
            )
            .when(!on, |d| {
                d.child(
                    btn("toggle", tr("添加"))
                        .on_click(cx.listener(move |f, _, w, cx| f.toggle(chosen, w, cx))),
                )
            })
            .when(on, |d| {
                d.child(div().text_color(p.muted).child(tr("列宽 (px)")))
                    .child(div().w(px(98.)).child(Input::new(&self.fields[4]).small()))
            })
            .child(self.menu(
                "alignment",
                labels[align as usize].into(),
                labels.map(str::to_owned).to_vec(),
                |f, i, _, _| {
                    f.rule.options.align.retain(|v| v.0 != f.chosen);
                    if i > 0 {
                        f.rule.options.align.push((f.chosen, i as u8))
                    }
                },
                cx,
            ));
        stack()
            .flex_1()
            .min_h_0()
            .p_3()
            .child(row().child(top).child(right))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .flex_1()
                    .min_h_0()
                    .child(wrap(available, 0))
                    .child(wrap(active, 1)),
            )
            .when(
                matches!(chosen, Rating | Comment | Keywords)
                    || (query.is_empty() && column_groups()[self.group] == "扩展属性"),
                |d| {
                    d.child(
                        div()
                            .text_color(p.muted)
                            .text_size(theme::SMALL_TEXT)
                            .child(if cfg!(target_os = "macos") {
                                tr("从支持的文档中读取注释和关键词, 无可用信息时显示 -")
                            } else {
                                tr("只读文件已有的星级, 注释和关键词, 未填写或格式不支持时显示 -")
                            }),
                    )
                },
            )
            .child(tools)
    }
}
