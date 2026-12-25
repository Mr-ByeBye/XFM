use super::*;

fn row(title: &'static str, p: theme::Palette) -> Div {
    div().flex().items_center().gap_2().flex_none().child(
        div()
            .w(px(76.))
            .flex_none()
            .truncate()
            .text_color(p.muted)
            .child(title),
    )
}
impl Render for Form {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let p = main.palette;
        let input = |i: usize| {
            div()
                .min_w_0()
                .flex_1()
                .child(Input::new(&self.fields[i]).small())
        };
        let mut body = div()
            .id("criteria")
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .max_h((w.viewport_size().height - px(206.)).clamp(px(110.), px(372.)));
        let enabled = !main.desktop.quick_tools.disable_tags;
        let saved = &main.desktop.quick_tools.searches;
        let visible = saved
            .iter()
            .enumerate()
            .filter(|(_, (_, c))| enabled || c.tags.is_empty());
        let saved_count = visible.clone().count();
        if self.show_saved {
            for (i, (_, criteria)) in visible {
                let c = criteria.clone();
                let title = expression(&c).unwrap_or_else(|err| err.to_owned());
                let desc = format!(
                    "{}  |  {}",
                    self.labels.get(c.scope).copied().unwrap_or_default(),
                    title
                );
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_none()
                        .child(
                            div()
                                .id(("saved", i))
                                .flex_1()
                                .min_w_0()
                                .p_1()
                                .truncate()
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.hover))
                                .child(desc)
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.load(c.clone(), w, cx)),
                                ),
                        )
                        .child(
                            Button::new(("delete-filter", i))
                                .small()
                                .ghost()
                                .label(tr("移除"))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    let _ = this.owner.update(cx, |main, cx| {
                                        let saved = &mut main.desktop.quick_tools.searches;
                                        if i < saved.len() {
                                            saved.remove(i);
                                            main.remember(w);
                                            cx.notify();
                                        }
                                    });
                                    cx.notify();
                                })),
                        ),
                );
            }
            if saved_count == 0 {
                body = body.child(tr("没有匹配项"));
            }
        } else {
            body = body
                .child(
                    row(tr("搜索范围"), p)
                        .child(self.menu("scope", self.labels.to_vec(), |c| &mut c.scope, cx))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(p.muted)
                                .child(main.pane(main.active).tab().address()),
                        ),
                )
                .child(row(tr("文件名"), p).child(input(0)))
                .child(
                    row(tr("文件类型"), p)
                        .child(self.menu(
                            "kind",
                            vec![
                                tr("所有类型"),
                                tr("文件夹"),
                                tr("文件"),
                                tr("图片"),
                                tr("文档"),
                                "PDF",
                                tr("音频"),
                                tr("视频"),
                                tr("压缩包"),
                            ],
                            |c| &mut c.kind,
                            cx,
                        ))
                        .child(input(1)),
                )
                .child(
                    row(tr("文件内容"), p).child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(Input::new(&self.fields[2]).small()),
                    ),
                )
                .child(
                    row(tr("文件大小"), p)
                        .pt_2()
                        .border_t_1()
                        .border_color(p.border)
                        .child(self.menu(
                            "compare",
                            vec![tr("大于"), tr("小于"), tr("介于")],
                            |c| &mut c.comparison,
                            cx,
                        ))
                        .child(input(3))
                        .when(self.c.comparison == 2, |d| d.child(input(4)))
                        .child(self.menu("units", UNITS.to_vec(), |c| &mut c.units, cx)),
                )
                .child(
                    row(tr("修改日期"), p)
                        .child(self.menu(
                            "period",
                            vec![
                                tr("不限日期"),
                                tr("今天"),
                                tr("昨天"),
                                tr("近 7 天"),
                                tr("近 30 天"),
                                tr("指定日期"),
                            ],
                            |c| &mut c.period,
                            cx,
                        ))
                        .when(self.c.period == 5, |d| d.child(input(5)).child(input(6))),
                );
            if enabled {
                let mut tags = div()
                    .id("criteria-tags")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .max_h(px(68.))
                    .overflow_y_scroll()
                    .flex_wrap()
                    .gap_1();
                let choices = main.catalog_tags();
                if choices.is_empty() {
                    tags = tags.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(tr("暂无文件标签")),
                    );
                }
                for (i, (name, color, _)) in choices.into_iter().enumerate() {
                    let selected = self.c.tags.contains(&name);
                    tags = tags.child(
                        div()
                            .id(("criteria-tag", i))
                            .rounded(theme::RADIUS)
                            .flex()
                            .items_center()
                            .px_1()
                            .gap_1()
                            .h(px(26.))
                            .cursor_pointer()
                            .bg(if selected { p.selected } else { p.chrome })
                            .hover(move |s| s.bg(p.hover))
                            .child(marker(color, main.desktop.quick_tools.display(), 10.))
                            .child(div().max_w(px(136.)).truncate().child(name.clone()))
                            .when(selected, |d| {
                                d.child(
                                    crate::icons::icon("check")
                                        .size(px(12.))
                                        .text_color(p.accent),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if selected {
                                    this.c.tags.retain(|n| n != &name);
                                } else {
                                    this.c.tags.push(name.clone());
                                }
                                this.error = None;
                                cx.notify();
                            })),
                    );
                }
                body = body.child(
                    row(tr("文件标签"), p)
                        .border_t_1()
                        .border_color(p.border)
                        .pt_2()
                        .child(self.menu(
                            "combine",
                            vec![tr("包含全部"), tr("包含任一")],
                            |c| &mut c.any,
                            cx,
                        ))
                        .child(tags),
                );
            }
            let mut checks = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .pt_1()
                .flex_none();
            for (i, (label, value)) in [
                (tr("区分大小写"), self.c.sensitive),
                (tr("完整名称"), self.c.exact),
                (tr("正则表达式"), self.c.regex),
                (tr("含隐藏项"), self.c.hidden),
            ]
            .into_iter()
            .enumerate()
            {
                checks = checks.child(
                    Checkbox::new(("search-flag", i))
                        .checked(value)
                        .label(label)
                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                            match i {
                                0 => this.c.sensitive = *v,
                                1 => this.c.exact = *v,
                                2 => this.c.regex = *v,
                                _ => this.c.hidden = *v,
                            }
                            cx.notify();
                        })),
                );
            }
            body = body.child(checks);
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(body)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if self.error.is_some() {
                        p.error
                    } else {
                        p.muted
                    })
                    .child(
                        self.error
                            .unwrap_or_else(|| tr("可组合多个条件, 按 Enter 搜索")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_t_1()
                    .pt_2()
                    .border_color(p.border)
                    .child(
                        Button::new("reset")
                            .small()
                            .ghost()
                            .label(tr("重置"))
                            .on_click(
                                cx.listener(|this, _, w, cx| this.load(Criteria::default(), w, cx)),
                            ),
                    )
                    .child(
                        Button::new("save")
                            .small()
                            .ghost()
                            .label(tr("保存条件"))
                            .on_click(cx.listener(|this, _, w, cx| this.submit(true, w, cx))),
                    )
                    .child(
                        Button::new("saved")
                            .small()
                            .ghost()
                            .selected(self.show_saved)
                            .label(format!("{} ({})", tr("已保存"), saved_count))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_saved = !this.show_saved;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("search")
                            .small()
                            .primary()
                            .label(tr("搜索"))
                            .on_click(cx.listener(|this, _, w, cx| this.submit(false, w, cx))),
                    ),
            )
    }
}
