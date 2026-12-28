use super::*;
impl Form {
    pub(super) fn current_columns(&self) -> &[DetailColumn] {
        if self.page == 6
            && let Some(cols) = self.prefs.header_columns()
        {
            return cols;
        }
        &self.rule.view.columns
    }
    pub(super) fn edit_columns(&mut self) -> &mut Vec<DetailColumn> {
        if self.page == 6
            && let Some(i) = self.prefs.header_index()
        {
            return &mut self.prefs.header_sets[i].1;
        }
        &mut self.rule.view.columns
    }
    pub(super) fn column_categories(&self) -> Vec<String> {
        column_groups()
            .iter()
            .map(|s| tr(s).to_owned())
            .chain(
                self.prefs
                    .header_sets
                    .iter()
                    .map(|(s, _)| format!("{} / {}", tr("自定义"), s)),
            )
            .collect()
    }
    pub(super) fn available_keys(&self, group: &str, query: &str) -> Vec<SortKey> {
        if query.is_empty()
            && let Some(i) = self.group.checked_sub(column_groups().len())
            && let Some((_, cols)) = self.prefs.header_sets.get(i)
        {
            return cols
                .iter()
                .map(|c| c.key)
                .filter(|&k| {
                    (self.tags || k != Tags) && (!cfg!(target_os = "macos") || portable_column(k))
                })
                .collect();
        }
        column_choices(group, query, self.tags).collect()
    }
    pub(super) fn reset_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.group = 0;
        self.scroll[0].set_offset(Default::default());
        self.scroll[3].set_offset(Default::default());
        self.set(0, String::new(), w, cx);
        self.scroll[1].set_offset(Default::default());
        self.choose(Name, w, cx);
    }
    fn header_bar(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let mut names = vec![tr("默认").to_owned()];
        names.extend(
            self.prefs
                .header_sets
                .iter()
                .map(|(label, _)| label.clone()),
        );
        let index = self.prefs.header_index();
        let label = names[index.map_or(0, |i| i + 1)].clone();
        let name = self.value(7, cx);
        let name = name.trim();
        let duplicate = self.prefs.header_sets.iter().any(|(n, _)| n == name);
        row()
            .flex_wrap()
            .bg(p.header)
            .rounded(theme::RADIUS)
            .px_2()
            .py_1()
            .child(div().text_color(p.muted).child(tr("菜单组合")))
            .child(self.menu(
                "header-set",
                label,
                names,
                |f, i, w, cx| {
                    f.remove_header = false;
                    f.prefs.header_set = i
                        .checked_sub(1)
                        .and_then(|i| f.prefs.header_sets.get(i))
                        .map(|v| v.0.clone());
                    f.reset_picker(w, cx);
                },
                cx,
            ))
            .when(index.is_some(), |d| {
                d.child(
                    btn(
                        "delete-header",
                        tr(if self.remove_header {
                            "确认移除"
                        } else {
                            "移除"
                        }),
                    )
                    .ghost()
                    .when(self.remove_header, |b| b.text_color(p.error))
                    .on_click(cx.listener(|f, _, w, cx| {
                        if f.remove_header
                            && let Some(i) = f.prefs.header_index()
                        {
                            f.prefs.header_sets.remove(i);
                            f.prefs.header_set = None;
                            f.remove_header = false;
                            f.reset_picker(w, cx);
                        } else {
                            f.remove_header = true;
                            cx.notify();
                        }
                    })),
                )
            })
            .child(div().flex_1())
            .child(div().w(px(125.)).child(Input::new(&self.fields[7]).small()))
            .child(
                btn("create-header", tr("新建组合"))
                    .disabled(name.is_empty() || duplicate || name.chars().count() > 32)
                    .tooltip(tr(if duplicate {
                        "组合名称已存在"
                    } else {
                        "从已显示的列创建, 可独立增删和排序"
                    }))
                    .on_click(cx.listener(|f, _, w, cx| {
                        let label = f.value(7, cx).trim().to_owned();
                        if label.is_empty()
                            || label.chars().count() > 32
                            || f.prefs.header_sets.iter().any(|(n, _)| *n == label)
                        {
                            return;
                        }
                        let mut cols = f.rule.view.columns.clone();
                        for c in &mut cols {
                            c.width = None;
                        }
                        if !cols.iter().any(|c| c.key == Name) {
                            cols.insert(
                                0,
                                DetailColumn {
                                    key: Name,
                                    width: None,
                                },
                            );
                        }
                        f.prefs.header_sets.push((label.clone(), cols));
                        f.prefs.header_set = Some(label);
                        f.set(7, String::new(), w, cx);
                        f.reset_picker(w, cx);
                    })),
            )
    }
    pub(super) fn menu_page(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        stack()
            .flex_1()
            .min_h_0()
            .gap_0()
            .child(
                stack()
                    .px_3()
                    .pt_2()
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(tr("只调整列头右键菜单, 不改变列表中显示的列")),
                    )
                    .child(self.header_bar(p, cx)),
            )
            .when(self.prefs.header_index().is_some(), |d| {
                d.child(self.columns(p, cx))
            })
            .when(self.prefs.header_index().is_none(), |d| {
                d.child(hint(p, "输入组合名称, 从当前显示列创建菜单, 再勾选常用项"))
            })
    }
}
