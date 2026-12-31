use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    fs::{self, File, FileTimes, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use xfm_platform::{FileId, FileOps, FileStamp, ObjectKind};

use super::{
    Answer, Conflict, ConflictItem, ConflictKind, Decision, OperationError, Report, TaskControl,
    TransferPhase,
    error::{At, Result},
    metadata_batch::{PARALLEL_MIN, Scan, directory_workers, grouped, inspect_many},
    park, remove_recovery_parent, restore,
    safety::{CheckedDirectory, changed, checked_source, optional_stamp, validate_component},
    verify,
};

pub(super) mod moving;
mod parallel;
mod verification;

const CHUNK: usize = 1024 * 1024;
const MAX_TREE_DEPTH: usize = 256;

fn check_space(target: &Path, needed: u64, available: Option<u64>) -> Result<()> {
    if let Some(free) = available
        && needed > free
    {
        return Err(OperationError::at(
            xfm_core::tr("目标空间不足"),
            target,
            io::Error::new(
                io::ErrorKind::StorageFull,
                xfm_core::i18n::render(
                    "预计还差 {} 字节, 需要 {needed} 字节, 可用 {free} 字节",
                    &[
                        format!("{}", needed - free),
                        format!("{}", needed),
                        format!("{}", free),
                    ],
                ),
            ),
        ));
    }
    Ok(())
}

struct Node {
    source: PathBuf,
    stamp: FileStamp,
    children: Vec<Node>,
    batch_candidate: bool,
    // 只在复制根上记录本次目录分组宽度, 不缓存设备或文件身份.
    directory_workers: u8,
    // 只在跨盘移动预检时记录标记摘要, 不在内存中为整个目录保留流内容.
    #[cfg(windows)]
    zone_digest: Option<Box<[u8; 32]>>,
    files: u64,
    directories: u64,
    bytes: u64,
}

impl Node {
    fn scan(
        ops: &dyn FileOps,
        path: PathBuf,
        stamp: FileStamp,
        ancestors: &mut HashSet<FileId>,
        scan: Scan,
        control: &TaskControl,
    ) -> Result<Self> {
        control.check(&path)?;
        let mut node = Self {
            source: path,
            stamp,
            children: Vec::new(),
            batch_candidate: false,
            directory_workers: 1,
            #[cfg(windows)]
            zone_digest: None,
            files: 1,
            directories: 0,
            bytes: 0,
        };
        match stamp.kind {
            ObjectKind::File => node.bytes = stamp.bytes,
            ObjectKind::Link(_) => {}
            ObjectKind::Directory => {
                if ancestors.len() >= MAX_TREE_DEPTH || !ancestors.insert(stamp.id) {
                    return Err(OperationError::at(
                        xfm_core::tr("目录循环或嵌套过深"),
                        &node.source,
                        io::ErrorKind::InvalidInput.into(),
                    ));
                }
                node.files = 0;
                node.directories = 1;
                // 同批兄弟目录可能已等待过, 枚举前重新确认没有变为链接或其他对象.
                verify(ops, &node.source, stamp, xfm_core::tr("源目录已改变"))?;
                let mut children = Vec::new();
                for entry in
                    fs::read_dir(&node.source).at(xfm_core::tr("无法枚举源目录"), &node.source)?
                {
                    control.check(&node.source)?;
                    children.push(
                        entry
                            .at(xfm_core::tr("无法读取源目录条目"), &node.source)?
                            .path(),
                    );
                }
                verify(ops, &node.source, stamp, xfm_core::tr("源目录已改变"))?;
                let stamps = inspect_many(
                    ops,
                    control,
                    &node.source,
                    &children,
                    scan,
                    PathBuf::as_path,
                )?;
                if scan == Scan::CopyRoot {
                    node.directory_workers = directory_workers(ops, &node.source, &stamps);
                }
                node.children.reserve(children.len());
                if node.directory_workers > 1 {
                    let entries: Vec<_> = children.into_iter().zip(stamps).collect();
                    let groups = grouped(&entries, usize::from(node.directory_workers), |part| {
                        // 每一分支独立检测循环, 必须继承已核对的父目录身份.
                        let mut branch = ancestors.clone();
                        part.iter()
                            .map(|(path, stamp)| {
                                Self::scan(
                                    ops,
                                    path.clone(),
                                    *stamp,
                                    &mut branch,
                                    Scan::InGroup,
                                    control,
                                )
                            })
                            .collect::<Result<Vec<_>>>()
                    })?;
                    for part in groups {
                        node.children.extend(part);
                    }
                } else {
                    let next = if scan == Scan::InGroup {
                        scan
                    } else {
                        Scan::Ordinary
                    };
                    for (child, expected) in children.into_iter().zip(stamps) {
                        node.children
                            .push(Self::scan(ops, child, expected, ancestors, next, control)?);
                    }
                }
                for child in &node.children {
                    node.files = node.files.saturating_add(child.files);
                    node.directories = node.directories.saturating_add(child.directories);
                    node.bytes = node.bytes.saturating_add(child.bytes);
                }
                ancestors.remove(&stamp.id);
            }
            ObjectKind::Unsupported => {
                return Err(OperationError::at(
                    xfm_core::tr("无法安全复制该特殊项目"),
                    &node.source,
                    io::ErrorKind::Unsupported.into(),
                ));
            }
        }
        Ok(node)
    }

    fn name(&self) -> &std::ffi::OsStr {
        self.source.file_name().unwrap_or_default()
    }

    fn verify_tree(&self, ops: &dyn FileOps, control: &TaskControl) -> Result<()> {
        self.verify_branch(ops, control, Scan::Ordinary)
    }

    fn verify_branch(&self, ops: &dyn FileOps, control: &TaskControl, scan: Scan) -> Result<()> {
        control.check(&self.source)?;
        verify(ops, &self.source, self.stamp, xfm_core::tr("源项目已改变"))?;
        if self.directory_workers > 1 {
            grouped(
                &self.children,
                usize::from(self.directory_workers),
                |part| {
                    part.iter()
                        .try_for_each(|child| child.verify_branch(ops, control, Scan::InGroup))
                },
            )?;
        } else if self.children.len() >= PARALLEL_MIN
            && self.children.iter().all(|c| c.children.is_empty())
        {
            let stamps = inspect_many(ops, control, &self.source, &self.children, scan, |n| {
                &n.source
            })?;
            for (child, actual) in self.children.iter().zip(stamps) {
                if actual != child.stamp {
                    return Err(changed(xfm_core::tr("源项目已改变"), &child.source));
                }
            }
        } else {
            // 混合目录也能串行复核普通文件.目录及链接仍在递归入口核对句柄,
            // 避免预先读取整层后沿已被替换的子目录继续向下走.
            let batch = !self.children.is_empty() && ops.supports_batch_stamp(&self.source);
            for child in &self.children {
                if batch && child.stamp.kind == ObjectKind::File {
                    let path = &child.source;
                    control.check(path)?;
                    let action = xfm_core::tr("源项目已改变");
                    if ops.batch_stamp(path).at(action, path)? != child.stamp {
                        return Err(changed(action, path));
                    }
                } else {
                    child.verify_branch(ops, control, scan)?;
                }
            }
        }
        Ok(())
    }
}

fn duplicate_in_place(control: &TaskControl, path: &Path, parent: &CheckedDirectory) -> bool {
    control.duplicate.load(std::sync::atomic::Ordering::Relaxed)
        && path.parent() == Some(parent.path.as_path())
}
fn duplicate_path(
    ops: &dyn FileOps,
    control: &TaskControl,
    path: &Path,
    folder: bool,
) -> Result<PathBuf> {
    let base = if folder {
        path.file_name()
    } else {
        path.file_stem()
    }
    .unwrap_or_default();
    for n in 1..=10000 {
        control.check(path)?;
        let mut name = base.to_owned();
        name.push(" - ");
        name.push(xfm_core::tr("副本"));
        if n > 1 {
            name.push(format!(" ({n})"))
        }
        if !folder && let Some(ext) = path.extension() {
            name.push(".");
            name.push(ext)
        }
        validate_component(&name).at(xfm_core::tr("目标名称无效"), path)?;
        let candidate = path.with_file_name(name);
        if optional_stamp(ops, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    Err(changed(xfm_core::tr("未找到可用的副本名称"), path))
}

// 相同原始父路径只解析一次, 同批一直使用解析后的绝对路径.
// 源文件仍逐个检查排队快照, 打开句柄后再次核验, 目标仍须独占新建.
fn common_parent(
    ops: &dyn FileOps,
    paths: &[PathBuf],
    dest: &Path,
) -> Result<Option<CheckedDirectory>> {
    if paths.len() < PARALLEL_MIN {
        return Ok(None);
    }
    let Some(base) = paths[0].parent() else {
        return Ok(None);
    };
    if !paths.iter().all(|p| {
        p.file_name().is_some() && p.parent().map(Path::as_os_str) == Some(base.as_os_str())
    }) || !ops.supports_batch_stamp(base)
        || !ops.supports_cached_copy(dest)
    {
        return Ok(None);
    }
    let dir = CheckedDirectory::resolve(ops, base)?;
    Ok(ops.supports_cached_copy(&dir.path).then_some(dir))
}

struct RootInfo {
    path: PathBuf,
    stamp: FileStamp,
    existing: Option<FileStamp>,
}

fn check_siblings(
    ops: &dyn FileOps,
    control: &TaskControl,
    paths: &[PathBuf],
    base: &CheckedDirectory,
    dest: &Path,
) -> Result<Vec<RootInfo>> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(paths.len().div_ceil(32));
    let parts = grouped(paths, workers, |part| {
        part.iter()
            .map(|source| {
                control.check(source)?;
                let name = source
                    .file_name()
                    .ok_or_else(|| changed(xfm_core::tr("源项目已改变"), source))?;
                let path = base.path.join(name);
                let stamp = ops
                    .batch_stamp(&path)
                    .at(xfm_core::tr("无法读取源项目"), &path)?;
                let existing = optional_stamp(ops, &dest.join(name))?;
                Ok(RootInfo {
                    path,
                    stamp,
                    existing,
                })
            })
            .collect::<Result<Vec<_>>>()
    })?;
    base.check(ops)?;
    Ok(parts.into_iter().flatten().collect())
}

pub(super) fn run(
    ops: &dyn FileOps,
    sources: Vec<PathBuf>,
    parent: &Path,
    control: &TaskControl,
    conflict: impl FnMut(&Conflict) -> Answer,
) -> Result<Report> {
    control.check(parent)?;
    let parent = CheckedDirectory::resolve(ops, parent)?;
    let mut nodes = Vec::new();
    let mut required = 0u64;

    let mut unique = HashSet::new();
    let base = common_parent(ops, &sources, &parent.path)?;
    let mut prepared = Vec::new().into_iter();
    for (index, source) in sources.iter().enumerate() {
        control.check(source)?;
        if let Some(base) = &base
            && prepared.len() == 0
        {
            let end = (index + parallel::BATCH).min(sources.len());
            prepared =
                check_siblings(ops, control, &sources[index..end], base, &parent.path)?.into_iter();
        }
        let (path, checked) = match prepared.next() {
            Some(root) => (root.path, Some((root.stamp, root.existing))),
            None => (checked_source(ops, source)?, None),
        };
        if !unique.insert(path.clone()) {
            control.skipped_root(index);
            continue;
        }
        let stamp = match checked {
            Some((stamp, _)) => stamp,
            None => {
                ops.inspect(&path)
                    .at(xfm_core::tr("无法读取源项目"), &path)?
                    .stamp
            }
        };
        if !control.queued_matches(index, stamp) {
            return Err(changed(
                xfm_core::tr("排队期间源项目已改变, 请取消此项后重新复制"),
                &path,
            ));
        }
        if !control.source_matches(index, stamp.id) {
            return Err(changed(
                xfm_core::tr("来源已被替换, 请重新加入文件驿站"),
                &path,
            ));
        }
        parent.reject_subtree(ops, stamp, &path)?;
        let existing = match checked {
            Some((_, existing)) => existing,
            None => optional_stamp(ops, &parent.path.join(path.file_name().unwrap_or_default()))?,
        };
        let duplicate = duplicate_in_place(control, &path, &parent);
        if !duplicate && existing.is_some_and(|target| target.id == stamp.id) {
            return Err(OperationError::at(
                xfm_core::tr("源与目标是同一项目"),
                &path,
                io::ErrorKind::InvalidInput.into(),
            ));
        }
        let mut node = Node::scan(
            ops,
            path,
            stamp,
            &mut HashSet::new(),
            Scan::CopyRoot,
            control,
        )?;
        node.batch_candidate = existing.is_none()
            && !duplicate
            && (parallel::ordinary(&node)
                || (node.stamp.id.0 == parent.id.0 && ops.clone_candidate(node.stamp)));
        if existing.is_none() || duplicate {
            required = required.saturating_add(node.bytes);
        }
        nodes.push((index, node));
    }
    if let Some((_, node)) = nodes
        .iter()
        .find(|(_, node)| node.source.ancestors().skip(1).any(|p| unique.contains(p)))
    {
        return Err(changed(
            xfm_core::tr("不能同时复制上级目录和其中的项目"),
            &node.source,
        ));
    }
    // 同卷队列串行执行, 在轮到本任务时重新取值. 冲突项待用户决定后再计入
    control.check(&parent.path)?;
    let available = ops.available_bytes(&parent.path);
    check_space(&parent.path, required, available)?;
    control.update(|progress| {
        progress.phase = TransferPhase::Copying;
        progress.total_files = nodes
            .iter()
            .try_fold(0u64, |total, (_, node)| total.checked_add(node.files));
        progress.total_bytes = nodes
            .iter()
            .try_fold(0u64, |total, (_, node)| total.checked_add(node.bytes));
        progress.started = Some(std::time::Instant::now());
    });
    let mut worker = Copier {
        ops,
        control,
        verify_copy: control.progress().verify_copy,
        conflict,
        answers: BTreeMap::new(),
        report: Report::default(),
        buffer: Vec::new(),
        available,
    };
    // 以冲突和来源目录为界, 长批次里的个别大文件不会迫使整批退回逐个刷盘.
    for run in nodes.chunk_by(|(_, a), (_, b)| {
        a.batch_candidate == b.batch_candidate
            && xfm_copy_engine::FileSizeClass::of(a.bytes)
                == xfm_copy_engine::FileSizeClass::of(b.bytes)
            && a.source.parent() == b.source.parent()
    }) {
        if run[0].1.batch_candidate && worker.roots(run, &parent)? {
            continue;
        }
        for (index, node) in run {
            // 去重后的序号不能用来截取原始列表, 出错时从当前根项目重试
            control.update(|p| p.completed_roots = *index);
            let before = worker.report.skipped;
            if duplicate_in_place(control, &node.source, &parent) {
                let target = duplicate_path(
                    ops,
                    control,
                    &node.source,
                    node.stamp.kind == ObjectKind::Directory,
                )?;
                worker.publish(node, &parent, &target, None)?;
            } else {
                worker.copy(node, &parent, None)?;
            }
            if worker.report.skipped != before {
                control.skipped_root(*index);
            }
            control.update(|p| p.completed_roots = index + 1);
        }
    }
    Ok(worker.report)
}

enum Staging<'a> {
    Copy,
    Clone(Box<dyn xfm_platform::CloneBatch>),
    Move(&'a mut Vec<[u8; 32]>),
}

impl Staging<'_> {
    fn finish(&mut self, control: &TaskControl, target: &Path) -> Result<()> {
        if let Self::Clone(batch) = self {
            control.check(target)?;
            control.update(|p| p.phase = TransferPhase::Flushing);
            batch
                .finish()
                .at(xfm_core::tr("无法刷写临时文件"), target)?;
            control.update(|p| p.phase = TransferPhase::Copying);
        }
        Ok(())
    }
}

struct Copier<'a, F> {
    ops: &'a dyn FileOps,
    control: &'a TaskControl,
    verify_copy: bool,
    conflict: F,
    answers: BTreeMap<ConflictKind, Answer>,
    report: Report,
    buffer: Vec<u8>,
    available: Option<u64>,
}

