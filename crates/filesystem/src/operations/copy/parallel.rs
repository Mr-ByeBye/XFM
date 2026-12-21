//! 工作线程准备副本, 冲突,撤销和最终提交仍由队列线程依次处理.
use super::*;
mod reserved;
mod writers;
use std::sync::OnceLock;
use xfm_copy_engine::{
    FileSizeClass, LARGE_FILE as LARGE, LARGE_WORKERS, MAX_PENDING, MEDIUM_BATCH, MIN_CACHED_FILES,
    MIN_FILES, SmallPlan, TreeOrder, WorkerSetup, medium_workers,
};
// 刷盘期间不占用计算核心.单卷最多两个等待中的 I/O / 逻辑核,防止线程随文件数增加.
const MAX_LANES: usize = 48;
pub(super) const BATCH: usize = 512;

// Windows 文件属性白名单: HIDDEN, SYSTEM, ARCHIVE, NORMAL, NOT_CONTENT_INDEXED
const PLAIN_ATTRIBUTES: u32 = 0x02 | 0x04 | 0x20 | 0x80 | 0x2000;
pub(super) fn ordinary(node: &Node) -> bool {
    node.stamp.kind == ObjectKind::File && node.stamp.attributes & !PLAIN_ATTRIBUTES == 0
}

pub(super) fn native_file(
    ops: &dyn FileOps,
    control: &TaskControl,
    node: &Node,
    out: &Path,
    group: Option<&OnceLock<OperationError>>,
) -> Result<()> {
    let ready = || match group {
        Some(failure) => {
            control.check_batch(&node.source, failure).is_ok() && failure.get().is_none()
        }
        None => control.check(&node.source).is_ok(),
    };
    let mut seen = 0;
    let mut progress = |total: u64| {
        if !ready() {
            return false;
        }
        // 额外数据流及重复通知不计入主文件总量.
        let next = total.min(node.bytes);
        if next > seen {
            control.update(|p| {
                p.processed_bytes += next - seen;
                if p.current.as_ref() != Some(&node.source) {
                    p.current = Some(node.source.clone());
                }
            });
            seen = next;
            return ready();
        }
        true
    };
    let pending = ops.begin_copy(&node.source, node.stamp, out, Some(&mut progress));
    control.check_cancelled(&node.source)?;
    let pending = pending.at(xfm_core::tr("无法写入复制文件"), out)?;
    control.update(|p| {
        if group.is_none() {
            p.phase = TransferPhase::Flushing;
        }
        p.processed_bytes += node.bytes - seen;
    });
    control.check_cancelled(&node.source)?;
    pending
        .finish(ops, node.stamp)
        .at(xfm_core::tr("无法刷写临时文件"), out)?;
    control.check_cancelled(&node.source)?;
    control.update(|p| {
        if group.is_none() {
            p.phase = TransferPhase::Copying;
        } else {
            p.staged_files += 1;
        }
    });
    Ok(())
}

struct Job<'a> {
    node: &'a Node,
    out: PathBuf,
}

