//! 进度条复用预览底栏, 不创建额外任务窗口
use super::*;
use gpui::{Div, relative};
use gpui_component::{WindowExt, notification::Notification};
use xfm_core::{format_size, i18n::render};

impl Editor {
    pub(super) fn start_task(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Preview>,
    ) -> Arc<Progress> {
        let job = Arc::new(Progress::default());
        self.job = Some(job.clone());
        let token = Arc::downgrade(&job);
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(125))
                    .await;
                let Some(active) = token.upgrade() else { break };
                if !matches!(
                    weak.update_in(cx, |v, _, cx| {
                        if v.zip_editor
                            .as_ref()
                            .and_then(|z| z.job.as_ref())
                            .is_none_or(|j| !Arc::ptr_eq(j, &active))
                        {
                            return false;
                        }
                        cx.notify();
                        true
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        })
        .detach();
        job
    }
    pub(super) fn cancel_task(&self) {
        if let Some(job) = &self.job {
            job.cancel()
        }
    }
    pub(super) fn save_failure(&mut self, e: io::Error, job: Option<&Progress>) -> String {
        if e.kind() == io::ErrorKind::StorageFull
            || cfg!(windows) && matches!(e.raw_os_error(), Some(39 | 112))
        {
            self.prompt = Some(Prompt::Space);
            if let Some((need, free)) = job.and_then(|j| j.snapshot().space)
                && need > free
            {
                return render(
                    "空间不足, 预计需要 {}, 可用 {}",
                    &[format_size(need), format_size(free)],
                );
            }
            return tr("磁盘已满, 请另存到其他磁盘").into();
        }
        save_error(e)
    }
}

pub(super) fn bar(job: &Progress, p: theme::Palette, cx: &Context<Preview>) -> Div {
    let s = job.snapshot();
    let ratio = (s.done as f64 / s.total.max(1) as f64).min(1.) as f32;
    let phase = match s.phase {
        Phase::Checking => "检查原包",
        Phase::Importing => "检查导入文件",
        Phase::Writing => "写入新包",
        Phase::Verifying => "校验成员",
        Phase::Rechecking => "复查文件",
        Phase::Publishing => "正在提交",
        Phase::Finalizing => "提交后校验",
    };
    let mut status = tr(if s.cancelled {
        "正在取消..."
    } else {
        phase
    })
    .to_owned();
    if !s.cancelled && s.total > 0 {
        status.push_str(&format!(
            "  {}%   {} / {}",
            (ratio * 100.).floor() as u32,
            format_size(s.done),
            format_size(s.total)
        ));
    }
    let help = if let Some((required, free)) = s.space {
        render(
            "预计需要 {}, 可用 {}",
            &[format_size(required), format_size(free)],
        )
    } else {
        status.clone()
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(34.))
        .bg(p.chrome)
        .child(
            div()
                .w_full()
                .h(px(2.))
                .bg(p.border)
                .child(div().h_full().w(relative(ratio)).bg(p.accent)),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .px(px(8.))
                .gap(px(5.))
                .whitespace_nowrap()
                .child(
                    div()
                        .id("zip-progress")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(status)
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(help.clone()).build(w, cx)
                        }),
                )
                .when(!s.cancelled && !s.committing, |d| {
                    d.child(
                        div()
                            .id("zip-stop")
                            .flex_none()
                            .px(px(7.))
                            .py(px(3.))
                            .rounded(theme::RADIUS)
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.hover))
                            .child(tr("取消"))
                            .on_click(cx.listener(|v, _, _, cx| {
                                if let Some(z) = &v.zip_editor {
                                    z.cancel_task();
                                    cx.notify();
                                }
                            })),
                    )
                }),
        )
}

impl Workspace {
    pub(crate) fn check_zip_recovery(&self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.zip_profile.clone() else {
            return;
        };
        let platform = self.browser.platform.clone();
        let scan = cx.background_spawn(async move {
            let mut records = xfm_filesystem::zip_edit::interrupted(&root)?;
            records.retain(|r| {
                platform.preview_summary_access(&r.dir) == xfm_platform::PreviewAccess::Local
            });
            Ok::<_, io::Error>(records)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = scan.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if this.privacy.active() {
                    return;
                }
                let records = match result {
                    Ok(v) => v,
                    Err(e) => {
                        w.push_notification(
                            Notification::warning(e.to_string()).title(tr("无法读取 ZIP 恢复记录")),
                            cx,
                        );
                        return;
                    }
                };
                for record in records {
                    let record = Arc::new(record);
                    let owner = cx.weak_entity();
                    let message = format!(
                        "{}\n{}\n{}",
                        record.dest.display(),
                        record.dir.display(),
                        tr("点击查看恢复目录, 保留文件并停止提醒")
                    );
                    w.push_notification(
                        Notification::warning(message)
                            .title(tr("上次 ZIP 保存未完成"))
                            .autohide(false)
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |o, cx| {
                                    if o.privacy.active() {
                                        return;
                                    }
                                    o.new_tab_at(o.active, record.dir.clone(), w, cx);
                                    let item = record.clone();
                                    let clear =
                                        cx.background_spawn(async move { item.acknowledge() });
                                    cx.spawn_in(w, async move |weak, cx| {
                                        if let Err(e) = clear.await {
                                            let _ = weak.update_in(cx, |_, w, cx| {
                                                w.push_notification(
                                                    Notification::warning(e.to_string()),
                                                    cx,
                                                );
                                            });
                                        }
                                    })
                                    .detach();
                                });
                            }),
                        cx,
                    );
                }
            });
        })
        .detach()
    }
}
