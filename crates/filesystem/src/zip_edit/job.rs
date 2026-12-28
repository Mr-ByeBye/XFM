//! 每次后台请求持有独立进度. 取消和跨入不可中断的提交区在同一把短锁下裁决
use super::*;
use std::sync::Mutex;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Checking,
    Importing,
    Writing,
    Verifying,
    Rechecking,
    Publishing,
    Finalizing,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Snapshot {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub space: Option<(u64, u64)>,
    pub cancelled: bool,
    pub committing: bool,
}
#[derive(Default)]
pub struct Progress {
    pub(super) stop: AtomicBool,
    state: Mutex<Snapshot>,
}
impl Progress {
    fn state(&self) -> std::sync::MutexGuard<'_, Snapshot> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn snapshot(&self) -> Snapshot {
        *self.state()
    }
    pub fn cancel(&self) {
        let mut s = self.state();
        if !s.committing {
            s.cancelled = true;
            self.stop.store(true, Ordering::Release);
        }
    }
    pub(super) fn stage(&self, phase: Phase, total: u64) {
        let mut s = self.state();
        s.phase = phase;
        s.total = total;
        s.done = 0;
    }
    pub(super) fn advance(&self, bytes: u64) {
        let mut s = self.state();
        s.done = s.done.saturating_add(bytes);
    }
    pub(super) fn commit(&self, stop: &AtomicBool) -> io::Result<()> {
        let mut s = self.state();
        if s.cancelled || stop.load(Ordering::Acquire) {
            return Err(Interrupted.into());
        }
        s.committing = true;
        s.phase = Phase::Publishing;
        s.total = 0;
        s.done = 0;
        Ok(())
    }
    pub(super) fn check_space(&self, required: u64, available: u64) -> io::Result<()> {
        self.state().space = Some((required, available));
        if required > available {
            return Err(StorageFull.into());
        }
        Ok(())
    }
}

pub(super) struct Target<'a> {
    pub profile: &'a Path,
    pub free: u64,
    pub mode: xfm_core::ZipSaveMode,
}

impl Plan {
    pub fn save_task(
        &self,
        copy: Option<&Path>,
        platform: &dyn xfm_platform::Platform,
        profile: &Path,
        mode: xfm_core::ZipSaveMode,
        progress: &Progress,
    ) -> io::Result<Self> {
        if copy == Some(self.path.as_path()) {
            return Err(AlreadyExists.into());
        }
        let dest = copy.unwrap_or(&self.path);
        let parent = dest.parent().ok_or(InvalidInput)?;
        if platform.preview_summary_access(parent) != xfm_platform::PreviewAccess::Local {
            return Err(io::Error::other(xfm_core::tr("请选择本地磁盘上的文件夹")));
        }
        check(&self.items)?;
        let free = platform
            .file_ops()
            .and_then(|ops| ops.available_bytes(parent))
            .ok_or_else(|| io::Error::other(xfm_core::tr("无法获取目标磁盘可用空间")))?;
        stream::save(
            self,
            dest,
            &progress.stop,
            progress,
            Some(Target {
                profile,
                free,
                mode,
            }),
        )
    }

    // 写入和回读都按实际复制的压缩段(含数据描述符)或导入的原始字节计量
    pub(super) fn budget(&self, archive: &metadata::Archive) -> io::Result<(u64, u64)> {
        let mut work = 0u64;
        let mut required = (8u64 << 20) + 98 + archive.comment.len() as u64;
        for item in &self.items {
            let original = item
                .original
                .map(|i| archive.entries.get(i).ok_or(InvalidData))
                .transpose()?;
            let extra = original.map_or(0, |e| {
                e.local.len() - 30 - e.record.name.len()
                    + e.record.extra.len()
                    + e.record.comment.len()
            });
            // 两个文件头, 两份文件名, 原扩展字段和注释, 为 ZIP64 新字段留余量
            let mut overhead = (30 + 46 + 2 * item.name.len() + extra + 64) as u64;
            if let Some(e) = original {
                overhead += 2 * e.record.name.len().saturating_sub(item.name.len()) as u64;
            }
            let bytes = match &item.source {
                Source::Existing(i) => {
                    let e = archive.entries.get(*i).ok_or(InvalidData)?;
                    e.end - e.start
                }
                Source::Folder(_) => 0,
                Source::Local(..) => {
                    // 不假设新数据可压缩. 为 DEFLATE 最差膨胀和小文件开销留余量
                    overhead = overhead
                        .checked_add(item.size / 8 + 64)
                        .ok_or(FileTooLarge)?;
                    item.size
                }
            };
            work = work.checked_add(bytes).ok_or(FileTooLarge)?;
            required = required
                .checked_add(bytes)
                .and_then(|v| v.checked_add(overhead))
                .ok_or(FileTooLarge)?;
        }
        Ok((work, required))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_and_critical_section_are_mutually_exclusive() {
        let first = Progress::default();
        first.cancel();
        assert_eq!(first.commit(&first.stop).unwrap_err().kind(), Interrupted);
        assert!(!first.snapshot().committing);
        let second = Progress::default();
        second.commit(&second.stop).unwrap();
        second.cancel();
        assert!(!second.stop.load(Ordering::Acquire));
        assert!(second.snapshot().committing);
    }

    #[test]
    fn space_shortage_before_write_preserves_plan_for_a_different_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        let dest = dir.path().join("b.zip");
        let original = super::super::tests::legacy_zip(true);
        fs::write(&path, &original).unwrap();
        let mut plan = Plan::open(path.clone()).unwrap();
        plan.change(Some(0), "修改.docx".into(), None).unwrap();
        let new = dir.path().join("new.txt");
        fs::write(&new, vec![0; 1024 * 1024]).unwrap();
        plan.add_files("", vec![new]).unwrap();
        let run = |output: &Path, free: u64, job: &Progress| {
            stream::save(
                &plan,
                output,
                &job.stop,
                job,
                Some(Target {
                    profile: dir.path(),
                    free,
                    mode: xfm_core::ZipSaveMode::Quick,
                }),
            )
        };
        let task = Progress::default();
        assert_eq!(run(&path, 0, &task).err().unwrap().kind(), StorageFull);
        let (need, free) = task.snapshot().space.unwrap();
        assert!(need >= (8 << 20) + (1 << 20) + (1 << 17));
        assert_eq!(free, 0);
        assert_eq!(
            run(&dest, need - 1, &Progress::default())
                .err()
                .unwrap()
                .kind(),
            StorageFull
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        let task = Progress::default();
        let copy = run(&dest, need, &task).unwrap();
        assert!(task.snapshot().committing);
        assert_eq!(task.snapshot().space, Some((need, need)));
        assert_eq!(copy.items.len(), 2);
        assert_eq!(Plan::open(dest.clone()).unwrap().items[0].name, "修改.docx");
        assert_eq!(plan.changes().len(), 2);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(
            run(&dest, need, &Progress::default()).err().unwrap().kind(),
            AlreadyExists
        );
        assert!(interrupted(dir.path()).unwrap().is_empty());
    }
}
