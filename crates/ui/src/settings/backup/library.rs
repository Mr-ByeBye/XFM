use super::*;
impl Settings {
    pub(super) fn adjust(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut BackupSettings),
    ) {
        if let Some(ws) = self.owner.upgrade() {
            let mut plan = ws.read(cx).desktop.backup.clone();
            change(&mut plan);
            self.apply(Change::Backup(plan), w, cx)
        }
    }
    fn choices(
        &self,
        mask: u16,
        allowed: u16,
        importing: bool,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let mut grid = div()
            .flex()
            .flex_wrap()
            .w_full()
            .px(theme::INSET)
            .py_2()
            .gap_y_2();
        for (i, label) in LABELS.iter().enumerate() {
            let bit = 1 << i;
            if allowed & bit == 0 {
                continue;
            }
            grid = grid.child(
                div()
                    .w_1_2()
                    .min_w(px(190.))
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Switch::new(("scope", i + if importing { 20 } else { 0 }))
                            .small()
                            .disabled(busy || (!importing && mask == bit))
                            .checked(mask & bit != 0)
                            .on_click(cx.listener(move |s, on: &bool, w, cx| {
                                let set = |v: u16| if *on { v | bit } else { v & !bit };
                                if importing {
                                    s.confirm = None;
                                    s.backup.mask = set(s.backup.mask);
                                    cx.notify()
                                } else {
                                    s.adjust(w, cx, |p| {
                                        let next = set(p.scope);
                                        if next != 0 {
                                            p.scope = next
                                        }
                                    })
                                }
                            })),
                    )
                    .child(tr(label)),
            );
        }
        grid
    }
    pub(super) fn scope_controls(
        &self,
        plan: &BackupSettings,
        busy: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let mut row = div().flex().flex_wrap().gap_2().px(theme::INSET).py_2();
        for (i, (label, mask, share)) in [
            ("完整备份", ALL, false),
            ("仅设置", SHARE, false),
            ("分享设置", SHARE, true),
        ]
        .into_iter()
        .enumerate()
        {
            let chosen = share == plan.sharing && mask == plan.scope;
            row = row.child(
                Button::new(("preset", i))
                    .disabled(busy)
                    .small()
                    .outline()
                    .when(chosen, |b| b.primary())
                    .label(tr(label))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.adjust(w, cx, |p| {
                            p.scope = mask;
                            p.sharing = share
                        })
                    })),
            );
        }
        let note = if plan.sharing {
            "仅分享外观, 工具栏和快捷键, 不含个人路径和连接"
        } else if plan.scope == 0 {
            "请至少选择一项"
        } else {
            "手动和自动备份共用此范围, 不含密码, 私钥和搜索索引"
        };
        div()
            .child(row)
            .when(!plan.sharing, |d| {
                d.child(self.choices(plan.scope, ALL, false, busy, cx))
            })
            .child(
                div()
                    .px(theme::INSET)
                    .pb_2()
                    .whitespace_normal()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(tr(note)),
            )
    }
    pub(super) fn retention(
        &self,
        plan: &BackupSettings,
        busy: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let mut d = div();
        for (i, (title, value)) in [
            ("退出时备份", plan.on_exit),
            ("配置无变化时跳过", plan.skip_unchanged),
        ]
        .into_iter()
        .enumerate()
        {
            d = d.child(divider(p)).child(setting_row(
                tr(title),
                "",
                p,
                Switch::new(("auto-opt", i))
                    .small()
                    .checked(value)
                    .disabled(busy || (!plan.valid_target() && !value))
                    .on_click(cx.listener(move |s, v: &bool, w, cx| {
                        s.adjust(w, cx, |p| {
                            if i == 0 {
                                p.on_exit = *v
                            } else {
                                p.skip_unchanged = *v
                            }
                        })
                    })),
            ));
        }
        let invalid = positive_number(&self.backup.keep.read(cx).value(), 500).is_none();
        let mut count = div().flex().gap_1().items_center();
        for (i, n) in [5, 10, 30, 60, 100].into_iter().enumerate() {
            count = count.child(
                Button::new(("keep", i))
                    .small()
                    .outline()
                    .when(plan.keep == n, |b| b.primary())
                    .label(n.to_string())
                    .disabled(busy)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.backup
                            .keep
                            .update(cx, |i, cx| i.set_value(n.to_string(), w, cx));
                        s.save_backup_fields(Field::Keep, true, w, cx);
                    })),
            );
        }
        let count = count
            .child(div().ml_2().text_color(p.muted).child(tr("自定义")))
            .child(
                div()
                    .w(px(66.))
                    .child(Input::new(&self.backup.keep).small().disabled(busy)),
            );
        d.child(divider(p))
            .child(setting_row(
                tr("保留份数"),
                tr("1 到 500 份, 仅清理本机自动备份"),
                p,
                count,
            ))
            .when(invalid, |d| {
                d.child(
                    div()
                        .px(theme::INSET)
                        .text_color(p.error)
                        .child(tr("请输入 1 到 500 之间的整数")),
                )
            })
    }
    fn inspect_file(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        self.backup.choosing = true;
        self.backup.import = None;
        self.backup.notice = None;
        self.confirm = None;
        cx.notify();
        let task = cx.background_spawn(async move { snapshots::inspect(&path) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |s, _, cx| {
                s.backup.choosing = false;
                match result {
                    Ok(v) => {
                        s.backup.mask = v.scope;
                        s.backup.import = Some(Arc::new(v));
                    }
                    Err(e) => s.backup.notice = Some(e.to_string()),
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn choose_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("导入备份").into()),
        });
        self.backup.choosing = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result = dialog.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.backup.choosing = false;
                match result {
                    Ok(Ok(Some(mut files))) => {
                        if let Some(path) = files.pop() {
                            s.inspect_file(path, w, cx)
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => s.backup.notice = Some(tr("无法打开目录选择窗口").into()),
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn list_backups(&mut self, dir: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        self.backup.choosing = true;
        self.backup.limit = 5;
        self.backup.notice = None;
        cx.notify();
        self.backup.history.clear();
        self.backup.import = None;
        self.confirm = None;
        let task = cx.background_spawn(async move {
            match snapshots::history(&dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
                other => other,
            }
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |s, _, cx| {
                s.backup.choosing = false;
                match result {
                    Ok(paths) => {
                        if paths.is_empty() {
                            s.backup.notice = Some(tr("尚未备份").into())
                        }
                        s.backup.history = paths;
                    }
                    Err(e) => s.backup.notice = Some(e.to_string()),
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(in crate::settings) fn restore_import(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.backup.import.clone() else {
            return;
        };
        let mask = self.backup.mask;
        let rx = self
            .owner_window
            .update(cx, |_, main, cx| {
                let owner = self.owner.upgrade()?;
                let ws = owner.read(cx);
                if ws.privacy.active() || ws.privacy.starting() || ws.backup.busy {
                    return None;
                }
                ws.session_writer
                    .as_ref()?
                    .restore(ws.session_snapshot(main), (data, mask))
            })
            .ok()
            .flatten();
        let Some(rx) = rx else {
            self.backup.notice = Some(tr("当前无法还原, 请重启后重试").into());
            cx.notify();
            return;
        };
        self.backup.choosing = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result = rx.recv().await;
            let _ = weak.update_in(cx, |s, _, cx| {
                s.backup.choosing = false;
                s.backup.notice = Some(match result {
                    Ok(Ok(path)) => {
                        s.backup.import = None;
                        xfm_core::i18n::render(
                            "已还原, 请重启 XFM. 原配置已备份到 {}",
                            &[path.display().to_string()],
                        )
                    }
                    Ok(Err(e)) => e,
                    Err(_) => tr("当前无法还原, 请重启后重试").into(),
                });
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn library(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let busy = self.backup.choosing || main.backup.busy;
        if main
            .session_writer
            .as_ref()
            .is_some_and(|s| s.restoring() && !s.restore_writing())
            && !busy
        {
            return div()
                .child(setting_row(
                    tr("还原已保存, 重启后生效"),
                    main.updater
                        .error
                        .unwrap_or(tr("重启前请保存工作, 已还原的项目暂不接受新更改")),
                    p,
                    Button::new("restart-restore")
                        .small()
                        .primary()
                        .disabled(main.updater.restarting)
                        .label(tr("立即重启"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(owner) = s.owner.upgrade() {
                                owner.update(cx, |ws, cx| ws.defer_restart(cx));
                            }
                        })),
                ))
                .children(self.backup.notice.clone().map(|note| {
                    div()
                        .px(theme::INSET)
                        .whitespace_normal()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(note)
                }));
        }
        let mut buttons = div().flex().flex_wrap().gap_2();
        if let Some(root) = &main.zip_profile {
            let dir = root.join("restore-backups");
            buttons = buttons.child(
                Button::new("rollback-history")
                    .small()
                    .ghost()
                    .disabled(busy)
                    .label(tr("还原前备份"))
                    .on_click(cx.listener(move |s, _, w, cx| s.list_backups(dir.clone(), w, cx))),
            );
        }
        if let Some(path) = main.desktop.backup.directory.clone() {
            let api = main.browser.platform.clone();
            let folder = path.clone();
            buttons = buttons
                .child(
                    Button::new("open-backups")
                        .small()
                        .outline()
                        .disabled(busy)
                        .label(tr("打开目录"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let api = api.clone();
                            let path = folder.clone();
                            let task = cx.background_spawn(async move { api.open(&path) });
                            cx.spawn(async move |weak, cx| {
                                if let Err(e) = task.await {
                                    let _ = weak.update(cx, |s, cx| {
                                        s.backup.notice = Some(e.to_string());
                                        cx.notify()
                                    });
                                }
                            })
                            .detach()
                        })),
                )
                .child(
                    Button::new("history")
                        .small()
                        .outline()
                        .disabled(busy)
                        .label(tr("备份历史"))
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.list_backups(path.clone(), w, cx)),
                        ),
                );
        }
        buttons = buttons.child(
            Button::new("import-json")
                .small()
                .outline()
                .label(tr("导入备份"))
                .disabled(busy)
                .on_click(cx.listener(|s, _, w, cx| s.choose_file(w, cx))),
        );
        let mut d = div().child(setting_row(tr("选择备份文件"), "JSON", p, buttons));
        if let Some(note) = self.backup.notice.clone() {
            d = d.child(
                div()
                    .px(theme::INSET)
                    .text_color(p.accent)
                    .whitespace_normal()
                    .child(note),
            )
        }
        if let Some(data) = &self.backup.import {
            d = d
                .child(divider(p))
                .child(setting_row(
                    format!(
                        "XFM {} / {}",
                        data.version,
                        match data.platform.as_str() {
                            "windows" => "Windows",
                            "macos" => "macOS",
                            _ => "",
                        }
                    ),
                    chrono::DateTime::parse_from_rfc3339(&data.created)
                        .map(|v| {
                            v.with_timezone(&Local)
                                .format("%Y-%m-%d %H:%M:%S")
                                .to_string()
                        })
                        .unwrap_or_default(),
                    p,
                    Button::new("restore-json")
                        .small()
                        .primary()
                        .disabled(busy || self.backup.mask == 0)
                        .label(tr("还原配置"))
                        .on_click(cx.listener(|s, _, _, cx| s.ask(Confirm::Import, cx))),
                ))
                .child(self.choices(self.backup.mask, data.scope, true, busy, cx))
                .child(
                    div()
                        .px(theme::INSET)
                        .pb_2()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .whitespace_normal()
                        .child(tr("仅还原可信文件, 保留本机删除方式, 外部集成和更新授权")),
                )
                .when(data.legacy, |d| {
                    d.child(
                        div()
                            .px(theme::INSET)
                            .pb_2()
                            .text_color(p.error)
                            .child(tr("旧版备份没有校验摘要, 无法验证完整性")),
                    )
                });
        }
        for (i, path) in self
            .backup
            .history
            .iter()
            .take(self.backup.limit)
            .cloned()
            .enumerate()
        {
            d = d.child(divider(p)).child(setting_row(
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                "",
                p,
                Button::new(("use-backup", i))
                    .small()
                    .outline()
                    .disabled(busy)
                    .label(tr("选择"))
                    .on_click(cx.listener(move |s, _, w, cx| s.inspect_file(path.clone(), w, cx))),
            ));
        }
        if self.backup.history.len() > self.backup.limit {
            d = d.child(
                Button::new("more-history")
                    .small()
                    .label(tr("显示更多"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.backup.limit += 10;
                        cx.notify()
                    })),
            )
        }
        d
    }
}