impl<F: FnMut(&Conflict) -> Answer> Copier<'_, F> {
    fn copy(
        &mut self,
        node: &Node,
        parent: &CheckedDirectory,
        merge_files: Option<Decision>,
    ) -> Result<()> {
        self.control.check(&node.source)?;
        parent.check(self.ops)?;
        validate_component(node.name()).at(xfm_core::tr("目标名称无效"), &node.source)?;
        let original = parent.path.join(node.name());
        let Some(existing) = optional_stamp(self.ops, &original)? else {
            return self.publish(node, parent, &original, None);
        };
        if existing.id == node.stamp.id {
            return Err(OperationError::at(
                xfm_core::tr("源与目标是同一项目"),
                &node.source,
                io::ErrorKind::InvalidInput.into(),
            ));
        }
        let kind = ConflictKind::between(node.stamp.kind, existing.kind);
        // 子树规则优先于任务默认值, 不把目录内的覆盖授权扩展到同级文件或链接
        let answer = if let (ConflictKind::Files, Some(action)) = (kind, merge_files) {
            Answer::once(action)
        } else if let Some(&answer) = self.answers.get(&kind) {
            answer
        } else {
            let answer = (self.conflict)(&Conflict {
                kind,
                source: ConflictItem::new(node.source.clone(), node.stamp),
                target: ConflictItem::new(original.clone(), existing),
            });
            if !kind.allows(answer.decision)
                || answer.merge_files.is_some_and(|action| {
                    answer.decision != Decision::Merge
                        || !matches!(
                            action,
                            Decision::Skip | Decision::KeepBoth | Decision::Replace
                        )
                })
            {
                return Err(OperationError::at(
                    xfm_core::tr("该类型无法使用此冲突操作"),
                    &original,
                    io::ErrorKind::InvalidInput.into(),
                ));
            }
            if answer.repeat {
                self.answers.insert(kind, answer);
            }
            answer
        };
        self.control.check(&original)?;
        match answer.decision {
            Decision::Skip => {
                self.control.record_skip(&node.source, &original);
                self.report.skipped += 1;
                if self.verify_copy {
                    self.control.update(|p| {
                        p.total_bytes = p.total_bytes.map(|n| n.saturating_sub(node.bytes));
                        p.total_files = p.total_files.map(|n| n.saturating_sub(node.files));
                    });
                }
                Ok(())
            }
            Decision::Cancel => {
                self.control.cancel();
                self.control.check(&original)
            }
            Decision::KeepBoth => {
                let path = alternate(
                    self.ops,
                    self.control,
                    &original,
                    node.stamp.kind == ObjectKind::Directory,
                )?;
                self.publish(node, parent, &path, None)
            }
            Decision::Replace => self.publish(node, parent, &original, Some(existing)),
            Decision::Merge => {
                verify(
                    self.ops,
                    &original,
                    existing,
                    xfm_core::tr("目标目录已改变"),
                )?;
                verify(
                    self.ops,
                    &node.source,
                    node.stamp,
                    xfm_core::tr("源目录已改变"),
                )?;
                let into = CheckedDirectory::existing(self.ops, original)?;
                into.reject_subtree(self.ops, node.stamp, &node.source)?;
                let outer = self.available;
                if into.id.0 != parent.id.0 {
                    self.available = self.ops.available_bytes(&into.path);
                }
                // 每次目录合并都以该目录的答复为准. 仅选择重复时才通过 answers 沿用外层授权
                for child in &node.children {
                    self.copy(child, &into, answer.merge_files)?;
                }
                if into.id.0 != parent.id.0 {
                    self.available = outer;
                }
                node.verify_tree(self.ops, self.control)
            }
        }
    }

    fn publish(
        &mut self,
        node: &Node,
        parent: &CheckedDirectory,
        target: &Path,
        overwrite: Option<FileStamp>,
    ) -> Result<()> {
        parent.check(self.ops)?;
        // 合并目录可包含挂载点, 进入不同卷后按目标目录重新查询
        if self.available.is_some_and(|free| free < node.bytes) {
            self.available = self.ops.available_bytes(&parent.path);
            check_space(&parent.path, node.bytes, self.available)?;
        }
        if let Some(free) = &mut self.available {
            *free = free.saturating_sub(node.bytes);
        }
        let stage = tempfile::Builder::new()
            .prefix(".xfm-copy-")
            .tempdir_in(&parent.path)
            .at(xfm_core::tr("无法创建临时复制目录"), &parent.path)?;
        let payload = stage.path().join("item");
        if !self.tree(node, &payload, parent, overwrite.is_none())? {
            let mut mode = if overwrite.is_none() && node.stamp.id.0 == parent.id.0 {
                self.ops
                    .clone_batch(stage.path(), parent.id.0)
                    .map_or(Staging::Copy, Staging::Clone)
            } else {
                Staging::Copy
            };
            self.stage(node, &payload, &mut mode)?;
            mode.finish(self.control, target)?;
        }
        self.commit(node, parent, target, overwrite, payload)
    }

    fn commit(
        &mut self,
        node: &Node,
        parent: &CheckedDirectory,
        target: &Path,
        overwrite: Option<FileStamp>,
        payload: PathBuf,
    ) -> Result<()> {
        self.control.check(target)?;
        let checked = if self.verify_copy && overwrite.is_none() {
            self.control.update(|p| p.phase = TransferPhase::Verifying);
            let checked = self.verify_staged(node, &payload)?;
            self.control.update(|p| p.phase = TransferPhase::Publishing);
            Some(checked)
        } else {
            None
        };
        let staged = overwrite.is_none().then(|| {
            self.control.staged_copy(
                self.ops,
                &payload,
                node.files.saturating_add(node.directories),
                node.directory_workers,
            )
        });
        node.verify_tree(self.ops, self.control)?;
        parent.check(self.ops)?;
        self.control.check(target)?;

        if let Some(expected) = overwrite {
            if self.verify_copy {
                self.control.update(|p| p.phase = TransferPhase::Verifying);
            }
            // 目录改名会更新 ctime.跨这一步另外比对内容,避免只依赖可恢复的修改时间.
            // 覆盖会丢弃旧目标. 在动旧文件前对照源内容回读暂存副本, 不信任临时路径.
            let output = self
                .ops
                .inspect(&payload)
                .at(xfm_core::tr("无法检查待校验文件"), &payload)?
                .stamp;
            if output.kind != ObjectKind::File
                || output.bytes != node.stamp.bytes
                || self.fingerprint(&payload, output, self.verify_copy)?
                    != self.fingerprint(&node.source, node.stamp, self.verify_copy)?
            {
                return Err(changed(xfm_core::tr("目标内容已改变"), &payload));
            }
            if self.verify_copy {
                self.control.update(|p| p.phase = TransferPhase::Publishing);
            }
            let before = self.fingerprint(target, expected, false)?;
            self.control.check_cancelled(target)?;
            let (backup, captured) = park(self.ops, parent, target, expected)?;
            let commit = self
                .fingerprint(&backup, captured, false)
                .and_then(|after| {
                    if before == after {
                        Ok(())
                    } else {
                        Err(changed(xfm_core::tr("目标内容已改变"), target))
                    }
                })
                .and_then(|()| self.control.check(target))
                .and_then(|()| parent.check(self.ops))
                .and_then(|()| {
                    verify(
                        self.ops,
                        &node.source,
                        node.stamp,
                        xfm_core::tr("源文件已改变"),
                    )
                })
                .and_then(|()| verify(self.ops, &payload, output, xfm_core::tr("目标内容已改变")))
                .and_then(|()| self.control.check_cancelled(target))
                .and_then(|()| {
                    self.ops
                        .rename_exclusive(&payload, target)
                        .at(xfm_core::tr("无法提交复制文件"), target)
                });
            if let Err(error) = commit {
                let error = restore(self.ops, &backup, target, error);
                if error.recovery.is_some() {
                    self.control.unverified_commit();
                }
                return Err(error);
            }
            // 发布后只接受同一副本. 失败时不覆盖未知目标, 保留原件并显示恢复位置.
            if !optional_stamp(self.ops, target)
                .is_ok_and(|now| now.is_some_and(|stamp| super::safety::same_data(stamp, output)))
            {
                self.control.unverified_commit();
                let mut error = changed(xfm_core::tr("目标内容已改变"), target);
                error.recovery = Some(backup);
                return Err(error);
            }
            // 仅清理用户确认覆盖且仍与原快照相符的备件.竞争或权限问题保留恢复路径.
            if optional_stamp(self.ops, &backup).is_ok_and(|found| found == Some(captured))
                && fs::remove_file(&backup).is_ok()
            {
                remove_recovery_parent(&backup);
            } else {
                self.report.retained_backups.push(backup);
            }
        } else {
            if let Some(stamps) = checked {
                self.confirm_staged(node, &payload, &mut stamps.into_iter())?;
                parent.check(self.ops)?;
                self.control.check_cancelled(target)?;
            }
            self.ops
                .rename_exclusive(&payload, target)
                .at(xfm_core::tr("无法提交复制项目"), target)?;
        }
        if let Some(staged) = staged {
            self.control
                .record_copy(self.ops, target, parent.id, staged);
        } else {
            self.control.non_reversible();
        }
        self.report.files += node.files;
        self.report.directories += node.directories;
        self.control.update(|progress| {
            progress.processed_files = self.report.files;
            progress.phase = TransferPhase::Copying;
        });
        Ok(())
    }

    fn fingerprint(&mut self, path: &Path, expected: FileStamp, track: bool) -> Result<[u8; 32]> {
        self.control.check(path)?;
        let mut file = self
            .ops
            .open_source(path)
            .at(xfm_core::tr("无法打开待校验文件"), path)?;
        if self
            .ops
            .inspect_open_file(&file)
            .at(xfm_core::tr("无法检查待校验文件"), path)?
            .stamp
            != expected
        {
            return Err(changed(xfm_core::tr("目标文件已改变"), path));
        }
        // 平台复制不使用通用传输缓冲.校验必须自行准备空间, 否则空切片读取会被当作 EOF.
        self.buffer.resize(CHUNK, 0);
        let mut digest = Sha256::new();
        let mut bytes = 0u64;
        loop {
            self.control.check(path)?;
            let count = match file.read(&mut self.buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result.at(xfm_core::tr("无法读取待校验文件"), path)?,
            };
            if count == 0 {
                break;
            }
            bytes = bytes.saturating_add(count as u64);
            if bytes > expected.bytes {
                return Err(changed(xfm_core::tr("目标文件已改变"), path));
            }
            digest.update(&self.buffer[..count]);
            if track {
                self.control
                    .update(|p| p.verified_bytes = p.verified_bytes.saturating_add(count as u64));
            }
        }
        if bytes != expected.bytes
            || self
                .ops
                .inspect_open_file(&file)
                .at(xfm_core::tr("无法检查待校验文件"), path)?
                .stamp
                != expected
        {
            return Err(changed(xfm_core::tr("目标文件已改变"), path));
        }
        verify(self.ops, path, expected, xfm_core::tr("目标文件已改变"))?;
        Ok(digest.finalize().into())
    }

    fn stage(&mut self, node: &Node, out: &Path, mode: &mut Staging<'_>) -> Result<()> {
        self.control.check(&node.source)?;
        let info = self
            .ops
            .inspect(&node.source)
            .at(xfm_core::tr("无法读取源项目"), &node.source)?;
        if info.stamp != node.stamp {
            return Err(changed(xfm_core::tr("源项目已改变"), &node.source));
        }
        match node.stamp.kind {
            ObjectKind::Directory => {
                fs::create_dir(out).at(xfm_core::tr("无法创建临时目录"), out)?;
                for child in &node.children {
                    validate_component(child.name())
                        .at(xfm_core::tr("目标名称无效"), &child.source)?;
                    self.stage(child, &out.join(child.name()), mode)?;
                }
                fs::set_times(out, times(&info.metadata))
                    .at(xfm_core::tr("无法保留目录时间"), out)?;
                fs::set_permissions(out, copy_permissions(&info.metadata))
                    .at(xfm_core::tr("无法保留目录权限"), out)?;
            }
            ObjectKind::Link(kind) => {
                self.control
                    .update(|progress| progress.current = Some(node.source.clone()));
                let value = fs::read_link(&node.source)
                    .at(xfm_core::tr("无法读取符号链接"), &node.source)?;
                verify(
                    self.ops,
                    &node.source,
                    node.stamp,
                    xfm_core::tr("符号链接已改变"),
                )?;
                self.ops
                    .create_link(&value, out, kind)
                    .at(xfm_core::tr("无法复制符号链接"), out)?;
            }
            ObjectKind::File => self.stage_file(node, out, &info.metadata, mode)?,
            ObjectKind::Unsupported => {
                return Err(OperationError::at(
                    xfm_core::tr("无法安全复制该特殊项目"),
                    &node.source,
                    io::ErrorKind::Unsupported.into(),
                ));
            }
        }
        verify(
            self.ops,
            &node.source,
            node.stamp,
            xfm_core::tr("源项目已改变"),
        )
    }

    fn stage_file(
        &mut self,
        node: &Node,
        out: &Path,
        metadata: &Metadata,
        mode: &mut Staging<'_>,
    ) -> Result<()> {
        self.control
            .update(|progress| progress.current = Some(node.source.clone()));
        // 跨卷移动仍需逐块计算摘要并在删除源前复核.
        if !matches!(mode, Staging::Move(_)) && self.ops.supports_individual_copy(node.stamp) {
            self.control.check(&node.source)?;
            return parallel::native_file(self.ops, self.control, node, out, None);
        }
        let mut input = self
            .ops
            .open_source(&node.source)
            .at(xfm_core::tr("无法打开源文件"), &node.source)?;
        if self
            .ops
            .inspect_open_file(&input)
            .at(xfm_core::tr("无法检查打开的源文件"), &node.source)?
            .stamp
            != node.stamp
        {
            return Err(changed(xfm_core::tr("源文件已改变"), &node.source));
        }
        self.control.check_cancelled(&node.source)?;
        if let Staging::Clone(batch) = mode
            && batch
                .try_clone(&input, node.stamp, out)
                .at(xfm_core::tr("无法写入复制文件"), out)?
        {
            self.control
                .update(|p| p.processed_bytes += node.stamp.bytes);
            self.control.check(&node.source)?;
            if self
                .ops
                .inspect_open_file(&input)
                .at(xfm_core::tr("无法核对源文件"), &node.source)?
                .stamp
                != node.stamp
            {
                return Err(changed(xfm_core::tr("源文件已改变"), &node.source));
            }
            return Ok(());
        }
        let hashes = match mode {
            Staging::Move(list) => Some(list),
            _ => None,
        };
        self.buffer.resize(CHUNK, 0);
        let mut output = File::create_new(out).at(xfm_core::tr("无法新建临时文件"), out)?;
        // 跨卷移动复用写入时读到的字节, 保留独立回读目标校验
        let mut digest = hashes.as_ref().map(|_| Sha256::new());
        let copied = transfer(
            &mut input,
            &mut output,
            &mut self.buffer,
            Transfer {
                source: &node.source,
                target: out,
                expected: node.stamp.bytes,
                digest: digest.as_mut(),
                control: self.control,
            },
        )?;
        if copied != node.stamp.bytes
            || self
                .ops
                .inspect_open_file(&input)
                .at(xfm_core::tr("无法核对源文件"), &node.source)?
                .stamp
                != node.stamp
        {
            return Err(changed(xfm_core::tr("源文件已改变"), &node.source));
        }
        #[cfg(windows)]
        if node.zone_digest.is_some() {
            let data = node.read_zone(self.ops, &node.source, node.stamp)?;
            let stamp = self
                .ops
                .inspect_open_file(&output)
                .at(xfm_core::tr("无法保留文件来源标记, 已保留原件"), out)?
                .stamp;
            self.control.check(&node.source)?;
            self.ops.write_move_zone(out, stamp, &data).at(
                xfm_core::tr("无法保留文件来源标记, 已保留原件"),
                &node.source,
            )?;
        }
        output
            .set_times(times(metadata))
            .at(xfm_core::tr("无法保留文件时间"), out)?;
        output
            .set_permissions(copy_permissions(metadata))
            .at(xfm_core::tr("无法保留文件权限"), out)?;
        self.control.update(|p| p.phase = TransferPhase::Flushing);
        self.control.check_cancelled(&node.source)?;
        output
            .sync_all()
            .at(xfm_core::tr("无法刷写临时文件"), out)?;
        if let (Some(list), Some(digest)) = (hashes, digest) {
            list.push(digest.finalize().into());
        }
        self.control.update(|p| p.phase = TransferPhase::Copying);
        Ok(())
    }
}

