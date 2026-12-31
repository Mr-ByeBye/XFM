use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use super::error::{OperationError, Result};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TransferPhase {
    #[default]
    Preparing,
    Copying,
    Flushing,
    Verifying,
    Publishing,
    Recycling,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: TransferPhase,
    /// 普通复制的可选校验会分别读取源文件与暂存副本, verified_bytes 计入两次读取
    pub verify_copy: bool,
    pub verified_bytes: u64,
    pub move_total: Option<u64>,
    pub move_completed: u64,
    pub completed_roots: usize,
    pub current: Option<PathBuf>,
    pub processed_files: u64,
    /// 已完成暂存的并发文件数, 不代表已发布或可跳过的根项目.
    pub staged_files: u64,
    pub total_files: Option<u64>,
    pub processed_bytes: u64,
    pub total_bytes: Option<u64>,
    pub started: Option<Instant>,
    pub updated: Option<Instant>,
}

impl Progress {
    // 普通复制一次写入, 可选校验两次读取. 逐根提交时总进度不随阶段切换回退
    pub fn copy_progress_bytes(&self) -> u64 {
        if self.verify_copy {
            ((self.processed_bytes as u128 + self.verified_bytes as u128) / 3) as u64
        } else {
            self.processed_bytes
        }
    }
}

pub type PathChanges = std::collections::BTreeMap<PathBuf, Option<PathBuf>>;
#[derive(Default)]
struct PathWatch {
    watched: std::collections::BTreeSet<PathBuf>,
    changes: Mutex<PathChanges>,
}

type ProgressObserver = dyn Fn(&Progress) + Send + Sync;

pub struct TaskControl {
    pub(super) history: Mutex<super::UndoBatch>,
    progress: Mutex<Progress>,
    pub(super) cancelled: std::sync::Arc<AtomicBool>,
    pub(super) duplicate: AtomicBool,
    paused: AtomicBool,
    pause_epoch: std::sync::atomic::AtomicUsize,
    pause_guard: Mutex<Option<Instant>>,
    resume: std::sync::Condvar,
    observer: Option<Box<ProgressObserver>>,
    watch: std::sync::OnceLock<PathWatch>,
    queued: std::sync::OnceLock<Vec<xfm_platform::FileStamp>>,
    expected: std::sync::OnceLock<Vec<xfm_platform::FileId>>,
    skipped_roots: Mutex<Vec<usize>>,
    // 仅前台任务按需采集, 不把路径放入频繁克隆的进度
    review: std::sync::OnceLock<Mutex<SkippedItems>>,
}

#[derive(Default)]
struct SkippedItems {
    items: Vec<(PathBuf, PathBuf)>,
    bytes: usize,
    omitted: usize,
}

#[test]
fn preview_of_skips_is_opt_in_bounded_and_drained() {
    let control = TaskControl::default();
    let src = Path::new("folder/entry");
    let dest = Path::new("target/entry");
    control.record_skip(src, dest);
    assert_eq!(control.take_review(), Default::default());
    control.enable_review();
    control.record_skip(Path::new(&"x".repeat(128 * 1024)), dest);
    for _ in 0..513 {
        control.record_skip(src, dest)
    }
    let (paths, lost) = control.take_review();
    assert_eq!(paths.len(), 512);
    assert_eq!(lost, 2);
    assert_eq!(paths[0], (src.into(), dest.into()));
    assert_eq!(control.take_review(), Default::default());
}

impl TaskControl {
    pub(crate) fn enable_review(&self) {
        self.review.get_or_init(Default::default);
    }

    pub(super) fn record_skip(&self, source: &Path, target: &Path) {
        let Some(slot) = self.review.get() else {
            return;
        };
        let Ok(mut log) = slot.lock() else { return };
        let size = source
            .as_os_str()
            .len()
            .saturating_add(target.as_os_str().len());
        if log.items.len() >= 512 || size > (128 * 1024usize).saturating_sub(log.bytes) {
            log.omitted += 1;
            return;
        }
        log.bytes += size;
        log.items.push((source.to_owned(), target.to_owned()));
    }

    pub(crate) fn take_review(&self) -> (Vec<(PathBuf, PathBuf)>, usize) {
        let Some(mut slot) = self.review.get().and_then(|m| m.lock().ok()) else {
            return Default::default();
        };
        let items = std::mem::take(&mut *slot);
        (items.items, items.omitted)
    }
}

impl Default for TaskControl {
    fn default() -> Self {
        Self {
            progress: Mutex::new(Progress::default()),
            cancelled: Default::default(),
            duplicate: Default::default(),
            paused: Default::default(),
            pause_epoch: Default::default(),
            pause_guard: Default::default(),
            resume: Default::default(),
            observer: None,
            watch: Default::default(),
            queued: Default::default(),
            expected: Default::default(),
            skipped_roots: Default::default(),
            review: Default::default(),
            history: Default::default(),
        }
    }
}

#[cfg(windows)]
fn ordinary_disk_path(path: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::VerbatimDisk(drive) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let mut result = PathBuf::from(format!("{}:\\", char::from(drive)));
    result.push(parts.as_path());
    Some(result)
}

