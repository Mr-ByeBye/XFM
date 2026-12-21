use super::*;
use xfm_filesystem::update::{self, Release};

#[derive(Default, Clone)]
pub(super) enum State {
    #[default]
    Ready,
    Checking,
    Current,
    Available(Release),
    Downloading,
    #[cfg(windows)]
    Confirm(Release),
    #[cfg(windows)]
    Scheduled,
    #[cfg(target_os = "macos")]
    Opened,
    Failed(&'static str),
}
impl Settings {
    pub(super) fn update_row(&self, p: Palette, cx: &Context<Self>) -> Div {
        let (hint, label) = match &self.update {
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
            #[cfg(windows)]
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
        let busy = matches!(self.update, State::Checking | State::Downloading);
        #[cfg(windows)]
        let busy = busy || matches!(self.update, State::Scheduled);
        setting_row(
            xfm_core::tr("在线更新"),
            hint,
            p,
            Button::new("check-update")
                .small()
                .label(label)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| this.check_update(cx))),
        )
    }
    fn check_update(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        #[cfg(target_os = "macos")]
        let platform = owner.read(cx).browser.platform.clone();
        #[cfg(windows)]
        let active_root = owner.read(cx).profile.root.clone();
        let writable = owner.read(cx).session_writer.is_some();
        let state = self.update.clone();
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
                this.update = result;
                cx.notify()
            });
        })
        .detach();
    }
}