struct Transfer<'a> {
    digest: Option<&'a mut Sha256>,
    source: &'a Path,
    target: &'a Path,
    expected: u64,
    control: &'a TaskControl,
}

fn transfer(
    input: &mut impl Read,
    output: &mut impl Write,
    buffer: &mut [u8],
    mut transfer: Transfer<'_>,
) -> Result<u64> {
    let mut copied = 0u64;
    loop {
        transfer.control.check(transfer.source)?;
        let bytes = match input.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            value => value.at(xfm_core::tr("无法读取源文件"), transfer.source)?,
        };
        if bytes == 0 {
            transfer.control.check_cancelled(transfer.source)?;
            return Ok(copied);
        }
        copied = copied.saturating_add(bytes as u64);
        if copied > transfer.expected {
            return Err(changed(
                xfm_core::tr("源文件在复制期间增长"),
                transfer.source,
            ));
        }
        // 网络读取或短写可能长时间阻塞. 返回后先处理取消, 不再发起下一次写入
        let mut pending = &buffer[..bytes];
        while !pending.is_empty() {
            transfer.control.check(transfer.source)?;
            let written = match output.write(pending) {
                Ok(0) => Err(io::ErrorKind::WriteZero.into()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                value => value,
            }
            .at(xfm_core::tr("无法写入复制文件"), transfer.target)?;
            pending = &pending[written..];
        }
        if let Some(hash) = transfer.digest.as_mut() {
            hash.update(&buffer[..bytes]);
        }
        transfer
            .control
            .update(|progress| progress.processed_bytes += bytes as u64);
    }
}

