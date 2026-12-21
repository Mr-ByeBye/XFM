use super::*;
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

const MAX_WORKERS: usize = 8;
const MIN_FILES: usize = 128;
const BATCH: usize = 2048;

pub(super) fn worker_count(ops: &dyn FileOps, plan: &DeletePlan) -> usize {
    if plan.mode != DeleteMode::Fast
        || (plan.items.len() < MIN_FILES
            && !plan
                .items
                .iter()
                .any(|(_, s)| s.kind == ObjectKind::Directory))
        || !ops.supports_parallel_delete(&plan.root)
    {
        return 1;
    }
    thread::available_parallelism().map_or(1, |v| v.get().min(MAX_WORKERS))
}

// 保留首个错误, 让其他线程在下一次检查时退出, 不用任务的取消标记掩盖真实错误
#[derive(Default)]
pub(super) struct Stop(OnceLock<OperationError>);
impl Stop {
    pub(super) fn check(&self, control: &TaskControl, path: &Path) -> Result<()> {
        if self.0.get().is_some() {
            return Err(OperationError::at(
                xfm_core::tr("删除已停止"),
                path,
                io::ErrorKind::Interrupted.into(),
            ));
        }
        control.check(path)
    }
}

pub(super) fn parallel<T: Sync>(
    items: &[T],
    workers: usize,
    parent: &Path,
    run: impl Fn(&T, &Stop) -> Result<()> + Sync,
) -> Result<()> {
    let stop = Stop::default();
    let next = AtomicUsize::new(0);
    let worker = || {
        while stop.0.get().is_none() {
            let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            if let Err(error) = run(item, &stop) {
                let _ = stop.0.set(error);
                break;
            }
        }
    };
    // 当前文件任务也承担一份工作, 子树内不再创建线程
    thread::scope(|scope| {
        for _ in 1..workers.min(items.len()) {
            if let Err(error) = thread::Builder::new().spawn_scoped(scope, worker) {
                let _ = stop.0.set(OperationError::at(
                    xfm_core::tr("无法启动删除线程"),
                    parent,
                    error,
                ));
                break;
            }
        }
        worker();
    });
    stop.0.into_inner().map_or(Ok(()), Err)
}

pub(super) fn remove(
    ops: &dyn FileOps,
    parent: &fs::File,
    path: &Path,
    expected: FileStamp,
    control: &TaskControl,
    workers: usize,
) -> Result<()> {
    // 常见的多层外包装目录也应在第一个分叉处并行, 向下时始终持有祖先句柄
    let mut parents: Vec<(PathBuf, FileStamp, fs::File)> = Vec::new();
    let mut current = path.to_owned();
    let mut stamp = expected;
    loop {
        control.check(&current)?;
        let owner = parents.last().map_or(parent, |f| &f.2);
        let guard = guard_tree(ops, owner, &current, stamp)?;
        let next = remove_children(ops, &guard, &current, control, workers)?;
        parents.push((current, stamp, guard));
        let Some((child, expected)) = next else { break };
        current = child;
        stamp = expected;
    }
    while let Some((dir, stamp, guard)) = parents.pop() {
        control.check(&dir)?;
        drop(guard);
        let owner = parents.last().map_or(parent, |f| &f.2);
        ops.remove_child(owner, &dir, stamp)
            .at(xfm_core::tr("快速删除失败"), &dir)?;
    }
    Ok(())
}

fn remove_children(
    ops: &dyn FileOps,
    guard: &fs::File,
    path: &Path,
    control: &TaskControl,
    workers: usize,
) -> Result<Option<(PathBuf, FileStamp)>> {
    let mut entries = fs::read_dir(path).at(xfm_core::tr("无法读取目录"), path)?;
    let mut batch = Vec::new();
    loop {
        batch.clear();
        let mut dirs = 0;
        for entry in entries.by_ref().take(BATCH) {
            control.check(path)?;
            let entry = entry.at(xfm_core::tr("无法读取子项"), path)?;
            dirs += usize::from(
                entry
                    .file_type()
                    .at(xfm_core::tr("无法读取类型"), path)?
                    .is_dir(),
            );
            batch.push(entry.path());
        }
        if batch.is_empty() {
            return Ok(None);
        }
        if batch.len() == 1 && dirs == 1 {
            let child = &batch[0];
            let stamp = ops
                .inspect(child)
                .at(xfm_core::tr("无法检查子项"), child)?
                .stamp;
            if stamp.kind == ObjectKind::Directory {
                return Ok(Some((child.clone(), stamp)));
            }
        }
        let limit = if batch.len() >= MIN_FILES {
            workers
        } else {
            dirs.max(1).min(workers)
        };
        parallel(&batch, limit, path, |child, stop| {
            stop.check(control, child)?;
            let stamp = ops
                .inspect(child)
                .at(xfm_core::tr("无法检查子项"), child)?
                .stamp;
            stop.check(control, child)?;
            if stamp.kind == ObjectKind::Directory {
                remove_tree(ops, guard, child, stamp, |p| stop.check(control, p))
            } else {
                ops.remove_child(guard, child, stamp)
                    .at(xfm_core::tr("快速删除失败"), child)
            }
        })?;
    }
}
