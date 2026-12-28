use super::*;
mod batch;
use gpui::{Div, MouseButton};
use gpui_component::{
    button::ButtonCustomVariant,
    scroll::{Scrollbar, ScrollbarShow},
    tooltip::Tooltip,
};
use theme::Palette;
use xfm_core::i18n::render;

fn row() -> Div {
    div().flex().items_center().flex_none().gap_2()
}
fn stack() -> Div {
    div().flex().flex_col().gap_2()
}
fn wrap() -> Div {
    div().flex().flex_wrap().items_center().gap(theme::GAP)
}
fn tinted_action(color: gpui::Hsla, cx: &gpui::App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .foreground(color)
        .color(color.opacity(0.11))
        .border(color.opacity(0.24))
        .hover(color.opacity(0.18))
        .active(color.opacity(0.25))
}

fn caption(label: &'static str, n: usize, p: Palette) -> Div {
    row()
        .h(px(24.))
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(label))
        .child(
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .child(n.to_string()),
        )
}
impl Editor {
    fn set_mark(&mut self, name: &str, add: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.paths.is_empty() || self.editing.is_some() {
            return;
        }
        let ok = crate::tool_window::with_main(self.main, &self.owner, cx, |ws, w, cx| {
            ws.mark_paths(&self.paths, &[name.to_owned()], add, w, cx)
        });
        if matches!(ok, Some(true)) {
            self.error = None;
            if add && !self.field.read(cx).value().is_empty() {
                self.reset(w, cx);
            }
        } else {
            self.error = Some(tr("标签名称重复或超过数量限制").to_owned());
        }
        cx.notify();
    }

