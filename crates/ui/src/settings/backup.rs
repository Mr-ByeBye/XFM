use super::*;
use std::sync::Arc;
use xfm_core::tr;
use xfm_filesystem::snapshots::{self, ALL, Import, LABELS, SHARE};
mod library;
use chrono::{DateTime, Duration, Local, TimeZone};
use gpui_component::input::{Input, InputEvent};
use xfm_core::BackupSettings;

pub(super) struct Editor {
    pub(super) import: Option<Arc<Import>>,
    pub(super) mask: u16,
    history: Vec<PathBuf>,
    limit: usize,
    notice: Option<String>,
    input: Entity<InputState>,
    keep: Entity<InputState>,
    timer: Option<gpui::Task<()>>,
    pub(super) choosing: bool,
    _changes: [Subscription; 2],
    pub(super) error: Option<&'static str>,
}

fn time_text(plan: &BackupSettings, daily: bool) -> String {
    if daily {
        format!(
            "{:02}:{:02}",
            plan.minute_of_day / 60,
            plan.minute_of_day % 60
        )
    } else {
        plan.interval_minutes.to_string()
    }
}

pub(super) fn parse_time(text: &str, daily: bool) -> Option<u16> {
    let text = text.trim();
    if daily {
        let (h, m) = text.split_once(':')?;
        if !(1..=2).contains(&h.len())
            || m.len() != 2
            || !h.bytes().chain(m.bytes()).all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
        return (h < 24 && m < 60).then_some(h * 60 + m);
    }
    positive_number(text, 10080)
}

fn positive_number(text: &str, max: u16) -> Option<u16> {
    let text = text.trim();
    if !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|v| (1..=max).contains(v))
}

// 只替换校验通过的字段. 修改保留份数或重复输入同一时间不推迟计划
fn edited_plan(
    current: &BackupSettings,
    time: Option<&str>,
    keep: Option<&str>,
    now: i64,
) -> BackupSettings {
    let mut plan = current.clone();
    if let Some(value) = time.and_then(|v| parse_time(v, plan.daily)) {
        if plan.daily {
            plan.minute_of_day = value;
        } else {
            plan.interval_minutes = value.into();
        }
        if plan.minute_of_day != current.minute_of_day
            || plan.interval_minutes != current.interval_minutes
        {
            plan.scheduled_from = now;
        }
    }
    if let Some(n) = keep.and_then(|v| positive_number(v, 500)) {
        plan.keep = n;
    }
    plan
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Time,
    Keep,
    Both,
}

// 与 BackupSettings::due 使用同一时间基准.先识别已到期的计划,避免把补做显示成下一天.
fn next_backup(plan: &BackupSettings, now: DateTime<Local>) -> Option<String> {
    if !plan.enabled || !plan.valid_target() {
        return None;
    }
    if plan.due(now) {
        return Some(xfm_core::tr("已到计划时间").to_owned());
    }
    let base = plan
        .scheduled_from
        .max(plan.last_success.unwrap_or_default());
    let next = if plan.daily {
        if plan.minute_of_day >= 1440 {
            return None;
        }
        let date = now.date_naive();
        let hour = u32::from(plan.minute_of_day / 60);
        let minute = u32::from(plan.minute_of_day % 60);
        let today = Local
            .from_local_datetime(&date.and_hms_opt(hour, minute, 0)?)
            .earliest()?;
        if today.timestamp() > base && today > now {
            today
        } else {
            Local
                .from_local_datetime(&date.succ_opt()?.and_hms_opt(hour, minute, 0)?)
                .earliest()?
        }
    } else {
        if !(1..=10080).contains(&plan.interval_minutes) {
            return None;
        }
        Local
            .timestamp_opt(base, 0)
            .single()?
            .checked_add_signed(Duration::minutes(i64::from(plan.interval_minutes)))?
    };
    Some(next.format("%Y-%m-%d %H:%M").to_string())
}

