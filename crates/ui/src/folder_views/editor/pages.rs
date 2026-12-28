use super::*;
impl Form {
    pub(super) fn sort_page(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let v = &self.rule.view;
        let o = v.extra;
        let placement = self.menu(
            "folder-order",
            tr(FOLDERS
                .iter()
                .find(|(_, m)| *m == o.folders)
                .map_or(FOLDERS[0].0, |v| v.0))
            .into(),
            FOLDERS.map(|v| tr(v.0).into()).to_vec(),
            |f, i, _, _| f.rule.view.extra.folders = FOLDERS[i].1,
            cx,
        );
        let manual = Switch::new("manual-order")
            .small()
            .checked(o.manual)
            .on_click(cx.listener(|f, b: &bool, _, cx| {
                f.rule.view.extra.manual = *b;
                if *b {
                    f.rule.scope = ViewScope::Here;
                    f.rule.view.extra.group = None
                }
                cx.notify()
            }));
        let mut keys_panel = section(p, "排列顺序").child(setting_row(
            tr("手动排序"),
            tr("仅当前目录, 拖动调整顺序, 开启后取消分组"),
            p,
            manual,
        ));
        if o.manual {
            return stack()
                .child(keys_panel)
                .child(hint(p, "在当前目录内拖动调整顺序, 不移动文件"));
        }
        keys_panel =
            keys_panel
                .child(divider(p))
                .child(setting_row(tr("文件夹位置"), "", p, placement));
        for (i, current) in [Some((v.key, v.descending)), o.then[0], o.then[1]]
            .into_iter()
            .enumerate()
        {
            let mut keys = vec![Name, Size, Kind, Modified, Created, Accessed, Extension];
            for c in &v.columns {
                if c.key == GitStatus && !self.git.enabled {
                    continue;
                }
                if c.key != Tags && !keys.contains(&c.key) {
                    keys.push(c.key)
                }
            }
            if i > 0 {
                keys.retain(|key| {
                    *key != v.key && (i != 2 || o.then[0].is_none_or(|c| c.0 != *key))
                });
            }
            let weak = cx.weak_entity();
            if i == 2 && o.then[0].is_none() {
                break;
            }
            let controls = row()
                .child(
                    btn(
                        ("sort-key", i),
                        current.map_or(tr("无"), |c| {
                            if c.0 == GitStatus && !self.git.enabled {
                                return tr("Git 状态 (已关闭)");
                            }
                            column_label(c.0)
                        }),
                    )
                    .min_w(px(128.))
                    .outline()
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(
                        gpui::Corner::TopLeft,
                        move |mut menu, _, _| {
                            for k in std::iter::once(None)
                                .filter(|_| i != 0)
                                .chain(keys.iter().copied().map(Some))
                            {
                                let weak = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(k.map_or(tr("无"), column_label)).on_click(
                                        move |_, _, cx| {
                                            let _ = weak.update(cx, |f, cx| {
                                                let v = &mut f.rule.view;
                                                v.extra.manual = false;
                                                if i == 0 {
                                                    if let Some(key) = k {
                                                        v.key = key
                                                    }
                                                } else {
                                                    v.extra.then[i - 1] = k.map(|key| (key, false))
                                                }
                                                let mut seen = vec![v.key];
                                                let mut next =
                                                    v.extra.then.into_iter().flatten().filter(
                                                        |&(key, _)| {
                                                            if seen.contains(&key) {
                                                                false
                                                            } else {
                                                                seen.push(key);
                                                                true
                                                            }
                                                        },
                                                    );
                                                v.extra.then = [next.next(), next.next()];
                                                cx.notify()
                                            });
                                        },
                                    ),
                                );
                            }
                            menu
                        },
                    ),
                )
                .child(
                    btn(
                        ("direction", i),
                        if current.is_some_and(|c| c.1) {
                            tr("降序")
                        } else {
                            tr("升序")
                        },
                    )
                    .min_w(px(76.))
                    .outline()
                    .icon(crate::icons::line_icon(if current.is_some_and(|v| v.1) {
                        "down"
                    } else {
                        "up"
                    }))
                    .disabled(current.is_none())
                    .on_click(cx.listener(move |f, _, _, cx| {
                        let v = &mut f.rule.view;
                        if i == 0 {
                            v.descending = !v.descending
                        } else if let Some(c) = &mut v.extra.then[i - 1] {
                            c.1 = !c.1
                        }
                        cx.notify()
                    })),
                );
            keys_panel = keys_panel.child(divider(p)).child(setting_row(
                tr(["主要排序", "第二排序", "第三排序"][i]),
                if i == 1 {
                    tr("上一项相同时使用")
                } else {
                    ""
                },
                p,
                controls,
            ));
        }
        let mut flags = section(p, "排序选项");
        for (i, (title, checked)) in [
            ("按数字大小排序", !o.lexical),
            ("区分大小写", o.case_sensitive),
            ("忽略首尾空格", o.trim),
            ("名称和扩展名分别排序", o.split_extension),
            ("文件夹始终按名称升序", o.folder_names),
            ("空值在前", o.empty_first),
            ("新文件自动排序", !o.append_new),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                flags = flags.child(divider(p))
            }
            let toggle = Switch::new(("sort-option", i))
                .small()
                .checked(checked)
                .on_click(cx.listener(move |f, b: &bool, _, cx| {
                    let o = &mut f.rule.view.extra;
                    match i {
                        0 => o.lexical = !*b,
                        1 => o.case_sensitive = *b,
                        2 => o.trim = *b,
                        3 => o.split_extension = *b,
                        4 => o.folder_names = *b,
                        5 => o.empty_first = *b,
                        _ => o.append_new = !*b,
                    }
                    cx.notify()
                }));
            flags = flags.child(setting_row(
                tr(title),
                if i == 0 { "2 < 10 < 100" } else { "" },
                p,
                toggle,
            ));
        }
        stack().child(keys_panel).child(flags)
    }
}
