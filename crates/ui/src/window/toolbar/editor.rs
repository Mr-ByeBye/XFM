//! 与日常工具栏共享行布局,编辑操作独占下方一条,不挤占按钮或搜索框.
use super::*;
pub(super) const CONTROLS: Pixels = px(34.);

struct Ghost(Item, Palette);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.1;
        div()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .h(theme::ROW)
            .px(theme::GAP)
            .bg(p.chrome)
            .border_1()
            .border_color(p.accent)
            .text_color(p.text)
            .text_size(theme::BODY_TEXT)
            .child(self.0.glyph(p))
            .child(self.0.label)
    }
}

impl Workspace {
    pub(super) fn toolbar_controls(&self, edit: Edit, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = self.palette;
        let view = cx.weak_entity();
        let hidden: Vec<_> = ordered(&self.toolbar_settings)
            .into_iter()
            .filter(|it| it.hidden(&self.toolbar_settings))
            .collect();
        let bar = div()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .w_full()
            .h(CONTROLS)
            .flex_shrink_0()
            .px(theme::INSET)
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .children([false, true].map(|fixed| {
                let label = if fixed {
                    xfm_core::tr("固定两行")
                } else {
                    xfm_core::tr("自动分行")
                };
                Button::new(label)
                    .outline()
                    .small()
                    .label(label)
                    .selected(edit.fixed == fixed)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if fixed == is_fixed(&this.toolbar_settings) {
                            return;
                        }
                        if fixed {
                            fix_rows(&mut this.toolbar_settings, edit.auto_wrap);
                        } else {
                            auto_rows(&mut this.toolbar_settings);
                        }
                        this.remember(window);
                        cx.notify();
                    }))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.muted)
                    .text_size(theme::SMALL_TEXT)
                    .child(if edit.fixed {
                        xfm_core::tr("拖动到任意一行, 右键可指定位置")
                    } else if edit.auto_wrap.is_some() {
                        xfm_core::tr("拖动后固定两行, 可切回自动分行")
                    } else {
                        xfm_core::tr("点击固定两行可添加第二行")
                    }),
            )
            .children(
                [
                    (
                        "toolbar-add-separator",
                        "添加分隔线",
                        item("sep1", "", "分隔线"),
                        Drag::NewSeparator,
                        edit.can_separator,
                    ),
                    (
                        "toolbar-add-gap",
                        "添加弹性间隔",
                        item("gap", "", "弹性间隔"),
                        Drag::NewGap,
                        edit.can_gap,
                    ),
                ]
                .map(|(id, label, ghost, source, can_insert)| {
                    div()
                        .id(id)
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .h(theme::ROW)
                        .px(theme::GAP)
                        .gap(theme::GAP)
                        .rounded_sm()
                        .border_1()
                        .border_color(p.border)
                        .text_color(p.text)
                        .child(icon("plus").size(px(14.)))
                        .child(xfm_core::tr(label))
                        .when(!can_insert, |button| button.opacity(0.4))
                        .when(can_insert, |button| {
                            button
                                .cursor_move()
                                .hover(move |s| s.bg(p.hover))
                                .on_drag(source, move |_, _, _, cx| {
                                    cx.new(|_| Ghost(ghost.localized(), p))
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    edit.place(
                                        &mut this.toolbar_settings,
                                        source,
                                        Target::At("", true),
                                    );
                                    this.remember(window);
                                    cx.notify();
                                }))
                        })
                }),
            );
        let bar = if hidden.is_empty() {
            bar
        } else {
            bar.child(
                Button::new("toolbar-restore-item")
                    .small()
                    .ghost()
                    .label(xfm_core::tr("恢复图标"))
                    .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |menu, _, _| {
                        hidden.iter().copied().fold(menu, |menu, it| {
                            let view = view.clone();
                            menu.item(PopupMenuItem::new(it.label).on_click(
                                move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        edit.preserve(&mut this.toolbar_settings);
                                        if it.id == "columns" {
                                            this.toolbar_settings.show_columns = true;
                                        } else if it.id == "tree" {
                                            this.toolbar_settings.show_tree = true;
                                        }
                                        this.toolbar_settings.hidden.remove(it.id);
                                        this.remember(window);
                                        cx.notify();
                                    });
                                },
                            ))
                        })
                    }),
            )
        };
        bar.child(
            Button::new("toolbar-reset")
                .small()
                .ghost()
                .label(xfm_core::tr("恢复默认"))
                .on_click(cx.listener(|this, _, window, cx| {
                    reset(&mut this.toolbar_settings);
                    this.remember(window);
                    cx.notify();
                })),
        )
        .child(
            Button::new("toolbar-end")
                .small()
                .primary()
                .label(xfm_core::tr("完成"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.editing_toolbar = false;
                    cx.notify()
                })),
        )
        .into_any_element()
    }

    pub(super) fn edit_item(
        &self,
        slot: &layout::Slot,
        edit: Edit,
        after_gap: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let it = slot.item;
        let left_edge = after_gap && !slot.left;
        let p = self.palette;
        let gap = is_gap(it.id);
        let search = it.id == "search-box";
        let size = self.toolbar_settings.icon_size();
        let height = px(button_size(size).1);
        let view = cx.weak_entity();
        let button = div()
            .id("drag")
            .relative()
            .flex()
            .justify_center()
            .items_center()
            .h(height)
            .w_full()
            .overflow_hidden()
            .rounded_sm()
            .bg(p.header)
            .hover(move |s| s.bg(p.hover))
            .cursor_move()
            .when(gap, |b| {
                b.border_x_1()
                    .border_color(p.accent)
                    .text_color(p.muted)
                    .child("↔")
            })
            .when(search, |b| {
                b.gap(theme::GAP)
                    .child(icon("search"))
                    .child(xfm_core::i18n::render(
                        "搜索栏  {} px",
                        &[self.search_width().to_string()],
                    ))
            })
            .when(!gap && !search, |b| {
                if it.symbol.is_empty() {
                    return b.child(separator(p).bg(p.muted));
                }
                let (symbol, label) = match it.id {
                    "appearance" => appearance_item(self.appearance),
                    "copy-other" => (self.copy_other_direction().0, it.label),
                    "display" => (self.pane(self.active).tab().display.item().0, it.label),
                    "sidebar" if self.sidebar_right() => ("sidebar-right", it.label),
                    _ => (it.symbol, it.label),
                };
                b.child(
                    icon(symbol)
                        .monochrome(!self.desktop.view.color_icons)
                        .size(px(f32::from(size))),
                )
                .when(slot.label, |b| {
                    b.text_sm().whitespace_nowrap().gap(px(4.)).child(label)
                })
            })
            .on_drag(Drag::Existing(it), move |_, _, _, cx| {
                cx.new(|_| Ghost(it, p))
            })
            .child(
                div().absolute().inset_0().flex().children(
                    [false, true]
                        .map(|after| edit.zone(Target::At(it.id, after), after, p, cx).flex_1()),
                ),
            );
        let button = button.context_menu(move |mut menu, _, _| {
            for (source, enabled, before, after_label) in [
                (
                    Drag::NewSeparator,
                    edit.can_separator,
                    "在前面插入分隔线",
                    "在后面插入分隔线",
                ),
                (
                    Drag::NewGap,
                    edit.can_gap,
                    "在前面插入弹性间隔",
                    "在后面插入弹性间隔",
                ),
            ] {
                if !enabled {
                    continue;
                }
                for (after, label) in [
                    (false, xfm_core::tr(before)),
                    (true, xfm_core::tr(after_label)),
                ] {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            edit.place(
                                &mut this.toolbar_settings,
                                source,
                                Target::At(it.id, after),
                            );
                            this.remember(window);
                            cx.notify();
                        });
                    }));
                }
                menu = menu.separator();
            }
            for (row, end, label) in [
                (0, false, xfm_core::tr("移到第一行开头")),
                (0, true, xfm_core::tr("移到第一行末尾")),
                (1, false, xfm_core::tr("移到第二行开头")),
                (1, true, xfm_core::tr("移到第二行末尾")),
            ] {
                let view = view.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        edit.place(
                            &mut this.toolbar_settings,
                            Drag::Existing(it),
                            Target::Edge(row, end),
                        );
                        this.show_toolbar_edge(row, end);
                        this.remember(window);
                        cx.notify();
                    });
                }));
            }
            let split_view = view.clone();
            menu = menu
                .item(PopupMenuItem::new(xfm_core::tr("从此项换行")).on_click(
                    move |_, window, cx| {
                        let _ = split_view.update(cx, |this, cx| {
                            fix_rows(&mut this.toolbar_settings, Some(it.id));
                            this.show_toolbar_edge(1, false);
                            this.remember(window);
                            cx.notify();
                        });
                    },
                ))
                .separator();
            let title = if gap {
                xfm_core::tr("移除弹性间隔").to_owned()
            } else if is_separator(it.id) {
                xfm_core::tr("移除分隔线").to_owned()
            } else {
                xfm_core::i18n::render("隐藏 \"{}\"", &[it.label.to_string()])
            };
            let view = view.clone();
            menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    edit.preserve(&mut this.toolbar_settings);
                    if gap {
                        remove_gap(&mut this.toolbar_settings, it.id);
                    } else {
                        if it.id == "columns" {
                            this.toolbar_settings.show_columns = false;
                        } else if it.id == "tree" {
                            this.toolbar_settings.show_tree = false;
                        } else {
                            this.toolbar_settings.hidden.insert(it.id.into());
                        }
                    }
                    this.remember(window);
                    cx.notify();
                });
            }))
        });
        let outer = div()
            .id(it.id)
            .flex()
            .items_center()
            .h(height)
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(it.label).build(window, cx)
            });
        if gap {
            return outer
                .flex_1()
                .min_w(theme::INSET)
                .child(button)
                .into_any_element();
        }
        if !search {
            return outer
                .w(px(slot.width))
                .flex_shrink_0()
                .child(button)
                .into_any_element();
        }
        let width = self.search_width();
        let grip = |cx: &Context<Self>| {
            Self::resize_handle(
                ResizeDrag::Search { width, left_edge },
                "search-resize",
                p.accent,
                cx,
            )
            .w(px(10.))
        };
        outer
            .w(px(f32::from(width)))
            .min_w(px(f32::from(theme::SEARCH_MIN)))
            .when(left_edge, |row| row.child(grip(cx)))
            .child(div().flex_1().min_w_0().child(button))
            .when(!left_edge, |row| row.child(grip(cx)))
            .into_any_element()
    }
}
