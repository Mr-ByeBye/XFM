use super::*;
use chrono::{DateTime, Duration, Local, TimeZone};
use gpui_component::input::Input;
use xfm_core::BackupSettings;

pub(super) struct Editor {
    input: Entity<InputState>,
    daily: bool,
    pub(super) choosing: bool,
    _changes: Subscription,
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

fn parse_time(text: &str, daily: bool) -> Option<u16> {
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
    text.parse().ok().filter(|v| (1..=10080).contains(v))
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
    pub(super) fn dirty(&self, plan: &BackupSettings, cx: &Context<Settings>) -> bool {
        self.daily != plan.daily
            || parse_time(&self.input.read(cx).value(), self.daily).map(u32::from)
                != Some(if plan.daily {
                    plan.minute_of_day.into()
                } else {
                    plan.interval_minutes
                })
    }
    pub(super) fn new(plan: BackupSettings, w: &mut Window, cx: &mut Context<Settings>) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).default_value(time_text(&plan, plan.daily)));
        let changes = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, gpui_component::input::InputEvent::Change) {
                this.backup.error = None;
                cx.notify();
            }
        });
        Self {
            input,
            _changes: changes,
            daily: plan.daily,
            choosing: false,
            error: None,
        }
    }
}

impl Settings {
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

    fn save_schedule(&mut self, enabled: Option<bool>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut plan = owner.read(cx).desktop.backup.clone();
        self.backup.error = None;
        if enabled != Some(false) {
            let daily = self.backup.daily;
            let Some(v) = parse_time(&self.backup.input.read(cx).value(), daily) else {
                self.backup.error = Some(if daily {
                    xfm_core::tr("时间格式为 HH:MM, 例如 18:30")
                } else {
                    xfm_core::tr("请输入 1 到 10080 之间的整数分钟")
                });
                cx.notify();
                return;
            };
            plan.daily = daily;
            if daily {
                plan.minute_of_day = v;
            } else {
                plan.interval_minutes = v.into();
            }
        }
        if let Some(enabled) = enabled {
            plan.enabled = enabled;
        }
        if plan != owner.read(cx).desktop.backup {
            plan.scheduled_from = Local::now().timestamp();
            self.apply(Change::Backup(plan), w, cx);
        }
        cx.notify();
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
        const HELP: &str = "每次新建一份 JSON, 已有备份不会被覆盖或自动删除. 包含设置, 工作区, 收藏夹和标签路径, 不含启动密码和搜索索引";
        let daily = self.backup.daily;
        let dirty = self.backup.dirty(plan, cx);
        div()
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
                    .on_click(cx.listener(|this, v, w, cx| this.save_schedule(Some(*v), w, cx))),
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
            .child(child_setting(
                xfm_core::tr("备份时间"),
                if dirty {
                    xfm_core::tr("时间未保存, 开启自动备份时也会保存新时间")
                } else {
                    xfm_core::tr("修改后点击保存时间")
                },
                p,
                RadioGroup::horizontal("backup-mode")
                    .disabled(busy)
                    .children(
                        [xfm_core::tr("按间隔"), xfm_core::tr("每天定时")]
                            .map(|name| Radio::new(name).label(name).small()),
                    )
                    .selected_index(Some(usize::from(daily)))
                    .on_click(cx.listener(|this, i, w, cx| {
                        let Some(owner) = this.owner.upgrade() else {
                            return;
                        };
                        let next = *i == 1;
                        if next == this.backup.daily {
                            return;
                        }
                        this.backup.daily = next;
                        this.backup.error = None;
                        let text = time_text(&owner.read(cx).desktop.backup, next);
                        this.backup
                            .input
                            .update(cx, |i, cx| i.set_value(text, w, cx));
                        cx.notify();
                    })),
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
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .w(px(100.))
                            .child(Input::new(&self.backup.input).small()),
                    )
                    .child(
                        Button::new("backup-apply")
                            .small()
                            .outline()
                            .label(xfm_core::tr("保存时间"))
                            .disabled(busy || !dirty)
                            .on_click(
                                cx.listener(|this, _, w, cx| this.save_schedule(None, w, cx)),
                            ),
                    ),
            ))
            .when_some(self.backup.error, |d, e| {
                d.child(div().px(theme::INSET).text_color(p.error).child(e))
            })
            .child(divider(p))
            .child(setting_row(
                xfm_core::tr("上次成功备份"),
                last,
                p,
                Button::new("backup-now")
                    .small()
                    .primary()
                    .disabled(busy || !plan.valid_target())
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
            })
            .child(
                div()
                    .p(theme::INSET)
                    .whitespace_normal()
                    .text_color(p.muted)
                    .child(xfm_core::tr(HELP)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
