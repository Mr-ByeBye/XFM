use super::*;
use gpui_component::Selectable;
mod detached;
use xfm_filesystem::{Progress, TransferPhase};

fn fraction(p: &Progress, moving: bool) -> Option<f64> {
    if !moving && p.total_bytes == Some(0) {
        return p
            .total_files
            .filter(|v| *v > 0)
            .map(|total| (p.processed_files.max(p.staged_files) as f64 / total as f64).min(1.));
    }
    let size = p.total_bytes.filter(|v| *v > 0)? as f64;
    // 移动按写入和回读两个阶段的实际字节计量. 全选普通文件时按大小加权
    let value = if moving {
        let work = (p.processed_bytes as f64 + p.verified_bytes as f64) / 2.;
        if let Some(total) = p.move_total.filter(|n| *n > 0) {
            (p.move_completed as f64 + work) / total as f64
        } else {
            work / size
        }
    } else {
        p.copy_progress_bytes() as f64 / size
    };
    Some(value.clamp(0., 1.))
}

fn status_text(
    p: &Progress,
    moving: bool,
    paused: bool,
    waiting: bool,
    cancelling: bool,
) -> String {
    use TransferPhase::*;
    let phase = if cancelling {
        xfm_core::tr("正在取消")
    } else if waiting {
        xfm_core::tr("等待处理冲突")
    } else if paused {
        xfm_core::tr("已暂停")
    } else {
        match p.phase {
            Preparing => xfm_core::tr("正在检查"),
            Copying => xfm_core::tr("正在复制"),
            Flushing => xfm_core::tr("写入磁盘"),
            Verifying => xfm_core::tr("校验副本"),
            Publishing => xfm_core::tr("正在提交"),
            Recycling => xfm_core::tr("回收原件"),
        }
    };
    let mut text = if moving {
        xfm_core::i18n::render("移动 | {phase}", &[phase.to_string()])
    } else {
        phase.to_string()
    };
    let idle = p.updated.map_or(0, |at| at.elapsed().as_secs());
    let stalled = idle >= STALLED_SECS && (cancelling || (!paused && !waiting));
    if stalled {
        if cancelling {
            text.push_str(xfm_core::tr(" | 等待当前操作返回"));
        } else {
            text.push_str(&xfm_core::i18n::render(
                " | {idle} 秒未更新进度",
                &[format!("{}", idle)],
            ));
        }
    }
    if let Some(total) = p.total_files {
        if moving {
            text.push_str(&xfm_core::i18n::render(
                " | 第 {}/{} 项",
                &[
                    format!("{}", (p.processed_files + 1).min(total)),
                    format!("{}", total),
                ],
            ));
        } else {
            text.push_str(&xfm_core::i18n::render(
                " | 文件 {}/{}",
                &[
                    format!("{}", p.processed_files.max(p.staged_files)),
                    format!("{}", total),
                ],
            ));
        }
    }
    if let Some(total) = p.total_bytes.filter(|n| *n > 0) {
        let done = if p.verify_copy {
            p.copy_progress_bytes()
        } else if p.phase == Verifying {
            p.verified_bytes
        } else {
            p.processed_bytes
        };
        text.push_str(&format!(
            " | {} / {}",
            format_size(done),
            format_size(total)
        ));
        if !stalled
            && !paused
            && !waiting
            && !cancelling
            && matches!(p.phase, Copying | Verifying)
            && let Some(start) = p.started
            && done > 0
        {
            let elapsed = start.elapsed().as_secs_f64();
            if elapsed >= 0.2 {
                let rate = done as f64 / elapsed;
                let left = (total.saturating_sub(done) as f64 / rate).ceil() as u64;
                text.push_str(&format!(" | {}/s", format_size(rate as u64)));
                if left > 0 {
                    text.push_str(&xfm_core::i18n::render(
                        if p.verify_copy {
                            " | 剩余约 {left} 秒"
                        } else {
                            " | 本阶段约 {left} 秒"
                        },
                        &[format!("{}", left)],
                    ));
                }
            }
        }
    }
    if let Some(name) = p.current.as_ref().and_then(|p| p.file_name()) {
        text.push_str(" | ");
        text.push_str(&name.to_string_lossy());
    }
    text
}

