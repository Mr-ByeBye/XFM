use super::*;
use crate::window::toolbar::{
    ROW_BREAK, auto_rows, can_add_gap, can_add_separator, fix_rows, insert_gap, insert_separator,
    is_fixed, is_gap, is_separator, ordered, remove_gap, reposition,
};
use xfm_core::ToolbarSettings;

#[derive(Clone, Copy)]
enum Edit {
    Transfer,
    Shift(bool),
    AddGap(&'static str),
    AddSeparator(&'static str),
    RemoveGap,
    BreakBefore,
    AutoRows,
}

fn can_hide(id: &str) -> bool {
    id != ROW_BREAK && !is_gap(id)
}

impl Settings {
    fn edit_toolbar(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut opts = owner.read(cx).toolbar_settings.clone();
        match edit {
            Edit::AddGap(target) | Edit::AddSeparator(target) => {
                let insert = if matches!(edit, Edit::AddGap(_)) {
                    insert_gap
                } else {
                    insert_separator
                };
                let Some(id) = insert(&mut opts, target, true) else {
                    return;
                };
                self.toolbar_selection = Some(id);
            }
            Edit::RemoveGap => {
                let Some(id) = self.toolbar_selection.filter(|id| is_gap(id)) else {
                    return;
                };
                remove_gap(&mut opts, id);
                self.toolbar_selection = None;
            }
            Edit::BreakBefore => {
                let Some(id) = self.toolbar_selection else {
                    return;
                };
                if is_fixed(&opts)
                    || !ordered(&opts)
                        .iter()
                        .any(|it| it.id == id && !it.hidden(&opts))
                {
                    return;
                }
                fix_rows(&mut opts, Some(id));
                self.toolbar_selection = Some(ROW_BREAK);
            }
            Edit::AutoRows => {
                auto_rows(&mut opts);
                if self.toolbar_selection == Some(ROW_BREAK) {
                    self.toolbar_selection = None;
                }
            }
            Edit::Transfer => {
                let Some(id) = self.toolbar_selection.filter(|id| can_hide(id)) else {
                    return;
                };
                if id == "columns" {
                    opts.show_columns = !opts.show_columns;
                } else if id == "tree" {
                    opts.show_tree = !opts.show_tree;
                } else if !opts.hidden.remove(id) {
                    opts.hidden.insert(id.into());
                    if is_separator(id) {
                        self.toolbar_selection = None;
                    }
                }
            }
            Edit::Shift(down) => {
                let Some(id) = self.toolbar_selection else {
                    return;
                };
                let items: Vec<_> = ordered(&opts)
                    .into_iter()
                    .filter(|it| !it.hidden(&opts))
                    .collect();
                let Some(index) = items.iter().position(|it| it.id == id) else {
                    return;
                };
                let Some(target) = items.get(if down {
                    index + 1
                } else {
                    index.saturating_sub(1)
                }) else {
                    return;
                };
                reposition(&mut opts, id, target.id, down);
            }
        }
        // 新增或移动的项目可能刚好超出列表可视范围.
        if let Some(id) = self.toolbar_selection
            && let Some(index) = ordered(&opts)
                .iter()
                .filter(|it| !it.hidden(&opts))
                .position(|it| it.id == id)
        {
            self.toolbar_visible_scroll.scroll_to_item(index);
        }
        self.apply(Change::ToolbarLayout(opts), window, cx);
    }

    pub(super) fn tab_buttons(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        use xfm_core::tr;
        let view = &main.desktop.view;
        let toolbar = &main.toolbar_settings;
        let cell = || {
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(108.))
                .flex_none()
        };
        let row = || div().flex().items_center().gap_2().py_2();
        let mut body = div().px(theme::INSET).pb_2().child(
            row()
                .text_color(p.muted)
                .child(div().flex_1().child(tr("按钮")))
                .child(cell().child(tr("标签栏")))
                .child(cell().child(tr("工具栏"))),
        );
        for (tree, id, label, tab, bar) in [
            (
                true,
                "tree",
                "树形列表",
                !view.hide_tree_button,
                toolbar.show_tree,
            ),
            (
                false,
                "columns",
                "分栏浏览",
                !view.hide_column_button,
                toolbar.show_columns,
            ),
        ] {
            let key = if tree {
                visibility::OptionKey::TreeButton
            } else {
                visibility::OptionKey::ColumnButton
            };
            body = body.child(divider(p)).child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                crate::icons::icon(id)
                                    .size(px(17.))
                                    .monochrome(!view.color_icons),
                            )
                            .child(tr(label)),
                    )
                    .child(
                        cell().child(
                            Switch::new(("show-tab", usize::from(tree)))
                                .small()
                                .checked(tab)
                                .on_click(cx.listener(move |s, on, w, cx| {
                                    s.apply(Change::View(key.clone(), *on), w, cx)
                                })),
                        ),
                    )
                    .child(
                        cell().child(
                            Switch::new(("show-tool", usize::from(tree)))
                                .small()
                                .checked(bar)
                                .on_click(cx.listener(move |s, on, w, cx| {
                                    let Some(main) = s.owner.upgrade() else {
                                        return;
                                    };
                                    let mut opts = main.read(cx).toolbar_settings.clone();
                                    if tree {
                                        opts.show_tree = *on
                                    } else {
                                        opts.show_columns = *on
                                    }
                                    s.apply(Change::ToolbarLayout(opts), w, cx);
                                })),
                        ),
                    ),
            );
        }
        body.child(
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .child(tr("两个位置可独立开关, 工具栏中的顺序可在工具栏布局中调整")),
        )
    }

    pub(super) fn toolbar_editor(
        &self,
        opts: &ToolbarSettings,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let items = ordered(opts);
        let visible: Vec<_> = items.iter().filter(|it| !it.hidden(opts)).collect();
        let pos = visible
            .iter()
            .position(|it| Some(it.id) == self.toolbar_selection);
        let fixed = is_fixed(opts);
        let column = |hidden: bool| {
            let rows: Vec<_> = items
                .iter()
                .copied()
                .filter(|it| it.hidden(opts) == hidden)
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(theme::GAP)
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(theme::ROW - theme::GAP)
                        .child(if hidden {
                            xfm_core::tr("已隐藏")
                        } else {
                            xfm_core::tr("已显示")
                        })
                        .when(!hidden, |header| {
                            let (label, edit) = if fixed {
                                (xfm_core::tr("自动分行"), Edit::AutoRows)
                            } else {
                                (xfm_core::tr("从此项换行"), Edit::BreakBefore)
                            };
                            header.child(
                                Button::new("toolbar-wrap")
                                    .xsmall()
                                    .outline()
                                    .label(label)
                                    .disabled(!fixed && pos.is_none())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.edit_toolbar(edit, window, cx)
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .id(if hidden {
                            "hidden-tools"
                        } else {
                            "visible-tools"
                        })
                        .h(theme::ROW * 9. + px(2.))
                        .border_1()
                        .border_color(p.border)
                        .bg(p.canvas)
                        .overflow_y_scroll()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .when(!hidden, |list| {
                            list.track_scroll(&self.toolbar_visible_scroll)
                        })
                        .when(hidden && rows.is_empty(), |list| {
                            list.child(
                                div()
                                    .p(theme::INSET)
                                    .text_color(p.muted)
                                    .child(xfm_core::tr("暂无隐藏项")),
                            )
                        })
                        .children(rows.into_iter().map(|it| {
                            let selected = Some(it.id) == self.toolbar_selection;
                            div()
                                .id(it.id)
                                .flex()
                                .items_center()
                                .gap(theme::GAP)
                                .px(theme::GAP)
                                .h(theme::ROW)
                                .cursor_pointer()
                                .when(selected, |row| row.bg(p.selected).text_color(p.accent))
                                .when(!selected, |row| row.hover(move |style| style.bg(p.hover)))
                                .when(it.id == ROW_BREAK, |row| {
                                    row.text_color(p.accent)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(div().w(px(22.)).h(px(1.)).bg(p.accent))
                                        .child(it.label)
                                        .child(div().flex_1().h(px(1.)).bg(p.accent))
                                })
                                .when(it.id != ROW_BREAK, |row| {
                                    row.child(
                                        div().w(px(22.)).flex().justify_center().child(it.glyph(p)),
                                    )
                                    .child(it.label)
                                })
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, window, cx| {
                                        this.toolbar_selection = Some(it.id);
                                        if event.click_count() == 2 && can_hide(it.id) {
                                            this.edit_toolbar(Edit::Transfer, window, cx)
                                        }
                                        cx.notify()
                                    },
                                ))
                        })),
                )
        };
        // 主窗口也能独立编辑, 已移除的间隔和分界不能再充当插入位置.
        let selected = self
            .toolbar_selection
            .filter(|id| items.iter().any(|it| it.id == *id));
        let can_transfer = selected.is_some_and(can_hide);
        let gap_selected = pos.is_some_and(|i| is_gap(visible[i].id));
        let separator_selected = pos.is_some_and(|i| is_separator(visible[i].id));
        let actions = div().flex().flex_col().gap(theme::GAP).children(
            [
                (
                    "forward",
                    xfm_core::tr("隐藏选中项"),
                    Edit::Transfer,
                    can_transfer && pos.is_some(),
                ),
                (
                    "back",
                    xfm_core::tr("恢复选中项"),
                    Edit::Transfer,
                    can_transfer && pos.is_none(),
                ),
                (
                    "up",
                    xfm_core::tr("上移"),
                    Edit::Shift(false),
                    pos.is_some_and(|i| i > 0),
                ),
                (
                    "move-down",
                    xfm_core::tr("下移"),
                    Edit::Shift(true),
                    pos.is_some_and(|i| i + 1 < visible.len()),
                ),
            ]
            .map(|(symbol, label, edit, enabled)| {
                Button::new(label)
                    .small()
                    .outline()
                    .child(crate::icons::icon(symbol))
                    .tooltip(label)
                    .disabled(!enabled)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_toolbar(edit, window, cx)),
                    )
            }),
        );
        div()
            .flex()
            .flex_col()
            .p(theme::INSET)
            .gap(theme::GAP)
            .child(div().text_color(p.muted).child(xfm_core::tr(
                "双击可隐藏或恢复图标, 也可以在主窗口右键选择编辑工具栏",
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::GAP)
                    .children(
                        [
                            (
                                "toolbar-add-separator",
                                "添加分隔线",
                                "在后面插入分隔线",
                                can_add_separator(opts),
                                Edit::AddSeparator(selected.unwrap_or("")),
                            ),
                            (
                                "toolbar-add-gap",
                                "添加弹性间隔",
                                "在后面插入弹性间隔",
                                can_add_gap(opts),
                                Edit::AddGap(selected.unwrap_or("")),
                            ),
                        ]
                        .map(|(id, label, tip, enabled, action)| {
                            Button::new(id)
                                .small()
                                .outline()
                                .label(xfm_core::tr(label))
                                .when(pos.is_some(), |b| b.tooltip(xfm_core::tr(tip)))
                                .disabled(!enabled || (selected.is_some() && pos.is_none()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit_toolbar(action, window, cx)
                                }))
                        }),
                    )
                    .child(
                        Button::new("toolbar-remove-spacing")
                            .small()
                            .outline()
                            .label(xfm_core::tr("移除"))
                            .when(separator_selected, |b| {
                                b.tooltip(xfm_core::tr("移除分隔线"))
                            })
                            .when(gap_selected, |b| b.tooltip(xfm_core::tr("移除弹性间隔")))
                            .disabled(!gap_selected && !separator_selected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_toolbar(
                                    if separator_selected {
                                        Edit::Transfer
                                    } else {
                                        Edit::RemoveGap
                                    },
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("toolbar-default")
                            .small()
                            .outline()
                            .label(xfm_core::tr("恢复工具栏布局..."))
                            .on_click(cx.listener(|this, _, _, cx| this.ask(Confirm::Buttons, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::INSET)
                    .child(column(false))
                    .child(actions)
                    .child(column(true)),
            )
    }
}