impl Editor {
    fn draft(&self, plan: &BackupSettings, field: Field, cx: &gpui::App) -> BackupSettings {
        let time = self.input.read(cx).value();
        let keep = self.keep.read(cx).value();
        edited_plan(
            plan,
            (field != Field::Keep).then_some(time.as_ref()),
            (field != Field::Time).then_some(keep.as_ref()),
            Local::now().timestamp(),
        )
    }
    // 主窗口退出时 Workspace 已被借用, 从设置窗直接取值, 不反向读取主窗口
    pub(super) fn closing_plan(&self, plan: &BackupSettings, cx: &gpui::App) -> BackupSettings {
        self.draft(plan, Field::Both, cx)
    }

    pub(super) fn new(plan: BackupSettings, w: &mut Window, cx: &mut Context<Settings>) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).default_value(time_text(&plan, plan.daily)));
        let keep = cx.new(|cx| InputState::new(w, cx).default_value(plan.keep.to_string()));
        let changes = [(&input, Field::Time), (&keep, Field::Keep)].map(|(input, field)| {
            cx.subscribe_in(input, w, move |this, _, event, w, cx| {
                match event {
                    InputEvent::Change => {
                        // 份数会影响旧备份清理. 输入 100 时不能因中途停顿就按 1 份处理
                        if field == Field::Time {
                            this.backup.timer = Some(cx.spawn_in(w, async move |weak, cx| {
                                gpui::Timer::after(std::time::Duration::from_millis(550)).await;
                                let _ = weak.update_in(cx, |s, w, cx| {
                                    s.save_backup_fields(Field::Time, false, w, cx);
                                });
                            }));
                        }
                        cx.notify();
                    }
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        this.save_backup_fields(field, true, w, cx);
                    }
                    _ => {}
                }
            })
        });
        Self {
            import: None,
            mask: 0,
            history: Vec::new(),
            limit: 5,
            notice: None,
            input,
            keep,
            timer: None,
            _changes: changes,
            choosing: false,
            error: None,
        }
    }
}

impl Settings {
    fn save_backup_fields(
        &mut self,
        field: Field,
        finish: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if finish && field != Field::Keep {
            self.backup.timer = None;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let main = owner.read(cx);
        if main
            .session_writer
            .as_ref()
            .is_none_or(|writer| writer.restoring())
        {
            return;
        }
        let current = &main.desktop.backup;
        let plan = self.backup.draft(current, field, cx);
        let changed = plan != *current;
        if finish {
            for (kind, input, text) in [
                (
                    Field::Time,
                    &self.backup.input,
                    time_text(&plan, plan.daily),
                ),
                (Field::Keep, &self.backup.keep, plan.keep.to_string()),
            ] {
                if (field == Field::Both || field == kind)
                    && input.read(cx).value().as_ref() != text
                {
                    input.update(cx, |i, cx| i.set_value(text, w, cx));
                }
            }
        }
        if changed {
            self.apply(Change::Backup(plan), w, cx);
        }
    }

    pub(super) fn finish_backup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.save_backup_fields(Field::Both, true, w, cx);
    }

    fn backup_mode(&mut self, daily: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.backup.timer = None;
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut plan = self
            .backup
            .draft(&owner.read(cx).desktop.backup, Field::Time, cx);
        if plan.daily == daily {
            return;
        }
        plan.daily = daily;
        plan.scheduled_from = Local::now().timestamp();
        let text = time_text(&plan, daily);
        self.backup
            .input
            .update(cx, |field, cx| field.set_value(text, w, cx));
        self.apply(Change::Backup(plan), w, cx);
    }