impl TaskControl {
    pub fn enable_copy_verification(&self) {
        self.update(|p| p.verify_copy = true);
    }
    pub fn allow_same_directory_copy(&self) {
        self.duplicate.store(true, Ordering::Relaxed);
    }
    // 文件驿站排队时固定源标识. 结果按输入下标记录, 避免每次读取进度都克隆列表
    pub fn expect_sources(&self, ids: Vec<xfm_platform::FileId>) {
        self.expected.get_or_init(|| ids);
    }
    pub(crate) fn expect_queued_sources(&self, stamps: Vec<xfm_platform::FileStamp>) {
        self.queued.get_or_init(|| stamps);
    }

    pub(super) fn queued_matches(&self, index: usize, stamp: xfm_platform::FileStamp) -> bool {
        self.queued
            .get()
            .is_none_or(|stamps| stamps.get(index) == Some(&stamp))
    }

    pub(super) fn source_matches(&self, index: usize, id: xfm_platform::FileId) -> bool {
        self.expected
            .get()
            .is_none_or(|ids| ids.get(index) == Some(&id))
    }
    pub(super) fn skipped_root(&self, index: usize) {
        if self.expected.get().is_some() {
            self.skipped_roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(index);
        }
    }
    pub fn take_skipped_roots(&self) -> Vec<usize> {
        std::mem::take(
            &mut *self
                .skipped_roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
    // 仅跟踪调用方关心的路径. 跳过, 失败及未提交的项目不会生成记录
    pub fn watch_paths<'a>(&self, paths: impl Iterator<Item = &'a PathBuf>) {
        let watched = paths.cloned().collect::<std::collections::BTreeSet<_>>();
        if !watched.is_empty() {
            self.watch.get_or_init(|| PathWatch {
                watched,
                ..Default::default()
            });
        }
    }
    pub(super) fn tracking_paths(&self) -> bool {
        self.watch.get().is_some()
    }
    pub(super) fn committed(&self, from: &Path, destination: impl FnOnce() -> Option<PathBuf>) {
        let Some(watch) = self.watch.get() else {
            return;
        };
        use std::ops::Bound::*;
        let tracked = |path: &Path| {
            watch
                .watched
                .range::<Path, _>((Included(path), Unbounded))
                .next()
                .is_some_and(|p| p.starts_with(path))
        };
        let exact = tracked(from);
        #[cfg(windows)]
        // 只为标签和最近文件补齐普通盘符路径, 不修改实际操作路径或撤销凭据
        let alias = ordinary_disk_path(from).filter(|path| tracked(path));
        #[cfg(not(windows))]
        let alias: Option<PathBuf> = None;
        if !exact && alias.is_none() {
            return;
        }
        let to = destination();
        let mut changes = watch
            .changes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(windows)]
        if let Some(path) = alias {
            let target = to
                .as_ref()
                .map(|dest| ordinary_disk_path(dest).unwrap_or_else(|| dest.clone()));
            changes.insert(path, target);
        }
        if exact {
            changes.insert(from.to_owned(), to);
        }
    }
    pub fn take_changes(&self) -> PathChanges {
        self.watch
            .get()
            .map(|watch| {
                std::mem::take(
                    &mut *watch
                        .changes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                )
            })
            .unwrap_or_default()
    }
    pub fn with_observer(observer: impl Fn(&Progress) + Send + Sync + 'static) -> Self {
        Self {
            observer: Some(Box::new(observer)),
            ..Self::default()
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.pause(false);
    }

    pub fn pause(&self, value: bool) {
        let mut guard = self
            .pause_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let paused = value && !self.cancelled.load(Ordering::Acquire);
        if paused {
            self.pause_epoch.fetch_add(1, Ordering::Release);
            guard.get_or_insert_with(Instant::now);
        } else if let Some(since) = guard.take() {
            let mut progress = self
                .progress
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(start) = &mut progress.started {
                *start += since.max(*start).elapsed();
            }
            progress.updated = Some(Instant::now());
        }
        self.paused.store(paused, Ordering::Release);
        if !paused {
            self.resume.notify_all();
        }
    }

    pub(super) fn pause_epoch(&self) -> usize {
        self.pause_epoch.load(Ordering::Acquire)
    }

    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(super) fn check(&self, path: &Path) -> Result<()> {
        self.check_until(path, || false)
    }

    pub(super) fn check_batch(
        &self,
        path: &Path,
        failure: &std::sync::OnceLock<OperationError>,
    ) -> Result<()> {
        self.check_until(path, || failure.get().is_some())
    }
    fn check_until(&self, path: &Path, stop: impl Fn() -> bool) -> Result<()> {
        if self.paused.load(Ordering::Acquire) {
            let guard = self
                .pause_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            drop(
                self.resume
                    .wait_while(guard, |_| self.paused.load(Ordering::Acquire) && !stop())
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
        self.check_cancelled(path)
    }

    // 完成最后一次身份检查后不能再等待暂停, 否则恢复时检查结果可能已失效
    pub(super) fn check_cancelled(&self, path: &Path) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(OperationError::cancelled(path))
        } else {
            Ok(())
        }
    }

    pub(super) fn update(&self, change: impl FnOnce(&mut Progress)) {
        let snapshot = {
            let mut progress = self
                .progress
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            change(&mut progress);
            progress.updated = Some(Instant::now());
            self.observer.as_ref().map(|_| progress.clone())
        };
        if let Some((observer, snapshot)) = self.observer.as_ref().zip(snapshot.as_ref()) {
            observer(snapshot);
        }
    }
}
