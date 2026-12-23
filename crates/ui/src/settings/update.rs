use super::*;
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
    #[cfg(target_os = "macos")]
    Opened,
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
        let auto_hint = xfm_core::tr("自动校验并在退出时替换可写的 XFM.app, 下次启动生效");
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
                xfm_core::tr("下载更新"),
            ),
            State::Downloading => (
                xfm_core::tr("正在下载并校验...").into(),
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
                xfm_core::tr("将在下次启动时安装更新").into(),
                xfm_core::tr("已安排"),
            ),
            #[cfg(target_os = "macos")]
            State::Opened => (
                xfm_core::tr("校验通过, 请退出 XFM 后拖入应用程序文件夹").into(),
                xfm_core::tr("检查更新"),
            ),
            State::Failed(msg) => ((*msg).to_owned(), xfm_core::tr("重试")),
        };
        let busy = matches!(main.update, State::Checking | State::Downloading);
        let busy = busy || matches!(main.update, State::Scheduled);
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
                        owner.update(cx, |ws, cx| ws.check_update(false, cx));
                    }
                })),
        ))
    }
}
impl Workspace {
    pub(crate) fn update_notice(&self, cx: &Context<Self>) -> Option<Div> {
        if self.update_dismissed || self.privacy.active() {
            return None;
        }
        let label = match &self.update {
            State::Available(r) => format!("{} {}", xfm_core::tr("发现新版本"), r.version()),
            #[cfg(windows)]
            State::Confirm(r) => format!("{} {}", xfm_core::tr("下次启动更新"), r.version()),
            State::Scheduled => xfm_core::tr("将在下次启动时安装更新").to_owned(),
            _ => return None,
        };
        Some(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .id("update-notice")
                        .cursor_pointer()
                        .text_color(self.palette.accent)
                        .child(label)
                        .on_click(cx.listener(|this, _, w, cx| this.open_about(w, cx))),
                )
                .child(
                    div()
                        .id("close-update-notice")
                        .cursor_pointer()
                        .px(theme::INSET)
                        .child(icon("close").size(px(13.)).text_color(self.palette.muted))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_dismissed = true;
                            cx.notify()
                        })),
                ),
        )
    }
    pub(crate) fn check_update(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if matches!(self.update, State::Checking | State::Downloading) {
            return;
        }
        if matches!(self.update, State::Scheduled) {
            return;
        }
        #[cfg(target_os = "macos")]
        let platform = self.browser.platform.clone();
        #[cfg(windows)]
        let active_root = self.profile.root.clone();
        let writable = self.session_writer.is_some();
        let state = std::mem::take(&mut self.update);
        self.update = match state {
            State::Available(_) => State::Downloading,
            #[cfg(windows)]
            State::Confirm(_) => State::Downloading,
            _ => State::Checking,
        };
        cx.notify();
        let task = cx.background_spawn(async move {
            let root = || {
                #[cfg(windows)]
                {
                    writable.then(|| active_root.clone())
                }
                #[cfg(target_os = "macos")]
                std::env::var_os("XFM_SESSION_DIR")
                    .map(PathBuf::from)
                    .or_else(|| platform.config_directory())
                    .filter(|_| writable)
            };
            match state {
                State::Available(r) => {
                    let Some(dir) = root() else {
                        return State::Failed(xfm_core::tr("请在主窗口中更新"));
                    };
                    match update::download(&r, &dir) {
                        Err(_) => {
                            State::Failed(xfm_core::tr("下载或校验失败, 请检查网络和更新目录"))
                        }
                        #[cfg(windows)]
                        Ok(_) => State::Confirm(r),
                        #[cfg(target_os = "macos")]
                        Ok(path) if automatic => match update::prepare_mac(&r, &path) {
                            Ok(plan) => State::Prepared(Box::new(plan)),
                            Err(_) => State::Failed(xfm_core::tr(
                                "无法自动安装, 请手动更新并检查应用位置和写入权限",
                            )),
                        },
                        #[cfg(target_os = "macos")]
                        Ok(path) => {
                            if platform.open(&path).is_ok() {
                                State::Opened
                            } else {
                                State::Failed(xfm_core::tr("无法打开安装包"))
                            }
                        }
                    }
                }
                #[cfg(windows)]
                State::Confirm(r) => {
                    if root().is_some_and(|dir| update::schedule(&r, &dir).is_ok()) {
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
                        if this.desktop.view.check_updates && this.desktop.view.auto_install =>
                    {
                        cx.set_global(Pending(Some(plan)));
                        gpui::App::on_app_quit(cx, |cx| {
                            if let Some(plan) = cx.global_mut::<Pending>().0.take() {
                                match plan.install() {
                                    Ok(path) => eprintln!("XFM backup: {}", path.display()),
                                    Err(err) => eprintln!("XFM update: {err}"),
                                }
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
                    this.update = result;
                    #[cfg(windows)]
                    let advance = matches!(this.update, State::Available(_) | State::Confirm(_));
                    #[cfg(target_os = "macos")]
                    let advance = matches!(this.update, State::Available(_));
                    if automatic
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
struct Pending(Option<Box<update::MacInstall>>);
#[cfg(target_os = "macos")]
impl gpui::Global for Pending {}
#[cfg(target_os = "macos")]
pub(super) fn cancel_mac(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    if cx.has_global::<Pending>()
        && let Some(plan) = cx.global_mut::<Pending>().0.take()
    {
        cx.background_spawn(async move { drop(plan) }).detach();
        workspace.update = State::Ready;
    }
}
