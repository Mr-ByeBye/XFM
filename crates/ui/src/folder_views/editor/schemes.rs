use super::*;

fn builtin_index(rule: &FolderRule) -> Option<usize> {
    PRESETS.iter().position(|(_, keys)| {
        rule.view
            .columns
            .iter()
            .filter(|col| col.key != Tags || rule.options.tag_column == Some(true))
            .map(|col| col.key)
            .eq(keys.iter().copied())
    })
}

pub(super) fn use_columns(target: &mut FolderRule, source: &FolderRule) {
    target.view.columns.clone_from(&source.view.columns);
    target.options.align.clone_from(&source.options.align);
    target.options.tag_column = source.options.tag_column;
    target.label.clone_from(&source.label);
}

impl Form {
    fn scheme_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let names = self
            .prefs
            .templates
            .iter()
            .map(|t| t.label.clone())
            .collect::<Vec<_>>();
        let mine = self.prefs.templates.iter().position(|t| {
            t.label == self.rule.label
                && t.view.columns == self.rule.view.columns
                && t.options.align == self.rule.options.align
                && t.options.tag_column == self.rule.options.tag_column
        });
        let builtin = mine.is_none().then(|| builtin_index(&self.rule)).flatten();
        let recommended = self
            .prefs
            .detected
            .get(&self.rule.view.path)
            .copied()
            .filter(|_| self.prefs.recommend);
        let title = mine.map(|i| names[i].clone()).unwrap_or_else(|| {
            builtin.map_or_else(|| tr("自定义").to_owned(), |i| tr(PRESETS[i].0).to_owned())
        });
        let weak = cx.weak_entity();
        btn("column-scheme", title)
            .outline()
            .min_w(px(106.))
            .max_w(px(174.))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |mut menu, _, _| {
                if !names.is_empty() {
                    menu = menu.label(tr("我的方案"));
                    for (i, name) in names.iter().enumerate() {
                        let weak = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(mine == Some(i))
                                .on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |f, cx| {
                                        if let Some(t) = f.prefs.templates.get(i) {
                                            let mut r = f.draft(cx);
                                            use_columns(&mut r, t);
                                            f.load(r, w, cx);
                                        }
                                    });
                                }),
                        );
                    }
                    menu = menu.separator();
                }
                menu = menu.label(tr("内置方案"));
                for (i, (label, _)) in PRESETS.iter().enumerate() {
                    let weak = weak.clone();
                    let label = if recommended == Some(i) {
                        format!("{} ({})", tr(label), tr("推荐"))
                    } else {
                        tr(label).to_owned()
                    };
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(builtin == Some(i))
                            .on_click(move |_, w, cx| {
                                let _ = weak.update(cx, |f, cx| {
                                    let mut r = f.draft(cx);
                                    preset(&mut r, i, false);
                                    f.load(r, w, cx);
                                });
                            }),
                    );
                }
                let weak = weak.clone();
                menu.separator()
                    .item(PopupMenuItem::new(tr("自定义 (仅保留名称列)")).on_click(
                        move |_, w, cx| {
                            let _ = weak.update(cx, |f, cx| {
                                f.rule.view.columns.retain(|c| c.key == Name);
                                f.rule.options.align.retain(|(k, _)| *k == Name);
                                f.rule.options.tag_column = Some(false);
                                f.rule.label.clear();
                                f.reset_picker(w, cx);
                            });
                        },
                    ))
            })
    }

    pub(super) fn scheme_bar(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let bar = row().px_3().pt_2().flex_wrap();
        if self.saving_template {
            let name = self.value(3, cx);
            let name = name.trim();
            let duplicate = self.prefs.templates.iter().any(|t| t.label == name)
                || PRESETS.iter().any(|(key, _)| tr(key) == name)
                || name == tr("自定义");
            return bar
                .child(tr("方案名称"))
                .child(div().w(px(170.)).child(Input::new(&self.fields[3]).small()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(p.error)
                        .when(duplicate, |d| d.child(tr("方案名称已存在"))),
                )
                .child(
                    btn("dismiss-save", tr("取消"))
                        .ghost()
                        .on_click(cx.listener(|f, _, w, cx| {
                            f.saving_template = false;
                            f.set(3, String::new(), w, cx);
                            cx.notify()
                        })),
                )
                .child(
                    btn("save-scheme", tr("保存并应用"))
                        .primary()
                        .disabled(duplicate || name.is_empty() || name.chars().count() > 32)
                        .on_click(cx.listener(|f, _, w, cx| {
                            let mut t = f.draft(cx);
                            if !f.validate_filters(&t, w, cx)
                                || f.error == Some(tr("请输入有效宽度"))
                            {
                                return;
                            }
                            t.label = f.value(3, cx).trim().to_owned();
                            f.rule.label.clone_from(&t.label);
                            t.options.manual.clear();
                            t.view.extra.manual = false;
                            t.scope = ViewScope::Here;
                            t.view.path.clear();
                            f.prefs.templates.push(t);
                            f.saving_template = false;
                            f.set(3, String::new(), w, cx);
                            f.submit(true, w, cx);
                        })),
                );
        }
        bar.child(
            div()
                .text_size(theme::BODY_TEXT)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(tr("列方案")),
        )
        .child(self.scheme_menu(cx))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(p.muted)
                .child(xfm_core::i18n::render(
                    "内置 {} 种方案, 跨分类勾选即可自定义",
                    &[PRESETS.len().to_string()],
                )),
        )
        .child(
            btn("save-as", tr("另存为方案"))
                .ghost()
                .on_click(cx.listener(|f, _, w, cx| {
                    f.saving_template = true;
                    f.fields[3].update(cx, |s, cx| s.focus(w, cx));
                    cx.notify()
                })),
        )
    }

    pub(super) fn view_presets(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        section(p, "视图方案").child(setting_row(
            tr("套用内置视图"),
            tr("同时替换列, 排序, 分组, 视图和筛选"),
            p,
            self.menu(
                "view-preset",
                tr("选择方案").into(),
                PRESETS
                    .iter()
                    .map(|(label, _)| tr(label).to_owned())
                    .collect(),
                |f, i, w, cx| {
                    let mut r = f.draft(cx);
                    preset(&mut r, i, true);
                    f.load(r, w, cx)
                },
                cx,
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn general() -> FolderRule {
        FolderRule {
            view: detected_view(std::path::Path::new("folder"), 0),
            options: Default::default(),
            scope: ViewScope::Tree,
            label: String::new(),
        }
    }
    #[test]
    fn custom_column_selection_does_not_change_scope_sort_or_filters() {
        let mut current = general();
        current.options.include = "*.rs".into();
        current.view.key = Modified;
        current.view.descending = true;
        assert_eq!(builtin_index(&current), Some(0));
        let mut picked = general();
        for key in [GitStatus, Duration] {
            picked.view.columns.push(DetailColumn { key, width: None });
        }
        use_columns(&mut current, &picked);
        assert_eq!(builtin_index(&current), None);
        assert_eq!(current.view.columns, picked.view.columns);
        assert_eq!(current.options.include, "*.rs");
        assert_eq!(current.scope, ViewScope::Tree);
        assert_eq!(current.view.key, Modified);
        assert!(current.view.descending);
        preset(&mut current, 11, false);
        assert!(current.view.columns.iter().any(|c| c.key == GitStatus));
        assert_eq!(current.options.include, "*.rs");
        assert_eq!(current.view.key, Modified);
        assert_eq!(current.scope, ViewScope::Tree);
    }
}