fn alternate(
    ops: &dyn FileOps,
    control: &TaskControl,
    target: &Path,
    directory: bool,
) -> Result<PathBuf> {
    let base = if directory {
        target.file_name()
    } else {
        target.file_stem()
    }
    .unwrap_or_default();
    for index in 2..=10_000 {
        control.check(target)?;
        let mut name = OsString::from(base);
        name.push(format!(" ({index})"));
        if !directory && let Some(ext) = target.extension() {
            name.push(".");
            name.push(ext);
        }
        let sibling = target.with_file_name(name);
        if optional_stamp(ops, &sibling)?.is_none() {
            return Ok(sibling);
        }
    }
    Err(OperationError::at(
        xfm_core::tr("未找到可用的副本名称"),
        target,
        io::ErrorKind::AlreadyExists.into(),
    ))
}

fn copy_permissions(metadata: &Metadata) -> fs::Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // 目标对象可能有不同所有者,复制普通模式位,不继承提权位.
        fs::Permissions::from_mode(metadata.permissions().mode() & 0o777)
    }
    #[cfg(windows)]
    metadata.permissions()
}

fn times(metadata: &Metadata) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(accessed) = metadata.accessed() {
        times = times.set_accessed(accessed);
    }
    if let Ok(modified) = metadata.modified() {
        times = times.set_modified(modified);
    }
    times
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    struct DelayedRead {
        blocked: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
        reset: bool,
    }

    impl Read for DelayedRead {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.blocked.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(5)).unwrap();
            if self.reset {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            buffer[..3].copy_from_slice(b"def");
            Ok(3)
        }
    }

    #[test]
    fn stalled_read_allows_progress_and_cancel_without_writing_the_next_chunk() {
        for cancel in [true, false] {
            let control = TaskControl::default();
            let (blocked, waiting) = mpsc::channel();
            let (resume, release) = mpsc::channel();
            let mut input = b"abc".as_slice().chain(DelayedRead {
                blocked,
                release,
                reset: !cancel,
            });
            let mut staging = Vec::new();
            let error = std::thread::scope(|scope| {
                let job = scope.spawn(|| {
                    transfer(
                        &mut input,
                        &mut staging,
                        &mut [0; 3],
                        Transfer {
                            source: Path::new("source"),
                            target: Path::new("staging"),
                            expected: 6,
                            digest: None,
                            control: &control,
                        },
                    )
                });
                waiting.recv_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(control.progress().processed_bytes, 3);
                if cancel {
                    control.cancel();
                }
                resume.send(()).unwrap();
                job.join().unwrap().unwrap_err()
            });
            if cancel {
                assert!(error.is_cancelled());
            } else {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
                assert_eq!(error.path, Path::new("source"));
            }
            assert_eq!(staging, b"abc");
            assert_eq!(control.progress().processed_bytes, 3);
            assert_eq!(control.progress().processed_files, 0);
        }
    }

    struct ShortWrite {
        output: File,
        left: usize,
    }

    impl Write for ShortWrite {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if self.left == 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            let written = self.output.write(&buffer[..buffer.len().min(self.left)])?;
            self.left -= written;
            Ok(written)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.output.flush()
        }
    }

    #[test]
    fn short_write_followed_by_disk_full_is_an_error_not_a_completed_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::write(&source, b"abcdef").unwrap();
        let staging = dir.path().join("staging");
        let mut writer = ShortWrite {
            output: File::create_new(&staging).unwrap(),
            left: 3,
        };
        let control = TaskControl::default();
        let error = transfer(
            &mut File::open(&source).unwrap(),
            &mut writer,
            &mut [0; 6],
            Transfer {
                source: &source,
                target: &staging,
                expected: 6,
                digest: None,
                control: &control,
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(control.progress().processed_files, 0);
        assert_eq!(fs::read(&staging).unwrap(), b"abc");
        assert_eq!(fs::read(&source).unwrap(), b"abcdef");
    }
}
