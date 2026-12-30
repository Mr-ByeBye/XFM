//! 右栏就是可编辑的主菜单. 行间插入, 子菜单展开后拖出提升, 不执行样例命令
use super::arrange::Place;
use super::editor::{Ghost, Moving};
use super::*;
use gpui_component::menu::ContextMenuExt;

fn foldable(id: &str) -> bool {
    matches!(id, OPEN_AS | "more")
        || id.starts_with("group:")
        || id.starts_with("branch:")
        || layout::source_handler(id).is_some()
}

impl Settings {
    fn select_preview(&mut self, id: &str, expand: bool, cx: &mut Context<Self>) {
        if id == "manage" {
            self.studio_tab(1, cx);
            return;
        }
        if id != "system" && id != "|" {
            self.catalog.programs.remove = None;
            let s = &mut self.catalog.studio;
            s.select(id);
            s.picked.clear();
            if expand && !s.opened.remove(id) {
                s.opened.insert(id.to_owned());
            }
            cx.notify()
        }
    }

    fn tree_footer(
        &self,
        ws: &Workspace,
        stage: &preview::Stage,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let id = &stage.selection;
        let editable = self.can_arrange(ws);
        let narrow = self.catalog.studio.narrow;
        let remove = id.starts_with("line:");
        let selected = id.clone();
        let grouped = preview::group_of(ws, id).is_some();
        let can_group = (groups::groupable(id) && grouped)
            || id.starts_with("ext:")
            || layout::leaf_parts(id).is_some()
            || layout::program_id(id).is_some();
        let total = ws.menu_hides.values().map(|r| r.len()).sum::<usize>()
            + ws.hidden_native_menu_items.len();
        let inspect = id.clone();
        row()
            .px(px(7.))
            .gap(px(3.))
            .bg(p.sidebar)
            .border_t_1()
            .border_color(p.line)
            .h(px(41.))
            .flex_shrink_0()
            .child(
                Button::new("studio-sep")
                    .small()
                    .ghost()
                    .label(tr(if remove {
                        "移除分隔线"
                    } else {
                        "分隔线"
                    }))
                    .disabled(!editable || !(remove || stage.can_insert()))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.catalog.studio.select(&selected);
                        this.separator(remove, w, cx)
                    })),
            )
            .when(can_group, |d| {
                let k = id.clone();
                d.child(
                    Button::new("studio-group")
                        .small()
                        .ghost()
                        .when(narrow, |b| {
                            b.compact()
                                .w_6()
                                .tooltip(tr(if grouped { "移出分组" } else { "分组" }))
                                .child(icon("menu-submenu").size(px(14.)))
                        })
                        .when(!narrow, |b| {
                            b.label(tr(if grouped { "移出分组" } else { "分组" }))
                        })
                        .disabled(!editable)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if grouped {
                                this.group_entry(&k, "", w, cx);
                                return;
                            }
                            this.catalog.group_edit = None;
                            let s = &mut this.catalog.studio;
                            if layout::leaf_parts(&k).is_some() || k.starts_with("ext:") {
                                s.inspecting = false;
                                s.picked = vec![k.clone()];
                            } else {
                                s.inspecting = true;
                            }
                            s.grouping = true;
                            this.menu_group_input.update(cx, |input, cx| {
                                input.set_value("", w, cx);
                                input.focus(w, cx)
                            });
                            cx.notify();
                        })),
                )
            })
            .when(!remove && !id.starts_with("group:"), |d| {
                d.child(
                    Button::new("studio-inspect")
                        .small()
                        .ghost()
                        .when(narrow, |b| {
                            b.compact()
                                .w_6()
                                .tooltip(tr("菜单项设置"))
                                .child(icon("settings").size(px(14.)))
                        })
                        .when(!narrow, |b| {
                            b.child(button_label("settings", tr("菜单项设置")))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let s = &mut this.catalog.studio;
                            s.select(&inspect);
                            s.inspecting = !s.inspecting;
                            s.picked.clear();
                            cx.notify()
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("hidden-preview")
                    .ghost()
                    .small()
                    .when(narrow, |b| {
                        b.compact()
                            .tooltip(tr("已隐藏"))
                            .child(button_label("hidden-off", total.to_string()))
                    })
                    .when(!narrow, |b| {
                        b.child(button_label(
                            "hidden-off",
                            format!("{} ({total})", tr("已隐藏")),
                        ))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        let s = &mut this.catalog.studio;
                        s.review_hidden = true;
                        s.inspecting = false;
                        s.picked.clear();
                        cx.notify()
                    })),
            )
    }

    pub(super) fn menu_tree(
        &self,
        ws: &Workspace,
        stage: &preview::Stage,
        m: &Model,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let s = &self.catalog.studio;
        let header = self.target_heading(ws, &stage.selection, p, cx);
        let path = sample_name(s.extension());
        let mut panel = stack()
            .id("studio-tree")
            .min_h_0()
            .flex_1()
            .px(px(7.))
            .py(px(5.))
            .overflow_y_scroll()
            .track_scroll(&s.preview_scroll)
            .text_size(px(13.))
            .on_drag_move(
                cx.listener(|this, ev: &gpui::DragMoveEvent<Moving>, _, cx| {
                    if !ev.bounds.contains(&ev.event.position) {
                        return;
                    }
                    let step = if ev.event.position.y < ev.bounds.top() + px(20.) {
                        12.
                    } else if ev.event.position.y > ev.bounds.bottom() - px(20.) {
                        -12.
                    } else {
                        return;
                    };
                    let scroll = &this.catalog.studio.preview_scroll;
                    let mut pos = scroll.offset();
                    pos.y = (pos.y + px(step))
                        .min(px(0.))
                        .max(-scroll.max_offset().height);
                    scroll.set_offset(pos);
                    cx.notify();
                }),
            );
        let rev = self.catalog.editor.revision;
        let edit = self.can_arrange(ws);
        let mut index = 0usize;
        let mut anchor = 0;
        for parent in &stage.roots {
            let opened = s.opened.contains(&parent.id);
            let sub = if opened {
                preview::children(ws, s, m, std::path::Path::new(&path), &parent.id)
            } else {
                Vec::new()
            };
            // 展开状态和操作范围属于当前行, 不能借用外层菜单的展开状态
            let nested = sub
                .iter()
                .map(|item| {
                    if foldable(&item.id) && s.opened.contains(&item.id) {
                        preview::children(ws, s, m, std::path::Path::new(&path), &item.id)
                    } else {
                        Vec::new()
                    }
                })
                .collect::<Vec<_>>();
            let rows = std::iter::once((parent, parent, 0)).chain(
                sub.iter().zip(&nested).flat_map(|(item, children)| {
                    std::iter::once((item, parent, 1))
                        .chain(children.iter().map(move |entry| (entry, item, 2)))
                }),
            );
            for (r, parent, depth) in rows {
                let child = depth > 0;
                let opened = s.opened.contains(&r.id);
                let opener = child && parent.id == OPEN_AS;
                let line = r.id.starts_with("line:") || r.id == "|";
                let group = r.id.starts_with("group:");
                let active = stage.selection == r.id;
                if active {
                    anchor = index;
                }
                let expand = depth < 2 && foldable(&r.id);
                let dynamic = child && !parent.id.starts_with("group:") && parent.id != "more";
                let draggable =
                    edit && !opener && !matches!(r.id.as_str(), "system" | "|" | "manage");
                let height = if line {
                    11.
                } else if stage.compact {
                    25.
                } else {
                    28.
                };
                let click = r.id.clone();
                let mut cell = row()
                    .id("entry")
                    .px(px(5.))
                    .gap(px(5.))
                    .h(px(height))
                    .rounded(px(4.))
                    .border_l_2()
                    .border_color(gpui::transparent_black())
                    .when(child, |d| d.pl(px(5. + 18. * depth as f32)).bg(p.chrome))
                    .when(!line || draggable, |d| {
                        d.cursor_pointer().hover(move |d| d.bg(p.hover))
                    })
                    .when(active, |d| d.bg(p.selected).border_color(p.accent))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, w, cx| {
                        if ev.click_count() == 2
                            && let Some(name) = layout::marker(&click)
                        {
                            this.begin_group_edit(name, w, cx);
                        } else {
                            this.select_preview(&click, expand, cx);
                        }
                    }));
                if line {
                    cell = cell.child(div().flex_1().h(px(1.)).bg(if active {
                        p.accent
                    } else {
                        p.border
                    }));
                } else {
                    if draggable {
                        cell = cell.child(icon("grip").size(px(11.)).text_color(p.muted));
                    } else {
                        cell = cell.child(div().w(px(11.)));
                    }
                    cell = cell
                        .child(if group {
                            let name = layout::marker(&r.id);
                            let mut members =
                                m.all.iter().filter(|k| preview::group_of(ws, k) == name);
                            if let Some(first) = members.next()
                                && let Some((provider, ..)) = layout::leaf_parts(first)
                                && !provider.is_empty()
                                && members.all(|item| {
                                    layout::leaf_parts(item).is_some_and(|v| v.0 == provider)
                                })
                            {
                                symbol(ws, first, p)
                            } else {
                                div().child(
                                    icon("menu-submenu")
                                        .colored(ws.desktop.view.menu_uses_color())
                                        .size(px(15.))
                                        .text_color(p.accent),
                                )
                            }
                        } else {
                            symbol(ws, if r.id == "manage" { "tab" } else { &r.id }, p)
                        })
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .when(group, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(r.text.clone()),
                        );
                    let hint = match r.id.as_str() {
                        "open" => "Enter",
                        "delete" => "Del",
                        "properties" => "Alt+Enter",
                        _ if opener
                            && preferred(ws, s.extension())
                                .is_some_and(|cmd| layout::program_id(&r.id) == Some(cmd.id)) =>
                        {
                            tr("XFM 默认")
                        }
                        _ => "",
                    };
                    if !hint.is_empty() {
                        cell = cell.child(small(p).child(hint));
                    }
                    if edit
                        && expand
                        && opened
                        && s.sample.children.get(&r.id).is_some_and(|rows| {
                            rows.iter()
                                .any(|v| v.id.as_ref().is_some_and(|k| !m.all.contains(k)))
                        })
                    {
                        let id = r.id.clone();
                        cell = cell.child(
                            Button::new(("flatten-group", index))
                                .ghost()
                                .xsmall()
                                .when(s.narrow, |b| {
                                    b.compact()
                                        .w_6()
                                        .tooltip(tr("展开到主菜单"))
                                        .child(icon("up").size(px(14.)))
                                })
                                .when(!s.narrow, |b| b.label(tr("展开到主菜单")))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.flatten_menu(&id, w, cx)
                                })),
                        );
                    }
                    if edit
                        && !opener
                        && let Some(app) = layout::program_id(&r.id)
                    {
                        cell = cell.child(self.remove_command_button(app, index, p, cx));
                    }
                    if draggable && external(&r.id) {
                        let id = r.id.clone();
                        let push = dynamic || secondary(ws, &id);
                        cell = cell.child(
                            Button::new(("unpin-item", index))
                                .ghost()
                                .xsmall()
                                .compact()
                                .w_5()
                                .tooltip(tr(if push {
                                    "移到 XFM 主菜单"
                                } else {
                                    "取消固定"
                                }))
                                .child(
                                    icon(if push { "up" } else { "close" })
                                        .size(px(12.))
                                        .text_color(p.muted),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.arrange(
                                        std::slice::from_ref(&id),
                                        if push {
                                            Place::Before(None)
                                        } else {
                                            Place::Remove
                                        },
                                        w,
                                        cx,
                                    )
                                })),
                        );
                    }
                    if r.id == OPEN_AS && opened && edit {
                        cell = cell.child(self.scope_button(cx));
                    }
                    if opener && edit && !line {
                        let id = if r.id == "manage" {
                            filter::MANAGE.to_owned()
                        } else {
                            groups::choice_key(&r.text)
                        };
                        let label = r.text.clone();
                        let ext = s.extension();
                        let checked = !groups::hidden(&ws.menu_hides, ext, &id);
                        let locked =
                            self.catalog.local_choices && groups::hidden(&ws.menu_hides, "", &id);
                        cell = cell.child(
                            gpui_component::checkbox::Checkbox::new(("choice-visible", index))
                                .checked(checked)
                                .disabled(locked)
                                .on_click(cx.listener(move |this, on, w, cx| {
                                    cx.stop_propagation();
                                    this.set_choice(id.clone(), label.clone(), *on, w, cx)
                                })),
                        );
                    }
                    if r.branch && expand {
                        cell = cell.child(
                            icon(if expand && opened { "down" } else { "chevron" })
                                .size(px(12.))
                                .text_color(p.muted),
                        );
                    }
                }
                let mut wrap = div().id(("studio-tree-row", index)).flex_shrink_0();
                if draggable {
                    let text = if line {
                        tr("分隔线").to_owned()
                    } else {
                        r.text.clone()
                    };
                    wrap = wrap.on_drag(Moving(r.id.clone(), rev), move |_, _, _, cx| {
                        cx.new(|_| Ghost(text.clone(), p))
                    });
                }
                if edit && (!child || parent.id.starts_with("group:") || parent.id == "more") {
                    let target = r.id.clone();
                    let into = parent.id.clone();
                    let grouped = child && parent.id.starts_with("group:");
                    let other = child && parent.id == "more";
                    wrap = wrap
                        .drag_over::<Moving>(move |d, _, _, _| {
                            if group || grouped {
                                d.bg(p.selected)
                            } else {
                                d.border_t_2().border_color(p.accent)
                            }
                        })
                        .on_drop(cx.listener(move |this, from: &Moving, w, cx| {
                            if rev != from.1 || rev != this.catalog.editor.revision {
                                return;
                            }
                            if other {
                                this.move_menu(&from.0, true, Some(&target), w, cx);
                            } else if grouped
                                && let Some(owner) = this.owner.upgrade()
                                && preview::group_of(owner.read(cx), &from.0)
                                    != into.strip_prefix("group:")
                            {
                                this.drop_entry(from, Some(&into), w, cx);
                            } else if grouped {
                                this.move_menu_unscoped(&from.0, false, Some(&target), w, cx);
                            } else {
                                this.drop_entry(from, Some(&target), w, cx);
                            }
                        }));
                }
                let context = edit
                    && s.scene() == Scope::File
                    && !line
                    && !group
                    && (opener || draggable && !dynamic);
                panel = panel.child(if group && edit {
                    let view = cx.weak_entity();
                    let name = r.text.clone();
                    wrap.child(
                        cell.context_menu(move |menu, _, _| {
                            groups::actions(menu, view.clone(), &name)
                        }),
                    )
                } else if context {
                    let item = customize::TargetItem {
                        to_other: (!opener && movable(&r.id)).then(|| !secondary(ws, &r.id)),
                        system_visible: r.id == OPEN_AS && !m.scoped.has(filter::SYSTEM_CHOICES),
                        id: if !opener {
                            r.id.clone()
                        } else if r.id == "manage" {
                            filter::MANAGE.into()
                        } else {
                            filter::choice(&r.text)
                        },
                        label: r.text.clone(),
                        ext: s.extension().to_owned(),
                    };
                    let view = cx.weak_entity();
                    wrap.child(cell.context_menu(move |menu, _, _| item.menu(menu, view.clone())))
                } else {
                    wrap.child(cell)
                });
                index += 1;
            }
            if opened && sub.is_empty() && foldable(&parent.id) {
                let empty = parent.id.clone();
                panel = panel.child(
                    small(p)
                        .id(("empty-menu", index))
                        .pl(px(34.))
                        .py(px(5.))
                        .when(edit && layout::marker(&empty).is_some(), |d| {
                            d.drag_over::<Moving>(move |d, _, _, _| d.bg(p.selected))
                                .on_drop(cx.listener(move |this, from: &Moving, w, cx| {
                                    this.drop_entry(from, Some(&empty), w, cx)
                                }))
                        })
                        .child(tr(if layout::marker(&parent.id).is_some() {
                            "拖入命令"
                        } else if s.loading() {
                            "正在读取..."
                        } else {
                            "没有可用的扩展命令"
                        })),
                );
                index += 1;
            }
        }
        if s.reveal.replace(false) {
            s.preview_scroll.scroll_to_item(anchor);
        }
        panel = panel.child(
            div()
                .id("drop-tail")
                .min_h(px(15.))
                .flex_grow()
                .drag_over::<Moving>(move |d, _, _, _| d.border_t_2().border_color(p.accent))
                .on_drop(cx.listener(move |this, from: &Moving, w, cx| {
                    this.drop_entry(from, None, w, cx)
                })),
        );
        stack()
            .bg(p.chrome)
            .child(header)
            .child(
                stack()
                    .min_h_0()
                    .flex_1()
                    .mx(px(9.))
                    .mb(px(9.))
                    .rounded(px(6.))
                    .bg(p.canvas)
                    .border_1()
                    .border_color(p.border)
                    .child(panel),
            )
            .child(self.tree_footer(ws, stage, p, cx))
    }
}
