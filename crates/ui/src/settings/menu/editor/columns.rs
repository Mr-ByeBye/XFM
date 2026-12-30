use super::*;
use gpui::{ScrollStrategy, uniform_list};
use gpui_component::{menu::ContextMenuExt, tooltip::Tooltip};
use plan::Source;
use std::rc::Rc;

impl Settings {
    pub(super) fn menu_columns(
        &self,
        plan: Plan,
        ws: &Workspace,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let plan = Rc::new(plan);
        let id = self
            .catalog
            .editor
            .at
            .and_then(|i| plan.ids.get(i))
            .map_or("", String::as_str);
        let sources = self.source_heading(plan.origins.clone(), p, cx);
        let layout = self.target_heading(ws, id, p, cx);
        div()
            .flex()
            .flex_grow()
            .flex_shrink_0()
            .min_h(theme::MENU * 8. + px(2.))
            .child(self.menu_column(true, sources, plan.clone(), p, cx))
            .child(self.menu_column(false, layout, plan, p, cx))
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
                range.map(|i| rows.row(i, ws, this, cx)).collect()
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
            .flex()
            .flex_col()
            .when(source, |d| {
                d.w(gpui::relative(0.455))
                    .border_r_1()
                    .border_color(p.border)
            })
            .when(!source, |d| d.flex_1())
            .min_w_0()
            .bg(p.canvas)
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(theme::MENU * 7.)
                    .overflow_hidden()
                    .when(count > 0, |d| {
                        d.child(div().absolute().inset_0().child(list)).child(
                            div().absolute().inset_0().child(
                                Scrollbar::vertical(scroll).scrollbar_show(ScrollbarShow::Always),
                            ),
                        )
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
        settings: &Settings,
        cx: &Context<Settings>,
    ) -> gpui::AnyElement {
        let editor = &settings.catalog.editor;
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
        let extension = layout::extension_name(id).is_some()
            || cfg!(windows) && id.starts_with("leaf:")
            || cfg!(target_os = "macos") && id.starts_with("svc:");
        let app = programs::command(ws, id);
        let hidden = !divider && plan.hidden(id);
        let hidden = app.map_or(hidden, |c| !c.enabled);
        let implicit = plan.implicit(index);
        let selected = editor.at == Some(index);
        let marker = layout::marker(id).is_some();
        let expandable =
            !source && (marker || matches!(id.as_str(), "mac-open-with" | "win-open-with"));
        let expanded = expandable && settings.catalog.opened.contains(id);
        let choice = cfg!(target_os = "macos") && !source && implicit && id.starts_with("ext:");
        #[cfg(target_os = "macos")]
        let hidden = hidden
            || choice
                && groups::hidden(
                    &ws.menu_hides,
                    &settings.catalog.extension,
                    &groups::choice_key(&layout::title(id)),
                );
        let text = layout::title(id);
        let text = app.map_or(text, |c| c.label().to_owned());
        #[cfg(windows)]
        let group = tree::group(ws, id);
        #[cfg(target_os = "macos")]
        let group = if layout::movable(id) {
            layout::secondary(id, &ws.menu_groups).then(|| tr("其他 macOS 操作"))
        } else {
            ws.menu_groups.get(id).map(String::as_str)
        };
        #[cfg(target_os = "macos")]
        let group = app
            .filter(|c| !c.pinned && !c.group.is_empty())
            .map(|c| c.group_label())
            .or(group);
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
        let expand_id = id.clone();
        let locate = plan.visible.iter().position(|&j| j == index);
        let checkbox = || {
            let toggle = id.clone();
            let text = layout::title(id);
            #[cfg(target_os = "macos")]
            let locked = choice
                && settings.catalog.local_choices
                && groups::hidden(&ws.menu_hides, "", &groups::choice_key(&text));
            #[cfg(windows)]
            let locked = false;
            Checkbox::new((
                if source {
                    "menu-show-source"
                } else {
                    "menu-show-layout"
                },
                i,
            ))
            .checked(!hidden)
            .disabled(locked)
            .on_click(cx.listener(move |this, checked, w, cx| {
                cx.stop_propagation();
                if this.catalog.editor.revision == revision {
                    if choice {
                        if *checked {
                            this.transfer(true, text.clone(), w, cx);
                        }
                        this.set_choice(groups::choice_key(&text), text.clone(), *checked, w, cx);
                    } else {
                        this.toggle_menu(&toggle, *checked, w, cx);
                    }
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
        let row = div()
            .id((if source { "menu-entry" } else { "menu-row" }, i))
            .w_full()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .h(theme::MENU)
            .pl(if !source && (choice || group.is_some() && !marker) {
                px(26.)
            } else {
                theme::GAP
            })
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
                    #[cfg(target_os = "macos")]
                    if let Some(path) = tree::provider(ws, id) {
                        return d.child(
                            gpui::img(crate::icons::menu_image(
                                settings.owner.clone(),
                                path.to_owned(),
                            ))
                            .size(px(16.)),
                        );
                    }
                    if marker {
                        return d.child(
                            icon("menu-submenu")
                                .colored(ws.desktop.view.menu_uses_color())
                                .size(px(15.))
                                .text_color(p.accent),
                        );
                    }
                    #[cfg(windows)]
                    if let Some(image) =
                        layout::source_handler(id).and_then(|s| programs::native::icon(ws, s))
                    {
                        return d.child(image);
                    }
                    #[cfg(windows)]
                    if let Some(c) = app {
                        if let Some(image) =
                            ws.shell_icons.get(&crate::icons::program_key(&c.program))
                        {
                            return d.child(gpui::img(image).size(px(15.)));
                        }
                        return d.child(
                            icon(if c.template { "archive" } else { "rename" }).size(px(15.)),
                        );
                    }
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
                .when(
                    !source
                        && cfg!(target_os = "macos")
                        && id != "mac-open-with"
                        && group == Some(tr("其他 macOS 操作")),
                    |d| {
                        d.when_some(group, |d, name| {
                            d.child(
                                div()
                                    .max_w(gpui::relative(0.30))
                                    .truncate()
                                    .text_color(p.accent)
                                    .text_size(theme::SMALL_TEXT)
                                    .child(name.to_owned()),
                            )
                        })
                    },
                )
                .when(program, |d| {
                    d.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.accent)
                            .child(tr("子菜单")),
                    )
                })
                .when(expanded && id == "mac-open-with", |d| {
                    d.child(settings.scope_button(cx))
                })
                .when(expandable, |d| {
                    d.child(
                        icon(if expanded { "down" } else { "chevron" })
                            .size(px(13.))
                            .text_color(p.muted),
                    )
                })
                .when(source && !implicit, |d| {
                    d.child(
                        icon(if hidden { "hidden-off" } else { "check" })
                            .size(px(14.))
                            .text_color(if hidden { p.muted } else { p.accent }),
                    )
                })
                .when(
                    source && implicit && !program && !id.starts_with("ext:"),
                    |d| d.child(checkbox()),
                )
                .when(
                    (source && implicit) || (!source && !choice && (program || extension)),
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
                .when(!source && !choice && ws.session_writer.is_some(), |d| {
                    d.when_some(app, |d, cmd| {
                        d.child(settings.remove_command_button(cmd.id, i, p, cx))
                    })
                    .when_some(layout::marker(id), |d, name| {
                        let name = name.to_owned();
                        d.child(
                            Button::new(("remove-custom-menu", i))
                                .xsmall()
                                .ghost()
                                .compact()
                                .w_5()
                                .text_color(p.error)
                                .child(icon("trash").size(px(13.)))
                                .tooltip(tr("删除子菜单, 保留所有命令"))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if this.catalog.editor.revision == revision {
                                        this.change_group(&name, "", w, cx);
                                    }
                                })),
                        )
                    })
                })
                .when(!source && !program, |d| d.child(checkbox()))
            })
            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, w, cx| {
                if this.catalog.editor.revision != revision {
                    return;
                }
                if !source
                    && ev.click_count() == 2
                    && let Some(name) = layout::marker(&expand_id)
                {
                    this.begin_group_edit(name, w, cx);
                    return;
                }
                #[cfg(windows)]
                if expandable && expand_id == layout::OPEN_AS {
                    this.edit_open_with_sample(cx);
                    return;
                }
                if expandable {
                    let id = expand_id.clone();
                    if !this.catalog.opened.remove(&id) {
                        this.catalog.opened.insert(id);
                    }
                    this.catalog.editor.revision = this.catalog.editor.revision.wrapping_add(1);
                }
                this.catalog.programs.remove = None;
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
                        if this.group_drop(&now, from, index, w, cx) {
                            return;
                        }
                        #[cfg(target_os = "macos")]
                        if layout::movable(&from.id) && from.index != index {
                            let nested = target == "more"
                                || layout::secondary(&target, &owner.read(cx).menu_groups);
                            this.edit_order(Edit::Move(from.index, index), w, cx);
                            if !this.catalog.editor.limit {
                                let slot = if nested { "@mac:more" } else { "@mac:main" };
                                this.apply(Change::MenuGroup(from.id.clone(), slot.into()), w, cx);
                            }
                            return;
                        }
                        this.edit_order(Edit::Move(from.index, index), w, cx);
                    }
                }))
            });
        if let Some(name) = layout::marker(id) {
            let view = cx.weak_entity();
            let name = name.to_owned();
            row.context_menu(move |menu, _, _| groups::actions(menu, view.clone(), &name))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}
