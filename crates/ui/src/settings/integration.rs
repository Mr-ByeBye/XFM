use super::*;
use xfm_core::{ExcludedDirectory, ExternalFolders};
use xfm_platform::{FolderMode, Integration};
type FolderSwitch = (
    &'static str,
    &'static str,
    bool,
    fn(&mut ExternalFolders, bool),
);

#[derive(Default)]
pub(super) struct Editor {
    current: Option<Integration>,
    draft: Integration,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    stale: bool,
}
impl Editor {
    pub(super) fn dirty(&self) -> bool {
        self.current.is_some_and(|v| v != self.draft)
    }
    fn loaded(&mut self, value: Integration) {
        self.current = Some(value);
        self.draft = value;
        self.stale = false;
    }
}
const MODES: [(FolderMode, &str); 4] = [
    (FolderMode::Off, "不替换资源管理器"),
    (FolderMode::Menu, "仅添加 '用 XFM 打开' 右键菜单"),
    (FolderMode::Default, "对所有常规文件夹使用 XFM (推荐)"),
    (FolderMode::Except, "对指定排除目录以外的常规文件夹使用 XFM"),
];

impl Settings {
    pub(super) fn sync_integration(&mut self, apply: bool, cx: &mut Context<Self>) {
        if self.integration.busy || (apply && self.integration.stale) {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let platform = owner.read(cx).browser.platform.clone();
        let change = if apply {
            let Some(old) = self.integration.current else {
                return;
            };
            Some((old, self.integration.draft))
        } else {
            None
        };
        self.integration.busy = true;
        self.integration.error = None;
        cx.notify();
        let job = cx.background_spawn(async move { platform.integration(change) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |this, cx| {
                let editor = &mut this.integration;
                editor.busy = false;
                match result {
                    Ok(value) => {
                        editor.loaded(value);
                    }
                    Err(err) => {
                        editor.error = Some(xfm_core::i18n::render(
                            "Windows 设置未更新, {err}",
                            &[format!("{}", err)],
                        ));
                        // 系统拒绝写入时保留草稿.重新读取成功前不允许用过期的基线再次写入.
                        editor.stale = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn save_summon(&self, value: String, cx: &mut Context<Self>) -> Result<(), String> {
        let owner = self.owner.upgrade().ok_or(xfm_core::tr("主窗口已关闭"))?;
        self.owner_window
            .update(cx, |_, w, cx| {
                owner.update(cx, |main, cx| {
                    main.register_summon(&value, w).map_err(str::to_owned)?;
                    main.desktop.view.external.summon = value;
                    crate::commands::shortcuts::install(cx, &main.desktop, &main.workspaces);
                    main.remember(w);
                    cx.notify();
                    Ok(())
                })
            })
            .map_err(|e| e.to_string())?
    }
    pub(super) fn edit_external(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ExternalFolders),
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut opts = owner.read(cx).desktop.view.external.clone();
        change(&mut opts);
        self.apply(Change::External(opts), window, cx);
    }
    fn add_exclusions(&mut self, window: &Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(xfm_core::tr("选择排除目录").into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = selection.await;
            let _ = weak.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => this.edit_external(window, cx, |opts| {
                    for path in paths {
                        if path.is_absolute()
                            && !opts.exclusions.iter().any(|entry| entry.0 == path)
                        {
                            opts.exclusions.push(ExcludedDirectory(path));
                        }
                    }
                }),
                Ok(Ok(None)) => {}
                _ => {
                    this.integration.error = Some(xfm_core::tr("无法打开目录选择窗口").into());
                    cx.notify()
                }
            });
        })
        .detach();
    }
    pub(super) fn integration_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let storage = self.section(Group::Storage, p, cx, || self.profile_rows(main, p, cx));
        if main.session_writer.is_none() {
            return div()
                .child(self.section(Group::System, p, cx, || {
                    div()
                        .p(theme::INSET)
                        .child(xfm_core::tr("当前会话只读, 请在主实例中设置系统集成"))
                }))
                .child(storage);
        }
        let opts = &main.desktop.view.external;
        let protected = main.privacy.enabled();
        let edit = &self.integration;
        let disabled = edit.busy || edit.current.is_none();
        let changed = edit.dirty();
        let selected = edit.current.and_then(|_| {
            MODES
                .iter()
                .position(|(mode, _)| *mode == edit.draft.folders)
        });
        let modes = RadioGroup::vertical("folder-open-mode")
            .disabled(disabled)
            .children(MODES.map(|(_, label)| Radio::new(label).label(xfm_core::tr(label)).small()))
            .selected_index(selected)
            .on_click(cx.listener(|this, index, _, cx| {
                if let Some((mode, _)) = MODES.get(*index) {
                    this.integration.draft.folders = *mode;
                    cx.notify();
                }
            }));
        let hint = div()
            .whitespace_normal()
            .text_color(p.muted)
            .text_size(theme::SMALL_TEXT)
            .child(xfm_core::tr(
                "常规文件夹不含此电脑, 盘符和回收站. 移动或删除 XFM 前请先取消接入和登录启动",
            ));
        let system = self.section(Group::System, p, cx, || {
            let mut rows = div().child(
                setting_group(xfm_core::tr("资源管理器替换"))
                    .child(modes)
                    .child(hint),
            );
            if edit.draft.folders == FolderMode::Except {
                rows = rows
                    .child(setting_row(
                        xfm_core::tr("排除目录"),
                        xfm_core::tr("包含子目录, 跳过时交给资源管理器, 列表立即保存"),
                        p,
                        Button::new("exclude-add")
                            .small()
                            .outline()
                            .label(xfm_core::tr("添加..."))
                            .on_click(cx.listener(|this, _, w, cx| this.add_exclusions(w, cx))),
                    ))
                    .children(opts.exclusions.iter().enumerate().map(|(i, entry)| {
                        let path = entry.0.clone();
                        div()
                            .px(theme::INSET)
                            .flex()
                            .items_center()
                            .gap(theme::GAP)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(path.display().to_string()),
                            )
                            .child(
                                Button::new(("remove-exclusion", i))
                                    .ghost()
                                    .small()
                                    .label(xfm_core::tr("移除"))
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.edit_external(w, cx, |o| {
                                            o.exclusions.retain(|v| v.0 != path)
                                        })
                                    })),
                            )
                    }));
            }
            rows.child(divider(p))
                .child(setting_row(
                    xfm_core::tr("用 XFM 打开此电脑"),
                    xfm_core::tr("仅接管桌面上的此电脑"),
                    p,
                    Switch::new("this-pc")
                        .small()
                        .disabled(disabled)
                        .checked(edit.draft.computer)
                        .on_click(cx.listener(|this, v, _, cx| {
                            this.integration.draft.computer = *v;
                            cx.notify();
                        })),
                ))
                .child(setting_row(
                    xfm_core::tr("用 Win+E 打开 XFM"),
                    xfm_core::tr(
                        "沿用下方此电脑的打开方式, 也可能影响任务栏的资源管理器入口, 移动或删除 XFM 前请关闭",
                    ),
                    p,
                    Switch::new("win-e")
                        .small()
                        .disabled(disabled)
                        .checked(edit.draft.win_e)
                        .on_click(cx.listener(|this, v, _, cx| {
                            this.integration.draft.win_e = *v;
                            cx.notify();
                        })),
                ))
                .child(setting_row(
                    xfm_core::tr("登录 Windows 时自动启动 XFM"),
                    xfm_core::tr("仅当前用户, 系统禁用的启动项需在 Windows 中重新启用"),
                    p,
                    Switch::new("login")
                        .small()
                        .disabled(disabled)
                        .checked(edit.draft.login)
                        .on_click(cx.listener(|this, v, _, cx| {
                            this.integration.draft.login = *v;
                            cx.notify()
                        })),
                ))
                .child(child_setting(
                    xfm_core::tr("静默启动到系统托盘"),
                    xfm_core::tr("仅登录自启时生效, 开启后自动显示托盘图标"),
                    p,
                    Switch::new("login-tray")
                        .small()
                        .checked(edit.draft.login && main.desktop.tray_icon && opts.start_hidden)
                        .disabled(disabled || !edit.draft.login)
                        .on_click(cx.listener(|this, v, w, cx| this.apply(Change::LoginTray(*v), w, cx))),
                ))
.child(setting_row(
                    xfm_core::tr("应用到 Windows"),
                    if edit.busy {
                        xfm_core::tr("正在读取或更新系统设置...")
                    } else if changed {
                        xfm_core::tr("确认后应用上方更改, 可能影响其他文件管理器的默认操作")
                    } else {
                        xfm_core::tr("下方选项即时生效")
                    },
                    p,
                    div()
                        .flex()
                        .gap(theme::GAP)
                        .child(
                            Button::new("reload-system")
                                .small()
                                .ghost()
                                .label(xfm_core::tr("重新读取"))
                                .disabled(edit.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.integration.dirty() {
                                        this.ask(Confirm::Reload, cx)
                                    } else {
                                        this.sync_integration(false, cx)
                                    }
                                })),
                        )
                        .child(
                            Button::new("apply-system")
                                .small()
                                .primary()
                                .label(xfm_core::tr("确认应用"))
                                .disabled(disabled || !changed || edit.stale)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.sync_integration(true, cx)),
                                ),
                        ),
                ))
                .when_some(edit.error.as_ref(), |row, err| {
                    row.child(
                        div()
                            .p(theme::INSET)
                            .whitespace_normal()
                            .text_color(p.error)
                            .child(err.clone()),
                    )
                })
        });
        div()
            .child(system)
            .child(storage)
            .child(self.startup_controls(main, p, cx))
            .child(self.section(Group::External, p, cx, || {
                let rows = div()
                    .child(setting_row(
                        xfm_core::tr("双击此电脑时"),
                        if opts.computer_tab {
                            xfm_core::tr("在当前面板新建, 已有此电脑标签时直接切换")
                        } else {
                            xfm_core::tr("只唤起主窗口, 保留当前标签和选区")
                        },
                        p,
                        RadioGroup::horizontal("this-pc-action")
                            .children(
                                [
                                    xfm_core::tr("显示 XFM 主界面"),
                                    xfm_core::tr("新建此电脑标签页"),
                                ]
                                .map(|label| Radio::new(label).label(label).small()),
                            )
                            .selected_index(Some(usize::from(opts.computer_tab)))
                            .on_click(cx.listener(|this, index, w, cx| {
                                this.edit_external(w, cx, |o| o.computer_tab = *index == 1)
                            })),
                    ))
                    .child(self.summon_controls(&opts.summon, p, cx))
                    .child(divider(p))
                    .child(setting_group(xfm_core::tr("外部文件夹打开方式")));
                let flags: [FolderSwitch; 4] = [
                    (
                        xfm_core::tr("始终在新窗口打开"),
                        if protected {
                            xfm_core::tr("启动密码开启期间使用主窗口, 关闭密码后恢复原偏好")
                        } else {
                            xfm_core::tr("启用后忽略以下三项, 只有主窗口保存会话")
                        },
                        !protected && opts.new_window,
                        |o, v| o.new_window = v,
                    ),
                    (
                        xfm_core::tr("在新标签页中打开外部文件夹"),
                        xfm_core::tr("关闭时使用当前页, 锁定页除外"),
                        opts.new_tab,
                        |o, v| o.new_tab = v,
                    ),
                    (
                        xfm_core::tr("已打开的目录直接切换到对应标签页"),
                        xfm_core::tr("先检查首选面板, 再检查另一可见面板"),
                        opts.reuse_tab,
                        |o, v| o.reuse_tab = v,
                    ),
                    (
                        xfm_core::tr("优先在当前活动面板打开"),
                        xfm_core::tr("关闭时优先使用左侧或上方面板"),
                        opts.active_pane,
                        |o, v| o.active_pane = v,
                    ),
                ];
                rows.children(flags.into_iter().enumerate().map(
                    |(i, (label, hint, checked, set))| {
                        setting_row(
                            label,
                            hint,
                            p,
                            Switch::new(label)
                                .small()
                                .disabled(if protected {
                                    i == 0
                                } else {
                                    opts.new_window && i != 0
                                })
                                .checked(checked)
                                .on_click(cx.listener(move |this, v, w, cx| {
                                    this.edit_external(w, cx, |o| set(o, *v))
                                })),
                        )
                    },
                ))
            }))
    }
}
