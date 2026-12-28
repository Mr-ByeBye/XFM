use super::*;
use std::rc::Rc;
use xfm_core::{i18n::render, tr};
use xfm_filesystem::{Undo, UndoBatch};

const MAX_RECORDS: usize = 32;

pub(super) struct Replay {
    pub(super) total: usize,
    pub(super) renaming: bool,
}

struct Record {
    title: String,
    items: Vec<Undo>,
}

#[derive(Default)]
struct Stack {
    records: Vec<Record>,
    boundary: Option<String>,
}

fn complete_batch(batch: &UndoBatch, committed: usize) -> bool {
    batch.issue.is_none()
        && batch.committed == committed
        && batch.captured == committed
        && batch.items.len() == committed
}

impl Stack {
    fn push(&mut self, record: Record) {
        if self.records.len() == MAX_RECORDS {
            self.records.remove(0);
        }
        self.records.push(record);
    }

    fn take(&mut self) -> Result<Record, String> {
        self.records.pop().ok_or_else(|| {
            self.boundary
                .clone()
                .unwrap_or_else(|| tr("没有可撤销或重做的操作").into())
        })
    }

    fn store(
        &mut self,
        title: String,
        batch: UndoBatch,
        committed: usize,
        redo: bool,
    ) -> Option<String> {
        if !complete_batch(&batch, committed) {
            let reason = batch.incomplete_reason().unwrap_or(tr("操作记录不完整"));
            let warning = render(
                "本批无法{} | 已提交 {} 项, 可核验 {} 项 | {}",
                &[
                    tr(if redo { "重做" } else { "撤销" }).into(),
                    committed.to_string(),
                    batch.captured.to_string(),
                    reason.into(),
                ],
            );
            // 不能跳过没有凭据的最近一批, 否则下一次 Ctrl+Z 可能操作更早的文件
            self.records.clear();
            self.boundary = Some(format!("{title} | {warning}"));
            return Some(warning);
        }
        if !batch.items.is_empty() {
            self.push(Record {
                title,
                items: batch.items,
            });
        }
        None
    }
}

#[derive(Default)]
pub(super) struct History {
    past: Stack,
    future: Stack,
    pending_saves: Rc<()>,
}

impl History {
    pub(super) fn record(
        &mut self,
        title: String,
        batch: UndoBatch,
        committed: usize,
    ) -> Option<String> {
        if committed > 0 || batch.issue.is_some() {
            self.future = Stack::default();
        }
        if batch.issue == Some(xfm_filesystem::UndoIssue::PermanentDelete) {
            self.past.records.clear();
            self.past.boundary = Some(title);
            return None;
        }
        self.past.store(title, batch, committed, false)
    }

    fn stacks(&mut self, redo: bool) -> (&mut Stack, &mut Stack) {
        if redo {
            (&mut self.future, &mut self.past)
        } else {
            (&mut self.past, &mut self.future)
        }
    }

    fn finish(
        &mut self,
        redo: bool,
        remaining: Record,
        inverse: UndoBatch,
        completed: usize,
    ) -> Option<String> {
        let (source, target) = self.stacks(redo);
        if let Some(previous) = source.records.last_mut()
            && completed > 0
            && complete_batch(&inverse, completed)
        {
            let by_path: std::collections::HashMap<_, _> =
                inverse.items.iter().map(|i| (i.path(), i)).collect();
            for item in &mut previous.items {
                if let Some(new) = by_path.get(item.path()) {
                    item.follow_replay(new)
                }
            }
        }
        let title = remaining.title.clone();
        if !remaining.items.is_empty() {
            source.push(remaining);
        }
        target.store(title, inverse, completed, !redo)
    }
}

impl Operations {
    // 剪贴板和 PNG 保存不经过文件任务队列, 其完成回调也会写入同一窗口的历史栈
    pub(crate) fn reserve_save(&self) -> Option<Rc<()>> {
        if self.running.as_ref().is_some_and(|r| r.replay.is_some()) {
            return None;
        }
        Some(self.history.pending_saves.clone())
    }

