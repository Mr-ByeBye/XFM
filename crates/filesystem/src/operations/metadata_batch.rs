//! 读取单层文件快照或分组处理兄弟目录.一次只在一个层级分配工作线程.
use super::*;

pub(super) const PARALLEL_MIN: usize = 96;

/// 多个目录合用同一组工作线程.每个分片内部串行递归, 不再创建下一组线程.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scan {
    CopyRoot,
    Ordinary,
    InGroup,
}

pub(super) fn directory_workers(ops: &dyn FileOps, root: &Path, stamps: &[FileStamp]) -> u8 {
    // 限制在支持本地快照且无寻道惩罚的设备.CPU 较少或子目录很少时无需分组.
    if stamps
        .iter()
        .filter(|s| s.kind == ObjectKind::Directory)
        .take(8)
        .count()
        < 8
        || !ops.supports_batch_stamp(root)
        || !ops.supports_parallel_copy(root)
    {
        return 1;
    }
    std::thread::available_parallelism().map_or(1, |n| n.get().min(6) as u8)
}

/// 保留枚举顺序.线程创建失败时由调用者处理对应分片, 退出前收回所有工作线程.
pub(super) fn grouped<'a, T: Sync, R: Send, E: Send>(
    items: &'a [T],
    workers: usize,
    run: impl Fn(&'a [T]) -> std::result::Result<R, E> + Sync,
) -> std::result::Result<Vec<R>, E> {
    let workers = workers.min(items.len());
    if workers <= 1 {
        return Ok(vec![run(items)?]);
    }
    std::thread::scope(|scope| {
        let mut pending = Vec::with_capacity(workers - 1);
        let mut parts = items.chunks(items.len().div_ceil(workers));
        let first = parts.next().unwrap_or_default();
        for part in parts {
            let reader = &run;
            let task = std::thread::Builder::new()
                .name("xfm-directory".into())
                .spawn_scoped(scope, move || reader(part))
                .ok();
            pending.push((part, task));
        }
        let mut result = Vec::with_capacity(workers);
        result.push(run(first)?);
        for (part, task) in pending {
            result.push(match task {
                Some(task) => task
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?,
                None => run(part)?,
            });
        }
        Ok(result)
    })
}

pub(super) fn inspect_many<T: Sync>(
    ops: &dyn FileOps,
    control: &TaskControl,
    dir: &Path,
    items: &[T],
    scan: Scan,
    path: impl Fn(&T) -> &Path + Sync,
) -> Result<Vec<FileStamp>> {
    // 快照查询便宜时, 小目录逐层探测物理介质和启动线程更慢.
    // 缺少快照接口的平台保留原来的句柄读取并发门槛.
    let fast = !items.is_empty() && ops.supports_batch_stamp(dir);
    let threshold = if fast { 256 } else { PARALLEL_MIN };
    let workers =
        if scan != Scan::InGroup && items.len() >= threshold && ops.supports_parallel_copy(dir) {
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(8)
                .min(items.len().div_ceil(32))
        } else {
            1
        };
    let batch = workers > 1 || fast;
    let inspect = |slice: &[T]| -> Result<Vec<FileStamp>> {
        slice
            .iter()
            .map(|item| {
                let p = path(item);
                control.check(p)?;
                let stamp = if batch {
                    ops.batch_stamp(p)
                } else {
                    ops.inspect(p).map(|entry| entry.stamp)
                };
                stamp.at(xfm_core::tr("无法读取源项目"), p)
            })
            .collect()
    };
    if workers == 1 {
        return inspect(items);
    }
    let parts = grouped(items, workers, inspect)?;
    let mut stamps = Vec::with_capacity(items.len());
    for part in parts {
        stamps.extend(part);
    }
    Ok(stamps)
}