    fn colors(&self, p: Palette, cx: &Context<Self>) -> Div {
        let mut colors = row().gap(px(2.));
        for i in 0..8u8 {
            let active = i == self.color;
            colors = colors.child(
                div()
                    .id(("hue", i as usize))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(21.))
                    .rounded_full()
                    .border_1()
                    .border_color(if active { hue(i) } else { p.canvas.opacity(0.) })
                    .hover(move |s| s.border_color(hue(i).opacity(0.65)))
                    .child(
                        dot(i)
                            .size(px(15.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(active, |d| {
                                d.child(
                                    icon("check")
                                        .monochrome(true)
                                        .size(px(11.))
                                        .text_color(gpui::white()),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color = i;
                        cx.notify();
                    })),
            );
        }
        colors
    }
    fn controls(&self, ws: &Workspace, catalog: &[(String, u8, usize)], cx: &Context<Self>) -> Div {
        let p = ws.palette;
        let editing = self.editing.as_deref();
        let value = self.field.read(cx).value();
        let raw = value.trim();
        let existing = catalog
            .iter()
            .find(|(name, _, _)| name.to_lowercase() == raw.to_lowercase());
        let cancel = Button::new("cancel-edit")
            .small()
            .label(tr("取消"))
            .on_click(cx.listener(|this, _, w, cx| {
                if this.deleting {
                    this.deleting = false;
                    cx.notify()
                } else {
                    this.reset(w, cx)
                }
            }));
        let action = if editing.is_some() {
            tr("保存")
        } else if self.paths.is_empty() {
            tr("新建标签")
        } else if existing.is_some() {
            tr("添加标签")
        } else {
            tr("新建并添加")
        };
        let mut line = row()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.field).small().cleanable(true).prefix(
                        icon(if editing.is_some() {
                            "rename"
                        } else {
                            "search"
                        })
                        .text_color(p.muted)
                        .size(px(15.)),
                    ),
                ),
            )
            .child(self.colors(p, cx))
            .child(
                Button::new("save-tag")
                    .small()
                    .primary()
                    .disabled(
                        raw.is_empty()
                            || (editing.is_none() && self.paths.is_empty() && existing.is_some()),
                    )
                    .label(action)
                    .on_click(cx.listener(|this, _, w, cx| this.save(w, cx))),
            );
        let mut block = stack().flex_none();
        if let Some(old) = editing {
            let count = ws
                .marks
                .counts
                .get(&old.to_lowercase())
                .map_or(0, |(_, n)| *n);
            let name = old.to_owned();
            let delete = Button::new("delete-tag")
                .small()
                .custom(tinted_action(p.error, cx))
                .when(self.deleting, |b| b.danger())
                .label(if self.deleting {
                    tr("确认删除标签")
                } else {
                    tr("删除标签")
                })
                .on_click(cx.listener(move |this, _, w, cx| {
                    if this.deleting {
                        let _ = crate::tool_window::with_main(
                            this.main,
                            &this.owner,
                            cx,
                            |ws, w, cx| {
                                ws.revise_tags(
                                    Revision::Delete(&HashSet::from([name.to_lowercase()])),
                                    w,
                                    cx,
                                )
                            },
                        );
                        this.reset(w, cx);
                    } else {
                        this.deleting = true;
                        cx.notify()
                    }
                }));
            if self.deleting {
                let saved = ws
                    .desktop
                    .quick_tools
                    .searches
                    .iter()
                    .filter(|(_, c)| has(&c.tags, old))
                    .count();
                return block
                    .child(
                        row()
                            .child(marker(
                                ws.tag_color(old),
                                ws.desktop.quick_tools.display(),
                                10.,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.error)
                                    .child(old.to_owned()),
                            )
                            .child(cancel)
                            .child(delete),
                    )
                    .child(div().text_color(p.muted).child(render(
                        "将从 {} 个项目中移除此标签, 原文件不受影响",
                        &[count.to_string()],
                    )))
                    .when(saved > 0, |d| {
                        d.child(div().text_color(p.error).child(render(
                            "同时删除引用此标签的 {} 个已保存搜索",
                            &[saved.to_string()],
                        )))
                    });
            }
            let brush = old.to_owned();
            line = line.child(cancel);
            block = block.child(line).child(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(p.muted)
                            .text_size(px(12.))
                            .child(render(
                                "修改会应用到全部 {} 个已标记项目",
                                &[count.to_string()],
                            )),
                    )
                    .child(
                        Button::new("tag-brush")
                            .small()
                            .custom(tinted_action(p.accent, cx))
                            .label(tr("连续标记"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                w.remove_window();
                                let _ = crate::tool_window::with_main(
                                    this.main,
                                    &this.owner,
                                    cx,
                                    |ws, w, cx| ws.tag_brush(&brush, w, cx),
                                );
                            })),
                    )
                    .child(delete),
            );
        } else {
            block = block.child(line)
        }
        block.when_some(self.error.clone(), |d, e| {
            d.child(div().text_color(p.error).child(e))
        })
    }
}
impl Editor {
    fn chip(
        &self,
        i: usize,
        item: &(String, u8, usize),
        count: usize,
        ws: &Workspace,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let p = ws.palette;
        let (name, color, uses) = item;
        let color = *color;
        let tint = hue(color);
        let total = self.paths.len();
        let partial = count > 0 && count < total;
        let active = self.editing.as_ref() == Some(name);
        let selected = self
            .batch
            .as_ref()
            .map_or(count > 0, |b| b.selected.contains(&name.to_lowercase()));
        let assigning = total > 0 && self.editing.is_none();
        let label = name.to_owned();
        let edit = name.to_owned();
        let right = name.to_owned();
        let tip = name.to_owned();
        let remove = name.to_owned();
        let mut chip = div()
            .id(("chip", i))
            .flex()
            .flex_none()
            .items_center()
            .h(px(28.))
            .max_w(px(236.))
            .pl(px(8.))
            .pr(px(4.))
            .gap(px(5.))
            .rounded(theme::RADIUS)
            .border_1()
            .border_color(if active {
                p.accent
            } else if selected {
                tint.opacity(0.5)
            } else {
                p.border
            })
            .bg(if active {
                p.selected
            } else if selected {
                tint.opacity(0.12)
            } else {
                p.chrome
            })
            .child(marker(color, ws.desktop.quick_tools.display(), 9.))
            .child(div().min_w_0().truncate().child(name.clone()))
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
        if let Some(batch) = &self.batch {
            let key = name.to_lowercase();
            return chip
                .pr(px(8.))
                .child(
                    div()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(uses.to_string()),
                )
                .when(batch.confirmation.is_none(), |chip| {
                    chip.hover(move |s| s.border_color(tint))
                        .child(
                            div()
                                .size(px(14.))
                                .flex_none()
                                .rounded_sm()
                                .border_1()
                                .border_color(if selected { p.accent } else { p.muted })
                                .bg(if selected { p.accent } else { p.canvas })
                                .when(selected, |d| {
                                    d.child(
                                        icon("check")
                                            .monochrome(true)
                                            .size(px(12.))
                                            .text_color(p.canvas),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(batch) = &mut this.batch {
                                batch.toggle(key.clone());
                                cx.notify();
                            }
                        }))
                });
        }
        chip = chip.when(!self.deleting, |chip| {
            chip.hover(move |s| s.border_color(tint))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.begin_edit(&right, color, w, cx)
                    }),
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    if assigning {
                        if count < total {
                            this.set_mark(&label, true, w, cx)
                        }
                    } else if !active {
                        this.begin_edit(&label, color, w, cx)
                    }
                }))
        });
        if total == 0 || partial {
            chip = chip.child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(if partial {
                        format!("{count}/{total}")
                    } else {
                        uses.to_string()
                    }),
            );
        }
        if assigning && count < total {
            chip = chip.child(icon("plus").text_color(p.muted).size(px(12.)));
        }
        if !self.deleting {
            chip = chip.child(
                div()
                    .id(("edit-tag", i))
                    .size(px(18.))
                    .rounded_sm()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(p.hover))
                    .child(icon("rename").size(px(15.)).text_color(p.muted))
                    .tooltip(|w, cx| Tooltip::new(tr("编辑标签")).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        if !active {
                            this.begin_edit(&edit, color, w, cx)
                        }
                    })),
            );
        }
        if selected && assigning {
            chip = chip.child(
                div()
                    .id(("remove-one", i))
                    .size(px(18.))
                    .rounded_sm()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(tint.opacity(0.22)))
                    .child(icon("close").text_color(p.text).size(px(13.)))
                    .tooltip(|w, cx| Tooltip::new(tr("仅从所选项目移除")).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.set_mark(&remove, false, w, cx)
                    })),
            );
        }
        chip
    }

    fn library(
        &self,
        ws: &Workspace,
        catalog: &[(String, u8, usize)],
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = ws.palette;
        let query = if self.editing.is_some() {
            String::new()
        } else {
            self.field.read(cx).value().trim().to_lowercase()
        };
        let mut counts = BTreeMap::<String, usize>::new();
        for path in self.paths.iter() {
            for tag in ws.marks.get(path).tags.iter() {
                *counts.entry(tag.to_lowercase()).or_default() += 1;
            }
        }
        let mut assigned = wrap();
        let mut choices = wrap();
        let mut available = 0;
        for (i, item) in catalog.iter().enumerate() {
            let key = item.0.to_lowercase();
            let count = counts.get(&key).copied().unwrap_or_default();
            if count > 0 {
                assigned = assigned.child(self.chip(i, item, count, ws, cx));
            } else if key.contains(&query) {
                available += 1;
                choices = choices.child(self.chip(i, item, count, ws, cx));
            }
        }
        let mut body = stack().gap(theme::GAP);
        let has_assigned = !counts.is_empty();
        if has_assigned {
            let head = caption(tr("已添加"), counts.len(), p).when(self.editing.is_none(), |d| {
                d.child(div().flex_1()).child(
                    Button::new("remove-tags")
                        .small()
                        .custom(tinted_action(p.error, cx))
                        .label(tr("移除全部标签"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = crate::tool_window::with_main(
                                this.main,
                                &this.owner,
                                cx,
                                |ws, w, cx| {
                                    ws.mark_paths(
                                        &this.paths,
                                        &counts.keys().cloned().collect::<Vec<_>>(),
                                        false,
                                        w,
                                        cx,
                                    )
                                },
                            );
                            cx.notify();
                        })),
                )
            });
            body = body.child(head).child(assigned);
        }
        if available > 0 {
            body = body
                .when(has_assigned, |d| d.child(div().mt_1().h(px(1.)).bg(p.line)))
                .child(caption(
                    if self.paths.is_empty() {
                        tr("标签库")
                    } else {
                        tr("可添加")
                    },
                    available,
                    p,
                ))
                .child(choices);
        } else if !has_assigned {
            body = body.child(
                row()
                    .justify_center()
                    .h(px(64.))
                    .text_color(p.muted)
                    .child(icon("tag").size(px(16.)))
                    .child(if query.is_empty() {
                        tr("输入名称创建第一个标签")
                    } else {
                        tr("没有匹配的标签")
                    }),
            );
        }
        self.scrolling_tags(body, p, w)
    }
    fn scrolling_tags(&self, body: Div, p: Palette, w: &Window) -> Div {
        let (reserved, cap) = if self.batch.is_some() {
            (262., 246.)
        } else if self.editing.is_some() {
            (361., 152.)
        } else {
            (361., 186.)
        };
        let list = div()
            .id("tag-items")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .px(theme::INSET)
            .py_2()
            .min_h(px(92.))
            .max_h((w.viewport_size().height - px(reserved)).clamp(px(92.), px(cap)))
            .child(body);
        div()
            .relative()
            .border_1()
            .rounded(theme::RADIUS)
            .border_color(p.border)
            .child(list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.scroll).scrollbar_show(ScrollbarShow::Always)),
            )
    }
}
// 用同一条文件名示意不同的显示方式, 切换时不改动任何文件
fn sample(style: TagDisplay, p: Palette) -> Div {
    let name = div().h(px(3.)).w(px(22.)).rounded_sm().bg(p.muted);
    let badge = div()
        .w(px(15.))
        .h(px(8.))
        .rounded(px(2.))
        .bg(hue(5).opacity(0.36))
        .flex()
        .items_center()
        .justify_center()
        .child(div().w(px(8.)).h(px(2.)).bg(hue(5)));
    let line = row()
        .gap_1()
        .h(px(16.))
        .child(icon("file").size(px(15.)).text_color(p.muted))
        .child(name);
    match style {
        TagDisplay::Dots => line.child(dot(0).size(px(6.))).child(dot(5).size(px(6.))),
        TagDisplay::Icons => line
            .gap(px(2.))
            .child(marker(0, style, 6.))
            .child(marker(5, style, 6.)),
        TagDisplay::Badges => line.child(badge),
        TagDisplay::Column => line
            .child(div().mx_1().h(px(14.)).w(px(1.)).bg(p.muted.opacity(0.55)))
            .child(badge),
        TagDisplay::Hidden => line,
    }
}
impl Editor {
    fn styles(&self, ws: &Workspace, cx: &Context<Self>) -> Div {
        let p = ws.palette;
        let current = ws.desktop.quick_tools.display();
        let mut options = row().gap(theme::GAP);
        for (i, (title, style)) in DISPLAY_CHOICES.into_iter().enumerate() {
            let active = current == style;
            options = options.child(
                div()
                    .id(("display-tags", i))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .h(px(50.))
                    .rounded(theme::RADIUS)
                    .border_1()
                    .border_color(if active { p.accent } else { p.border })
                    .bg(if active { p.selected } else { p.chrome })
                    .text_color(if active { p.accent } else { p.text })
                    .hover(move |s| s.border_color(p.accent))
                    .child(sample(style, p))
                    .child(div().text_size(px(12.)).child(tr(title)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = crate::tool_window::with_main(
                            this.main,
                            &this.owner,
                            cx,
                            |ws, w, cx| {
                                ws.desktop.quick_tools.set_display(style);
                                ws.refresh_tag_display(w, cx);
                                ws.remember(w);
                            },
                        );
                        cx.notify();
                    })),
            );
        }
        stack()
            .flex_none()
            .gap(theme::GAP)
            .child(
                row().child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(tr("标签显示方式")),
                ),
            )
            .child(options)
    }
}

