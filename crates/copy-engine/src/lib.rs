//! XFM Copy Engine.此层分配工作和数据区间, 不持有目标命名权.
//! 平台负责句柄与原生 I/O, 文件系统层负责冲突,撤销,复核和发布.
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicUsize, Ordering};

mod extents;
pub use extents::clone_prefix;
mod buffer;
pub use buffer::CopyBuffer;

pub const LARGE_FILE: u64 = 16 * 1024 * 1024;
pub const MIN_FILES: usize = 32;
/// 仅适用于已经确认可以缓存写入的新副本.短批次也能避免逐文件等待刷盘.
pub const MIN_CACHED_FILES: usize = 4;
/// 单批主流总量最多 128 MiB.普通缓存批次只为每个工作线程分配一个缓冲区.
pub const BATCH_COPY_LIMIT: u64 = 128 * 1024;
pub const MAX_PENDING: usize = 1024;
pub const LARGE_WORKERS: usize = 2;
/// 中等文件逐个完整刷盘.多选时单批最多 8 项, 合计主流小于 128 MiB.
pub const MEDIUM_BATCH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSizeClass {
    Small,
    Medium,
    Large,
}

impl FileSizeClass {
    pub fn of(bytes: u64) -> Self {
        if bytes <= 1024 * 1024 {
            Self::Small
        } else if bytes < LARGE_FILE {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

/// 中等文件没有文件内分块线程.纯中等组并行等待各个文件的同步, 混合时给大文件让出带宽.
pub fn medium_workers(count: usize, cores: usize, mixed: bool) -> usize {
    let cap = if mixed { 4 } else { MEDIUM_BATCH };
    count.min(cores.clamp(1, cap))
}

/// 只有暂存目录内的独立文件允许换序.均分为多个区间, 轮流从各段取一项,
/// 降低同一时刻反复创建同一父目录下文件的概率.无需再分配一份任务数组.
#[derive(Clone, Copy, Default)]
pub struct TreeOrder {
    parts: usize,
    width: usize,
    extra: usize,
    from_ends: usize,
}

impl TreeOrder {
    pub fn small_files(files: usize, directories: u64, workers: usize) -> Self {
        let parts = workers.saturating_mul(4);
        if files <= MAX_PENDING || workers < 2 || files < parts || directories < parts as u64 {
            return Self::default();
        }
        Self {
            parts,
            width: files / parts,
            extra: files % parts,
            ..Self::default()
        }
    }

    /// 仅用于暂存目录内已写完的缓存批次.交替释放首尾句柄, 让正序和倒序
    /// 读取都能尽早访问文件.单页小文件实测没有稳定收益, 保持原顺序.
    pub fn cached_close(files: usize, largest: u64) -> Self {
        if !(MIN_FILES..=MAX_PENDING).contains(&files) || largest <= 4096 {
            return Self::default();
        }
        Self {
            from_ends: files,
            ..Self::default()
        }
    }

    /// 末轮只剩前 extra 段还有文件.调用方传入 0..files 内的调度序号.
    pub fn index(self, position: usize) -> usize {
        if self.from_ends != 0 {
            let offset = position / 2;
            return if position.is_multiple_of(2) {
                offset
            } else {
                self.from_ends - 1 - offset
            };
        }
        if self.parts == 0 {
            return position;
        }
        let part = position % self.parts;
        part * self.width + part.min(self.extra) + position / self.parts
    }
}

pub type WorkerSetup = Box<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmallPlan {
    /// 成组写入, 然后复核和关闭.
    Batch,
    /// 多批或混合目录逐项交给平台, 限制长期占用的句柄数.
    Streaming { workers: usize },
}

/// 仅在调用方已确认两端介质和目标安全条件后选择缓存写入的调度方式.
pub fn cached_plan(files: usize, largest: u64, mixed: bool, cores: usize) -> SmallPlan {
    if !mixed && files <= MAX_PENDING && largest <= BATCH_COPY_LIMIT {
        SmallPlan::Batch
    } else {
        SmallPlan::Streaming {
            workers: cores.clamp(1, 6).min(files),
        }
    }
}

/// 只对成批的中等大小文件尝试扩宽.小文件的创建和关闭竞争目录锁,
/// 混合批次还要给大文件留出并发空间.平台须确认能安排同组的 8 个物理核心.
pub fn streaming_workers(
    baseline: usize,
    cores: usize,
    mixed: bool,
    mut sizes: impl ExactSizeIterator<Item = u64>,
    setup: impl Fn(usize) -> Option<WorkerSetup>,
) -> (usize, Option<WorkerSetup>) {
    const WIDE: usize = 8;
    if !mixed
        && cores >= WIDE
        && sizes.len() >= 512
        && sizes.all(|n| (256 * 1024..=1024 * 1024).contains(&n))
        && let Some(init) = setup(WIDE)
    {
        return (WIDE, Some(init));
    }
    (baseline, setup(baseline))
}

/// 共享游标避免先把每个文件装进跨线程消息队列.返回 false 后该线程立刻退出,
/// 组间停止信号由调用者共享, 以便同时中断仍在进行的大文件进度回调.
pub fn dispatch(
    files: usize,
    workers: usize,
    setup: Option<&WorkerSetup>,
    execute: impl Fn(usize, &mut CopyBuffer) -> bool + Sync,
) {
    if files == 0 {
        return;
    }
    let workers = workers.max(1).min(files);
    let next = AtomicUsize::new(0);
    let run = || {
        let mut buffer = CopyBuffer::default();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= files || !execute(i, &mut buffer) {
                break;
            }
        }
    };
    std::thread::scope(|scope| {
        // 有调度提示时全部使用新线程.没有提示时让调用线程也承担一份工作.
        let existing = usize::from(setup.is_none());
        for _ in existing..workers {
            if std::thread::Builder::new()
                .name("xfm-copy".into())
                .spawn_scoped(scope, || {
                    if let Some(init) = setup {
                        init();
                    }
                    run();
                })
                .is_err()
            {
                // 线程资源不足时继续由调用者和已启动线程完成, 调用线程永远不应用提示.
                run();
                return;
            }
        }
        if setup.is_none() {
            run();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_groups_keep_the_cache_limit_and_bound_medium_jobs() {
        assert_eq!(FileSizeClass::of(1024 * 1024), FileSizeClass::Small);
        assert_eq!(FileSizeClass::of(1024 * 1024 + 1), FileSizeClass::Medium);
        assert_eq!(FileSizeClass::of(LARGE_FILE - 1), FileSizeClass::Medium);
        assert_eq!(FileSizeClass::of(LARGE_FILE), FileSizeClass::Large);
        assert_eq!(FileSizeClass::of(u64::MAX), FileSizeClass::Large);
        assert_eq!(medium_workers(0, 4, false), 0);
        assert_eq!(medium_workers(1000, 32, false), 8);
        assert_eq!(medium_workers(1000, 32, true), 4);
        assert_eq!(medium_workers(2, 32, true), 2);
        assert_eq!(medium_workers(8, 1, false), 1);
    }

    #[test]
    fn cached_close_pairs_both_ends_and_visits_the_middle_once() {
        for files in MIN_FILES..=MAX_PENDING {
            let order = TreeOrder::cached_close(files, 65536);
            let mut remaining = 0..files;
            for i in 0..files {
                let expected = if i.is_multiple_of(2) {
                    remaining.next()
                } else {
                    remaining.next_back()
                };
                assert_eq!(Some(order.index(i)), expected);
            }
        }
        for (files, bytes) in [(31, 65536), (1000, 4096), (MAX_PENDING + 1, 65536)] {
            let order = TreeOrder::cached_close(files, bytes);
            assert!((0..files).all(|i| order.index(i) == i));
        }
    }

    #[test]
    fn interleaving_visits_every_item_once_including_short_tails() {
        for workers in 2..=8 {
            for files in 4992..=5024 {
                let order = TreeOrder::small_files(files, 100, workers);
                assert!(order.index(1) > 1);
                let mut indexes: Vec<_> = (0..files).map(|i| order.index(i)).collect();
                indexes.sort_unstable();
                assert!(indexes.into_iter().eq(0..files));
            }
        }
        for (files, folders, workers) in [(5000, 1, 6), (5000, 100, 1), (1024, 100, 6)] {
            let order = TreeOrder::small_files(files, folders, workers);
            assert!((0..files).all(|i| order.index(i) == i));
        }
    }

    #[test]
    fn batches_are_bounded_even_for_mixed_directories() {
        assert_eq!(
            cached_plan(MAX_PENDING, BATCH_COPY_LIMIT, false, 32),
            SmallPlan::Batch
        );
        for (files, size, mix) in [
            (MAX_PENDING + 1, 1, false),
            (32, BATCH_COPY_LIMIT + 1, false),
            (32, 1, true),
        ] {
            assert_eq!(
                cached_plan(files, size, mix, 32),
                SmallPlan::Streaming { workers: 6 }
            );
            assert_eq!(
                cached_plan(files, size, mix, 1),
                SmallPlan::Streaming { workers: 1 }
            );
        }
    }
    #[test]
    fn wider_streams_require_homogeneous_files_and_enough_cores() {
        const LOW: u64 = 256 * 1024;
        const HIGH: u64 = 1024 * 1024;
        let widths = |n, last, mixed, cores, capacity| {
            let sizes = (0..n).map(|i| if i + 1 == n { last } else { LOW });
            let (count, setup) = streaming_workers(6, cores, mixed, sizes, |width| {
                (width <= capacity).then(|| Box::new(|| {}) as WorkerSetup)
            });
            (count, setup.is_some())
        };
        assert_eq!(widths(512, HIGH, false, 8, 8), (8, true));
        assert_eq!(widths(1000, LOW, false, 32, 8), (8, true));
        assert_eq!(widths(511, LOW, false, 32, 8), (6, true));
        assert_eq!(widths(512, LOW - 1, false, 32, 8), (6, true));
        assert_eq!(widths(512, HIGH + 1, false, 32, 8), (6, true));
        assert_eq!(widths(512, LOW, true, 32, 8), (6, true));
        assert_eq!(widths(512, LOW, false, 7, 8), (6, true));
        assert_eq!(widths(512, LOW, false, 32, 6), (6, true));
        assert_eq!(widths(512, LOW, false, 32, 0), (6, false));
    }
    #[test]
    fn worker_setup_never_runs_on_the_caller_and_each_item_runs_once() {
        let caller = std::thread::current().id();
        let setup: WorkerSetup = Box::new(move || assert_ne!(std::thread::current().id(), caller));
        let seen = [const { AtomicUsize::new(0) }; 4097];
        dispatch(seen.len(), 6, Some(&setup), |i, _| {
            seen[i].fetch_add(1, Ordering::Relaxed);
            true
        });
        assert!(seen.iter().all(|s| s.load(Ordering::Relaxed) == 1));
    }
    #[test]
    fn stop_and_empty_do_not_issue_extra_work() {
        let n = AtomicUsize::new(0);
        dispatch(0, 8, None, |_, _| panic!("empty"));
        dispatch(2048, 4, None, |_, _| {
            n.fetch_add(1, Ordering::Relaxed);
            false
        });
        assert!(n.into_inner() <= 4);
    }
}
