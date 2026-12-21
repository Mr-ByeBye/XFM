use super::*;
#[cfg(windows)]
use xfm_core::tr;
#[cfg(windows)]
use xfm_filesystem::{DeviceAction, PortableCopy};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Complete,
    Review,
    Failed,
}

#[derive(Default)]
pub(super) struct Batch(Option<Outcome>);

impl Batch {
    // 连续任务合并通知. 失败会暂停队列, 此时立即提醒, 不等待余下任务
    fn finish(
        &mut self,
        result: Option<Outcome>,
        waiting: bool,
        background: bool,
    ) -> Option<Outcome> {
        if !background || result.is_none() {
            self.0 = None;
            return None;
        }
        if self.0.is_none() || result != Some(Outcome::Complete) {
            self.0 = result;
        }
        if waiting && result != Some(Outcome::Failed) {
            return None;
        }
        self.0.take()
    }
}

impl Workspace {
    pub(super) fn notify_background_transfer(
        &mut self,
        job: &Transfer,
        running: &Running,
        result: &Result<Report, OperationError>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        let transfer = matches!(&job.operation, Operation::Copy { .. } | Operation::Move(_));
        #[cfg(windows)]
        let transfer = matches!(
            &job.operation,
            Operation::Copy { .. }
                | Operation::Move(_)
                | Operation::Portable(
                    PortableCopy::Download { .. }
                        | PortableCopy::Upload { .. }
                        | PortableCopy::Virtual { .. }
                        | PortableCopy::Manage {
                            action: DeviceAction::Pull { .. }
                                | DeviceAction::Push { .. }
                                | DeviceAction::Between { .. },
                            ..
                        }
                )
        );
        let background = self.desktop.transfer_notifications
            && !self.privacy.active()
            && !w.is_window_active()
            && !running.progress_window.is_some_and(|h| {
                h.update(cx, |_, window, _| window.is_window_active())
                    .unwrap_or(false)
            });
        let outcome = match result {
            _ if !transfer => None,
            Err(e) if cancelled_cleanly(e) => None,
            Err(_) => Some(Outcome::Failed),
            Ok(r) if r.skipped > 0 || job.excluded > 0 || !r.retained_backups.is_empty() => {
                Some(Outcome::Review)
            }
            Ok(_) => Some(Outcome::Complete),
        };
        let queue = &mut self.operations.queue;
        let Some(summary) = queue
            .notice
            .finish(outcome, !queue.waiting.is_empty(), background)
        else {
            return;
        };
        #[cfg(target_os = "macos")]
        self.browser
            .platform
            .mac_transfer_notice(summary != Outcome::Complete);
        #[cfg(windows)]
        {
            let Some(hwnd) = crate::title_bar::native_handle(w) else {
                return;
            };
            // 通知中心可在锁屏上显示, 不发送路径,文件名或系统错误原文
            let text = match summary {
                Outcome::Complete => tr("后台传输已完成"),
                Outcome::Review => tr("后台传输结束, 部分项目需要检查"),
                Outcome::Failed => tr("后台传输失败, 请在 XFM 中查看详情"),
            };
            let platform = self.browser.platform.clone();
            cx.background_spawn(async move {
                platform.notify_transfer(hwnd, text, summary != Outcome::Complete)
            })
            .detach();
        }
    }
}

#[test]
fn only_notify_background_batches_and_immediate_failures() {
    use Outcome::*;
    let mut b = Batch::default();
    assert_eq!(b.finish(Some(Complete), false, false), None);
    assert_eq!(b.finish(None, false, true), None);
    assert_eq!(b.finish(Some(Review), true, true), None);
    assert_eq!(b.finish(Some(Complete), false, true), Some(Review));
    assert_eq!(b.finish(Some(Failed), true, true), Some(Failed));
    assert_eq!(b.finish(Some(Complete), false, true), Some(Complete));
    assert_eq!(b.finish(Some(Complete), true, true), None);
    assert_eq!(b.finish(None, false, true), None);
    assert_eq!(b.finish(Some(Complete), true, true), None);
    assert_eq!(b.finish(Some(Failed), false, false), None);
    assert_eq!(b.finish(None, false, true), None);
}
