use super::*;
use xfm_core::tr;

#[derive(Default)]
pub(super) struct State {
    checking: bool,
    notice: Option<String>,
}
impl Settings {
    pub(super) fn profile_rows(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let profile = &main.profile;
        let path = profile.root.clone();
        let platform = main.browser.platform.clone();
        let mode = if profile.target.is_none() && std::env::var_os("XFM_SESSION_DIR").is_some() {
            tr("指定目录")
        } else if profile.portable {
            tr("便携模式")
        } else {
            tr("本地用户模式")
        };
        let open = path.clone();
        let buttons = div()
            .flex()
            .gap(theme::GAP)
            .child(
                Button::new("open-settings-directory")
                    .small()
                    .outline()
                    .label(tr("打开目录"))
                    .disabled(open.as_os_str().is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let platform = platform.clone();
                        let path = open.clone();
                        let task = cx.background_spawn(async move { platform.open(&path) });
                        cx.spawn(async move |weak, cx| {
                            if let Err(e) = task.await {
                                let _ = weak.update(cx, |this, cx| {
                                    this.migration.notice = Some(e.to_string());
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                        this.migration.notice = None;
                        cx.notify();
                    })),
            )
            .when(profile.target.is_some(), |d| {
                d.child(
                    Button::new("move-settings-directory")
                        .small()
                        .outline()
                        .label(if profile.portable {
                            tr("迁移到用户目录")
                        } else {
                            tr("迁移到程序目录")
                        })
                        .disabled(main.session_writer.is_none() || self.migration.checking)
                        .on_click(cx.listener(|this, _, _, cx| this.check_profile(cx))),
                )
            });
        div()
            .child(setting_row(mode, path.display().to_string(), p, buttons))
            .when_some(self.migration.notice.clone(), |d, text| {
                d.child(
                    div()
                        .px(theme::INSET)
                        .pb(theme::GAP)
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.error)
                        .child(text),
                )
            })
    }

    fn ready_to_move(&self, main: &Workspace, cx: &Context<Self>) -> bool {
        main.session_writer.is_some()
            && !main.privacy.active()
            && !main.privacy.starting()
            && !main.backup.busy
            && !self.choosing_home
            && !self.backup.choosing
            && !self.integration.busy
            && !self.pending_drafts(&main.desktop.backup, cx)
            && !matches!(
                main.update,
                update::State::Checking
                    | update::State::Downloading
                    | update::State::Confirm(_)
                    | update::State::Scheduled
            )
            && !main.collection_busy()
            && !main.has_active_console()
            && main.operations.can_switch_workspace(cx)
    }

    fn check_profile(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if !self.ready_to_move(owner.read(cx), cx) {
            self.migration.notice = Some(tr("请先保存草稿, 关闭终端并完成当前任务或更新").into());
            cx.notify();
            return;
        }
        let profile = owner.read(cx).profile.clone();
        self.migration.checking = true;
        self.migration.notice = None;
        self.confirm = None;
        cx.notify();
        let task = cx.background_spawn(async move { profile.inspect() });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.migration.checking = false;
                if this.category == Category::Integration && this.confirm.is_none() {
                    match result {
                        Ok(existing) => this.ask(Confirm::Migrate(existing), cx),
                        Err(e) => this.migration.notice = Some(e.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn migrate(&mut self, existing: bool, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if !self.ready_to_move(owner.read(cx), cx) {
            self.migration.notice = Some(tr("请先保存草稿, 关闭终端并完成当前任务或更新").into());
            cx.notify();
            return;
        }
        let _ = self.owner_window.update(cx, |_, main, cx| {
            owner.update(cx, |workspace, cx| {
                // 退出回调会等待会话写入, 最终迁移前再逐字节核对.
                let snapshot = workspace.session_snapshot(main);
                if workspace.profile.request(snapshot, existing) {
                    workspace.remember(main);
                    cx.quit();
                }
            });
        });
    }
}
