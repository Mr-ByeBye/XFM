use super::*;
use gpui::{ScrollStrategy, uniform_list};
use gpui_component::tooltip::Tooltip;
use plan::Source;
use std::rc::Rc;

impl Settings {
    pub(super) fn menu_columns(&self, plan: Plan, p: Palette, cx: &Context<Self>) -> Div {
        let plan = Rc::new(plan);
        #[cfg(windows)]
        let inline = plan.ids.iter().any(|id| id == "win:inline");
        let current = self.catalog.editor.origin;
        let origins = plan.origins.clone();
        let owner = cx.weak_entity();
        let filter = Button::new("menu-origin")
            .xsmall()
            .ghost()
            .label(current.title())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                for &origin in &origins {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(origin.title())
                            .checked(origin == current)
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.catalog.editor.origin = origin;
                                    this.catalog.search_changed();
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });
        let heading = || {
            div()
                .flex()
                .items_center()
                .gap(theme::GAP)
                .h(theme::MENU)
                .px(theme::INSET)
                .bg(p.header)
                .border_b_1()
                .border_color(p.border)
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
        };
        let sources = heading()
            .child(tr("来源"))
            .child(div().flex_1())
            .child(filter);
        let layout = heading()
            .child(tr("主菜单布局"))
            .child(div().flex_1())
            .child(div().pr(theme::GAP).child(tr("已显示")));
        let columns = div().flex().flex_col().gap(theme::GAP);
        #[cfg(windows)]
        let columns = columns.child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(theme::INSET)
                .child(tr("其他 Windows 操作"))
                .child(
                    RadioGroup::horizontal("menu-other-windows")
                        .children(
                            [tr("放入子菜单"), tr("直接显示")]
                                .map(|name| Radio::new(name).small().label(name)),
                        )
                        .selected_index(Some(usize::from(inline)))
                        .on_click(cx.listener(|this, index, w, cx| {
                            this.edit_order(Edit::Inline(*index == 1), w, cx);
                        })),
                ),
        );
        columns.child(
            div()
                .flex()
                .gap(theme::GAP)
                .child(self.menu_column(true, sources, plan.clone(), p, cx))
                .child(self.menu_column(false, layout, plan, p, cx)),
        )
    }

    fn menu_column(
        &self,
        source: bool,
        header: Div,
        plan: Rc<Plan>,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let editor = &self.catalog.editor;
        let (id, count, scroll) = if source {
            ("menu-sources", plan.sources.len(), &editor.source_scroll)
        } else {
            ("menu-order", plan.visible.len(), &editor.scroll)
        };
        let rows = Rows {
            source,
            plan,
            p,
            revision: editor.revision,
        };
        let list = uniform_list(
            id,
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(owner) = this.owner.upgrade() else {
                    return Vec::new();
                };
                let ws = owner.read(cx);
                range
                    .map(|i| rows.row(i, ws, &this.catalog.editor, cx))
                    .collect()
            }),
        )
        .size_full()
        .track_scroll(scroll.clone())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .when(!source, |list| {
            list.on_drag_move(cx.listener(|this, ev: &gpui::DragMoveEvent<Drag>, _, cx| {
                if !ev.bounds.contains(&ev.event.position) {
                    return;
                }
                let delta = if ev.event.position.y < ev.bounds.top() + px(20.) {
                    10.
                } else if ev.event.position.y > ev.bounds.bottom() - px(20.) {
                    -10.
                } else {
                    return;
                };
                let handle = &this.catalog.editor.scroll.0.borrow().base_handle;
                let mut offset = handle.offset();
                offset.y = (offset.y + px(delta))
                    .min(px(0.))
                    .max(-handle.max_offset().height);
                handle.set_offset(offset);
                cx.notify();
            }))
        });
        div()
            .when(source, |d| d.w(gpui::relative(0.44)))
            .when(!source, |d| d.flex_1())
            .min_w_0()
            .border_1()
            .border_color(p.border)
            .bg(p.canvas)
            .rounded(theme::RADIUS)
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .h(theme::MENU * 10.)
                    .overflow_hidden()
                    .when(count > 0, |d| {
                        d.child(list).child(div().absolute().inset_0().child(
                            Scrollbar::vertical(scroll).scrollbar_show(ScrollbarShow::Always),
                        ))
                    })
                    .when(count == 0, |d| {
                        d.child(
                            div()
                                .p(theme::INSET)
                                .text_color(p.muted)
                                .child(tr("没有匹配的菜单项")),
                        )
                    }),
            )
    }
}

// 两栏共享同一份布局快照. 仅为可见行创建控件, 拖放时再核对源和目标
struct Rows {
    source: bool,
    plan: Rc<Plan>,
    p: Palette,
    revision: u64,
}

