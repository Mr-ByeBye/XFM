use super::*;
use gpui_component::WindowExt;
use xfm_core::tr;

#[derive(Default)]
pub(crate) struct Updater {
    pub percent: u8,
    pub error: Option<&'static str>,
    pub restarting: bool,
    #[cfg(windows)]
    pub restart_after_schedule: bool,
}

fn visible(state: &State, enabled: bool, dismissed: bool, private: bool) -> bool {
    #[cfg(windows)]
    let ready = matches!(
        state,
        State::Available(_) | State::Scheduled | State::Confirm(_)
    );
    #[cfg(target_os = "macos")]
    let ready = matches!(state, State::Available(_) | State::Scheduled);
    enabled && !dismissed && !private && ready
}

impl Workspace {
    pub(crate) fn update_notice(&self, compact: bool, cx: &Context<Self>) -> Option<Div> {
        if !visible(
            &self.update,
            self.desktop.view.check_updates,
            self.update_dismissed,
            self.privacy.active(),
        ) {
            return None;
        }
        let blue = self.palette.accent;
        let alert = icon("update-alert").size(px(16.)).text_color(blue);
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_1()
            .text_color(blue);
        if let State::Available(release) = &self.update {
            let label = if compact {
                tr("有新版本").to_owned()
            } else {
                format!("{} {}", tr("有新版本"), release.version())
            };
            return Some(
                row.child(
                    div()
                        .id("update-notice")
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .hover(|d| d.underline())
                        .child(alert)
                        .child(label)
                        .on_click(cx.listener(|s, _, w, cx| s.open_about(w, cx))),
                ),
            );
        }
        let row = row.child(alert);
        {
            if self.updater.restarting {
                return Some(row.child(tr("正在重启...")));
            }
            let label = if self.updater.error.is_some() {
                tr("暂时无法重启")
            } else {
                tr("更新已就绪")
            };
            Some(
                row.when(!compact || self.updater.error.is_some(), |d| d.child(label))
                    .child(
                        div()
                            .id("update-now")
                            .px_1()
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .child(tr("立即重启"))
                            .on_click(cx.listener(|s, _, w, cx| {
                                if matches!(s.update, State::Scheduled) {
                                    s.begin_restart(w, cx);
                                }
                                #[cfg(windows)]
                                if matches!(s.update, State::Confirm(_)) {
                                    if s.restart_allowed(w, cx) {
                                        s.updater.restart_after_schedule = true;
                                        s.check_update(false, cx);
                                    } else {
                                        s.updater.error = Some(tr(
                                            "请先完成任务并关闭其他窗口, 保存未完成的编辑",
                                        ));
                                        cx.notify()
                                    }
                                }
                            })),
                    )
                    .child(div().w(px(1.)).h(px(12.)).bg(self.palette.border))
                    .child(
                        div()
                            .id("update-later")
                            .px_1()
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .child(tr("下次启动更新"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                // 自动更新在展示选项前已安排, 选择下次启动只需收起提示
                                #[cfg(windows)]
                                if matches!(s.update, State::Confirm(_)) {
                                    s.check_update(false, cx);
                                }
                                s.update_dismissed = true;
                                cx.notify();
                            })),
                    ),
            )
        }
    }
    pub(crate) fn defer_restart(&self, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        #[cfg(target_os = "macos")]
        let installing = matches!(self.update, State::Scheduled);
        cx.defer(move |app| {
            if let Some(h) = crate::window::main_window(app) {
                // 只借用窗口, 对话框检查会读取 Root, 不能在此独占根视图
                let _ = gpui::AnyWindowHandle::from(h).update(app, |_, w, app| {
                    weak.update(app, |s, cx| {
                        #[cfg(target_os = "macos")]
                        if installing
                            && (!matches!(s.update, State::Scheduled) || s.update_dismissed)
                        {
                            return;
                        }
                        s.begin_restart(w, cx)
                    })
                });
            }
        });
    }
    pub(crate) fn can_leave_workspace(&self, cx: &gpui::App) -> bool {
        self.session_writer
            .as_ref()
            .is_some_and(|writer| !writer.restore_writing())
            && !self.privacy.active()
            && !self.privacy.starting()
            && !self.backup.busy
            && !self.has_active_console()
            && !self.collection_busy()
            && !self.operations.saving_files()
            && self.operations.can_switch_workspace(cx)
            && !self.network_busy_for_restart()
            && !self.zip_pane_pending(cx)
            && cx.windows().len() <= 1 + usize::from(self.settings.is_some())
    }
    fn restart_allowed(&self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        !w.has_active_dialog(cx)
            && self.can_leave_workspace(cx)
            && !matches!(self.update, State::Checking | State::Downloading)
            && self.settings.is_none_or(|h| {
                h.read(cx).is_ok_and(|r| {
                    r.view().clone().downcast::<Settings>().is_ok_and(|v| {
                        let s = v.read(cx);
                        !s.pending_drafts()
                            && !s.backup.choosing
                            && !s.integration.busy
                            && !s.choosing_home
                    })
                })
            })
    }
    fn begin_restart(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.updater.restarting {
            return;
        }
        cx.notify();
        if !self.restart_allowed(w, cx) {
            self.updater.error = Some(tr("请先完成任务并关闭其他窗口, 保存未完成的编辑"));
            return;
        }
        let snapshot = self.session_snapshot(w);
        let Some(rx) = self
            .session_writer
            .as_ref()
            .and_then(|s| s.checkpoint(snapshot.clone()))
        else {
            self.updater.error = Some(tr("无法保存会话配置"));
            return;
        };
        self.updater.error = None;
        self.updater.restarting = true;
        let Some(root) = self.zip_profile.clone() else {
            self.updater.restarting = false;
            self.updater.error = Some(tr("无法保存会话配置"));
            return;
        };
        #[cfg(target_os = "macos")]
        let updating = matches!(self.update, State::Scheduled);
        let task =
            cx.background_spawn(
                async move { xfm_filesystem::WindowSlot::reserve_for_restart(&root) },
            );
        cx.spawn_in(w, async move |weak, cx| {
            let saved = rx.recv().await == Ok(true);
            let slots = task.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.updater.restarting = false;
                cx.notify();
                // 在保存会话期间取消了自动更新或选择了稍后安装, 不再尝试启动新进程
                #[cfg(target_os = "macos")]
                if updating && (!matches!(this.update, State::Scheduled) || this.update_dismissed) {
                    return;
                }
                if !saved {
                    this.updater.error = Some(tr("无法保存会话配置"));
                    return;
                }
                if slots.is_err()
                    || !this.restart_allowed(w, cx)
                    || this.session_snapshot(w) != snapshot
                {
                    this.updater.error = Some(tr("请先完成任务并关闭其他窗口, 保存未完成的编辑"));
                    return;
                }
                let launch = |exe: &std::path::Path| {
                    std::process::Command::new(exe)
                        .arg("--xfm-restart-wait")
                        .stdin(std::process::Stdio::piped())
                        .spawn()
                };
                let restart = || std::env::current_exe().and_then(|exe| launch(&exe));
                #[cfg(windows)]
                let child = restart();
                #[cfg(target_os = "macos")]
                let child = if updating {
                    let Some(plan) = cx.global_mut::<Pending>().0.take() else {
                        this.updater.error = Some(tr("无法重新启动 XFM"));
                        return;
                    };
                    match plan.install_and_launch(launch) {
                        Ok(child) => Ok(child),
                        Err(_) => {
                            this.update = State::Failed(tr("更新失败"));
                            this.updater.error = Some(tr("无法重新启动 XFM"));
                            return;
                        }
                    }
                } else {
                    restart()
                };
                match child {
                    Ok(child) => {
                        // 仅在正常退出已确定时保留写端, 系统关闭进程句柄时子进程才开始读取配置
                        std::mem::forget(child);
                        cx.quit();
                    }
                    Err(_) => this.updater.error = Some(tr("无法重新启动 XFM")),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_only_shows_actionable_updates_when_enabled() {
        assert!(visible(&State::Scheduled, true, false, false));
        assert!(!visible(&State::Scheduled, false, false, false));
        assert!(!visible(&State::Scheduled, true, true, false));
        assert!(!visible(&State::Scheduled, true, false, true));
        for state in [
            State::Ready,
            State::Current,
            State::Checking,
            State::Downloading,
            State::Failed("test"),
        ] {
            assert!(!visible(&state, true, false, false));
        }
    }
}
