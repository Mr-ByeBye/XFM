use super::*;
mod notice;
pub(crate) use notice::Updater;
use xfm_filesystem::update::{self, Release};

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Ready,
    Checking,
    Current,
    Available(Release),
    Downloading,
    #[cfg(windows)]
    Confirm(Release),
    Scheduled,
    #[cfg(target_os = "macos")]
    Prepared(Box<update::MacInstall>),
    Failed(&'static str),
}
impl Settings {
    pub(super) fn update_row(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let opts = &main.desktop.view;
        #[cfg(windows)]
        let auto_hint = xfm_core::tr("自动下载并校验, 下次启动时安装, 不打断当前任务");
        #[cfg(target_os = "macos")]
        let auto_hint = xfm_core::tr("自动下载并校验, 安全时自动重启");
        let (hint, label) = match &main.update {
            State::Ready => (
                xfm_core::tr("从 GitHub Releases 检查新版本").into(),
                xfm_core::tr("检查更新"),
            ),
            State::Checking => (
                xfm_core::tr("正在检查更新...").into(),
                xfm_core::tr("检查更新"),
            ),
            State::Current => (
                xfm_core::tr("已是最新版本").into(),
                xfm_core::tr("检查更新"),
            ),
            State::Available(r) => (
                format!("{} {}", xfm_core::tr("发现新版本"), r.version()),
                if cfg!(target_os = "macos") {
                    xfm_core::tr("下载并重启")
                } else {
                    xfm_core::tr("下载更新")
                },
            ),
            State::Downloading => (
                format!(
                    "{} {}%",
                    xfm_core::tr("正在下载并校验..."),
                    main.updater.percent
                ),
                xfm_core::tr("请稍候"),
            ),
            #[cfg(windows)]
            State::Confirm(_) => (
                xfm_core::tr("校验通过, 新版启动后将删除旧程序和下载包").into(),
                xfm_core::tr("下次启动更新"),
            ),
            #[cfg(target_os = "macos")]
            State::Prepared(_) => (
                xfm_core::tr("正在下载并校验...").into(),
                xfm_core::tr("请稍候"),
            ),
            State::Scheduled => (
                main.updater
                    .error
                    .unwrap_or(xfm_core::tr(if cfg!(target_os = "macos") {
                        "更新已就绪"
                    } else {
                        "将在下次启动时安装更新"
                    }))
                    .into(),
                if cfg!(target_os = "macos") {
                    xfm_core::tr("立即重启")
                } else {
                    xfm_core::tr("已安排")
                },
            ),
            State::Failed(msg) => ((*msg).to_owned(), xfm_core::tr("重试")),
        };
        let busy = matches!(main.update, State::Checking | State::Downloading);
        let busy = busy
            || main.updater.restarting
            || (cfg!(windows) && matches!(main.update, State::Scheduled));
        let rows = div().child(self.view_switch(
            xfm_core::tr("启动时自动检查更新"),
            xfm_core::tr("发现新版本时在底栏提醒"),
            visibility::OptionKey::CheckUpdates,
            opts.check_updates,
            p,
            cx,
        ));
        let rows = rows.child(divider(p)).child(child_setting(
            xfm_core::tr("完全自动更新"),
            auto_hint,
            p,
            Switch::new("auto-install")
                .small()
                .checked(opts.check_updates && opts.auto_install)
                .disabled(!opts.check_updates)
                .on_click(cx.listener(|this, v, w, cx| {
                    this.apply(Change::View(visibility::OptionKey::AutoInstall, *v), w, cx)
                })),
        ));
        rows.child(divider(p)).child(setting_row(
            xfm_core::tr("在线更新"),
            hint,
            p,
            Button::new("check-update")
                .small()
                .label(label)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(owner) = this.owner.upgrade() {
                        owner.update(cx, |ws, cx| {
                            #[cfg(target_os = "macos")]
                            if matches!(ws.update, State::Scheduled) {
                                ws.update_dismissed = false;
                                ws.defer_restart(cx);
                                return;
                            }
                            ws.check_update(false, cx)
                        });
                    }
                })),
        ))
    }
}
impl Workspace {
    pub(crate) fn check_update(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if matches!(self.update, State::Checking | State::Downloading) {
            return;
        }
        if matches!(self.update, State::Scheduled) {
            return;
        }
        let active_root = self.zip_profile.clone();
        let writable = self.session_writer.is_some();
        let state = std::mem::take(&mut self.update);
        let (progress, rx) = async_channel::bounded(1);
        if matches!(state, State::Available(_)) {
            self.updater.percent = 0;
            cx.spawn(async move |weak, cx| {
                while let Ok(percent) = rx.recv().await {
                    if weak
                        .update(cx, |this, cx| {
                            if matches!(this.update, State::Downloading) {
                                this.updater.percent = percent;
                                cx.notify()
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        self.updater.error = None;
        if !automatic {
            self.update_dismissed = false;
        }

        self.update = match state {
            State::Available(_) => State::Downloading,
            #[cfg(windows)]
            State::Confirm(_) => State::Downloading,
            _ => State::Checking,
        };
        cx.notify();
        let task = cx.background_spawn(async move {
            let root = active_root.filter(|_| writable);
            match state {
                State::Available(r) => {
                    let Some(dir) = root else {
                        return State::Failed(xfm_core::tr("请在主窗口中更新"));
                    };
                    match update::download_with_progress(&r, &dir, |n| {
                        let _ = progress.force_send(n);
                    }) {
                        Err(_) => {
                            State::Failed(xfm_core::tr("下载或校验失败, 请检查网络和更新目录"))
                        }
                        #[cfg(windows)]
                        Ok(_) => State::Confirm(r),
                        #[cfg(target_os = "macos")]
                        Ok(path) => match update::prepare_mac(&r, &path) {
                            Ok(plan) => State::Prepared(Box::new(plan)),
                            Err(_) => State::Failed(xfm_core::tr(
                                "无法自动安装, 请手动更新并检查应用位置和写入权限",
                            )),
                        },
                    }
                }
                #[cfg(windows)]
                State::Confirm(r) => {
                    if root.is_some_and(|dir| update::schedule(&r, &dir).is_ok()) {
                        State::Scheduled
                    } else {
                        State::Failed(xfm_core::tr("无法安排更新, 请检查更新包或已有任务"))
                    }
                }
                _ => match update::check() {
                    Ok(Some(r)) => State::Available(r),
                    Ok(None) => State::Current,
                    Err(_) => State::Failed(xfm_core::tr("检查失败, 请稍后重试")),
                },
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                #[cfg(target_os = "macos")]
                let result = match result {
                    State::Prepared(plan)
                        if !automatic
                            || (this.desktop.view.check_updates
                                && this.desktop.view.auto_install) =>
                    {
                        cx.set_global(Pending(Some(plan), automatic));
                        gpui::App::on_app_quit(cx, |cx| {
                            if let Some(plan) = cx.global_mut::<Pending>().0.take()
                                && let Err(err) = plan.install()
                            {
                                eprintln!("XFM update: {err}")
                            }
                            async {}
                        })
                        .detach();
                        State::Scheduled
                    }
                    State::Prepared(plan) => {
                        cx.background_spawn(async move { drop(plan) }).detach();
                        State::Ready
                    }
                    other => other,
                };
                if automatic
                    && !this.desktop.view.check_updates
                    && matches!(
                        result,
                        State::Available(_) | State::Current | State::Failed(_)
                    )
                {
                    this.update = State::Ready;
                } else {
                    if let State::Available(r) = &result {
                        if automatic && r.version() == this.desktop.ignored_update {
                            this.update = State::Ready;
                            cx.notify();
                            return;
                        }
                        this.update_dismissed = false;
                    }
                    this.update = result;
                    #[cfg(windows)]
                    let restart = std::mem::take(&mut this.updater.restart_after_schedule);
                    // Mac 只在用户点击下载并重启或已允许全自动安装后才会生成安装计划
                    #[cfg(target_os = "macos")]
                    let restart = true;
                    if restart && matches!(this.update, State::Scheduled) {
                        this.defer_restart(cx);
                    }
                    #[cfg(windows)]
                    let advance = matches!(this.update, State::Available(_) | State::Confirm(_));
                    #[cfg(target_os = "macos")]
                    let advance = matches!(this.update, State::Available(_));
                    if (automatic || matches!(this.update, State::Available(_)))
                        && this.desktop.view.check_updates
                        && this.desktop.view.auto_install
                        && advance
                    {
                        this.check_update(true, cx);
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
struct Pending(Option<Box<update::MacInstall>>, bool);
#[cfg(target_os = "macos")]
impl gpui::Global for Pending {}
#[cfg(target_os = "macos")]
pub(super) fn cancel_mac(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    if cx.has_global::<Pending>()
        && cx.global::<Pending>().1
        && let Some(plan) = cx.global_mut::<Pending>().0.take()
    {
        cx.background_spawn(async move { drop(plan) }).detach();
        workspace.update = State::Ready;
    }
}
