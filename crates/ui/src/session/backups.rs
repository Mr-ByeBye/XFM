use super::*;
use chrono::Local;
use gpui::AppContext;

use std::time::Instant;

#[derive(Default)]
pub(crate) struct BackupState {
    timer: Option<gpui::Task<()>>,
    retry: Option<Instant>,
    pub busy: bool,
    pub error: Option<String>,
    pub filename: Option<String>,
}

impl Workspace {
    pub(crate) fn schedule_backups(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.backup.timer = None;
        self.backup.retry = None;
        self.backup.error = None;
        self.backup.filename = None;
        let plan = &self.desktop.backup;
        if self.session_writer.is_none() || !plan.enabled {
            return;
        }
        if !plan.valid_target()
            || (plan.daily && plan.minute_of_day >= 1440)
            || (!plan.daily && !(1..=10080).contains(&plan.interval_minutes))
        {
            self.backup.error = Some(xfm_core::tr("自动备份计划无效, 请检查目录和时间").into());
            return;
        }
        self.backup.timer = Some(cx.spawn_in(w, async move |weak, cx| {
            loop {
                let now = Local::now();
                let Ok(delay) = weak.update_in(cx, |this, w, cx| {
                    if this
                        .session_writer
                        .as_ref()
                        .is_some_and(|writer| writer.restoring())
                    {
                        return 60;
                    }
                    if !this.privacy.active()
                        && !this.privacy.starting()
                        && this.desktop.backup.due(now)
                        && this
                            .backup
                            .retry
                            .is_none_or(|retry| Instant::now() >= retry)
                    {
                        this.run_backup(true, w, cx);
                    }
                    // 定时检查当地时钟, 休眠唤醒或系统时间改变后重新判断
                    let plan = &this.desktop.backup;
                    let base = plan
                        .scheduled_from
                        .max(plan.last_success.unwrap_or_default());
                    let target = if plan.daily {
                        (now.timestamp().div_euclid(60) + 1) * 60
                    } else {
                        base.saturating_add(i64::from(plan.interval_minutes) * 60)
                    };
                    if this.backup.busy || this.backup.retry.is_some() || this.privacy.active() {
                        30
                    } else {
                        target.saturating_sub(now.timestamp()).clamp(1, 60) as u64
                    }
                }) else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
            }
        }));
    }

    pub(crate) fn backup_now(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.run_backup(false, w, cx);
    }
    fn run_backup(&mut self, auto: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .session_writer
            .as_ref()
            .is_none_or(|writer| writer.restoring())
            || self.privacy.active()
            || self.privacy.starting()
            || self.backup.busy
            || !self.desktop.backup.valid_target()
        {
            return;
        }
        let Some(exporting) = self
            .session_writer
            .as_ref()
            .and_then(SessionWriter::track_export)
        else {
            return;
        };
        self.backup.busy = true;
        self.backup.error = None;
        cx.notify();
        if self.desktop.backup.series.is_empty() {
            self.desktop.backup.series = xfm_filesystem::snapshots::series();
        }
        let snapshot = self.session_snapshot(w);
        let plan = snapshot.desktop.backup.clone();
        let job = cx.background_spawn(async move {
            let _exporting = exporting;
            use xfm_filesystem::snapshots::{Kind, export_report};
            let dir = snapshot
                .desktop
                .backup
                .directory
                .as_deref()
                .ok_or(std::io::ErrorKind::InvalidInput)?;
            export_report(&snapshot, dir, if auto { Kind::Auto } else { Kind::Manual })
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.backup.busy = false;
                cx.notify();
                let same = this.desktop.backup == plan;
                if !same && result.as_ref().is_ok_and(|r| !r.cleanup_failed) {
                    return;
                }
                match result {
                    Ok(report) => {
                        let path = report.path;
                        if report.cleanup_failed {
                            this.backup.error =
                                Some(xfm_core::tr("备份成功, 部分旧备份未能清理").into());
                        }
                        if !same {
                            return;
                        }
                        this.desktop.backup.last_success = Some(Local::now().timestamp());
                        this.backup.filename =
                            path.file_name().map(|v| v.to_string_lossy().into_owned());
                        this.backup.retry = None;
                        this.remember(w);
                    }
                    Err(e) => {
                        if this.backup.retry.is_none() && !this.privacy.active() {
                            this.backup.filename = None;
                        }
                        this.backup.error =
                            Some(xfm_core::i18n::render("备份失败, {e}", &[format!("{}", e)]));
                        if same {
                            this.backup.retry = Some(Instant::now() + Duration::from_secs(300));
                        }
                    }
                }
            });
        })
        .detach();
    }
}
