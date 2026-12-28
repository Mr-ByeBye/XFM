use super::*;
use std::{collections::VecDeque, rc::Rc, time::Instant};

const NOTICE_TIME: Duration = Duration::from_secs(3);
const HISTORY_LIMIT: usize = 20;

// 仅保存当前窗口的异常详情和新建草稿, 不保留任务句柄, 也不写入会话
#[derive(Clone)]
pub(super) struct Review {
    details: gpui::SharedString,
    retry: Option<(PathBuf, CreationDraft)>,
}

#[derive(Default)]
pub(super) struct NoticeHistory {
    next_id: usize,
    recent: VecDeque<Rc<Review>>,
}

pub(super) struct FileNotice {
    owner: Option<(PaneId, usize)>,
    pub(super) id: usize,
    pub(super) text: gpui::SharedString,
    pub(super) failed: bool,
    pub(super) review: Option<Rc<Review>>,
    remaining: Duration,
    started: Option<Instant>,
    dismiss: Option<gpui::Task<()>>,
}

impl FileNotice {
    pub(super) fn finished(text: String) -> Self {
        Self {
            owner: None,
            id: 0,
            text: text.into(),
            failed: false,
            review: None,
            remaining: NOTICE_TIME,
            started: None,
            dismiss: None,
        }
    }

    pub(super) fn warning(text: String) -> Self {
        let mut notice = Self::finished(text);
        notice.review = Some(Rc::new(Review {
            details: notice.text.clone(),
            retry: None,
        }));
        notice
    }

    pub(super) fn error(summary: String, details: String) -> Self {
        Self {
            failed: true,
            review: Some(Rc::new(Review {
                details: details.into(),
                retry: None,
            })),
            ..Self::finished(summary)
        }
    }

    pub(super) fn with_creation_retry(mut self, dir: PathBuf, draft: CreationDraft) -> Self {
        if let Some(review) = &mut self.review {
            Rc::make_mut(review).retry = Some((dir, draft));
        }
        self
    }

    pub(super) fn with_history_warning(mut self, warning: Option<String>) -> Self {
        let Some(warning) = warning else {
            return self;
        };
        let summary = if self.failed {
            format!("{} | {warning}", self.text)
        } else {
            format!("{warning} | {}", self.text)
        };
        if let Some(review) = &mut self.review {
            let review = Rc::make_mut(review);
            review.details = format!("{}\n{warning}", review.details).into();
            self.text = summary.into();
            self
        } else {
            Self::warning(summary)
        }
    }

    pub(super) fn can_retry_creation(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.retry.is_some())
    }

    fn pause(&mut self, now: Instant) {
        if let Some(start) = self.started.take() {
            self.remaining = self.remaining.saturating_sub(now.duration_since(start));
            self.dismiss = None;
        }
    }

    fn resume(&mut self, cx: &mut Context<Workspace>) {
        if self.started.is_some() {
            return;
        }
        let id = self.id;
        let start = Instant::now();
        self.started = Some(start);
        let timer = cx.background_executor().timer(self.remaining);
        self.dismiss = Some(cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                if this.operations.dismiss_notice(id, Some(start)) {
                    cx.notify();
                }
            });
        }));
    }
}

impl Operations {
    pub(super) fn notice(&self) -> Option<&FileNotice> {
        if self.queue.showing_failure() {
            self.queue.failure_notice.as_ref()
        } else {
            self.message.as_ref()
        }
    }

    fn notice_mut(&mut self) -> Option<&mut FileNotice> {
        if self.queue.showing_failure() {
            self.queue.failure_notice.as_mut()
        } else {
            self.message.as_mut()
        }
    }

    fn allow_open_wait(&self, tab_error: bool) -> bool {
        !tab_error && self.message.is_none() && !self.queue.showing_failure()
    }

    pub(super) fn record_notice(&mut self, mut notice: FileNotice) {
        if let Some(review) = &notice.review {
            self.notices.recent.push_front(review.clone());
            self.notices.recent.truncate(HISTORY_LIMIT);
        }
        self.queue.collapse_failure();
        self.notices.next_id = self.notices.next_id.wrapping_add(1);
        notice.id = self.notices.next_id;
        self.message = Some(notice);
    }

    // 计时已到但回调还在事件队列中时, 旧提示和悬停前的计时都不能关闭当前提示
    pub(super) fn dismiss_notice(&mut self, id: usize, start: Option<Instant>) -> bool {
        if !self
            .notice()
            .is_some_and(|n| n.id == id && (start.is_none() || n.started == start))
        {
            return false;
        }
        if self.queue.showing_failure() {
            self.queue.collapse_failure();
        } else {
            self.message = None;
        }
        true
    }