    fn choose_backup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.backup.choosing = true;
        self.backup.error = None;
        cx.notify();
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(xfm_core::tr("选择备份目录").into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = dialog.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.backup.choosing = false;
                cx.notify();
                let Some(owner) = this.owner.upgrade() else {
                    return;
                };
                let mut plan = owner.read(cx).desktop.backup.clone();
                match result {
                    Ok(Ok(Some(paths))) if paths.first().is_some_and(|p| p.is_absolute()) => {
                        if plan.directory.as_ref() != paths.first() {
                            this.backup.history.clear();
                            plan.directory = paths.into_iter().next();
                            plan.last_success = None;
                            plan.scheduled_from = Local::now().timestamp();
                            this.apply(Change::Backup(plan), w, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.backup.error = Some(xfm_core::tr("无法选择目录, 请重试")),
                }
            });
        })
        .detach();
    }

    pub(super) fn backup_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        if main.session_writer.is_none() {
            return div()
                .p(theme::INSET)
                .child(xfm_core::tr("当前配置只读, 请在主窗口设置备份"));
        }
        if main
            .session_writer
            .as_ref()
            .is_some_and(|writer| writer.restoring())
        {
            if !self.backup.choosing {
                return self.library(main, p, cx);
            }
            return div().p(theme::INSET).whitespace_normal().child(
                self.backup
                    .notice
                    .clone()
                    .unwrap_or_else(|| tr("正在还原, 完成后请重启 XFM").into()),
            );
        }
        let plan = &main.desktop.backup;
        let busy = main.backup.busy || self.backup.choosing;
        let directory = plan
            .directory
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| xfm_core::tr("请先选择一个可信的目录").into());
        let last = plan
            .last_success
            .and_then(|v| Local.timestamp_opt(v, 0).single())
            .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| xfm_core::tr("尚未备份").into());
        let time = if plan.daily {
            xfm_core::i18n::render("每天 {}", &[time_text(plan, true).to_string()])
        } else {
            xfm_core::i18n::render("每 {} 分钟", &[format!("{}", plan.interval_minutes)])
        };
        let daily = plan.daily;
        let invalid_time = parse_time(&self.backup.input.read(cx).value(), daily).is_none();
        let content = div()
            .child(setting_row(
                xfm_core::tr("备份目录"),
                directory,
                p,
                Button::new("backup-folder")
                    .outline()
                    .small()
                    .label(xfm_core::tr("选择目录..."))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, w, cx| this.choose_backup(w, cx))),
            ))
            .child(divider(p))
            .child(self.scope_controls(plan, busy, p, cx));
        let schedule =
            div()
                .child(setting_row(
                    xfm_core::tr("自动备份"),
                    xfm_core::i18n::render(
                        "已保存计划: {time}, 仅在 XFM 运行时执行, 错过后补一次",
                        std::slice::from_ref(&time),
                    ),
                    p,
                    Switch::new("backup-enabled")
                        .small()
                        .checked(plan.enabled)
                        .disabled(busy || (!plan.enabled && !plan.valid_target()))
                        .on_click(cx.listener(|this, v, w, cx| {
                            this.finish_backup(w, cx);
                            this.adjust(w, cx, |plan| {
                                plan.enabled = *v;
                                plan.scheduled_from = Local::now().timestamp();
                            });
                        })),
                ))
                .child(divider(p))
                .when_some(next_backup(plan, Local::now()), |d, next| {
                    d.child(
                        div()
                            .px(theme::INSET)
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(format!("{} · {next}", xfm_core::tr("下次计划"))),
                    )
                })
                .when(
                    plan.enabled || self.nav.only == Some(Group::Schedule),
                    |d| {
                        d.child(child_setting(
                            xfm_core::tr("备份时间"),
                            tr("修改后自动保存"),
                            p,
                            RadioGroup::horizontal("backup-mode")
                                .disabled(busy)
                                .children(
                                    [xfm_core::tr("按间隔"), xfm_core::tr("每天定时")]
                                        .map(|name| Radio::new(name).label(name).small()),
                                )
                                .selected_index(Some(usize::from(daily)))
                                .on_click(
                                    cx.listener(|this, i, w, cx| this.backup_mode(*i == 1, w, cx)),
                                ),
                        ))
                        .child(child_setting(
                            if daily {
                                xfm_core::tr("本地时间")
                            } else {
                                xfm_core::tr("间隔分钟数")
                            },
                            if daily {
                                xfm_core::tr("24 小时制, 例如 18:30")
                            } else {
                                xfm_core::tr("1 到 10080 分钟, 60 分钟为 1 小时")
                            },
                            p,
                            div()
                                .w(px(100.))
                                .child(Input::new(&self.backup.input).small().disabled(busy)),
                        ))
                        .when(invalid_time, |d| {
                            d.child(div().px(theme::INSET).text_color(p.error).child(tr(
                                if daily {
                                    "时间格式为 HH:MM, 例如 18:30"
                                } else {
                                    "请输入 1 到 10080 之间的整数分钟"
                                },
                            )))
                        })
                    },
                )
                .when_some(self.backup.error, |d, e| {
                    d.child(div().px(theme::INSET).text_color(p.error).child(e))
                })
                .child(self.retention(plan, busy, p, cx));
        let content = content
            .child(divider(p))
            .child(setting_row(
                xfm_core::tr("上次成功备份"),
                last,
                p,
                Button::new("backup-now")
                    .small()
                    .primary()
                    .disabled(busy || !plan.valid_target() || plan.scope == 0)
                    .label(if main.backup.busy {
                        xfm_core::tr("正在备份...")
                    } else {
                        xfm_core::tr("立即备份")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.owner_window.update(cx, |_, main, cx| {
                            let _ = this.owner.update(cx, |ws, cx| ws.backup_now(main, cx));
                        });
                    })),
            ))
            .when_some(main.backup.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(theme::INSET)
                        .whitespace_normal()
                        .text_color(p.error)
                        .child(e),
                )
            })
            .when_some(main.backup.filename.clone(), |d, name| {
                d.child(div().px(theme::INSET).text_color(p.muted).child(name))
            });
        div()
            .child(self.section(Group::Backup, p, cx, || content))
            .child(self.section(Group::Import, p, cx, || self.library(main, p, cx)))
            .child(self.section(Group::Schedule, p, cx, || schedule))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_changes_only_reschedule_a_different_valid_time() {
        let mut plan = BackupSettings {
            interval_minutes: 11,
            scheduled_from: 100,
            last_success: Some(90),
            ..Default::default()
        };
        for bad in ["", "0", "10081", "+6", "30.5", "65536"] {
            assert_eq!(edited_plan(&plan, Some(bad), None, 200), plan);
        }
        assert_eq!(edited_plan(&plan, Some("011"), None, 200), plan);
        let changed = edited_plan(&plan, Some("17"), Some("37"), 200);
        assert_eq!(changed.interval_minutes, 17);
        assert_eq!(changed.keep, 37);
        assert_eq!(changed.scheduled_from, 200);
        assert_eq!(changed.last_success, Some(90));
        plan.daily = true;
        assert_eq!(edited_plan(&plan, Some("9:"), None, 200), plan);
        let daily = edited_plan(&plan, Some("9:07"), Some("501"), 200);
        assert_eq!(daily.minute_of_day, 547);
        assert_eq!(daily.keep, 30);
        assert_eq!(daily.interval_minutes, 11);
        assert_eq!(daily.scheduled_from, 200);
    }

    #[test]
    fn retention_accepts_custom_counts_without_changing_the_clock() {
        let plan = BackupSettings::default();
        for n in [1, 2, 37, 100, 500] {
            let next = edited_plan(&plan, Some(""), Some(&n.to_string()), 900);
            assert_eq!(
                next,
                BackupSettings {
                    keep: n,
                    ..plan.clone()
                }
            );
        }
        for bad in ["", "-1", "0", "+1", "501", "10.5", "999999"] {
            assert_eq!(edited_plan(&plan, None, Some(bad), 900), plan);
        }
    }
    #[test]
    fn backup_next_matches_due_and_skips_disabled() {
        let now = Local::now();
        let mut p = BackupSettings {
            scheduled_from: now.timestamp(),
            directory: Some(std::env::temp_dir()),
            ..Default::default()
        };
        assert!(next_backup(&p, now).is_none());
        p.enabled = true;
        assert!(next_backup(&p, now).is_some());
        p.scheduled_from -= 7200;
        assert_eq!(
            next_backup(&p, now).as_deref(),
            Some(xfm_core::tr("已到计划时间"))
        );
    }
    #[test]
    fn backup_clock_input() {
        assert_eq!(parse_time("00:00", true), Some(0));
        assert_eq!(parse_time("23:59", true), Some(1439));
        for bad in ["24:00", "08:60", "8:9", "09", "-1:05"] {
            assert_eq!(parse_time(bad, true), None);
        }
        assert_eq!(parse_time("1", false), Some(1));
        assert_eq!(parse_time("10080", false), Some(10080));
        for bad in ["0", "10081", "a", "-1"] {
            assert_eq!(parse_time(bad, false), None);
        }
    }
}
