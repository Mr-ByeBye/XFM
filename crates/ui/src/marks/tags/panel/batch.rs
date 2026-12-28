use super::*;

impl Editor {
    pub(super) fn set_batch(&mut self, active: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.batch = active.then(Batch::default);
        self.error = None;
        self.scroll.set_offset(Default::default());
        self.field.update(cx, |s, cx| {
            s.set_placeholder(
                if active {
                    tr("搜索标签")
                } else {
                    tr("搜索或新建标签")
                },
                w,
                cx,
            );
            if !active {
                s.set_value("", w, cx);
            }
            s.focus(w, cx);
        });
        cx.notify();
    }

    fn review_or_delete(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_mut().filter(|b| !b.selected.is_empty()) else {
            return;
        };
        let applied = crate::tool_window::with_main(self.main, &self.owner, cx, |ws, w, cx| {
            if ws.desktop.quick_tools.disable_tags || ws.privacy.active() {
                return false;
            }
            let live: HashSet<_> = ws
                .catalog_tags()
                .into_iter()
                .map(|(n, _, _)| n.to_lowercase())
                .collect();
            let before = batch.selected.len();
            batch.selected.retain(|key| live.contains(key));
            if before != batch.selected.len() {
                batch.confirmation = None;
                return false;
            }
            let impact = batch.impact(&ws.marks, &ws.desktop.quick_tools);
            if batch.confirmation != Some(impact) {
                batch.confirmation = Some(impact);
                return false;
            }
            ws.revise_tags(Revision::Delete(&batch.selected), w, cx);
            true
        });
        if matches!(applied, Some(true)) {
            self.set_batch(false, w, cx);
        } else {
            self.scroll.set_offset(Default::default());
            cx.notify();
        }
    }

    pub(super) fn batch_view(
        &self,
        ws: &Workspace,
        catalog: &[(String, u8, usize)],
        batch: &Batch,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = ws.palette;
        let query = self.field.read(cx).value().trim().to_lowercase();
        let mut matches = Vec::new();
        let mut chips = wrap();
        let confirming = batch.confirmation.is_some();
        for (i, item) in catalog.iter().enumerate() {
            let key = item.0.to_lowercase();
            // 确认时展示完整选择, 不受搜索词限制
            let show = if confirming {
                batch.selected.contains(&key)
            } else {
                key.contains(&query)
            };
            if show {
                matches.push(key);
                chips = chips.child(self.chip(i, item, 0, ws, cx));
            }
        }
        if matches.is_empty() {
            chips = chips
                .justify_center()
                .h(px(64.))
                .text_color(p.muted)
                .child(tr("没有匹配的标签"));
        }
        let count = batch.selected.len();
        let mut panel = stack().gap(px(10.));
        if let Some(impact) = batch.confirmation {
            panel = panel
                .child(
                    div()
                        .text_color(p.error)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(render("从标签库删除 {} 个标签?", &[count.to_string()])),
                )
                .child(div().child(render(
                    "将从 {} 个项目中移除所选标签, 原文件不受影响",
                    &[impact.items.to_string()],
                )))
                .when(impact.searches > 0, |d| {
                    d.child(div().text_color(p.error).child(render(
                        "同时删除引用这些标签的 {} 个已保存搜索",
                        &[impact.searches.to_string()],
                    )))
                });
        } else {
            panel = panel
                .child(
                    div()
                        .text_color(p.muted)
                        .child(tr("选择要从标签库删除的标签, 搜索时保留已选项")),
                )
                .child(
                    row()
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.field)
                                    .small()
                                    .cleanable(true)
                                    .prefix(icon("search").size(px(15.)).text_color(p.muted)),
                            ),
                        )
                        .child(
                            Button::new("select-visible-tags")
                                .small()
                                .label(if query.is_empty() {
                                    tr("全选")
                                } else {
                                    tr("全选匹配项")
                                })
                                .disabled(
                                    matches.is_empty()
                                        || matches.iter().all(|k| batch.selected.contains(k)),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(b) = &mut this.batch {
                                        b.selected.extend(matches.iter().cloned());
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("clear-selected-tags")
                                .small()
                                .label(tr("清空选择"))
                                .disabled(count == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(b) = &mut this.batch {
                                        b.selected.clear();
                                        cx.notify();
                                    }
                                })),
                        ),
                );
        }
        panel.child(self.scrolling_tags(chips, p, w)).child(
            row()
                .pt_2()
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex_1()
                        .text_color(p.muted)
                        .child(render("已选 {} 个标签", &[count.to_string()])),
                )
                .child(
                    Button::new("cancel-tag-batch")
                        .small()
                        .label(if confirming {
                            tr("取消")
                        } else {
                            tr("返回")
                        })
                        .on_click(cx.listener(|this, _, w, cx| {
                            if let Some(b) = &mut this.batch
                                && b.confirmation.take().is_some()
                            {
                                this.scroll.set_offset(Default::default());
                                this.field.update(cx, |s, cx| s.focus(w, cx));
                                cx.notify();
                            } else {
                                this.set_batch(false, w, cx);
                            }
                        })),
                )
                .child(
                    Button::new("delete-tag-batch")
                        .small()
                        .custom(tinted_action(p.error, cx))
                        .when(confirming, |b| b.danger())
                        .label(if confirming {
                            tr("确认删除标签")
                        } else {
                            tr("删除所选标签")
                        })
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, w, cx| this.review_or_delete(w, cx))),
                ),
        )
    }
}
