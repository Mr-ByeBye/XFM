use super::*;

impl Batch {
    fn save_presets(&self, cx: &mut Context<Self>) {
        let _ = self.parent.update(cx, |_, w, cx| {
            let _ = self.owner.update(cx, |main, cx| {
                main.rename_presets = self.presets.clone();
                main.remember(w);
                cx.notify();
            });
        });
    }
    pub(super) fn prompt(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let (title, initial) = if let Edit::Name(i) = edit {
            let Some(plan) = &self.plan else { return };
            (xfm_core::tr("编辑完整新名称"), plan.rows()[i].name.clone())
        } else if matches!(edit, Edit::RenamePreset) {
            (
                xfm_core::tr("修改预设名称"),
                self.active.clone().unwrap_or_default(),
            )
        } else {
            (xfm_core::tr("另存为预设"), String::new())
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial)
                .placeholder(if !matches!(edit, Edit::Name(_)) {
                    xfm_core::tr("输入新的预设名称")
                } else {
                    xfm_core::tr("包含扩展名")
                })
        });
        let focus = input.clone();
        let weak = cx.weak_entity();
        let error = cx.new(|_| None::<String>);
        let placement = crate::operations::dialog_drag::DialogDrag::named("preset-name", true, cx);
        window.open_dialog(cx, move |d, popup, cx| {
            let input = input.clone();
            let weak = weak.clone();
            let error = error.clone();
            placement
                .place(
                    d,
                    popup,
                    gpui::div().id("preset-name-title").child(title),
                    gpui::px(440.),
                    gpui::px(232.),
                )
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(xfm_core::tr("确定"))
                        .cancel_text(xfm_core::tr("取消")),
                )
                .child(Input::new(&input))
                .children(error.read(cx).clone())
                .on_ok(move |_, w, cx| {
                    let text = input.read(cx).value().to_string();
                    let result = weak.update(cx, |this, cx| -> Result<(), String> {
                        if let Edit::Name(i) = edit {
                            if text.is_empty() {
                                return Err(xfm_core::tr("请输入新名称").into());
                            }
                            this.selection.manual.insert(i, text);
                            this.schedule(cx);
                        } else {
                            let title = text.trim().to_owned();
                            if title.is_empty() || title.chars().count() > 48 {
                                return Err(xfm_core::tr("预设名称应为 1 到 48 个字符").into());
                            }
                            if matches!(edit, Edit::RenamePreset)
                                && this.active.as_ref() == Some(&title)
                            {
                                return Ok(());
                            }
                            if this
                                .presets
                                .iter()
                                .chain(xfm_core::rename::builtins().iter())
                                .any(|p| {
                                    p.title.to_lowercase() == title.to_lowercase()
                                        && !(matches!(edit, Edit::RenamePreset)
                                            && Some(&p.title) == this.active.as_ref())
                                })
                            {
                                return Err(xfm_core::tr("预设名称已存在").into());
                            }
                            if matches!(edit, Edit::RenamePreset) {
                                let selected = this
                                    .presets
                                    .iter_mut()
                                    .find(|p| Some(&p.title) == this.active.as_ref())
                                    .ok_or(xfm_core::tr("请重新选择预设"))?;
                                selected.title = title.clone();
                            } else {
                                let rule = this.read_rule(cx)?;
                                this.presets.push(Preset {
                                    title: title.clone(),
                                    rule,
                                });
                            }
                            this.preset_search
                                .update(cx, |s, cx| s.set_value("", w, cx));
                            this.collapsed = false;
                            this.active = Some(title);
                            this.save_presets(cx);
                            cx.notify();
                        }
                        Ok(())
                    });
                    if let Ok(Err(e)) = result {
                        error.update(cx, |a, _| *a = Some(e));
                        w.refresh();
                        return false;
                    }
                    true
                })
        });
        window.on_next_frame(move |w, cx| focus.update(cx, |s, cx| s.focus(w, cx)));
    }
    fn change_preset(&self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.active.clone() else {
            return;
        };
        let rule = if delete {
            Rule::default()
        } else {
            let Ok(rule) = self.read_rule(cx) else { return };
            rule
        };
        let weak = cx.weak_entity();
        let placement =
            crate::operations::dialog_drag::DialogDrag::named("preset-confirm", true, cx);
        window.open_dialog(cx, move |d, popup, _| {
            let name = name.clone();
            let rule = rule.clone();
            let weak = weak.clone();
            let label = if delete {
                xfm_core::tr("删除预设")
            } else {
                xfm_core::tr("更新预设")
            };
            placement
                .place(
                    d,
                    popup,
                    gpui::div().id("preset-confirm-title").child(label),
                    gpui::px(450.),
                    gpui::px(196.),
                )
                .confirm()
                .child(format!("{label} [{name}]?"))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(xfm_core::tr("确定"))
                        .cancel_text(xfm_core::tr("取消")),
                )
                .on_ok(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(i) = this.presets.iter().position(|p| p.title == name) {
                            if delete {
                                this.presets.remove(i);
                                this.active = None;
                            } else {
                                this.presets[i].rule = rule.clone();
                            }
                            this.save_presets(cx);
                            cx.notify();
                        }
                    });
                    true
                })
        });
    }
    pub(super) fn sidebar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut list = div()
            .id("presets")
            .flex_1()
            .min_h_0()
            .track_scroll(&self.preset_scroll)
            .overflow_y_scroll()
            .p(theme::GAP);
        let defaults = xfm_core::rename::builtins();
        let query = self.preset_search.read(cx).value().trim().to_lowercase();
        let matching =
            |preset: &Preset| query.is_empty() || preset.title.to_lowercase().contains(&query);
        let rule = self.read_rule(cx).ok();
        let mut any = false;
        for (key, label, items) in [
            ("custom", xfm_core::tr("我的预设"), &self.presets),
            ("default", xfm_core::tr("常用预设"), &defaults),
        ] {
            if !items.iter().any(&matching) {
                continue;
            }
            any = true;
            list = list.child(
                div()
                    .px(theme::GAP)
                    .py(theme::INSET)
                    .text_color(p.muted)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            );
            for (i, preset) in items.iter().enumerate() {
                if !matching(preset) {
                    continue;
                }
                let preset = preset.clone();
                let selected = self.active.as_ref() == Some(&preset.title);
                let ghost = preset.title.clone();
                let dirty = selected && rule.as_ref() != Some(&preset.rule);
                let tip = if dirty {
                    xfm_core::i18n::render(
                        "{} (已修改, 再次点击恢复)",
                        std::slice::from_ref(&preset.title),
                    )
                } else {
                    preset.title.clone()
                };
                list = list.child(
                    div()
                        .id((key, i))
                        .h(theme::MENU)
                        .px(theme::GAP)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .rounded(theme::RADIUS)
                        .when(selected, |d| d.bg(p.selected).text_color(p.accent))
                        .hover(move |s| s.bg(p.hover))
                        .child(cell().child(preset.title.clone()))
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .when(dirty, |d| d.child(div().text_color(p.accent).child("*")))
                        .when(key == "custom" && query.is_empty(), |d| {
                            d.on_drag(PresetIndex(i), move |_, _, _, cx| {
                                cx.new(|_| Ghost(ghost.clone(), p))
                            })
                            .drag_over::<PresetIndex>(move |s, _, _, _| {
                                s.border_t_2().border_color(p.accent)
                            })
                            .on_drop(cx.listener(
                                move |this, source: &PresetIndex, _, cx| {
                                    if source.0 < this.presets.len() && i < this.presets.len() {
                                        let preset = this.presets.remove(source.0);
                                        this.presets.insert(i, preset);
                                        this.save_presets(cx);
                                        cx.notify();
                                    }
                                },
                            ))
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.load(preset.rule.clone(), Some(preset.title.clone()), w, cx)
                        })),
                );
            }
        }
        if !any {
            list = list.child(
                div()
                    .p(theme::GAP)
                    .text_color(p.muted)
                    .child(xfm_core::tr("没有匹配的预设")),
            )
        }
        let active = self
            .presets
            .iter()
            .find(|s| Some(&s.title) == self.active.as_ref() && matching(s));
        let custom = active.is_some();
        let changed = active.is_some_and(|s| Some(&s.rule) != rule.as_ref());
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(theme::SETTINGS_NAV)
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .p(theme::GAP)
                    .pb(px(0.))
                    .child(Input::new(&self.preset_search).small().cleanable(true)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::vertical(&self.preset_scroll)
                                .scrollbar_show(ScrollbarShow::Always),
                        ),
                    ),
            )
            .when(custom, |d| {
                d.child(
                    line()
                        .p(theme::GAP)
                        .child(
                            button("update", xfm_core::tr("更新"))
                                .compact()
                                .disabled(
                                    self.rule.mode == Mode::List || !changed || self.plan.is_none(),
                                )
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.change_preset(false, w, cx)),
                                ),
                        )
                        .child(
                            button("rename-preset", xfm_core::tr("改名"))
                                .compact()
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.prompt(Edit::RenamePreset, w, cx)
                                })),
                        )
                        .child(button("remove", xfm_core::tr("删除")).compact().on_click(
                            cx.listener(|this, _, w, cx| this.change_preset(true, w, cx)),
                        )),
                )
            })
    }
}
