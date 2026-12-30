use super::*;

pub(super) fn part(p: Palette, title: &'static str) -> Div {
    stack()
        .gap(px(8.))
        .py(px(9.))
        .border_t_1()
        .border_color(p.line)
        .flex_shrink_0()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
}
pub(super) fn identity(
    ws: &Workspace,
    id: &str,
    title: String,
    kind: &'static str,
    p: Palette,
) -> Div {
    row()
        .gap(px(12.))
        .py(px(10.))
        .min_h(px(60.))
        .flex_shrink_0()
        .child(symbol_size(ws, id, p, 30.))
        .child(
            stack()
                .flex_1()
                .gap(px(3.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(small(p).truncate().child(tr(kind))),
        )
}

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Show,
    Only,
    HideHere,
    HideAll,
}

fn choose(rules: &mut xfm_core::MenuHides, ext: &str, id: &str, label: &str, choice: Choice) {
    // 切换当前类型时保留用户在其他类型上设定的例外
    for scope in [filter::ALL_FILES, filter::ONLY, ext] {
        if let Some(entries) = rules.get_mut(scope) {
            entries.remove(id);
            if entries.is_empty() {
                rules.remove(scope);
            }
        }
    }
    let (scope, text) = match choice {
        Choice::Show => return,
        Choice::Only => (filter::ONLY, ext),
        Choice::HideHere => (ext, label),
        Choice::HideAll => (filter::ALL_FILES, label),
    };
    rules
        .entry(scope.into())
        .or_default()
        .insert(id.into(), text.into());
}

impl Settings {
    fn visibility_choices(
        &self,
        ws: &Workspace,
        id: &str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let ext = self.catalog.studio.extension().to_owned();
        let recommended = id == filter::SYSTEM_CHOICES;
        let title = if recommended {
            tr("Windows 推荐项").to_owned()
        } else {
            name(ws, id)
        };
        let only = ws.menu_hides.get(filter::ONLY).and_then(|m| m.get(id));
        let has = |scope: &str| ws.menu_hides.get(scope).is_some_and(|m| m.contains_key(id));
        let current = if has(filter::ALL_FILES) {
            Choice::HideAll
        } else if has(&ext) {
            Choice::HideHere
        } else if only.is_some() {
            Choice::Only
        } else {
            Choice::Show
        };
        let format = |s: &'static str| xfm_core::i18n::render(s, std::slice::from_ref(&ext));
        let mut options = vec![(
            Choice::Show,
            tr(if recommended {
                "显示推荐项"
            } else if layout::source_handler(id).is_some() {
                "软件支持的所有类型"
            } else {
                "所有适用文件"
            })
            .to_owned(),
        )];
        if !recommended {
            options.push((Choice::Only, format("仅对 .{} 显示")))
        }
        options.push((
            Choice::HideHere,
            format(if recommended {
                "仅对 .{} 隐藏推荐项"
            } else {
                "仅对 .{} 隐藏"
            }),
        ));
        options.push((
            Choice::HideAll,
            tr(if recommended {
                "对所有文件隐藏推荐项"
            } else {
                "对所有文件隐藏"
            })
            .to_string(),
        ));
        let label = if let Some(t) = only.filter(|_| current == Choice::Only) {
            xfm_core::i18n::render("仅对 .{} 显示", std::slice::from_ref(t))
        } else {
            options
                .iter()
                .find(|(k, _)| *k == current)
                .map(|(_, s)| s.clone())
                .unwrap_or_default()
        };
        let other_type = only.is_some_and(|t| t != &ext);
        let key = id.to_string();
        let view = cx.weak_entity();
        Button::new(if recommended {
            "suggestions-scope"
        } else {
            "item-scope"
        })
        .outline()
        .small()
        .w_full()
        .h(px(31.))
        .text_size(theme::BODY_TEXT)
        .dropdown_caret(true)
        .label(label)
        .disabled(ws.session_writer.is_none() || ws.windows_native_menu)
        .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |mut menu, _, _| {
            for (mode, text) in &options {
                let choice = *mode;
                let (view, ext, key, title) =
                    (view.clone(), ext.clone(), key.clone(), title.clone());
                menu = menu.item(
                    PopupMenuItem::new(text.clone())
                        .checked(choice == current && !(choice == Choice::Only && other_type))
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                let Some(owner) = this.owner.upgrade() else {
                                    return;
                                };
                                let ws = owner.read(cx);
                                if ws.session_writer.is_none() || ws.windows_native_menu {
                                    return;
                                }
                                let mut rules = ws.menu_hides.clone();
                                choose(&mut rules, &ext, &key, &title, choice);
                                this.apply(Change::MenuHides(rules), w, cx);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
    }
    fn group_controls(&self, ws: &Workspace, id: &str, p: Palette, cx: &Context<Self>) -> Div {
        let mut group = part(p, "分组");
        let allowed = !secondary(ws, id)
            && (id.starts_with("ext:")
                || layout::program_id(id).is_some()
                || layout::leaf_parts(id).is_some());
        if !allowed {
            return group.child(small(p).child(tr("请选择主菜单中的应用命令或单项扩展")));
        }
        let join = id.to_owned();
        let leave = join.clone();
        let value = self.menu_group_input.read(cx).value();
        let current = preview::group_of(ws, id);
        if let Some(g) = current {
            group = group.child(small(p).truncate().child(g.to_owned()))
        }
        group
            .child(Input::new(&self.menu_group_input).small())
            .child(
                row()
                    .child(
                        Button::new("join")
                            .small()
                            .outline()
                            .label(tr("加入分组"))
                            .disabled(layout::group_name(&value).is_none())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                let v = this.menu_group_input.read(cx).value();
                                if let Some(name) = layout::group_name(&v) {
                                    this.group_entry(&join, name, w, cx)
                                }
                            })),
                    )
                    .child(
                        Button::new("leave")
                            .small()
                            .ghost()
                            .label(tr("移出分组"))
                            .disabled(current.is_none())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.group_entry(&leave, "", w, cx)
                            })),
                    ),
            )
    }
    pub(super) fn inspector(
        &self,
        ws: &Workspace,
        stage: &preview::Stage,
        m: &Model,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let s = &self.catalog.studio;
        let id = &stage.selection;
        let other = secondary(ws, id);
        let line = id.starts_with("line:");
        let native = layout::source_handler(id).is_some();
        let app = layout::program_id(id);
        let edit =
            ws.session_writer.is_some() && !ws.windows_native_menu && !self.catalog.programs.busy();
        let mut head = heading("菜单项设置")
            .h(px(47.))
            .border_b_1()
            .border_color(p.line);
        for (i, arrow) in ["up", "down"].into_iter().enumerate() {
            let target = stage.neighbor(i == 1);
            let item = id.clone();
            let cannot_move = !edit || target.is_none() || id.starts_with("group:");
            head = head.child(
                Button::new(("studio-sort", i))
                    .ghost()
                    .small()
                    .disabled(cannot_move)
                    .compact()
                    .w_6()
                    .child(
                        icon(arrow)
                            .size(px(14.))
                            .when(cannot_move, |i| i.opacity(0.4)),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(t) = &target {
                            this.move_menu_unscoped(&item, other, Some(t), w, cx)
                        }
                    })),
            );
        }
        let mut detail = stack()
            .id("menu-inspector")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll();
        let body = stack().px(px(12.)).child(head);
        if s.review_hidden || id.is_empty() {
            return body.child(small(p).py(theme::INSET).child(tr(if s.review_hidden {
                "已隐藏的菜单项"
            } else {
                "没有可用的菜单项"
            })));
        }
        let title = if line {
            tr("分隔线").to_owned()
        } else if let Some(g) = id.strip_prefix("group:") {
            g.into()
        } else {
            name(ws, id)
        };
        let kind = if native {
            "Windows 原生扩展"
        } else if app.is_some() {
            "第三方应用"
        } else if layout::extension_name(id).is_some() || layout::leaf_parts(id).is_some() {
            "Windows 原生右键菜单"
        } else {
            "XFM 自绘"
        };
        detail = detail.child(identity(ws, id, title, kind, p));
        if programs::command(ws, id).is_some_and(|cmd| !cmd.enabled) {
            detail = detail.child(small(p).text_color(p.error).child(tr("已禁用")));
        }
        if s.grouping || preview::group_of(ws, id).is_some() && !other {
            detail = detail.child(self.group_controls(ws, id, p, cx));
        }
        if movable(id) {
            detail = detail.child(part(p, "显示位置").child(self.placement(ws, id, p, cx)))
        }
        if line {
            detail = detail.child(
                Button::new("delete-sep")
                    .outline()
                    .small()
                    .disabled(!edit)
                    .label(tr("移除分隔线"))
                    .on_click(cx.listener(|this, _, w, cx| this.separator(true, w, cx))),
            )
        } else if let Some((_, _, _, scope)) = layout::leaf_parts(id) {
            let title = match scope {
                "*" => tr("原生菜单有此命令时显示").to_owned(),
                "/" => Scope::Folder.label().to_owned(),
                "@" => Scope::Blank.label().to_owned(),
                "#" => Scope::Drive.label().to_owned(),
                _ => xfm_core::i18n::render("仅对 .{} 显示", &[scope.to_owned()]),
            };
            detail = detail.child(part(p, "显示范围").child(small(p).child(title)));
        } else if programs::command(ws, id).is_some_and(Command::opener)
            && ws
                .menu_hides
                .get(filter::ALL_FILES)
                .is_some_and(|items| items.contains_key(id))
        {
            detail = detail.child(
                small(p)
                    .whitespace_normal()
                    .child(tr("仅隐藏独立入口, 默认应用保持不变")),
            );
        } else if !id.starts_with("group:") && m.scene == Scope::File {
            detail = detail.child(part(p, "显示范围").child(self.visibility_choices(ws, id, cx)));
        }
        if m.scene != Scope::File
            && !line
            && !id.starts_with("group:")
            && !native
            && app.is_none()
            && layout::leaf_parts(id).is_none()
        {
            let text = name(ws, id);
            detail = detail.child(
                part(p, "显示范围").child(
                    Button::new("hide-everywhere")
                        .small()
                        .outline()
                        .label(tr("在所有场景隐藏"))
                        .disabled(!edit)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.transfer(false, text.clone(), w, cx);
                            this.catalog.studio.select("");
                            cx.notify()
                        })),
                ),
            )
        }
        if id == OPEN_AS {
            detail = detail.child(part(p, "Windows 推荐项").child(self.visibility_choices(
                ws,
                filter::SYSTEM_CHOICES,
                cx,
            )));
        } else if native {
            detail = detail.child(
                part(p, "子菜单").child(
                    row()
                        .bg(p.chrome)
                        .rounded(px(4.))
                        .p(px(9.))
                        .child(icon("tree").text_color(p.muted).size(px(13.)))
                        .child(small(p).flex_1().whitespace_normal().child(
                            xfm_core::i18n::render("由 {} 和 Windows 提供", &[name(ws, id)]),
                        )),
                ),
            );
        }
        let body = body.child(detail);
        if !native && app.is_none() && id != OPEN_AS {
            return body;
        }
        let target = id.clone();
        body.child(
            row()
                .flex_shrink_0()
                .h(px(40.))
                .border_t_1()
                .border_color(p.line)
                .child(
                    Button::new("app-link")
                        .small()
                        .ghost()
                        .text_color(p.accent)
                        .child(button_label("link", tr("查看应用设置")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.catalog.studio.select(&target);
                            this.studio_tab(1, cx)
                        })),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_edit_preserves_unrelated_rules() {
        let mut rules = xfm_core::MenuHides::new();
        choose(&mut rules, "txt", "open", "Open", Choice::HideHere);
        let original = rules.clone();
        choose(&mut rules, "zip", "open", "Open", Choice::Only);
        assert!(!filter::Hidden::for_type(&rules, "zip").has("open"));
        assert!(filter::Hidden::for_type(&rules, "txt").has("open"));
        choose(&mut rules, "zip", "open", "Open", Choice::Show);
        assert_eq!(rules, original)
    }
}
