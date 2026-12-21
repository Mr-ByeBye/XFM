//! 普通小文件的有界内存暂存.多选按原顺序提交, 目录内部可并行完成.
use super::*;
use std::sync::Mutex;

// 每批最多 512 个 16 KiB 以内的预读项.更大的文件只占用每个线程一份缓冲.
const PREFETCH: usize = 16 * 1024;
struct Input {
    source: File,
    metadata: Metadata,
    data: Vec<u8>,
}

fn read(ops: &dyn FileOps, node: &Node) -> io::Result<Option<Input>> {
    let Some((mut file, metadata)) = ops.open_plain_source(&node.source, node.stamp)? else {
        return Ok(None);
    };
    let n = usize::try_from(node.bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if n > CHUNK || metadata.len() != node.bytes {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    if n <= PREFETCH {
        data.try_reserve_exact(n)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        data.resize(n, 0);
        file.read_exact(&mut data)?;
    }
    Ok(Some(Input {
        source: file,
        metadata,
        data,
    }))
}

fn invalid(path: &Path) -> OperationError {
    changed(xfm_core::tr("副本校验未通过, 已保留源项目"), path)
}

fn write_checked(
    ops: &dyn FileOps,
    job: &Job<'_>,
    source: &File,
    metadata: &Metadata,
    data: &[u8],
    volume: u64,
) -> Result<(File, FileStamp)> {
    if ops
        .inspect_open_file(source)
        .at(xfm_core::tr("源文件已改变"), &job.node.source)?
        .stamp
        != job.node.stamp
    {
        return Err(changed(xfm_core::tr("源文件已改变"), &job.node.source));
    }
    let output = ops
        .reserve_copy(&job.out, metadata, data)
        .at(xfm_core::tr("无法写入复制文件"), &job.out)?;
    let stamp = ops
        .inspect_open_file(&output)
        .at(xfm_core::tr("无法读取目标属性"), &job.out)?
        .stamp;
    let src = job.node.stamp;
    if stamp.kind != ObjectKind::File
        || stamp.bytes != src.bytes
        || stamp.id == src.id
        || stamp.id.0 != volume
        || stamp.modified != src.modified
        || stamp.attributes != src.attributes
    {
        return Err(invalid(&job.out));
    }
    Ok((output, stamp))
}

fn worker_count(len: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(len)
}

// 整棵树只发布一次.每个线程保留一对句柄和一份缓冲, 在暂存目录中独立收尾.
// 若目标不支持独占新建后取消关闭删除, 在开始写入前退回原来的复制策略.
pub(super) fn stage_tree(
    ops: &dyn FileOps,
    control: &TaskControl,
    root: &Path,
    volume: u64,
    jobs: &[Job<'_>],
) -> Result<bool> {
    let Some(guard) = ops.guard_copy_destination(root) else {
        return Ok(false);
    };
    let dir = ops
        .inspect_open_file(&guard)
        .at(xfm_core::tr("目标目录已改变"), root)?
        .stamp;
    if dir.kind != ObjectKind::Directory || dir.id.0 != volume {
        return Err(changed(xfm_core::tr("目标目录已改变"), root));
    }
    let count = worker_count(jobs.len());
    let setup = ops.copy_worker_setup(count);
    run_jobs(jobs, control, count, setup.as_ref(), |_, job, _, buffer| {
        let path = &job.node.source;
        if let Some((source, metadata)) = ops
            .open_plain_source(path, job.node.stamp)
            .at(xfm_core::tr("无法读取源项目"), path)?
        {
            let data = buffer
                .read_reserved(&source, job.node.bytes)
                .at(xfm_core::tr("无法读取源项目"), path)?;
            let (output, before) = write_checked(ops, job, &source, &metadata, data, volume)?;
            control.check_cancelled(path)?;
            ops.publish_copy(&output)
                .at(xfm_core::tr("无法提交复制文件"), &job.out)?;
            drop(output);
            let after = ops
                .batch_stamp(&job.out)
                .at(xfm_core::tr("无法读取目标属性"), &job.out)?;
            if !super::super::super::safety::same_data(before, after) {
                return Err(invalid(&job.out));
            }
        } else {
            // 包含附加数据流,扩展属性或无法确认时只回退这一项.
            ops.copy_cached(path, job.node.stamp, &job.out)
                .at(xfm_core::tr("无法写入复制文件"), path)?;
        }
        control.check_cancelled(path)?;
        control.update(|p| {
            p.processed_bytes += job.node.bytes;
            p.current = Some(path.clone());
            p.staged_files += 1;
        });
        Ok(())
    })?;
    Ok(true)
}

struct Held {
    input: Input,
    output: OnceLock<(File, FileStamp)>,
}

pub(super) fn copy(
    ops: &dyn FileOps,
    control: &TaskControl,
    parent: &CheckedDirectory,
    chunk: &[(usize, Node)],
    report: &mut Report,
) -> Result<bool> {
    let jobs: Vec<_> = chunk
        .iter()
        .map(|(_, node)| Job {
            node,
            out: parent.path.join(node.name()),
        })
        .collect();
    let count = worker_count(jobs.len());
    let setup = ops.copy_worker_setup(count);
    let inputs: Vec<_> = jobs.iter().map(|_| OnceLock::new()).collect();
    run_jobs(&jobs, control, count, setup.as_ref(), |i, job, _, _| {
        let input = read(ops, job.node).at(xfm_core::tr("无法读取源项目"), &job.node.source)?;
        inputs[i].set(input).map_err(|_| invalid(&job.out))
    })?;
    // 属性不兼容时整组回到系统复制.此时还没有创建目标, 没有累计字节.
    let Some(held) = inputs
        .into_iter()
        .map(|slot| {
            slot.into_inner().flatten().map(|input| Held {
                input,
                output: OnceLock::new(),
            })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(false);
    };
    control.update(|p| {
        p.processed_bytes += held
            .iter()
            .map(|item| item.input.data.len() as u64)
            .sum::<u64>();
        p.current = Some(jobs[0].node.source.clone());
    });
    control.check(&parent.path)?;
    parent.check(ops)?;
    run_jobs(
        &jobs,
        control,
        count,
        setup.as_ref(),
        |i, job, _, buffer| {
            let item = &held[i];
            let bytes = job.node.bytes;
            let data = if bytes > PREFETCH as u64 {
                buffer
                    .read_reserved(&item.input.source, bytes)
                    .at(xfm_core::tr("无法读取源项目"), &job.node.source)?
            } else {
                &item.input.data
            };
            let checked = write_checked(
                ops,
                job,
                &item.input.source,
                &item.input.metadata,
                data,
                parent.id.0,
            )?;
            item.output.set(checked).map_err(|_| invalid(&job.out))?;
            control.update(|p| {
                p.processed_bytes += bytes - item.input.data.len() as u64;
                p.staged_files += 1;
                p.current = Some(job.node.source.clone());
            });
            Ok(())
        },
    )?;

    // 失败和取消也要为本批已经提交的每一项收齐撤销凭据.
    let mut published = 0;
    let publish = (|| {
        control.check(&parent.path)?;
        parent.check(ops)?;
        for (i, (index, node)) in chunk.iter().enumerate() {
            let target = &jobs[i].out;
            control.check(target)?;
            let (output, _) = held[i].output.get().ok_or_else(|| invalid(target))?;
            if ops
                .batch_stamp(&node.source)
                .at(xfm_core::tr("无法读取源项目"), &node.source)?
                != node.stamp
            {
                return Err(changed(xfm_core::tr("源项目已改变"), &node.source));
            }
            control.check_cancelled(target)?;
            ops.publish_copy(output)
                .at(xfm_core::tr("无法提交复制文件"), target)?;
            published += 1;
            report.files += 1;
            control.update(|p| {
                p.processed_files = report.files;
                p.completed_roots = index + 1;
            });
        }
        Ok(())
    })();

    // 不让取消跳过收尾.关闭以后时间戳才稳定, 用最终路径核对新文件身份.
    let closing: Vec<_> = held
        .into_iter()
        .map(|item| Mutex::new(Some(item)))
        .collect();
    let proofs: Vec<_> = (0..published).map(|_| OnceLock::new()).collect();
    xfm_copy_engine::dispatch(jobs.len(), count.min(6), setup.as_ref(), |i, _| {
        let item = closing[i]
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let stamp = item
            .as_ref()
            .and_then(|f| f.output.get())
            .map(|(_, stamp)| *stamp);
        drop(item);
        if i < published
            && let Some(before) = stamp
            && let Ok(after) = ops.batch_stamp(&jobs[i].out)
            && super::super::super::safety::same_data(before, after)
        {
            proofs[i].get_or_init(|| after);
        }
        true
    });
    let parent_ok = parent.check(ops);
    let mut check = Ok(());
    for (proof, job) in proofs.into_iter().zip(&jobs) {
        let stamp = proof.into_inner().filter(|_| parent_ok.is_ok());
        if stamp.is_none() && check.is_ok() {
            check = Err(invalid(&job.out));
        }
        control.record_reserved_copy(&job.out, parent.id, stamp);
    }
    parent_ok?;
    check?;
    publish?;
    Ok(true)
}
