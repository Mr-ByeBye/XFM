use super::*;
use gpui::relative;
fn text(s: SharedString) -> Div {
    div().min_w_0().truncate().child(s)
}
fn counts(f: usize, w: usize) -> String {
    let mut parts = Vec::new();
    if f > 0 {
        parts.push(msg("{count} 项失败", &[f.to_string()]))
    }
    if w > 0 {
        parts.push(msg("{count} 项提醒", &[w.to_string()]))
    }
    parts.join(", ")
}
fn line() -> Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::GAP)
        .px(px(9.))
        .h(px(31.))
}
fn status(failed: bool, p: theme::Palette) -> crate::icons::Glyph {
    icon(if failed { "menu-warning" } else { "info" })
        .size(px(15.))
        .text_color(if failed { p.error } else { p.accent })
}
impl NoticePanel {
    fn row(&self, index: usize, p: theme::Palette, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let (i, group, child) = match self.lines[index] {
            Line::Head(i, f, w) => (i, Some(counts(f, w)), false),
            Line::Item(i, child) => (i, None, child),
        };
        let r = self.records[i].clone();
        let batch = r.batch;
        let selected = group.is_none() && self.selected.as_ref().is_some_and(|v| Rc::ptr_eq(v, &r));
        let name = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .when(child, |v| v.pl(px(21.)));
        let name = if group.is_some() {
            name.child(
                icon(if self.folded.contains(&batch) {
                    "chevron"
                } else {
                    "down"
                })
                .size(px(13.))
                .text_color(p.muted),
            )
            .child(icon("folder").size(px(16.)).text_color(p.folder))
            .child(text(r.group.clone()).font_weight(gpui::FontWeight::SEMIBOLD))
        } else if r.name.is_empty() {
            name.child(status(r.failed, p))
                .child(text(r.reason.clone()))
        } else {
            name.child(crate::icons::file::named(Path::new(r.name.as_ref()), p).size(px(16.)))
                .child(text(r.name.clone()))
        };
        let heading = group.is_some();
        let reason = div()
            .flex()
            .min_w_0()
            .w(relative(0.30))
            .items_center()
            .gap(px(5.));
        let reason = if let Some(summary) = group {
            reason.child(text(summary.into()))
        } else if r.name.is_empty() {
            reason
                .text_color(p.muted)
                .child(if r.failed { tr("失败") } else { tr("提醒") })
        } else {
            reason
                .child(status(r.failed, p))
                .child(text(r.reason.clone()))
        };
        let tip = if heading {
            r.group.clone()
        } else {
            r.reason.clone()
        };
        line()
            .id(("review-row", index))
            .cursor_pointer()
            .border_b_1()
            .border_color(p.line)
            .when(heading, |v| v.bg(p.header))
            .when(selected, |v| {
                v.bg(p.selected)
                    .border_l_2()
                    .border_color(p.accent)
                    .pl(px(7.))
            })
            .when(!selected, |v| v.hover(|v| v.bg(p.hover)))
            .child(name)
            .child(
                text(if child {
                    SharedString::default()
                } else {
                    r.action.clone()
                })
                .w(relative(0.15))
                .text_color(p.muted),
            )
            .child(reason)
            .child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .text_right()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .when(!child, |v| v.child(r.at.clone())),
            )
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).max_w(px(460.)).build(w, cx))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.focus.focus(w);
                if heading {
                    if !this.folded.remove(&batch) {
                        this.folded.insert(batch);
                    }
                    this.rebuild()
                } else if this.records.iter().any(|v| Rc::ptr_eq(v, &r)) {
                    this.selected = Some(r.clone());
                }
                cx.notify()
            }))
    }
    fn tools(&self, p: theme::Palette, cx: &mut Context<Self>) -> Div {
        let options = self.actions.clone();
        let target = cx.weak_entity();
        let all = tr("全部操作");
        let select = Button::new("review-kind")
            .small()
            .label(self.action.clone().unwrap_or_else(|| all.into()))
            .dropdown_menu(move |mut m, _, _| {
                for a in std::iter::once(None).chain(options.iter().cloned().map(Some)) {
                    let weak = target.clone();
                    let label = a.clone().unwrap_or_else(|| all.into());
                    m = m.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.action = a.clone();
                            this.filter(cx)
                        });
                    }))
                }
                m
            });
        let mut tabs = div().w_full().flex().items_center().gap(px(3.));
        for (i, label) in [tr("全部"), tr("失败"), tr("提醒")].iter().enumerate() {
            tabs = tabs.child(
                div()
                    .id(("review-type", i))
                    .cursor_pointer()
                    .flex_none()
                    .px(px(8.))
                    .py(px(5.))
                    .border_b_2()
                    .border_color(gpui::transparent_black())
                    .when(self.kind == i, |d| {
                        d.border_color(p.accent)
                            .text_color(p.accent)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .hover(|s| s.bg(p.hover))
                    .child(format!("{label}  {}", self.counts[i]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = i;
                        this.filter(cx)
                    })),
            );
        }
        let collapse = self.groups.iter().all(|id| !self.folded.contains(id));
        tabs = tabs
            .child(div().flex_1())
            .when(!self.groups.is_empty(), |d| {
                d.child(
                    Button::new("review-fold")
                        .ghost()
                        .xsmall()
                        .label(if collapse {
                            tr("全部收起")
                        } else {
                            tr("全部展开")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            for k in &this.groups {
                                if collapse {
                                    this.folded.insert(*k);
                                } else {
                                    this.folded.remove(k);
                                }
                            }
                            this.rebuild();
                            cx.notify()
                        })),
                )
            });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.input)
                                .small()
                                .cleanable(true)
                                .prefix(icon("search").size(px(15.)).text_color(p.muted)),
                        ),
                    )
                    .child(select),
            )
            .child(tabs)
    }
    fn detail(&self, r: Rc<Review>, p: theme::Palette, cx: &mut Context<Self>) -> Div {
        let label = if r.name.is_empty() {
            r.reason.to_string()
        } else {
            format!("{} | {}", r.action, r.name)
        };
        let copy = r.clone();
        let retry = r.clone();
        let busy = self
            .owner
            .upgrade()
            .is_none_or(|ws| !ws.read(cx).operations.can_drag());
        let head = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(theme::GAP)
            .child(status(r.failed, p))
            .child(
                text(label.into())
                    .flex_1()
                    .font_weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(r.at.clone()),
            )
            .when(r.retry.is_some(), |d| {
                d.child(
                    Button::new("retry-notice")
                        .ghost()
                        .xsmall()
                        .disabled(busy)
                        .label(tr("重新编辑"))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if crate::tool_window::with_main(
                                this.parent,
                                &this.owner,
                                cx,
                                |ws, main, cx| {
                                    if !ws.operations.can_drag() {
                                        return false;
                                    }
                                    ws.retry_creation(&retry, main, cx);
                                    true
                                },
                            ) == Some(true)
                            {
                                w.remove_window()
                            }
                        })),
                )
            })
            .child(
                Button::new("copy-notice")
                    .ghost()
                    .xsmall()
                    .label(tr("复制详情"))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            copy.details.to_string(),
                        ))
                    }),
            )
            .child(
                Button::new("clear-notice")
                    .ghost()
                    .xsmall()
                    .label(tr("清除此条"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear(false, cx))),
            );
        div()
            .w_full()
            .flex_none()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .border_t_1()
            .border_color(p.border)
            .bg(p.header)
            .child(head)
            .child(
                div()
                    .id(("notice-body", r.batch.wrapping_add(r.index)))
                    .max_h(px(93.))
                    .overflow_y_scroll()
                    .child(div().w_full().whitespace_normal().child(r.details.clone())),
            )
    }
}
impl Render for NoticePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let header = line()
            .bg(p.header)
            .text_color(p.muted)
            .text_size(theme::SMALL_TEXT)
            .child(div().flex_1().child(tr("文件 / 批次")))
            .child(div().w(relative(0.15)).child(tr("操作")))
            .child(div().w(relative(0.30)).child(tr("原因")))
            .child(
                div()
                    .id("review-sort")
                    .cursor_pointer()
                    .w(px(64.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(3.))
                    .child(tr("时间"))
                    .child(icon(if self.asc { "up" } else { "down" }).size(px(12.)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.asc = !this.asc;
                        this.selected = None;
                        this.rebuild();
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify()
                    })),
            );
        let mut table = div().relative().w_full().flex_1().min_h_0();
        if self.lines.is_empty() {
            table = table
                .flex()
                .items_center()
                .justify_center()
                .gap(theme::GAP)
                .text_color(p.muted)
                .child(if self.records.is_empty() {
                    tr("暂无操作提示")
                } else {
                    tr("没有找到匹配的提示")
                })
                .when(self.filtered(), |d| {
                    d.child(
                        Button::new("reset-review")
                            .ghost()
                            .small()
                            .label(tr("清除筛选"))
                            .on_click(cx.listener(|this, _, w, cx| this.reset(w, cx))),
                    )
                });
        } else {
            table = table
                .child(
                    uniform_list(
                        "reviews",
                        self.lines.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range.map(|i| this.row(i, p, cx)).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(self.scroll.clone())
                    .size_full()
                    .pr(px(9.)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&self.scroll)),
                );
        }
        let n = self.matches.len().to_string();
        let label = if self.filtered() {
            msg(
                "匹配 {} / {} 条",
                &[n.clone(), self.records.len().to_string()],
            )
        } else {
            msg(
                "{} 次操作, {} 条提示",
                &[self.batches.to_string(), n.clone()],
            )
        };
        let clear = if self.filtered() {
            msg("清除匹配项 ({count})", &[n])
        } else {
            tr("清除全部提示").into()
        };
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::GAP)
            .child(
                text(label.into())
                    .flex_1()
                    .text_color(p.muted)
                    .text_size(theme::SMALL_TEXT),
            )
            .when(self.undo, |d| {
                d.child(
                    Button::new("undo-reviews")
                        .ghost()
                        .small()
                        .label(tr("撤销清除"))
                        .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
                )
            })
            .child(
                Button::new("clear-reviews")
                    .small()
                    .ghost()
                    .disabled(self.matches.is_empty())
                    .label(clear)
                    .tooltip(tr("只清除提示记录, 不影响文件或任务"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear(true, cx))),
            )
            .child(
                Button::new("close-reviews")
                    .small()
                    .primary()
                    .label(tr("关闭"))
                    .on_click(|_, w, _| w.remove_window()),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(theme::GAP)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e, w, cx| this.key(e, w, cx)))
            .child(self.tools(p, cx))
            .child(
                div()
                    .w_full()
                    .min_h_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .bg(p.canvas)
                    .rounded(theme::RADIUS)
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(header)
                    .child(table)
                    .when_some(self.selected.clone(), |d, r| d.child(self.detail(r, p, cx))),
            )
            .child(footer)
    }
}