    pub(crate) fn can_replay(&self, redo: bool) -> bool {
        let stack = if redo {
            &self.history.future
        } else {
            &self.history.past
        };
        !stack.records.is_empty()
            && self.can_drag()
            && !self.saving_files()
            && self.queue.current.is_none()
            && self.queue.waiting.is_empty()
            && !self.checking_delete
            && !self.close_after
    }

    pub(crate) fn saving_files(&self) -> bool {
        Rc::strong_count(&self.history.pending_saves) > 1
    }
}

impl Workspace {
    pub(crate) fn record_saved_files(
        &mut self,
        title: &'static str,
        items: Vec<Undo>,
        committed: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(warning) = self
            .operations
            .history
            .record(title.into(), items.into(), committed)
        {
            self.publish_file_notice(FileNotice::warning(format!("{warning} | {title}")), cx);
        }
    }
    pub(crate) fn history_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        if self.privacy.active()
            || self
                .operations
                .running
                .as_ref()
                .is_some_and(|r| r.replay.is_some())
        {
            return None;
        }
        let h = &self.operations.history;
        let redo = h.past.records.is_empty();
        let record = if redo {
            h.future.records.last()
        } else {
            h.past.records.last()
        }?;
        Some(
            Button::new("undo-file")
                .ghost()
                .xsmall()
                .label(tr(if redo { "重做" } else { "撤销" }))
                .tooltip(record.title.clone())
                .on_click(cx.listener(move |v, _, w, cx| v.replay_history(redo, w, cx))),
        )
    }
    pub(crate) fn show_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let h = &self.operations.history;
        let mut entries = Vec::new();
        for (label, group) in [(tr("撤销"), &h.past), (tr("重做"), &h.future)] {
            for record in group.records.iter().rev() {
                let paths = record
                    .items
                    .iter()
                    .take(5)
                    .map(|item| item.path().display().to_string())
                    .collect::<Vec<_>>();
                entries.push((Some(label), record.title.clone(), record.items.len(), paths));
            }
            if let Some(note) = &group.boundary {
                entries.push((None, note.clone(), 0, Vec::new()));
            }
        }
        if entries.is_empty() {
            self.shell_menu_feedback(tr("没有可撤销或重做的操作"), cx);
            return;
        }
        crate::tool_window::open(
            "file-history",
            "文件操作历史",
            [640., 462.],
            [430., 260.],
            w,
            cx,
            move |_, cx| {
                crate::tool_window::content(
                    move |win, cx| {
                        let p =
                            crate::theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
                        let height = win.viewport_size().height - px(30.);
                        let mut rows = div().id("file-history").max_h(height).overflow_y_scroll();
                        for (i, (label, title, count, paths)) in entries.iter().enumerate() {
                            let mut row = div()
                                .py_2()
                                .pr_2()
                                .when(i > 0, |d| d.border_t_1().border_color(p.border));
                            if let Some(label) = label {
                                row = row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().text_color(p.accent).child(*label))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(title.clone()),
                                        )
                                        .child(div().text_color(p.muted).child(format!(
                                            "{} {}",
                                            count,
                                            tr("项")
                                        ))),
                                );
                                for (j, path) in paths.iter().enumerate() {
                                    let tip = path.clone();
                                    row = row.child(
                                        div()
                                            .id(("history-item", i * 5 + j))
                                            .truncate()
                                            .pt_1()
                                            .text_color(p.muted)
                                            .child(path.clone())
                                            .tooltip(move |w, cx| {
                                                gpui_component::tooltip::Tooltip::new(tip.clone())
                                                    .build(w, cx)
                                            }),
                                    );
                                }
                                if *count > paths.len() {
                                    row = row.child(div().text_color(p.muted).child(format!(
                                        "+ {} {}",
                                        count - paths.len(),
                                        tr("项")
                                    )));
                                }
                            } else {
                                row = row.text_color(p.error).child(title.clone());
                            }
                            rows = rows.child(row);
                        }
                        div().child(rows)
                    },
                    cx,
                )
            },
        );
    }
    pub(crate) fn replay_history(&mut self, redo: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active()
            || w.has_active_dialog(cx)
            || !self.operations.can_switch_workspace(cx)
        {
            return;
        }
        if self.operations.saving_files() {
            self.shell_menu_feedback(tr("请等待当前文件操作结束"), cx);
            return;
        }
        let mut record = match self.operations.history.stacks(redo).0.take() {
            Ok(record) => record,
            Err(message) => {
                self.shell_menu_feedback(&message, cx);
                return;
            }
        };
        let api = self.browser.platform.clone();
        let (task, control) = FileTask::for_replay();
        task.watch_paths(self.marks.paths());
        let id = self.operations.next_id;
        self.operations.next_id += 1;
        let total = record.items.len();
        let label = tr(if redo { "重做" } else { "撤销" });
        self.operations.message = None;
        self.operations.running = Some(Running {
            pane: self.file_target(),
            began: std::time::Instant::now(),
            progress_window: None,
            id,
            task,
            title: format!("{label} {}", record.title),
            affected: None,
            waiting: false,
            deferred_conflict: None,
            cancelling: false,
            deleting: false,
            recursive_delete: false,
            dissolving: false,
            recycling: false,
            replay: Some(Replay {
                total,
                renaming: record.items.iter().all(Undo::is_rename),
            }),
            creation_draft: None,
            rename_editor: None,
        });
        Self::watch_file_progress(id, w, cx);
        let work = cx.background_spawn(async move {
            let result = api
                .file_ops()
                .ok_or_else(|| tr("系统不支持写入").to_owned())
                .and_then(|ops| Undo::replay_pending(ops, &mut record.items, &control));
            (record, result)
        });
        cx.spawn_in(w, async move |owner, cx| {
            let (record, result) = work.await;
            let _ = owner.update_in(cx, |v, w, cx| {
                let Some(running) = v.operations.running.take() else {
                    return;
                };
                v.update_marks(running.task.take_changes(), w, cx);
                let remaining = record.items.len();
                let completed = total.saturating_sub(remaining);
                let warning =
                    v.operations
                        .history
                        .finish(redo, record, running.task.take_undo(), completed);
                // 未处理项只在当前窗口内有效. 取消或失败后先让用户核对剩余范围
                if std::mem::take(&mut v.operations.close_after)
                    && result.is_ok()
                    && remaining == 0
                    && warning.is_none()
                {
                    v.remember(w);
                    v.close_settings(cx);
                    w.remove_window();
                    return;
                }
                let notice = replay_notice(running.title, result, completed, remaining)
                    .with_history_warning(warning);
                v.publish_file_notice(notice, cx);
                for id in [PaneId::Left, PaneId::Right, PaneId::Results] {
                    let tab = v.pane(id).tab();
                    let visible = if id == PaneId::Results {
                        tab.search.active()
                    } else {
                        v.dual || id == v.active
                    };
                    if visible && !tab.virtual_location() && tab.navigation.pending().is_none() {
                        v.request_directory(id, Intent::Refresh, w, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn replay_notice(
    title: String,
    result: Result<(), String>,
    completed: usize,
    remaining: usize,
) -> FileNotice {
    let progress = render(
        "{} | 已完成 {} 项, 剩余 {} 项",
        &[title, completed.to_string(), remaining.to_string()],
    );
    match result {
        Ok(()) if remaining == 0 => FileNotice::finished(progress),
        Ok(()) => FileNotice::warning(progress),
        Err(error) => {
            let msg = format!("{progress} | {error}");
            FileNotice::error(msg.clone(), msg)
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use xfm_platform::Platform;
    use xfm_platform_windows::Windows;

    fn sample(root: &Path, name: &str) -> Undo {
        let path = root.join(name);
        std::fs::File::create_new(&path).unwrap();
        Undo::created(Windows.file_ops().unwrap(), &path).unwrap()
    }

    #[test]
    fn save_guard_survives_overlapping_writes_and_drops_on_cancel() {
        let ops = Operations::default();
        let first = ops.reserve_save().unwrap();
        let second = ops.reserve_save().unwrap();
        drop(second);
        assert!(ops.saving_files());
        drop(first);
        assert!(!ops.saving_files());
    }

    #[test]
    fn history_limits_and_missing_proof_block_fallthrough() {
        let root = tempfile::tempdir().unwrap();
        let item = sample(root.path(), "sample");
        let mut history = History::default();
        for count in [2047, 2048] {
            let batch = UndoBatch::from(vec![item.clone(); count]);
            assert!(history.record("batch".into(), batch, count).is_none());
            assert_eq!(history.past.records.last().unwrap().items.len(), count);
        }
        let full = UndoBatch::from(vec![item.clone(); 2049]);
        let warning = history.record("large".into(), full, 2049).unwrap();
        assert!(warning.contains("2049") && warning.contains("2048"));
        assert!(history.past.take().is_err());
        let notice = FileNotice::finished("2049".into()).with_history_warning(Some(warning));
        assert!(notice.review.is_some());

        let missing = UndoBatch::from(vec![item.clone()]);
        assert!(history.record("missing".into(), missing, 2).is_some());
        assert!(history.past.take().is_err());
        assert!(
            history
                .record("later".into(), vec![item].into(), 1)
                .is_none()
        );
        assert_eq!(history.past.take().unwrap().title, "later");
        assert!(history.past.take().is_err());
    }

    #[test]
    fn permanent_delete_does_not_fall_through_to_an_earlier_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut history = History::default();
        let copy = vec![sample(dir.path(), "keep")];
        history.record("copy".into(), copy.clone().into(), 1);
        history.future.push(Record {
            title: "redo".into(),
            items: copy,
        });
        let deletion = UndoBatch {
            issue: Some(xfm_filesystem::UndoIssue::PermanentDelete),
            ..Default::default()
        };
        assert!(history.record("delete".into(), deletion, 0).is_none());
        assert!(history.past.take().is_err());
        assert!(history.future.take().is_err());
    }

    #[test]
    fn interrupted_replay_keeps_unfinished_and_completed_sides_separate() {
        let dir = tempfile::tempdir().unwrap();
        let a = sample(dir.path(), "a");
        let b = sample(dir.path(), "b");
        let mut h = History::default();
        for redo in [false, true] {
            let remaining = Record {
                title: "copy".into(),
                items: vec![a.clone()],
            };
            assert!(
                h.finish(redo, remaining, vec![b.clone()].into(), 1)
                    .is_none()
            );
            let (source, target) = h.stacks(redo);
            assert_eq!(source.take().unwrap().items[0].path(), a.path());
            assert_eq!(target.take().unwrap().items[0].path(), b.path());
        }
        let remaining = Record {
            title: "copy".into(),
            items: vec![a.clone()],
        };
        let warning = h.finish(false, remaining, UndoBatch::default(), 1);
        assert!(warning.is_some());
        assert_eq!(h.past.take().unwrap().items[0].path(), a.path());
        assert!(h.future.take().is_err());
        let notice =
            replay_notice("undo".into(), Err("stop".into()), 1, 1).with_history_warning(warning);
        assert!(notice.failed && notice.text.contains("stop"));
    }

    #[test]
    fn cancel_from_file_task_reaches_background_before_first_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut pending = vec![sample(dir.path(), "unchanged")];
        let (task, control) = FileTask::for_replay();
        task.cancel();
        let work = std::thread::spawn(move || {
            let result = Undo::replay_pending(Windows.file_ops().unwrap(), &mut pending, &control);
            (result, pending)
        });
        let (result, pending) = work.join().unwrap();
        assert!(result.is_err());
        assert_eq!(task.progress().completed_roots, 0);
        assert_eq!(task.take_undo().committed, 0);
        assert_eq!(pending.len(), 1);
        assert!(pending[0].path().exists());
    }
}
