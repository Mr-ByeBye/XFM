use std::sync::Arc;

use async_channel::{Receiver, Sender};
use xfm_platform::FileOps;

use crate::{
    Answer, Conflict, Decision, Operation, OperationError, Progress, Report, TaskControl, execute,
};

pub struct FileTask {
    control: Arc<TaskControl>,
    conflicts: Receiver<Conflict>,
    answers: Sender<Answer>,
}

pub struct FileJob {
    operation: Operation,
    control: Arc<TaskControl>,
    conflicts: Sender<Conflict>,
    answers: Receiver<Answer>,
}

impl FileTask {
    pub fn enable_review(&self) {
        self.control.enable_review()
    }
    pub fn take_review(&self) -> (Vec<(std::path::PathBuf, std::path::PathBuf)>, usize) {
        self.control.take_review()
    }
    pub fn enable_copy_verification(&self) {
        self.control.enable_copy_verification();
    }
    pub fn take_undo(&self) -> crate::UndoBatch {
        self.control.take_undo()
    }
    pub fn take_history(&self) -> Vec<crate::Undo> {
        self.control.take_history()
    }
    pub fn allow_same_directory_copy(&self) {
        self.control.allow_same_directory_copy();
    }
    fn channels() -> (Self, Sender<Conflict>, Receiver<Answer>) {
        let control = Arc::new(TaskControl::default());
        let (report, conflicts) = async_channel::bounded(1);
        let (answers, input) = async_channel::bounded(1);
        (
            Self {
                control,
                conflicts,
                answers,
            },
            report,
            input,
        )
    }

    pub fn new(operation: Operation) -> (Self, FileJob) {
        let (task, conflicts, answers) = Self::channels();
        let job = FileJob {
            operation,
            control: task.control.clone(),
            conflicts,
            answers,
        };
        (task, job)
    }

    // 撤销遇到冲突必须停止, 不接收覆盖决定. 与普通任务共用进度和取消控制器
    pub fn for_replay() -> (Self, Arc<TaskControl>) {
        let (task, _, _) = Self::channels();
        let control = task.control.clone();
        (task, control)
    }
    pub fn watch_paths<'a>(&self, paths: impl Iterator<Item = &'a std::path::PathBuf>) {
        self.control.watch_paths(paths);
    }
    pub fn take_changes(&self) -> crate::PathChanges {
        self.control.take_changes()
    }

    pub fn expect_queued_sources(&self, stamps: Vec<xfm_platform::FileStamp>) {
        self.control.expect_queued_sources(stamps);
    }

    pub fn expect_sources(&self, ids: Vec<xfm_platform::FileId>) {
        self.control.expect_sources(ids);
    }
    pub fn take_skipped_roots(&self) -> Vec<usize> {
        self.control.take_skipped_roots()
    }
    pub fn progress(&self) -> Progress {
        self.control.progress()
    }

    pub fn pause(&self, paused: bool) {
        self.control.pause(paused);
    }

    pub fn cancel(&self) {
        self.control.cancel();
        self.answers.close();
        self.conflicts.close();
    }

    pub fn conflicts(&self) -> Receiver<Conflict> {
        self.conflicts.clone()
    }

    pub fn next_conflict_blocking(&self) -> Option<Conflict> {
        self.conflicts.recv_blocking().ok()
    }

    pub fn answer(&self, answer: Answer) -> bool {
        self.answers.try_send(answer).is_ok()
    }
}

impl Drop for FileTask {
    fn drop(&mut self) {
        self.cancel();
        self.conflicts.close();
    }
}

impl FileJob {
    pub fn run(self, ops: &dyn FileOps) -> Result<Report, OperationError> {
        execute(ops, self.operation, &self.control, |conflict| {
            if self.conflicts.send_blocking(conflict.clone()).is_ok() {
                self.answers
                    .recv_blocking()
                    .unwrap_or(Answer::once(Decision::Cancel))
            } else {
                Answer::once(Decision::Cancel)
            }
        })
    }
}