fn large_workers(ops: &dyn FileOps, jobs: &[Job<'_>]) -> usize {
    let count = jobs.len().min(LARGE_WORKERS);
    if count < 2 {
        return count;
    }
    // 同一暂存树或同一多选批次共享目标卷.用最小文件判断整组是否达到阈值,
    // 只查询一次设备.卷号相等仅作为并发提示, 每个文件仍独立检查来源和目标.
    let first = &jobs[0];
    let mut smallest = first.node.bytes;
    for job in &jobs[1..] {
        if job.node.stamp.id.0 != first.node.stamp.id.0 {
            return count;
        }
        smallest = smallest.min(job.node.bytes);
    }
    if ops.prefers_one_large_file(&first.node.source, &first.out, smallest) {
        1
    } else {
        count
    }
}

// 多选已按大小分组.暂存树中必须先排大文件, 再排中等文件.两组共享停止信号,
// 互不占用对方的工作线程, 每个文件都要完成同步和源复核.
fn stage_synced(
    ops: &dyn FileOps,
    control: &TaskControl,
    jobs: &[Job<'_>],
    failure: &OnceLock<OperationError>,
) {
    let split = jobs.partition_point(|job| job.node.bytes >= LARGE);
    let (large, medium) = jobs.split_at(split);
    debug_assert!(large.iter().all(|job| job.node.bytes >= LARGE));
    debug_assert!(
        medium
            .iter()
            .all(|job| FileSizeClass::of(job.node.bytes) == FileSizeClass::Medium)
    );
    let run = |files: &[Job<'_>], count| {
        work_group(
            files,
            control,
            count,
            failure,
            None,
            TreeOrder::default(),
            |_, job, stop, _| native_file(ops, control, job.node, &job.out, Some(stop)),
        );
    };
    let run_large = || run(large, large_workers(ops, large));
    if medium.is_empty() {
        run_large();
        return;
    }
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let workers = medium_workers(medium.len(), cores, !large.is_empty());
    std::thread::scope(|scope| {
        if !large.is_empty()
            && std::thread::Builder::new()
                .name("xfm-chunked-copy".into())
                .spawn_scoped(scope, run_large)
                .is_err()
        {
            run_large();
        }
        run(medium, workers);
    });
}

fn stage_batch(ops: &dyn FileOps, control: &TaskControl, jobs: &[Job<'_>]) -> Result<()> {
    if jobs.is_empty() {
        return Ok(());
    }
    if FileSizeClass::of(jobs[0].node.bytes) != FileSizeClass::Small {
        let failure = OnceLock::new();
        stage_synced(ops, control, jobs, &failure);
        return failure.into_inner().map_or(Ok(()), Err);
    }
    if jobs.len() >= MIN_FILES
        && jobs
            .iter()
            .all(|job| job.node.bytes <= xfm_platform::BATCH_COPY_LIMIT)
    {
        return small_batch(ops, control, jobs, None);
    }
    let count = std::thread::available_parallelism()
        .map_or(1, |cores| cores.get().saturating_mul(2))
        .min(MAX_LANES)
        .min(jobs.len().div_ceil(8));
    let writers = writers::Writers::new(count);
    run_jobs(jobs, control, count, None, |_, job, failure, _| {
        let path = &job.node.source;
        let Some((started, pending)) = writers.write(|| {
            if failure.get().is_some() {
                return Ok(None);
            }
            control.check_batch(path, failure)?;
            if failure.get().is_some() {
                return Ok(None);
            }
            let start = std::time::Instant::now();
            let file = ops
                .begin_copy(path, job.node.stamp, &job.out, None)
                .at(xfm_core::tr("无法写入复制文件"), path)?;
            Ok(Some((start, file)))
        })?
        else {
            return Ok(());
        };
        let write = started.elapsed();
        control.check_cancelled(path)?;
        pending
            .finish(ops, job.node.stamp)
            .at(xfm_core::tr("无法刷写临时文件"), &job.out)?;
        writers.observe(write, started.elapsed());
        control.check_cancelled(path)?;
        control.update(|p| {
            p.processed_bytes += job.node.bytes;
            p.current = Some(path.clone());
            p.staged_files += 1;
        });
        Ok(())
    })
}

fn run_jobs(
    jobs: &[Job<'_>],
    control: &TaskControl,
    count: usize,
    setup: Option<&WorkerSetup>,
    work: impl Fn(
        usize,
        &Job<'_>,
        &OnceLock<OperationError>,
        &mut xfm_copy_engine::CopyBuffer,
    ) -> Result<()>
    + Sync,
) -> Result<()> {
    let failure = OnceLock::new();
    work_group(
        jobs,
        control,
        count,
        &failure,
        setup,
        TreeOrder::default(),
        work,
    );
    failure.into_inner().map_or(Ok(()), Err)
}

fn work_group(
    jobs: &[Job<'_>],
    control: &TaskControl,
    count: usize,
    failure: &OnceLock<OperationError>,
    setup: Option<&WorkerSetup>,
    order: TreeOrder,
    work: impl Fn(
        usize,
        &Job<'_>,
        &OnceLock<OperationError>,
        &mut xfm_copy_engine::CopyBuffer,
    ) -> Result<()>
    + Sync,
) {
    xfm_copy_engine::dispatch(jobs.len(), count, setup, |index, buffer| {
        if failure.get().is_some() {
            return false;
        }
        let index = order.index(index);
        let job = &jobs[index];
        let path = &job.node.source;
        let staged = control.check_batch(path, failure).and_then(|()| {
            if failure.get().is_some() {
                return Ok(());
            }
            work(index, job, failure, buffer)
        });
        if let Err(err) = staged {
            failure.get_or_init(|| err);
            // 另一个工作线程可能已进入暂停, 错误退出前必须唤醒它.
            control.pause(false);
            return false;
        }
        true
    });
}

// 大小文件共享第一个错误及暂停,取消状态.任何错误都会阻止整个暂存目录发布.
// 混合复制时, 每个小文件工作线程只保留当前文件的句柄, 大文件沿用独立分块及完整同步.
fn stage_cached(
    ops: &dyn FileOps,
    control: &TaskControl,
    synced: &[Job<'_>],
    small: &[Job<'_>],
    directories: u64,
    staged_tree: Option<(&Path, u64)>,
) -> Result<()> {
    // 单批小文件保留分组写入和关闭.实测逐文件解除关闭删除会拖慢副本首次打开.
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let largest = small.iter().map(|job| job.node.bytes).max().unwrap_or(0);
    let plan = xfm_copy_engine::cached_plan(small.len(), largest, !synced.is_empty(), cores);
    // 多页文件集中保留再关闭上千对句柄会产生明显停顿.受保护的新目录
    // 可以让各工作线程独立收尾, 不必等到恰好超过单批的数量或大小上限.
    if synced.is_empty()
        && let Some((root, volume)) = staged_tree
        && (matches!(plan, SmallPlan::Streaming { .. })
            || (small.len() >= MIN_FILES && largest > 4096))
        && reserved::stage_tree(ops, control, root, volume, small)?
    {
        return Ok(());
    }
    let SmallPlan::Streaming { workers: count } = plan else {
        let order = TreeOrder::cached_close(small.len(), largest);
        return small_batch(ops, control, small, Some(order));
    };
    let (count, setup) = xfm_copy_engine::streaming_workers(
        count,
        cores,
        !synced.is_empty(),
        small.iter().map(|job| job.node.bytes),
        |workers| ops.copy_worker_setup(workers),
    );
    let failure = OnceLock::new();
    let order = if synced.is_empty() && largest <= xfm_platform::BATCH_COPY_LIMIT {
        TreeOrder::small_files(small.len(), directories, count)
    } else {
        TreeOrder::default()
    };
    let copy_synced = || stage_synced(ops, control, synced, &failure);
    std::thread::scope(|scope| {
        if !synced.is_empty()
            && std::thread::Builder::new()
                .name("xfm-synced-copy".into())
                .spawn_scoped(scope, copy_synced)
                .is_err()
        {
            copy_synced();
        }
        work_group(
            small,
            control,
            count,
            &failure,
            setup.as_ref(),
            order,
            |_, job, _, _| {
                let path = &job.node.source;
                ops.copy_cached(path, job.node.stamp, &job.out)
                    .at(xfm_core::tr("无法写入复制文件"), path)?;
                control.check_cancelled(path)?;
                control.update(|p| {
                    p.processed_bytes += job.node.bytes;
                    p.current = Some(path.clone());
                    p.staged_files += 1;
                });
                Ok(())
            },
        );
    });
    failure.into_inner().map_or(Ok(()), Err)
}

// 最多 1024 对句柄.单批主流总量最多 128 MiB.
// 要求完整同步时等全组刷盘结束再关闭, 缓存模式在关闭前复核源.
fn small_batch(
    ops: &dyn FileOps,
    control: &TaskControl,
    jobs: &[Job<'_>],
    cached_close: Option<TreeOrder>,
) -> Result<()> {
    let cached = cached_close.is_some();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    for group in jobs.chunks(MAX_PENDING) {
        let writers = cores.min(8).min(group.len());
        let setup = if cached {
            ops.copy_worker_setup(writers)
        } else {
            None
        };
        let pending: Vec<_> = (0..group.len()).map(|_| OnceLock::new()).collect();
        let missing = || io::Error::from(io::ErrorKind::InvalidData);
        run_jobs(
            group,
            control,
            writers,
            setup.as_ref(),
            |i, job, _, buffer| {
                let path = &job.node.source;
                let file = if cached {
                    ops.begin_cached_batch_file(path, job.node.stamp, &job.out, buffer)
                } else {
                    ops.begin_copy(path, job.node.stamp, &job.out, None)
                }
                .at(xfm_core::tr("无法写入复制文件"), path)?;
                pending[i]
                    .set(file)
                    .map_err(|_| missing())
                    .at(xfm_core::tr("无法写入复制文件"), path)
            },
        )?;
        if !cached {
            run_jobs(group, control, writers, None, |i, job, _, _| {
                pending[i]
                    .get()
                    .ok_or_else(missing)
                    .and_then(|file| ops.prepare_batch_flush(&file.output))
                    .at(xfm_core::tr("无法刷写临时文件"), &job.out)
            })?;
            let flushers = cores.saturating_mul(2).min(64).min(group.len().div_ceil(8));
            run_jobs(group, control, flushers, None, |i, job, _, _| {
                pending[i]
                    .get()
                    .ok_or_else(missing)
                    .and_then(|file| file.flush_checked(ops, job.node.stamp))
                    .at(xfm_core::tr("无法刷写临时文件"), &job.out)
            })?;
        }
        let closing: Vec<_> = pending
            .into_iter()
            .map(|entry| std::sync::Mutex::new(entry.into_inner()))
            .collect();
        let closers = if cached { writers.min(6) } else { writers };
        // 只给复核和关闭阶段换序.work_group 统一映射下标, 确保句柄,源快照,
        // 取消检查和进度始终对应同一个文件.整组成功后才允许提交.
        let failure = OnceLock::new();
        work_group(
            group,
            control,
            closers,
            &failure,
            setup.as_ref(),
            cached_close.unwrap_or_default(),
            |i, job, _, _| {
                let file = closing[i]
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                if cached {
                    file.as_ref()
                        .ok_or_else(missing)
                        .and_then(|f| f.verify_source(ops, job.node.stamp))
                        .at(xfm_core::tr("源文件已改变"), &job.node.source)?;
                }
                drop(file);
                control.check_cancelled(&job.node.source)?;
                control.update(|p| {
                    p.processed_bytes += job.node.bytes;
                    p.current = Some(job.node.source.clone());
                    p.staged_files += 1;
                });
                Ok(())
            },
        );
        if let Some(error) = failure.into_inner() {
            return Err(error);
        }
    }
    Ok(())
}

impl<F: FnMut(&Conflict) -> Answer> Copier<'_, F> {
    // 多选根文件合用一个暂存目录.不同源目录,原地复制和已有冲突仍逐项询问.
    pub(super) fn roots(
        &mut self,
        nodes: &[(usize, Node)],
        parent: &CheckedDirectory,
    ) -> Result<bool> {
        let Some((_, first)) = nodes.first() else {
            return Ok(false);
        };
        let class = FileSizeClass::of(first.bytes);
        let small = class == FileSizeClass::Small;
        if nodes.len() < if small { MIN_CACHED_FILES } else { 2 } {
            return Ok(false);
        }
        let Some(base) = first.source.parent() else {
            return Ok(false);
        };
        // 同卷多选的小文件共享一个同步点.每项仍按原顺序核对,提交并登记撤销.
        let mut clones = if small && self.ops.clone_candidate(first.stamp) {
            self.ops
                .clone_batch(&parent.path, parent.id.0)
                .map(Staging::Clone)
        } else {
            None
        };
        if clones.is_none()
            && (!self.ops.supports_parallel_copy(base)
                || !self.ops.supports_parallel_copy(&parent.path))
        {
            return Ok(false);
        }
        let cache = clones.is_none()
            && small
            && self.ops.supports_cached_copy(base)
            && self.ops.supports_cached_copy(&parent.path);
        if small && !cache && clones.is_none() && nodes.len() < MIN_FILES {
            return Ok(false);
        }
        // 校验开启时仍可并行暂存, 但不能使用直接预留最终名称的提交路径
        let guard = if cache && !self.verify_copy {
            self.ops.guard_copy_destination(&parent.path)
        } else {
            None
        };
        // 新名称在提交前不可打开.沿用单批 128 MiB 的主数据上限.
        let width = if class == FileSizeClass::Large {
            LARGE_WORKERS
        } else if class == FileSizeClass::Medium {
            MEDIUM_BATCH
        } else if guard.is_some() || clones.is_some() {
            let max = nodes.iter().map(|(_, n)| n.bytes).max().unwrap_or(0).max(1);
            BATCH
                .min((xfm_platform::BATCH_COPY_LIMIT * MAX_PENDING as u64 / max) as usize)
                .max(1)
        } else {
            BATCH
        };
        for chunk in nodes.chunks(width) {
            self.control.check(&parent.path)?;
            parent.check(self.ops)?;
            for (_, node) in chunk {
                validate_component(node.name()).at(xfm_core::tr("目标名称无效"), &node.source)?;
            }
            let needed = chunk.iter().map(|(_, n)| n.bytes).sum();
            if self.available.is_some_and(|v| v < needed) {
                self.available = self.ops.available_bytes(&parent.path);
                check_space(&parent.path, needed, self.available)?;
            }
            if let Some(guard) = &guard {
                let dir = self
                    .ops
                    .inspect_open_file(guard)
                    .at(xfm_core::tr("目标目录已改变"), &parent.path)?
                    .stamp;
                if dir.kind != ObjectKind::Directory || dir.id != parent.id {
                    return Err(changed(xfm_core::tr("目标目录已改变"), &parent.path));
                }
                if reserved::copy(self.ops, self.control, parent, chunk, &mut self.report)? {
                    if let Some(free) = &mut self.available {
                        *free = free.saturating_sub(needed);
                    }
                    continue;
                }
            }
            let stage = tempfile::Builder::new()
                .prefix(".xfm-copy-")
                .tempdir_in(&parent.path)
                .at(xfm_core::tr("无法创建临时复制目录"), &parent.path)?;
            let mut jobs = Vec::with_capacity(chunk.len());
            for (index, node) in chunk {
                jobs.push(Job {
                    node,
                    out: stage.path().join(index.to_string()),
                });
            }
            if let Some(mode) = &mut clones {
                for job in &jobs {
                    self.stage(job.node, &job.out, mode)?;
                }
                mode.finish(self.control, &parent.path)?;
            } else if cache {
                stage_cached(self.ops, self.control, &[], &jobs, 0, None)?;
            } else {
                stage_batch(self.ops, self.control, &jobs)?;
            }
            if let Some(free) = &mut self.available {
                *free = free.saturating_sub(needed);
            }
            for ((index, node), job) in chunk.iter().zip(jobs) {
                self.control.update(|p| p.completed_roots = *index);
                self.commit(node, parent, &parent.path.join(node.name()), None, job.out)?;
                self.control.update(|p| p.completed_roots = index + 1);
            }
        }
        Ok(true)
    }

    pub(super) fn tree(
        &mut self,
        node: &Node,
        out: &Path,
        parent: &CheckedDirectory,
        new_target: bool,
    ) -> Result<bool> {
        let short = node.files < MIN_FILES as u64 && !(node.files >= 2 && node.bytes >= LARGE * 2);
        if node.stamp.kind != ObjectKind::Directory
            || (short && (!new_target || node.files < MIN_CACHED_FILES as u64))
            || !self.ops.supports_parallel_copy(&node.source)
            || !self.ops.supports_parallel_copy(&parent.path)
        {
            return Ok(false);
        }
        let ops = self.ops;
        let control = self.control;
        let cache = new_target
            && node.files >= MIN_CACHED_FILES as u64
            && ops.supports_cached_copy(&node.source)
            && ops.supports_cached_copy(&parent.path);
        if short && !cache {
            return Ok(false);
        }
        let root_metadata = create_folder(ops, control, node, out)?;
        let workers = usize::from(node.directory_workers);
        let mut branches = grouped(&node.children, workers, |part| -> Result<_> {
            let mut branch = Branch::default();
            branch.prepare(ops, control, part, out)?;
            Ok(branch)
        })?;
        let mut jobs = Vec::new();
        // 非批量文件和链接仍由原任务按枚举顺序处理, 不把冲突回调交给工作线程.
        for branch in &mut branches {
            for job in branch.other.drain(..) {
                self.stage(job.node, &job.out, &mut Staging::Copy)?;
            }
            if jobs.is_empty() {
                jobs = std::mem::take(&mut branch.jobs);
            } else {
                jobs.append(&mut branch.jobs);
            }
        }
        // 已规划完目录后再调度数据, 大文件排在前面.
        let mut split = 0;
        let mut chunked = 0;
        for i in 0..jobs.len() {
            let class = FileSizeClass::of(jobs[i].node.bytes);
            if class != FileSizeClass::Small {
                jobs.swap(i, split);
                if class == FileSizeClass::Large {
                    jobs.swap(chunked, split);
                    chunked += 1;
                }
                split += 1;
            }
        }
        let (synced, small) = jobs.split_at_mut(split);
        if cache && small.len() >= MIN_CACHED_FILES {
            stage_cached(
                ops,
                control,
                synced,
                small,
                node.directories,
                Some((out, parent.id.0)),
            )?;
        } else {
            stage_batch(self.ops, self.control, synced)?;
            // 目录整体提交, 可重排内部文件, 避免单个较大文件让整棵树失去批处理.
            // 多选根项目仍按原顺序处理冲突和提交.
            let mut boundary = 0;
            for i in 0..small.len() {
                if small[i].node.bytes <= xfm_platform::BATCH_COPY_LIMIT {
                    small.swap(i, boundary);
                    boundary += 1;
                }
            }
            let (batched, other) = small.split_at(boundary);
            stage_batch(self.ops, self.control, batched)?;
            stage_batch(self.ops, self.control, other)?;
        }
        // 每个分支内部已按子目录在前的顺序记录, 根目录最后单独恢复.
        let restore = |branches: &[Branch<'_>]| -> Result<()> {
            for branch in branches {
                for (node, path, meta) in &branch.folders {
                    restore_folder(control, node, path, meta)?;
                }
            }
            Ok(())
        };
        if branches.len() > 1 && node.directories >= 32 {
            grouped(&branches, workers, restore)?;
        } else {
            restore(&branches)?;
        }
        restore_folder(control, node, out, &root_metadata)?;
        Ok(true)
    }
}

fn create_folder(
    ops: &dyn FileOps,
    control: &TaskControl,
    node: &Node,
    out: &Path,
) -> Result<Metadata> {
    control.check(&node.source)?;
    let info = ops
        .inspect(&node.source)
        .at(xfm_core::tr("无法读取源项目"), &node.source)?;
    if info.stamp != node.stamp {
        return Err(changed(xfm_core::tr("源项目已改变"), &node.source));
    }
    fs::create_dir(out).at(xfm_core::tr("无法创建临时目录"), out)?;
    Ok(info.metadata)
}

fn restore_folder(control: &TaskControl, node: &Node, path: &Path, meta: &Metadata) -> Result<()> {
    control.check(&node.source)?;
    fs::set_times(path, times(meta)).at(xfm_core::tr("无法保留目录时间"), path)?;
    fs::set_permissions(path, copy_permissions(meta)).at(xfm_core::tr("无法保留目录权限"), path)
}

#[derive(Default)]
struct Branch<'a> {
    jobs: Vec<Job<'a>>,
    other: Vec<Job<'a>>,
    folders: Vec<(&'a Node, PathBuf, Metadata)>,
}

impl<'a> Branch<'a> {
    fn prepare(
        &mut self,
        ops: &dyn FileOps,
        control: &TaskControl,
        children: &'a [Node],
        out: &Path,
    ) -> Result<()> {
        for child in children {
            control.check(&child.source)?;
            validate_component(child.name()).at(xfm_core::tr("目标名称无效"), &child.source)?;
            let dest = out.join(child.name());
            if ordinary(child) {
                self.jobs.push(Job {
                    node: child,
                    out: dest,
                });
            } else if child.stamp.kind == ObjectKind::Directory {
                let meta = create_folder(ops, control, child, &dest)?;
                self.prepare(ops, control, &child.children, &dest)?;
                self.folders.push((child, dest, meta));
            } else {
                self.other.push(Job {
                    node: child,
                    out: dest,
                });
            }
        }
        Ok(())
    }
}