impl Workspace {
    pub(crate) fn pending_transfer(&self, cx: &mut Context<Self>) -> Option<Button> {
        let q = &self.operations.queue;
        if !q.failure_collapsed || q.failed.is_none() {
            return None;
        }
        let label = if q.waiting.is_empty() {
            xfm_core::tr("传输待处理").to_owned()
        } else {
            xfm_core::i18n::render("传输待处理 | 等待 {} 项", &[format!("{}", q.waiting.len())])
        };
        Some(
            Button::new("show-transfer-failure")
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(xfm_core::tr("查看失败原因和处理选项"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reopen_transfer_notice(cx);
                })),
        )
    }

    pub(crate) fn queue_button(&self, id: &'static str, cx: &mut Context<Self>) -> Option<Button> {
        let q = &self.operations.queue;
        let count = q.waiting.len() + usize::from(q.current.is_some() || q.failed.is_some());
        if count == 0 {
            return None;
        }
        Some(
            Button::new(id)
                .ghost()
                .xsmall()
                .selected(q.expanded)
                .label(xfm_core::i18n::render(
                    "队列 ({count})",
                    &[format!("{}", count)],
                ))
                .tooltip(if q.expanded {
                    xfm_core::tr("收起传输队列")
                } else {
                    xfm_core::tr("展开传输队列")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.operations.queue.expanded = !this.operations.queue.expanded;
                    this.reopen_transfer_notice(cx);
                    cx.notify();
                })),
        )
    }

    pub(in crate::operations) fn transfer_status(
        &self,
        row: Div,
        running: &Running,
        progress: Progress,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let q = &self.operations.queue;
        let p = self.palette;
        let summary = status_text(
            &progress,
            q.moving(),
            q.paused,
            running.waiting,
            running.cancelling,
        );
        let meter = fraction(&progress, q.moving());
        let row = row
            .children(self.queue_button("status-queue", cx))
            .children(meter.map(|value| {
                let prefix = if q.moving()
                    && progress.move_total.is_none()
                    && progress.total_files.is_some_and(|n| n > 1)
                {
                    xfm_core::tr("本项 ")
                } else {
                    ""
                };
                div().flex_none().child(format!(
                    "{prefix}{}%",
                    (value * 100.).floor().min(99.) as u32
                ))
            }))
            .child(
                div()
                    .id("transfer-summary")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .cursor_pointer()
                    .child(summary.clone())
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(summary.clone())
                            .max_w(px(760.))
                            .build(w, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.operations.queue.expanded = !this.operations.queue.expanded;
                        cx.notify();
                    })),
            )
            .children(meter.map(|value| {
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h(px(2.))
                    .w(gpui::relative(value as f32))
                    .bg(if q.paused { p.folder } else { p.accent })
            }));
        if compact || q.expanded {
            row
        } else {
            self.transfer_controls(row, running, &progress, cx)
        }
    }
    fn transfer_controls(
        &self,
        row: Div,
        running: &Running,
        progress: &Progress,
        cx: &mut Context<Self>,
    ) -> Div {
        let q = &self.operations.queue;
        let task_id = running.id;
        let row = row.child(
            Button::new("transfer-window")
                .ghost()
                .xsmall()
                .label(xfm_core::tr("独立进度"))
                .on_click(
                    cx.listener(|this, _, window, cx| this.show_transfer_progress(window, cx)),
                ),
        );
        row.child(
            Button::new("pause-transfer")
                .ghost()
                .xsmall()
                .disabled(
                    running.waiting
                        || running.cancelling
                        || progress.phase == TransferPhase::Recycling,
                )
                .label(if q.paused {
                    xfm_core::tr("继续")
                } else {
                    xfm_core::tr("暂停")
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(task) = &this.operations.running
                        && task.id == task_id
                    {
                        this.operations.queue.paused = !this.operations.queue.paused;
                        task.task.pause(this.operations.queue.paused);
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("cancel-file-task")
                .ghost()
                .xsmall()
                .label(xfm_core::tr("取消当前"))
                .disabled(running.cancelling || progress.phase == TransferPhase::Recycling)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if this
                        .operations
                        .running
                        .as_ref()
                        .is_some_and(|r| r.id == task_id)
                    {
                        this.cancel_file_task(w, cx);
                    }
                })),
        )
    }

    pub(crate) fn close_queue(&mut self, cx: &mut Context<Self>) -> bool {
        if !std::mem::take(&mut self.operations.queue.expanded) {
            return false;
        }
        self.reopen_transfer_notice(cx);
        cx.notify();
        true
    }
    pub(crate) fn queue_panel(&self, w: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let q = &self.operations.queue;
        if !q.expanded {
            return None;
        }
        let job = q.current.as_ref().or(q.failed.as_ref())?;
        let p = self.palette;
        let limit = if f32::from(w.viewport_size().height) < 700. {
            2
        } else {
            4
        };
        let rows = (1 + q.waiting.len()).min(limit);
        let header = div()
            .flex()
            .h(theme::FOOTER)
            .flex_shrink_0()
            .items_center()
            .gap(theme::INSET)
            .px(theme::INSET)
            .bg(p.header)
            .child(xfm_core::tr("传输队列"))
            .child(
                div()
                    .flex_1()
                    .text_color(p.muted)
                    .child(xfm_core::i18n::render(
                        "等待 {} 项",
                        &[format!("{}", q.waiting.len())],
                    )),
            )
            .when_some(
                self.operations
                    .running
                    .as_ref()
                    .filter(|_| q.current.is_some()),
                |row, running| self.transfer_controls(row, running, &running.task.progress(), cx),
            )
            .when(!q.waiting.is_empty(), |b| {
                b.child(
                    Button::new("clear-transfer-queue")
                        .ghost()
                        .xsmall()
                        .label(xfm_core::tr("取消全部等待"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this
                                .operations
                                .queue
                                .waiting
                                .drain(..)
                                .any(|job| job.expected.is_some())
                            {
                                this.collection.copy_stopped(xfm_core::tr("已取消排队"));
                            }
                            cx.notify();
                        })),
                )
            })
            .child(
                tool(
                    "queue-collapse",
                    "close",
                    Some(xfm_core::tr("收起队列, 不影响传输")),
                )
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_queue(cx);
                })),
            );
        let list = div()
            .id("transfer-queue")
            .overflow_y_scroll()
            .h(px(rows as f32 * 29.))
            .children(
                std::iter::once(job)
                    .chain(q.waiting.iter())
                    .enumerate()
                    .map(|(index, job)| {
                        let id = job.id;
                        let state = if index > 0 {
                            xfm_core::tr("等待")
                        } else if q.failed.is_some() {
                            xfm_core::tr("失败")
                        } else if q.paused {
                            xfm_core::tr("暂停")
                        } else {
                            xfm_core::tr("执行中")
                        };
                        let (first, count) = match &job.operation {
                            Operation::Copy { sources, .. } => {
                                (sources.first().map(PathBuf::as_path), sources.len())
                            }
                            #[cfg(windows)]
                            Operation::Portable(xfm_filesystem::PortableCopy::Download {
                                items,
                                ..
                            }) => (items.first().map(|e| Path::new(&e.name)), items.len()),
                            #[cfg(windows)]
                            Operation::Portable(xfm_filesystem::PortableCopy::Upload {
                                sources,
                                ..
                            }) => (sources.first().map(PathBuf::as_path), sources.len()),
                            #[cfg(windows)]
                            Operation::Portable(xfm_filesystem::PortableCopy::Manage {
                                action,
                                ..
                            }) => (Some(Path::new(xfm_core::tr("便携设备"))), action.count()),
                            Operation::Move(plan) => (plan.source(0), plan.paths().len()),
                            _ => (None, 0),
                        };
                        let source = first
                            .map(|p| xfm_filesystem::operation_display_path(p).into_owned())
                            .unwrap_or_default();
                        let dest = job
                            .operation
                            .affected_directory()
                            .map(|p| xfm_filesystem::operation_display_path(p).into_owned())
                            .unwrap_or_default();
                        div()
                            .flex()
                            .h(px(29.))
                            .items_center()
                            .gap(theme::INSET)
                            .px(theme::INSET)
                            .border_b_1()
                            .border_color(p.line)
                            .child(
                                div()
                                    .w(px(50.))
                                    .text_color(if index > 0 {
                                        p.muted
                                    } else if q.failed.is_some() {
                                        p.error
                                    } else {
                                        p.accent
                                    })
                                    .child(state),
                            )
                            .child(div().w(px(144.)).truncate().child(xfm_core::i18n::render(
                                "{} ({} 项)",
                                &[job.title.to_string(), format!("{}", count)],
                            )))
                            .child(
                                div()
                                    .id(("queue-source", id))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(source.clone())
                                    .tooltip(move |w, cx| {
                                        gpui_component::tooltip::Tooltip::new(source.clone())
                                            .max_w(px(720.))
                                            .build(w, cx)
                                    }),
                            )
                            .child(div().text_color(p.muted).child(xfm_core::tr("到")))
                            .child(
                                div()
                                    .id(("queue-target", id))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(dest.clone())
                                    .tooltip(move |w, cx| {
                                        gpui_component::tooltip::Tooltip::new(dest.clone())
                                            .max_w(px(720.))
                                            .build(w, cx)
                                    }),
                            )
                            .child(div().w(px(70.)).when(index > 0, |b| {
                                b.child(
                                    Button::new(("cancel-waiting", id))
                                        .ghost()
                                        .xsmall()
                                        .label(xfm_core::tr("取消排队"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this
                                                .operations
                                                .queue
                                                .cancel_waiting(id)
                                                .is_some_and(|job| job.expected.is_some())
                                            {
                                                this.collection
                                                    .copy_stopped(xfm_core::tr("已取消排队"));
                                            }
                                            cx.notify();
                                        })),
                                )
                            }))
                    }),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .absolute()
                .bottom(theme::FOOTER + px(4.))
                .right(px(8.))
                .w((w.viewport_size().width - px(16.)).min(px(820.)))
                .occlude()
                .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, w, cx| {
                    if event.position.y < w.viewport_size().height - theme::FOOTER
                        && !w.has_active_dialog(cx)
                    {
                        this.close_queue(cx);
                    }
                }))
                .shadow_lg()
                .rounded(px(4.))
                .overflow_hidden()
                .border_1()
                .border_color(p.border)
                .bg(p.canvas)
                .text_color(p.text)
                .text_size(theme::SMALL_TEXT)
                .child(header)
                .child(list),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_transfer_suppresses_rate_and_eta_until_progress_resumes() {
        use std::time::{Duration, Instant};
        let mut p = Progress {
            phase: TransferPhase::Copying,
            started: Some(Instant::now() - Duration::from_secs(12)),
            updated: Some(Instant::now() - Duration::from_secs(7)),
            processed_bytes: 1024,
            total_bytes: Some(2048),
            ..Default::default()
        };
        let stalled = status_text(&p, false, false, false, false);
        assert!(stalled.contains("未更新进度"));
        assert!(!stalled.contains("/s") && !stalled.contains("约"));
        assert!(!status_text(&p, false, true, false, false).contains("未更新进度"));
        assert!(!status_text(&p, false, false, true, false).contains("未更新进度"));
        assert!(status_text(&p, false, false, false, true).contains("等待当前操作返回"));
        p.updated = Some(Instant::now());
        let active = status_text(&p, false, false, false, false);
        assert!(active.contains("/s") && active.contains("约"));
        assert!(!active.contains("未更新进度"));
    }

    #[test]
    fn progress_counts_copy_and_verification_for_a_batch() {
        let mut p = Progress {
            total_bytes: Some(100),
            move_total: Some(500),
            move_completed: 200,
            processed_bytes: 50,
            ..Default::default()
        };
        assert_eq!(fraction(&p, true), Some(0.45));
        assert_eq!(fraction(&p, false), Some(0.5));
        p.processed_bytes = 100;
        p.verified_bytes = 50;
        assert_eq!(fraction(&p, true), Some(0.55));
        p.move_total = None;
        assert_eq!(fraction(&p, true), Some(0.75));
        p.verify_copy = true;
        assert_eq!(fraction(&p, false), Some(0.5));
        p.verified_bytes = 200;
        assert_eq!(fraction(&p, false), Some(1.0));
        p.total_bytes = Some(0);
        assert_eq!(fraction(&p, true), None);
    }
}
