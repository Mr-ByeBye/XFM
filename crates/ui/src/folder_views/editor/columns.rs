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
        let cols = self.edit_columns();
        let old = cols.iter().any(|c| c.key == k);
        if old {
            cols.retain(|c| c.key != k)
        } else {
            cols.push(DetailColumn {
                key: k,
                width: None,
            })
        }
        if k == Tags && self.page != 6 {
            self.rule.options.tag_column = Some(!old)
        }
        if self.page != 6 {
            self.rule.label.clear();
            if old {
                self.rule.options.align.retain(|(key, _)| *key != k);
            }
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
        let wrap = |title: Div, d: gpui::Stateful<Div>, i: usize| {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .when(i == 3, |d| d.w(px(132.)).flex_none())
                .when(i != 3, |d| d.flex_1())
                .min_h_0()
                .h_full()
                .bg(p.canvas)
                .rounded(theme::RADIUS)
                .border_1()
                .border_color(p.line)
                .overflow_hidden()
                .child(
                    title
                        .bg(p.header)
                        .h(px(36.))
                        .px_2()
                        .border_b_1()
                        .border_color(p.line),
                )
                .child(
                    div().flex_1().min_h_0().relative().child(d).child(
                        div().absolute().inset_0().child(
                            gpui_component::scroll::Scrollbar::vertical(&self.scroll[i])
                                .scrollbar_show(gpui_component::scroll::ScrollbarShow::Always),
                        ),
                    ),
                )
        };
        let query = self.value(0, cx).trim().to_lowercase();
        let mut available = list("available-cols", 0);
        let group = column_groups().get(self.group).copied().unwrap_or_default();
        let columns = self.current_columns();
        let mut categories = list("field-groups", 3);
        for (i, name) in self.column_categories().into_iter().enumerate() {
            let selected = query.is_empty() && self.group == i;
            categories = categories.child(
                row()
                    .id(("group", i))
                    .h(px(28.))
                    .px_2()
                    .cursor_pointer()
                    .gap_1()
                    .when(selected, |d| {
                        d.bg(p.selected)
                            .text_color(p.accent)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |d| d.hover(move |d| d.bg(p.hover)))
                    .child(div().flex_1().truncate().child(name.clone()))
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(move |f, _, w, cx| {
                        f.group = i;
                        f.scroll[0].set_offset(Default::default());
                        f.set(0, String::new(), w, cx);
                        cx.notify();
                    })),
            );
        }
        let git_enabled = self.git.enabled;
        let field_label = |k| {
            if k == GitStatus && !git_enabled {
                tr("Git 状态 (已关闭)")
            } else {
                column_label(k)
            }
        };
        let mut found = false;
        for k in self.available_keys(group, &query) {
            found = true;
            let checked = columns.iter().any(|c| c.key == k);
            let label = field_label(k);
            available = available.child(
                row()
                    .id(("field", k as usize))
                    .h(px(26.))
                    .px_2()
                    .hover(move |s| s.bg(p.hover))
                    .child(
                        Checkbox::new(("check-field", k as usize))
                            .small()
                            .w_full()
                            .label(label)
                            .checked(checked)
                            .disabled(k == Name || (k == GitStatus && !git_enabled && !checked))
                            .on_click(cx.listener(move |f, _, w, cx| f.toggle(k, w, cx))),
                    )
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(label).build(w, cx)
                    }),
            );
        }
        if !found {
            available = available.child(hint(p, "没有匹配的列"));
        }
        let mut active = list("visible-cols", 1);
        for (i, c) in columns.iter().enumerate() {
            let k = c.key;
            active = active.child(
                row()
                    .id(("displayed", i))
                    .px_2()
                    .h(px(28.))
                    .hover(move |s| s.bg(p.hover))
                    .when(k == self.chosen, |d| d.bg(p.selected))
                    .child(icon("grip").size(px(14.)).text_color(p.muted).flex_none())
                    .child(div().flex_1().truncate().child(field_label(k)))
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
                        let cols = f.edit_columns();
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
        let on = columns.iter().any(|c| c.key == chosen);
        let align = self
            .rule
            .options
            .align
            .iter()
            .find(|v| v.0 == chosen)
            .map_or(0, |v| v.1.min(3));
        let labels = ["自动对齐", "左对齐", "居中", "右对齐"].map(tr);
        let mut actions = row().gap_1();
        let pos = columns.iter().position(|c| c.key == chosen);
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
                .filter(|&n| n < columns.len());
            actions = actions.child(
                Button::new(("shift-column", i))
                    .small()
                    .outline()
                    .child(icon(symbol))
                    .tooltip(tr(title))
                    .disabled(to.is_none())
                    .on_click(cx.listener(move |f, _, _, cx| {
                        if let (Some(a), Some(b)) = (pos, to) {
                            let cols = f.edit_columns();
                            if a < cols.len() && b < cols.len() {
                                cols.swap(a, b);
                            }
                            cx.notify()
                        }
                    })),
            )
        }
        let group_title = row()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(tr("列分类"));
        let top = row().child(
            div()
                .min_w_0()
                .flex_1()
                .child(Input::new(&self.fields[0]).small()),
        );
        let right = row()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!(
                        "{} ({})",
                        tr(if self.page == 6 {
                            "菜单顺序"
                        } else {
                            "显示顺序"
                        }),
                        columns.len()
                    )),
            )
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
            .when(
                self.page == 0 && !Display::restored(&self.rule.view).details(),
                |d| {
                    d.child(
                        row()
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(p.muted)
                                    .child(tr("切换到详情视图后才能看到这些列")),
                            )
                            .child(
                                btn("show-details", tr("切换到详情视图"))
                                    .outline()
                                    .on_click(cx.listener(|f, _, _, cx| {
                                        f.rule.view.mode = 0;
                                        f.rule.view.icon_size = 0;
                                        cx.notify();
                                    })),
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .flex_1()
                    .min_h_0()
                    .child(wrap(group_title, categories, 3))
                    .child(wrap(top, available, 0))
                    .child(wrap(right, active, 1)),
            )
            .when(
                matches!(chosen, Rating | Comment | Keywords)
                    || (query.is_empty() && group == "扩展属性"),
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
            .map(|d| {
                if self.page == 0 {
                    return d.child(self.git_row(p, cx));
                }
                d
            })
            .when(self.page != 6, |d| d.child(tools))
    }
}
