use super::*;
use chrono::Local;
use gpui::AppContext;
use gpui_component::WindowExt;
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
                    if !this.privacy.active()
                        && !this.privacy.starting()
                        && this.desktop.backup.due(now)
                        && this
                            .backup
                            .retry
                            .is_none_or(|retry| Instant::now() >= retry)
                    {
                        this.backup_now(w, cx);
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
        if self.session_writer.is_none()
            || self.privacy.active()
            || self.privacy.starting()
            || self.backup.busy
            || !self.desktop.backup.valid_target()
        {
            return;
        }
        self.backup.busy = true;
        self.backup.error = None;
        cx.notify();
        let snapshot = self.session_snapshot(w);
        let plan = snapshot.desktop.backup.clone();
        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        // 外部目录可能离线, 不占用本地会话保存队列, 也不在退出时阻塞主配置落盘
        let job =
            cx.background_spawn(async move { SessionStore::export_snapshot(&snapshot, &stamp) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.backup.busy = false;
                cx.notify();
                if this.desktop.backup != plan {
                    return;
                }
                match result {
                    Ok(path) => {
                        this.desktop.backup.last_success = Some(Local::now().timestamp());
                        this.backup.filename =
                            path.file_name().map(|v| v.to_string_lossy().into_owned());
                        this.backup.retry = None;
                        this.remember(w);
                    }
                    Err(e) => {
                        if this.backup.retry.is_none() && !this.privacy.active() {
                            w.push_notification(
                                xfm_core::tr("配置备份失败, 请在设置中检查备份目录"),
                                cx,
                            );
                        }
                        this.backup.error =
                            Some(xfm_core::i18n::render("备份失败, {e}", &[format!("{}", e)]));
                        this.backup.retry = Some(Instant::now() + Duration::from_secs(300));
                    }
                }
            });
        })
        .detach();
    }
}
