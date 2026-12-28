use super::*;
use gpui_component::tooltip::Tooltip;

const CATEGORIES: [usize; 8] = [2, 3, 4, 5, 6, 7, 8, 11];
fn scope_name(scope: ViewScope) -> String {
    match scope {
        ViewScope::Here => tr("仅当前目录").into(),
        ViewScope::Tree => tr("包含子目录").into(),
        ViewScope::Global => tr("全局默认").into(),
        ViewScope::Category(n) => format!(
            "{} / {}",
            tr("目录类型"),
            PRESETS.get(n).map_or("-", |p| tr(p.0))
        ),
    }
}

impl Form {
    pub(super) fn scope_footer(
        &self,
        ws: &Workspace,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> Div {
        let scope = self.rule.scope;
        let manual = self.rule.view.extra.manual;
        let bar = row().flex_1().min_w_0();
        if self.page == 6 && self.draft(cx) == self.baseline {
            return bar.child(
                div()
                    .text_color(p.muted)
                    .child(tr("适用于所有文件夹的表头菜单")),
            );
        }
        if !matches!(scope, ViewScope::Here | ViewScope::Tree) {
            return bar.child(tr("应用到")).child(self.scope_control(cx));
        }
        let tree = scope == ViewScope::Tree;
        let path = &self.rule.view.path;
        let inherited = ws
            .desktop
            .view
            .directory_view(path)
            .is_some_and(|v| v.path != *path)
            && self
                .original
                .rule(path)
                .is_some_and(|r| r.scope == ViewScope::Tree);
        bar.flex_wrap()
            .child(
                Checkbox::new("include-subfolders")
                    .label(tr("同时应用到子文件夹"))
                    .checked(tree)
                    .disabled(manual)
                    .on_click(cx.listener(|f, checked: &bool, _, cx| {
                        f.rule.scope = if *checked {
                            ViewScope::Tree
                        } else {
                            ViewScope::Here
                        };
                        cx.notify()
                    })),
            )
            .child(div().text_color(p.muted).child(tr(if manual {
                "手动排序仅适用于当前目录"
            } else if tree {
                "已有单独设置的子文件夹保持原样"
            } else if self.baseline.scope == ViewScope::Tree {
                "取消后子文件夹不再继承此规则"
            } else if inherited {
                "当前继承上级设置, 应用后仅改此目录"
            } else {
                "仅当前目录"
            })))
    }

    fn scope_control(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let scope = self.rule.scope;
        let weak = cx.weak_entity();
        btn("scope-target", scope_name(scope))
            .outline()
            .min_w(px(145.))
            .disabled(self.rule.view.extra.manual)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                for option in [ViewScope::Here, ViewScope::Tree, ViewScope::Global]
                    .into_iter()
                    .chain(CATEGORIES.map(ViewScope::Category))
                {
                    if option == ViewScope::Category(CATEGORIES[0]) {
                        menu = menu.separator()
                    }
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(scope_name(option))
                            .checked(scope == option)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |f, cx| {
                                    f.rule.scope = option;
                                    cx.notify()
                                });
                            }),
                    );
                }
                menu
            })
    }
    pub(super) fn rules(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let caption = if self.rule.view.extra.manual {
            "手动排序仅适用于当前目录"
        } else {
            match self.rule.scope {
                ViewScope::Here => "只修改顶部选中的文件夹",
                ViewScope::Tree => "当前目录和子目录共用此视图, 子目录单独设置的规则优先",
                ViewScope::Category(_) => "应用于识别为此类型的目录",
                ViewScope::Global => "用于没有单独规则的目录",
            }
        };
        let scope = section(p, "文件夹视图")
            .child(setting_row(
                tr("应用到"),
                tr(caption),
                p,
                self.scope_control(cx),
            ))
            .child(divider(p))
            .child(hint(p, "优先级: 当前目录, 最近父目录, 目录类型, 全局默认"));
        let detection = section(p, "目录类型识别")
            .child(setting_row(
                tr("推荐列方案"),
                tr("在列方案菜单中标出推荐项"),
                p,
                Switch::new("recommend-view")
                    .small()
                    .checked(self.prefs.recommend)
                    .on_click(cx.listener(|f, b: &bool, _, cx| {
                        f.prefs.recommend = *b;
                        cx.notify()
                    })),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("自动应用匹配方案"),
                tr("优先保留已单独设置的视图"),
                p,
                Switch::new("auto-view")
                    .small()
                    .checked(self.prefs.auto)
                    .on_click(cx.listener(|f, b: &bool, _, cx| {
                        f.prefs.auto = *b;
                        cx.notify()
                    })),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("匹配比例"),
                tr("同类型文件至少 2 个, 且占比达到此值"),
                p,
                self.menu(
                    "threshold",
                    format!("{}%", self.prefs.threshold),
                    [50, 60, 70, 80, 90, 100].map(|n| format!("{n}%")).to_vec(),
                    |f, i, _, _| f.prefs.threshold = 50 + i as u8 * 10,
                    cx,
                ),
            ));
        let mut page = stack()
            .child(scope)
            .child(self.view_presets(p, cx))
            .child(detection);
        for (template, rules) in [(true, &self.prefs.templates), (false, &self.prefs.rules)] {
            if rules.is_empty() {
                continue;
            }
            let mut block = section(
                p,
                if template {
                    "我的方案"
                } else {
                    "已保存规则"
                },
            );
            for (i, rule) in rules.iter().enumerate() {
                if i != 0 {
                    block = block.child(divider(p))
                }
                block = block.child(self.rule_row(rule, template, i, p, cx));
            }
            page = page.child(block);
        }
        page
    }

    fn rule_row(
        &self,
        rule: &FolderRule,
        template: bool,
        i: usize,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> Div {
        let key = i * 2 + usize::from(template);
        let path = &rule.view.path;
        let local = !template && matches!(rule.scope, ViewScope::Here | ViewScope::Tree);
        let mode = Display::restored(&rule.view);
        let title = if template {
            rule.label.clone()
        } else if local {
            path.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        } else {
            scope_name(rule.scope)
        };
        let detail = if local {
            format!(
                "{}  /  {}    {}",
                scope_name(rule.scope),
                mode.item().1,
                path.display()
            )
        } else {
            format!(
                "{}  /  {} ({})",
                mode.item().1,
                tr("已显示"),
                rule.view.columns.len()
            )
        };
        let tip = if local {
            path.display().to_string()
        } else {
            title.clone()
        };
        let info = stack()
            .id(("rule-path", key))
            .gap_1()
            .flex_1()
            .overflow_hidden()
            .child(
                div()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(detail),
            )
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
        let confirm = self.remove == Some((template, i));
        let mut line = row()
            .px(theme::INSET)
            .py_2()
            .child(icon(if local { "folder" } else { mode.item().0 }).size(px(18.)))
            .child(info);
        if confirm {
            line = line.child(btn(("cancel-remove", key), tr("取消")).ghost().on_click(
                cx.listener(|f, _, _, cx| {
                    f.remove = None;
                    cx.notify()
                }),
            ))
        } else {
            let weak = cx.weak_entity();
            line = line.child(
                btn(("load-rule", key), tr("套用"))
                    .outline()
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut m, _, _| {
                        for (label, full) in [
                            ("仅套用列", false),
                            ("同时套用排序, 分组, 视图和筛选", true),
                        ] {
                            let weak = weak.clone();
                            m = m.item(PopupMenuItem::new(tr(label)).on_click(move |_, w, cx| {
                                let _ = weak.update(cx, |f, cx| {
                                    let items = if template {
                                        &f.prefs.templates
                                    } else {
                                        &f.prefs.rules
                                    };
                                    if let Some(item) = items.get(i) {
                                        let mut draft = if full {
                                            item.clone()
                                        } else {
                                            let mut draft = f.draft(cx);
                                            super::schemes::use_columns(&mut draft, item);
                                            draft
                                        };
                                        if draft.view.path != f.rule.view.path {
                                            draft.options.manual.clear();
                                            draft.view.extra.manual = false;
                                        }
                                        if draft.view.extra.manual {
                                            f.rule.scope = ViewScope::Here
                                        }
                                        f.remove = None;
                                        f.load(draft, w, cx);
                                        cx.notify()
                                    }
                                });
                            }));
                        }
                        m
                    }),
            );
        }
        line.child(
            btn(
                ("remove-rule", key),
                tr(if confirm { "确认移除" } else { "移除" }),
            )
            .ghost()
            .when(confirm, |b| b.text_color(p.error))
            .on_click(cx.listener(move |f, _, _, cx| {
                if confirm {
                    let items = if template {
                        &mut f.prefs.templates
                    } else {
                        &mut f.prefs.rules
                    };
                    if i < items.len() {
                        items.remove(i);
                    }
                    f.remove = None
                } else {
                    f.remove = Some((template, i))
                }
                cx.notify()
            })),
        )
    }
}