impl Render for Editor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let ws = owner.read(cx);
        let p = ws.palette;
        if ws.desktop.quick_tools.disable_tags {
            return div().child(tr("文件标签已关闭"));
        }
        let catalog = ws.catalog_tags();
        if let Some(batch) = &self.batch {
            return self.batch_view(ws, &catalog, batch, w, cx);
        }
        let total = self.paths.len();
        let title = match total {
            0 => tr("点击标签编辑名称和颜色, 数字表示使用次数").to_owned(),
            1 => crate::tab::path_title(&self.paths[0]),
            _ => render("已选 {} 项", &[total.to_string()]),
        };
        let hint = match ws.desktop.quick_tools.display() {
            TagDisplay::Icons | TagDisplay::Dots => {
                tr("标记显示在名称列末尾, 手动设置的文件标签列优先")
            }
            TagDisplay::Column => tr("有标签的文件夹会自动显示文件标签列, 手动设置优先"),
            TagDisplay::Hidden => tr("仅隐藏列表中的标签, 已添加的标签仍会保留"),
            _ => tr("显示方式适用于所有文件夹, 手动设置优先"),
        };
        stack()
            .gap(px(10.))
            .child(
                row()
                    .child(icon(if total == 0 { "tag" } else { "file" }).size(px(16.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .child(title),
                    )
                    .when(!catalog.is_empty() && self.editing.is_none(), |d| {
                        d.child(
                            Button::new("batch-tags")
                                .small()
                                .custom(tinted_action(p.accent, cx))
                                .label(tr("批量管理"))
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.set_batch(true, w, cx)),
                                ),
                        )
                    }),
            )
            .child(self.controls(ws, &catalog, cx))
            .child(self.library(ws, &catalog, w, cx))
            .when(!self.deleting, |d| d.child(self.styles(ws, cx)))
            .when(self.editing.is_none(), |d| {
                d.child(
                    row()
                        .border_t_1()
                        .border_color(p.border)
                        .pt_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(hint),
                        )
                        .child(
                            Button::new("done")
                                .small()
                                .primary()
                                .label(tr("完成"))
                                .on_click(|_, w, _| w.remove_window()),
                        ),
                )
            })
    }
}