impl Rows {
    fn row(
        &self,
        i: usize,
        ws: &Workspace,
        editor: &Editor,
        cx: &Context<Settings>,
    ) -> gpui::AnyElement {
        let p = self.p;
        let source = self.source;
        let plan = &self.plan;
        let revision = self.revision;
        let index = if source {
            match plan.sources[i] {
                Source::Heading(origin) => {
                    return div()
                        .flex()
                        .items_center()
                        .h(theme::MENU)
                        .px(theme::INSET)
                        .gap(theme::GAP)
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(origin.title())
                        .child(div().flex_1().h(px(1.)).bg(p.border))
                        .into_any_element();
                }
                Source::Item(index) => index,
            }
        } else {
            plan.visible[i]
        };
        let id = &plan.ids[index];
        let divider = id == "|";
        let program = cfg!(windows) && id.starts_with("source:");
        let extension = layout::extension_name(id).is_some();
        let submenu =
            id.starts_with("branch:") || !source && matches!(id.as_str(), "more" | "mac-open-with");
        let hidden = !divider && plan.hidden(id);
        let implicit = plan.implicit(index);
        let selected = editor.at == Some(index);
        let text = layout::title(id);
        let group = ws.menu_groups.get(id);
        let mut title = group.map_or_else(|| text.clone(), |name| format!("{name} / {text}"));
        if hidden {
            title = format!("{} / {title}", tr("已隐藏"));
        }
        let ghost = text.clone();
        let drag = Drag {
            index,
            id: id.clone(),
            revision,
        };
        let target = id.clone();
        let locate = plan.visible.iter().position(|&j| j == index);
        let checkbox = || {
            let toggle = id.clone();
            Checkbox::new((
                if source {
                    "menu-show-source"
                } else {
                    "menu-show-layout"
                },
                i,
            ))
            .checked(!hidden)
            .on_click(cx.listener(move |this, checked, w, cx| {
                cx.stop_propagation();
                if this.catalog.editor.revision == revision {
                    this.toggle_menu(&toggle, *checked, w, cx);
                }
            }))
        };
        let color = if hidden {
            p.muted
        } else if selected {
            p.accent
        } else {
            p.text
        };
        div()
            .id((if source { "menu-entry" } else { "menu-row" }, i))
            .w_full()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .h(theme::MENU)
            .pl(theme::GAP)
            .pr(px(16.))
            .cursor_pointer()
            .when(selected, |d| d.bg(p.selected))
            .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
            .child(
                icon("grip")
                    .monochrome(true)
                    .size(px(13.))
                    .text_color(p.muted),
            )
            .when(divider, |d| {
                d.child(div().flex_1().h(px(1.)).bg(p.border))
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(tr("分隔线")),
                    )
                    .child(div().flex_1().h(px(1.)).bg(p.border))
            })
            .when(!divider, |d| {
                d.when(!ws.desktop.view.hide_menu_icons, |d| {
                    d.child(
                        icon(if program { "folder" } else { layout::glyph(id) })
                            .colored(ws.desktop.view.menu_uses_color())
                            .size(px(15.))
                            .text_color(
                                if extension || program || layout::glyph(id) == "menu-mac" {
                                    p.accent
                                } else {
                                    p.muted
                                },
                            ),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(color)
                        .when(program, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(text),
                )
                .when(!source, |d| {
                    d.when_some(group, |d, name| {
                        d.child(
                            div()
                                .max_w(gpui::relative(0.30))
                                .truncate()
                                .text_color(p.accent)
                                .text_size(theme::SMALL_TEXT)
                                .child(name.clone()),
                        )
                    })
                })
                .when(program, |d| {
                    d.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.accent)
                            .child(tr("子菜单")),
                    )
                })
                .when(submenu, |d| {
                    d.child(icon("chevron").size(px(13.)).text_color(p.muted))
                })
                .when(source && !implicit, |d| {
                    d.child(
                        icon(if hidden { "hidden-off" } else { "check" })
                            .size(px(14.))
                            .text_color(if hidden { p.muted } else { p.accent }),
                    )
                })
                .when(source && implicit && !program, |d| d.child(checkbox()))
                .when(
                    (source && implicit) || (!source && (program || extension)),
                    |d| {
                        d.child(
                            Button::new((if source { "menu-add" } else { "menu-remove" }, i))
                                .xsmall()
                                .ghost()
                                .child(icon(if implicit { "plus" } else { "close" }).size(px(14.)))
                                .tooltip(tr(if implicit {
                                    "固定到主菜单"
                                } else {
                                    "取消固定"
                                }))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if this.catalog.editor.revision == revision {
                                        this.edit_order(Edit::Pin(index), w, cx);
                                    }
                                })),
                        )
                    },
                )
                .when(!source && !program, |d| d.child(checkbox()))
            })
            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, w, cx| {
                if this.catalog.editor.revision != revision {
                    return;
                }
                this.catalog.editor.at = Some(index);
                if source && implicit && ev.click_count() == 2 {
                    this.edit_order(Edit::Pin(index), w, cx);
                } else if source && let Some(pos) = locate {
                    this.catalog
                        .editor
                        .scroll
                        .scroll_to_item(pos, ScrollStrategy::Center);
                }
                cx.notify();
            }))
            .on_drag(drag, move |_, _, _, cx| {
                cx.new(|_| Preview(ghost.clone(), p))
            })
            .when(!source, |d| {
                d.drag_over::<Drag>(move |s, drag, _, _| {
                    if drag.index == index {
                        s
                    } else if drag.index < index {
                        s.border_b_2().border_color(p.accent)
                    } else {
                        s.border_t_2().border_color(p.accent)
                    }
                })
                .on_drop(cx.listener(move |this, from: &Drag, w, cx| {
                    let Some(owner) = this.owner.upgrade() else {
                        return;
                    };
                    if from.revision != revision || revision != this.catalog.editor.revision {
                        return;
                    }
                    let now = this.menu_plan(owner.read(cx), cx);
                    if now.ids.get(from.index) == Some(&from.id)
                        && now.ids.get(index) == Some(&target)
                    {
                        this.edit_order(Edit::Move(from.index, index), w, cx);
                    }
                }))
            })
            .into_any_element()
    }
}