    pub(super) fn hover_notice(&mut self, id: usize, hovered: bool, cx: &mut Context<Workspace>) {
        let expanded = self.queue.showing_failure() && self.queue.expanded;
        if let Some(notice) = self.notice_mut().filter(|n| n.id == id) {
            if hovered || expanded {
                notice.pause(Instant::now());
            } else {
                notice.resume(cx);
            }
        }
    }
}

impl Workspace {
    pub(super) fn notice_target(&self, dir: Option<&Path>) -> PaneId {
        let source = self.file_target();
        if let Some(path) = dir
            && self.dual_visible()
            && self.pane(source).tab().path() != path
            && self.pane(source.other()).tab().path() == path
        {
            return source.other();
        }
        source
    }
    pub(crate) fn transfer_tip(&self, id: PaneId) -> Option<&str> {
        self.operations.transfer_tips[id.index()]
            .as_ref()
            .filter(|(tab, at, _)| {
                *tab == self.pane(id).tab().id && at.elapsed() < Duration::from_secs(5)
            })
            .map(|(_, _, text)| text.as_str())
    }
    pub(crate) fn pane_message(&self, id: PaneId) -> Option<gpui::SharedString> {
        self.operations.pane_messages[id.index()]
            .as_ref()
            .map(|(text, _)| text.clone())
    }
    pub(super) fn pane_feedback(&mut self, id: PaneId, notice: FileNotice, cx: &mut Context<Self>) {
        if notice.review.is_some()
            || notice.failed
            || id == PaneId::Results
            || self.pane(id).tab().virtual_location()
            || (!self.dual_visible() && id != self.active)
        {
            self.global_notice(notice, cx);
            return;
        }
        // 每栏独立持有定时任务, 替换文本时取消旧任务, 不影响另一栏或队列错误
        let timer = cx.background_executor().timer(Duration::from_secs(2));
        let task = cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                this.operations.pane_messages[id.index()] = None;
                cx.notify();
            });
        });
        self.operations.pane_messages[id.index()] = Some((notice.text, task));
        cx.notify();
    }
    pub(super) fn publish_file_notice(&mut self, notice: FileNotice, cx: &mut Context<Self>) {
        self.pane_feedback(self.file_target(), notice, cx);
    }
    pub(super) fn local_review(
        &mut self,
        pane: PaneId,
        mut notice: FileNotice,
        cx: &mut Context<Self>,
    ) {
        notice.owner = Some((pane, self.pane(pane).tab().id));
        self.global_notice(notice, cx);
    }
    fn global_notice(&mut self, notice: FileNotice, cx: &mut Context<Self>) {
        self.operations.record_notice(notice);
        if let Some(notice) = &mut self.operations.message {
            notice.resume(cx);
        }
        cx.notify();
    }

    pub(crate) fn show_file_message(&mut self, text: String, cx: &mut Context<Self>) {
        self.publish_file_notice(FileNotice::finished(text), cx);
    }

    pub(crate) fn show_file_error(&mut self, text: String, cx: &mut Context<Self>) {
        self.show_file_error_details(text.clone(), text, cx);
    }

    pub(crate) fn show_file_error_details(
        &mut self,
        summary: String,
        details: String,
        cx: &mut Context<Self>,
    ) {
        self.publish_file_notice(FileNotice::error(summary, details), cx);
    }

    pub(crate) fn open_wait_feedback(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.privacy.active()
            && self
                .operations
                .allow_open_wait(self.pane(self.file_target()).tab().error.is_some())
        {
            self.publish_file_notice(FileNotice::finished(text.to_owned()), cx);
        }
    }

    pub(crate) fn blocked_drop_notice(&mut self, cx: &mut Context<Self>) {
        let queue = &self.operations.queue;
        if queue.failed.is_some() && queue.failure_notice.is_some() {
            self.reopen_transfer_notice(cx);
        } else {
            self.show_file_error(
                xfm_core::tr("无法加入队列, 请先处理当前任务或等待队列空位").to_owned(),
                cx,
            );
        }
    }

    pub(super) fn reopen_transfer_notice(&mut self, cx: &mut Context<Self>) {
        if let Some(notice) = &mut self.operations.queue.failure_notice {
            self.operations.message = None;
            self.operations.queue.failure_collapsed = false;
            notice.pause(Instant::now());
            notice.remaining = NOTICE_TIME;
            if !self.operations.queue.expanded {
                notice.resume(cx);
            }
            cx.notify();
        }
    }

    // 非活动栏的目录错误留在对应栏.文件操作占用底栏时, 两个错误也能同时看到
    pub(crate) fn panel_error(&self, id: PaneId) -> Option<&String> {
        self.pane(id)
            .tab()
            .error
            .as_ref()
            .filter(|_| id != self.file_target() || self.operations.notice().is_some())
            .map(|error| &error.text)
    }

    // 短提示只占底栏右边, 任务进度和展开的队列仍可独立操作
    pub(crate) fn footer_notice(
        &self,
        slot: Option<PaneId>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let p = self.palette;
        let queue = &self.operations.queue;
        let showing_failure = queue.showing_failure();
        let row = div()
            .flex()
            .items_center()
            .h_full()
            .min_w_0()
            .when(slot.is_none(), |d| d.max_w(gpui::relative(0.80)))
            .when(slot.is_some(), |d| d.flex_1())
            .gap(theme::GAP)
            .text_color(p.text);
        let label = |text: gpui::SharedString, failed: bool| {
            div()
                .id("footer-notice-text")
                .min_w_0()
                // 整组由左侧自适应区域推到右边. 文字按起始位置截断, 保留操作名.
                .truncate()
                .text_color(if failed { p.error } else { p.text })
                .child(text.clone())
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(text.clone())
                        .max_w(px(720.))
                        .build(w, cx)
                })
        };
        let Some(notice) = self.operations.notice() else {
            let pane = self.file_target();
            if self.status_pane(pane) != slot {
                return None;
            }
            let tab = self.pane(pane).tab();
            let id = tab.id;
            let error = tab.error.as_ref()?;
            return Some(
                row.id(("footer-tab-error", id))
                    .child(label(error.text.clone().into(), true))
                    .when_some(error.retry.as_ref().map(|r| r.0), |row, request| {
                        row.child(
                            Button::new("retry-directory")
                                .ghost()
                                .xsmall()
                                .label(xfm_core::tr("重试"))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    if this.privacy.active() || this.file_target() != pane {
                                        return;
                                    }
                                    let tab = this.pane(pane).tab();
                                    if tab.id == id
                                        && tab.navigation.pending().is_none()
                                        && let Some((current, intent)) =
                                            tab.error.as_ref().and_then(|e| e.retry.as_ref())
                                        && *current == request
                                    {
                                        this.request_directory(pane, intent.clone(), w, cx);
                                    }
                                })),
                        )
                    }),
            );
        };
        let target = notice.owner.and_then(|(pane, tab)| {
            self.status_pane(pane)
                .filter(|_| self.pane(pane).tab().id == tab)
        });
        if target != slot {
            return None;
        }
        let id = notice.id;
        let row = row
            .id(("file-notice", id))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.operations.hover_notice(id, *hovered, cx);
            }))
            .child(label(notice.text.clone(), notice.failed))
            .when(showing_failure, |b| {
                b.children(self.queue_button("status-queue", cx))
                    .child(
                        Button::new("retry-transfer")
                            .ghost()
                            .xsmall()
                            .label(xfm_core::tr("重试"))
                            .on_click(
                                cx.listener(|this, _, w, cx| this.advance_queue(true, w, cx)),
                            ),
                    )
                    .when(self.operations.queue.insufficient_space, |b| {
                        b.child(
                            Button::new("retarget-transfer")
                                .ghost()
                                .xsmall()
                                .label(xfm_core::tr("更换目标"))
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.change_destination(w, cx)),
                                ),
                        )
                        .child(
                            Button::new("cancel-full-transfer")
                                .ghost()
                                .xsmall()
                                .label(xfm_core::tr("取消此项"))
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.advance_queue(false, w, cx)),
                                ),
                        )
                    })
                    .when(!self.operations.queue.insufficient_space, |b| {
                        b.child(
                            Button::new("next-transfer")
                                .ghost()
                                .xsmall()
                                .label(if queue.waiting.is_empty() {
                                    xfm_core::tr("取消此项")
                                } else {
                                    xfm_core::tr("跳过并继续")
                                })
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.advance_queue(false, w, cx)),
                                ),
                        )
                    })
            });
        let dismiss_label = if showing_failure {
            xfm_core::tr("收起提示, 保留失败任务和等待队列")
        } else {
            xfm_core::tr("关闭操作状态")
        };
        Some(
            row.when(notice.can_retry_creation(), |row| {
                row.child(
                    Button::new("retry-folders")
                        .ghost()
                        .xsmall()
                        .label(xfm_core::tr("重新编辑"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(review) = this
                                .operations
                                .notice()
                                .filter(|n| n.id == id)
                                .and_then(|n| n.review.clone())
                            {
                                this.retry_creation(&review, window, cx);
                            }
                        })),
                )
            })
            .when_some(notice.review.clone(), |row, review| {
                row.child(
                    Button::new("file-task-details")
                        .ghost()
                        .xsmall()
                        .label(xfm_core::tr("详情"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.file_notice_details(vec![review.clone()], window, cx);
                        })),
                )
            })
            .child(
                tool("dismiss-file-status", "close", Some(dismiss_label)).on_click(cx.listener(
                    move |this, _, _w, cx| {
                        if this.operations.dismiss_notice(id, None) {
                            cx.notify();
                        }
                    },
                )),
            ),
        )
    }

    pub(crate) fn recent_file_errors(&self, cx: &mut Context<Self>) -> Option<Button> {
        let recent = &self.operations.notices.recent;
        if recent.is_empty() || self.privacy.active() {
            return None;
        }
        Some(
            Button::new("recent-file-notices")
                .ghost()
                .xsmall()
                .label(xfm_core::i18n::render(
                    "最近提示 ({count})",
                    &[recent.len().to_string()],
                ))
                .tooltip(xfm_core::tr("查看本窗口最近的文件操作提示"))
                .on_click(cx.listener(|this, _, window, cx| {
                    let records = this.operations.notices.recent.iter().cloned().collect();
                    this.file_notice_details(records, window, cx);
                })),
        )
    }

    pub(super) fn retry_creation(
        &mut self,
        review: &Review,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.privacy.active()
            && self.operations.can_drag()
            && let Some((dir, draft)) = &review.retry
        {
            self.creation_dialog(dir.clone(), draft.kind, draft.source.clone(), w, cx);
        }
    }

    pub(super) fn file_notice_details(
        &self,
        records: Vec<Rc<Review>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let owner = cx.weak_entity();
        let parent = window.window_handle();
        let height = if records.len() > 1 { 440. } else { 250. };
        crate::tool_window::open(
            "file-notice",
            "文件操作详情",
            [620., height],
            [380., 200.],
            window,
            cx,
            move |_, cx| {
                crate::tool_window::content(
                    move |_, cx| {
                        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
                        let busy = owner
                            .upgrade()
                            .is_none_or(|ws| !ws.read(cx).operations.can_drag());
                        let mut list = div().w_full().min_w_0().flex().flex_col().gap(theme::GAP);
                        for (i, record) in records.iter().enumerate() {
                            let details = record.details.clone();
                            let mut actions = div().flex().items_center().gap(theme::GAP).child(
                                Button::new(("copy-notice", i))
                                    .ghost()
                                    .xsmall()
                                    .label(xfm_core::tr("复制详情"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            details.to_string(),
                                        ));
                                    }),
                            );
                            if record.retry.is_some() {
                                let item = record.clone();
                                let target = owner.clone();
                                actions = actions.child(
                                    Button::new(("retry-notice", i))
                                        .ghost()
                                        .xsmall()
                                        .disabled(busy)
                                        .label(xfm_core::tr("重新编辑"))
                                        .on_click(move |_, w, cx| {
                                            if crate::tool_window::with_main(
                                                parent,
                                                &target,
                                                cx,
                                                |ws, main, cx| {
                                                    if !ws.operations.can_drag() {
                                                        return false;
                                                    }
                                                    ws.retry_creation(&item, main, cx);
                                                    true
                                                },
                                            ) == Some(true)
                                            {
                                                w.remove_window();
                                            }
                                        }),
                                );
                            }
                            list = list.child(
                                div()
                                    .py(theme::GAP)
                                    .pr(theme::INSET)
                                    .when(i > 0, |d| d.border_t_1().border_color(p.border))
                                    .w_full()
                                    .min_w_0()
                                    .flex_none()
                                    .child(
                                        div()
                                            .w_full()
                                            .whitespace_normal()
                                            .child(record.details.clone()),
                                    )
                                    .child(actions),
                            );
                        }
                        list.child(
                            div().flex().justify_end().pt(theme::GAP).child(
                                Button::new("close-file-notice")
                                    .small()
                                    .primary()
                                    .label(xfm_core::tr("确定"))
                                    .on_click(|_, w, _| w.remove_window()),
                            ),
                        )
                    },
                    cx,
                )
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_notices_share_one_timeout_and_honor_hover() {
        for notice in [
            FileNotice::finished("完成".into()),
            FileNotice::warning("取消或跳过".into()),
            FileNotice::error("失败".into(), "完整错误".into()),
        ] {
            let mut ops = Operations::default();
            ops.record_notice(notice);
            let notice = ops.notice_mut().unwrap();
            let id = notice.id;
            let start = Instant::now();
            assert_eq!(notice.remaining, Duration::from_secs(3));
            notice.started = Some(start);
            notice.pause(start + Duration::from_millis(800));
            notice.pause(start + Duration::from_secs(6));
            assert_eq!(notice.remaining, Duration::from_millis(2200));
            assert!(!ops.dismiss_notice(id, Some(start)));
            let resume = start + Duration::from_secs(8);
            ops.notice_mut().unwrap().started = Some(resume);
            assert!(!ops.dismiss_notice(id, Some(start)));
            assert!(ops.dismiss_notice(id, Some(resume)));
            assert!(ops.notice().is_none());
        }
    }

    #[test]
    fn replacing_identical_text_invalidates_the_old_timer_and_close_button() {
        let mut ops = Operations::default();
        let start = Instant::now();
        ops.record_notice(FileNotice::finished("复制完成".into()));
        let first = ops.notice().unwrap().id;
        ops.record_notice(FileNotice::finished("复制完成".into()));
        ops.notice_mut().unwrap().started = Some(start);
        assert!(!ops.dismiss_notice(first, Some(start)));
        assert!(!ops.dismiss_notice(first, None));
        assert!(ops.dismiss_notice(ops.notice().unwrap().id, None));
        assert!(ops.notices.recent.is_empty());
    }

    #[test]
    fn opening_feedback_yields_to_active_errors_and_messages() {
        let mut ops = Operations::default();
        assert!(ops.allow_open_wait(false));
        assert!(!ops.allow_open_wait(true));
        for notice in [
            FileNotice::finished("完成".into()),
            FileNotice::warning("部分跳过".into()),
            FileNotice::error("失败".into(), "详细原因".into()),
        ] {
            ops.record_notice(notice);
            assert!(!ops.allow_open_wait(false));
            assert!(ops.dismiss_notice(ops.notice().unwrap().id, None));
            assert!(ops.allow_open_wait(false));
        }
    }

    #[test]
    fn replacement_after_hover_cannot_close_new_footer_or_discard_old_details() {
        let mut ops = Operations::default();
        ops.record_notice(FileNotice::error("失败".into(), "详细原因".into()));
        let first = ops.notice_mut().unwrap();
        let id = first.id;
        let start = Instant::now();
        first.started = Some(start);
        first.pause(start + Duration::from_secs(1));
        ops.record_notice(FileNotice::finished("处理完成".into()));
        assert!(!ops.dismiss_notice(id, None));
        assert!(!ops.dismiss_notice(id, Some(start)));
        let current = ops.notice().unwrap();
        assert_eq!(current.remaining, NOTICE_TIME);
        assert!(!current.failed);
        assert!(ops.dismiss_notice(current.id, None));
        assert!(ops.notice().is_none());
        assert_eq!(ops.notices.recent[0].details.as_ref(), "详细原因");
    }

    #[test]
    fn only_twenty_reviews_survive_dismissal_in_the_originating_window() {
        let mut ops = Operations::default();
        for i in 1..=24 {
            ops.record_notice(FileNotice::warning(format!("跳过 {i}")));
        }
        let draft = CreationDraft {
            kind: CreateKind::File,
            source: "a\nb".into(),
            targets: 2,
        };
        let details = "保留路径 /temporary/test/backup";
        ops.record_notice(
            FileNotice::error("失败".into(), details.into())
                .with_creation_retry("temporary/test".into(), draft),
        );
        assert!(ops.notice().unwrap().can_retry_creation());
        assert!(ops.dismiss_notice(ops.notice().unwrap().id, None));
        ops.record_notice(FileNotice::finished("完成".into()));
        assert!(!ops.notice().unwrap().can_retry_creation());
        let history = &ops.notices.recent;
        assert_eq!(history.len(), 20);
        assert_eq!(history[19].details.as_ref(), "跳过 6");
        assert_eq!(history[0].details.as_ref(), details);
        let (dir, draft) = history[0].retry.as_ref().unwrap();
        assert_eq!(dir, Path::new("temporary/test"));
        assert_eq!(draft.source, "a\nb");
        assert!(Operations::default().notices.recent.is_empty());
    }
}
