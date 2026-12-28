use super::*;
use std::{path::PathBuf, sync::Arc};
use xfm_filesystem::git_status;
use xfm_platform::Platform;

pub(super) struct Setup {
    pub(super) enabled: bool,
    pub(super) original: Option<PathBuf>,
    pub(super) path: Option<PathBuf>,
    detected: Option<PathBuf>,
    invalid: bool,
    busy: bool,
    generation: Arc<()>,
}

impl Setup {
    pub(super) fn new(
        path: Option<PathBuf>,
        enabled: bool,
        api: Arc<dyn Platform>,
        cx: &mut Context<Form>,
    ) -> Self {
        let setup = Self {
            enabled,
            original: path.clone(),
            path,
            detected: None,
            invalid: false,
            busy: enabled,
            generation: Arc::new(()),
        };
        if !enabled {
            return setup;
        }
        let check = Arc::downgrade(&setup.generation);
        let custom = setup.path.clone();
        cx.spawn(async move |weak, cx| {
            let token = check.clone();
            let probe = cx.background_spawn(async move {
                if token.strong_count() == 0 {
                    return None;
                }
                let invalid = custom.is_some_and(|p| !git_status::local_git(api.as_ref(), &p));
                Some((git_status::executable(api.as_ref()), invalid))
            });
            let Some((detected, invalid)) = probe.await else {
                return;
            };
            let _ = weak.update(cx, |f, cx| {
                if check.ptr_eq(&Arc::downgrade(&f.git.generation)) {
                    f.git.detected = detected;
                    f.git.invalid = invalid;
                    f.git.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
        setup
    }
}

impl Form {
    fn set_git_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.git.enabled == enabled {
            return;
        }
        // 开关属于本机设置, 不提交当前文件夹尚未应用的列方案
        let result = self.owner_window.update(cx, |_, w, cx| {
            self.owner.update(cx, |ws, cx| {
                ws.desktop.git_enabled = enabled;
                if !enabled {
                    ws.metadata.stop_git();
                }
                ws.remember(w);
                cx.notify();
                ws.browser.platform.clone()
            })
        });
        if let Ok(Ok(api)) = result {
            let mut next = Setup::new(self.git.path.clone(), enabled, api, cx);
            next.original = self.git.original.take();
            self.git = next;
        } else {
            self.error = Some(tr("设置已改变, 请重新加载"));
        }
        cx.notify();
    }

    fn choose_git(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.git.enabled {
            return;
        }
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let api = main.read(cx).browser.platform.clone();
        self.git.busy = true;
        self.error = None;
        let generation = Arc::downgrade(&self.git.generation);
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                tr(if cfg!(windows) {
                    "选择可信的 git.exe"
                } else {
                    "选择可信的 Git 程序"
                })
                .into(),
            ),
        });
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let path = match picker.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                Ok(Ok(None)) => None,
                _ => Some(PathBuf::new()),
            };
            if generation.strong_count() == 0 {
                return;
            }
            let result = if let Some(path) = path {
                Some(
                    cx.background_spawn(async move {
                        git_status::validate_executable(api.as_ref(), &path).map(|()| path)
                    })
                    .await,
                )
            } else {
                None
            };
            let _ = weak.update(cx, |f, cx| {
                if !generation.ptr_eq(&Arc::downgrade(&f.git.generation)) {
                    return;
                }
                f.git.busy = false;
                match result {
                    Some(Ok(path)) => {
                        f.git.path = Some(path);
                        f.git.invalid = false;
                    }
                    Some(Err(_)) => {
                        f.error = Some(tr(if cfg!(windows) {
                            "无法验证 Git, 请选择本机的 git.exe"
                        } else {
                            "无法验证 Git, 请选择本机的 Git 程序"
                        }))
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn git_row(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let setup = &self.git;
        let row = row()
            .h(px(32.))
            .px_2()
            .rounded(theme::RADIUS)
            .bg(p.header)
            .child(icon("git-branch").size(px(15.)))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tr("启用 Git")),
            )
            .child(
                Switch::new("git-enabled")
                    .small()
                    .checked(setup.enabled)
                    .on_click(cx.listener(|f, on: &bool, _, cx| f.set_git_enabled(*on, cx))),
            );
        if !setup.enabled || self.rule.view.path.as_os_str().is_empty() {
            return row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.muted)
                    .child(tr(if setup.enabled {
                        "所有文件夹共用, 立即生效"
                    } else {
                        "所有文件夹共用, 关闭后不检测仓库或运行 Git"
                    })),
            );
        }
        let path = setup.path.as_ref().or(setup.detected.as_ref());
        let missing = setup.invalid || path.is_none();
        let label = if setup.busy {
            tr("正在检测").to_owned()
        } else if missing {
            tr(if cfg!(windows) {
                "未检测到 Git, 请选择本机的 git.exe"
            } else {
                "未检测到 Git, 请选择本机的 Git 程序"
            })
            .to_owned()
        } else {
            path.map(|p| p.display().to_string()).unwrap_or_default()
        };
        row.child(
            div()
                .id("git-exe")
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(if missing && !setup.busy {
                    p.error
                } else {
                    p.muted
                })
                .child(label.clone())
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                }),
        )
        .when(setup.path.is_some(), |d| {
            d.child(
                btn("git-auto", tr("恢复自动检测"))
                    .ghost()
                    .disabled(setup.busy)
                    .on_click(cx.listener(|f, _, _, cx| {
                        f.git.path = None;
                        f.git.invalid = false;
                        f.error = None;
                        cx.notify();
                    })),
            )
        })
        .child(
            btn(
                "git-executable",
                tr(if cfg!(windows) {
                    "选择 git.exe"
                } else {
                    "选择 Git 程序"
                }),
            )
            .outline()
            .disabled(setup.busy)
            .on_click(cx.listener(|f, _, w, cx| f.choose_git(w, cx))),
        )
    }
}
