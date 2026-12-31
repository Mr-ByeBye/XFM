use super::*;
use crate::operations::{UndoIssue, history::LocalChange};

#[derive(Debug)]
struct MoveSource {
    original: PathBuf,
    path: PathBuf,
    stamp: FileStamp,
    same_local: bool,
}

#[derive(Clone, Debug)]
pub struct MovePlan {
    pub parent: PathBuf,
    destination: xfm_platform::FileId,
    entries: std::sync::Arc<[MoveSource]>,
    start: usize,
    local_only: bool,
    // 仅用于单项撤销. 保留两者时路径的叶名称已改变, 不能沿用当前名称.
    restore_name: Option<OsString>,
}

// 同盘自动移动仅用于规范化后落在同一本机驱动器且卷序列号相同的路径.
// SMB 的卷序列号可能相同或缺失, 不能据此推断两个共享间可安全改名.
#[cfg(windows)]
fn same_local_drive(path: &Path, id: FileId, target: &CheckedDirectory) -> bool {
    use std::path::{Component, Prefix};
    let letter = |path: &Path| match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some(d.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    };
    id.0 != 0
        && id.0 == target.id.0
        && letter(path).is_some_and(|d| Some(d) == letter(&target.path))
}

#[cfg(target_os = "macos")]
fn same_local_drive(_: &Path, id: FileId, target: &CheckedDirectory) -> bool {
    // st_dev 区分同一块磁盘上的不同挂载卷.挂载点本身在 prepare 中另行拒绝.
    id.0 != 0 && id.0 == target.id.0
}

impl MovePlan {
    /// 仅供后台悬停与松手判断, 按来源父目录去重, 不遍历目录内容.
    /// 真正入队前继续用 prepare 核对每一个对象, 不将提示当成授权.
    pub fn same_volume_hint(ops: &dyn FileOps, sources: &[PathBuf], parent: &Path) -> bool {
        let Ok(target) = CheckedDirectory::resolve(ops, parent) else {
            return false;
        };
        let mut checked = HashSet::new();
        !sources.is_empty()
            && sources.iter().all(|p| {
                let Some(folder) = p.parent() else {
                    return false;
                };
                !checked.insert(folder)
                    || CheckedDirectory::resolve(ops, folder)
                        .is_ok_and(|dir| same_local_drive(&dir.path, dir.id, &target))
            })
    }
    pub fn same_local_volume(&self) -> bool {
        self.start < self.entries.len() && self.entries[self.start..].iter().all(|e| e.same_local)
    }
    #[cfg(windows)]
    pub fn cross_volume_count(&self) -> usize {
        self.entries[self.start..]
            .iter()
            .filter(|e| {
                e.stamp.id.0 != 0 && self.destination.0 != 0 && e.stamp.id.0 != self.destination.0
            })
            .count()
    }
    /// 未明确选择跨盘移动时, 系统报告跨设备也不能自动转为复制后回收源.
    pub fn local_only(mut self) -> Result<Self> {
        if !self.same_local_volume() {
            return Err(changed(
                xfm_core::tr("目标卷已改变, 请重新操作"),
                &self.parent,
            ));
        }
        self.local_only = true;
        Ok(self)
    }

    pub fn prepare(ops: &dyn FileOps, sources: Vec<PathBuf>, parent: &Path) -> Result<Self> {
        Self::prepare_inner(ops, sources, parent, None)
    }

    pub(in crate::operations) fn prepare_replay(
        ops: &dyn FileOps,
        source: &Path,
        destination: &Path,
        crossed_volume: bool,
    ) -> Result<Self> {
        let invalid = || changed(xfm_core::tr("目标名称无效"), destination);
        let parent = destination.parent().ok_or_else(invalid)?;
        let name = destination.file_name().ok_or_else(invalid)?;
        let mut plan =
            Self::prepare_inner(ops, vec![source.to_owned()], parent, Some(name.to_owned()))?;
        plan.local_only = !crossed_volume;
        Ok(plan)
    }

    fn prepare_inner(
        ops: &dyn FileOps,
        sources: Vec<PathBuf>,
        parent: &Path,
        restore_name: Option<OsString>,
    ) -> Result<Self> {
        let dest = CheckedDirectory::resolve(ops, parent)?;
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        for source in sources {
            let path = checked_source(ops, &source)?;
            if !seen.insert(path.clone()) {
                continue;
            }
            let stamp = ops
                .inspect(&path)
                .at(xfm_core::tr("无法检查移动源"), &path)?
                .stamp;
            #[cfg(target_os = "macos")]
            if stamp.kind == ObjectKind::Directory
                && let Some(parent) = path.parent()
                && ops
                    .inspect(parent)
                    .at(xfm_core::tr("无法确认源卷"), parent)?
                    .stamp
                    .id
                    .0
                    != stamp.id.0
            {
                return Err(changed(xfm_core::tr("不能移动挂载卷根目录"), &path));
            }
            dest.reject_subtree(ops, stamp, &path)?;
            let name = restore_name
                .as_deref()
                .or_else(|| path.file_name())
                .unwrap_or_default();
            validate_component(name).at(xfm_core::tr("目标名称无效"), &path)?;
            if stamp.kind == ObjectKind::Unsupported
                || optional_stamp(ops, &dest.path.join(name))?
                    .is_some_and(|other| other.id == stamp.id)
            {
                return Err(OperationError::at(
                    xfm_core::tr("特殊项目或目标与源相同"),
                    &path,
                    io::ErrorKind::InvalidInput.into(),
                ));
            }
            roots.push(MoveSource {
                same_local: same_local_drive(&path, stamp.id, &dest),
                original: source,
                path,
                stamp,
            });
        }
        if let Some(item) = roots
            .iter()
            .find(|item| item.path.ancestors().skip(1).any(|dir| seen.contains(dir)))
        {
            return Err(OperationError::at(
                xfm_core::tr("不能同时移动上级目录和其中的项目"),
                &item.original,
                io::ErrorKind::InvalidInput.into(),
            ));
        }
        if roots.is_empty() {
            return Err(changed(xfm_core::tr("没有可移动的项目"), parent));
        }
        Ok(Self {
            parent: parent.to_owned(),
            destination: dest.id,
            entries: roots.into(),
            start: 0,
            local_only: false,
            restore_name,
        })
    }
    pub fn retarget(&self, ops: &dyn FileOps, parent: &Path) -> Result<Self> {
        let plan = Self::prepare(ops, self.paths().map(Path::to_owned).collect(), parent)?;
        let remaining = &self.entries[self.start..];
        if plan.entries.len() != remaining.len()
            || plan
                .entries
                .iter()
                .zip(remaining)
                .any(|(a, b)| a.path != b.path || a.stamp != b.stamp)
        {
            return Err(changed(xfm_core::tr("移动源已改变, 请重新选择"), parent));
        }
        if self.local_only {
            return plan.local_only();
        }
        Ok(plan)
    }
    pub fn paths(&self) -> impl ExactSizeIterator<Item = &Path> + '_ {
        self.entries[self.start..]
            .iter()
            .map(|item| item.original.as_path())
    }
    pub fn source(&self, index: usize) -> Option<&Path> {
        self.entries[self.start..]
            .get(index)
            .map(|item| item.original.as_path())
    }
    pub fn remaining(&mut self, done: usize) {
        self.start += done.min(self.entries.len() - self.start);
    }
}
pub(in crate::operations) fn run(
    ops: &dyn FileOps,
    plan: MovePlan,
    control: &TaskControl,
    conflict: impl FnMut(&Conflict) -> Answer,
) -> Result<Report> {
    control.check(&plan.parent)?;
    let dest = CheckedDirectory::resolve(ops, &plan.parent)?;
    if dest.id != plan.destination {
        return Err(changed(xfm_core::tr("移动目标目录已改变"), &plan.parent));
    }
    let roots = &plan.entries[plan.start..];
    // 仅普通文件可直接汇总, 目录在确定需要跨卷后才扫描, 避免拖慢同卷改名
    let total = roots.iter().try_fold(0u64, |sum, item| {
        (item.stamp.kind == ObjectKind::File).then_some(())?;
        sum.checked_add(item.stamp.bytes)
    });
    control.update(|p| {
        p.total_files = Some(roots.len() as u64);
        p.move_total = total;
    });
    let mut worker = Copier {
        verify_copy: false,
        ops,
        control,
        conflict,
        answers: BTreeMap::new(),
        report: Report::default(),
        buffer: vec![],
        available: None,
    };
    let mut completed = 0u64;
    for (
        index,
        MoveSource {
            path,
            stamp,
            original,
            ..
        },
    ) in roots.iter().enumerate()
    {
        control.check(path)?;
        if checked_source(ops, original)? != *path {
            return Err(changed(xfm_core::tr("移动源目录已改变"), original));
        }
        control.update(|p| {
            p.move_completed = completed;
            p.current = Some(original.clone());
            p.phase = TransferPhase::Preparing;
            p.total_bytes = None;
            p.started = None;
            p.processed_bytes = 0;
            p.verified_bytes = 0;
        });
        completed = completed.saturating_add(stamp.bytes);
        control.check(path)?;
        dest.check(ops)?;
        let mut target = dest.path.join(
            plan.restore_name
                .as_deref()
                .or_else(|| path.file_name())
                .unwrap_or_default(),
        );
        if let Some(other) = optional_stamp(ops, &target)? {
            if plan.restore_name.is_some() {
                return Err(changed(xfm_core::tr("项目已更改或目标已存在"), &target));
            }
            let kind = ConflictKind::between(stamp.kind, other.kind);
            let action = if let Some(answer) = worker.answers.get(&kind) {
                answer.decision
            } else {
                // 移动不允许覆盖或合并, 避免部分移动后丢失源项目
                let answer = (worker.conflict)(&Conflict {
                    kind,
                    source: ConflictItem::new(path.clone(), *stamp),
                    target: ConflictItem::new(target.clone(), other),
                });
                if answer.repeat {
                    worker.answers.insert(kind, answer);
                }
                answer.decision
            };
            match action {
                Decision::Skip => {
                    control.record_skip(path, &target);
                    worker.report.skipped += 1;
                    control.update(|p| p.processed_files = index as u64 + 1);
                    continue;
                }
                Decision::KeepBoth => {
                    target = alternate(ops, control, &target, stamp.kind == ObjectKind::Directory)?
                }
                _ => {
                    control.cancel();
                    return Err(OperationError::cancelled(path));
                }
            }
        }
        control.check(path)?;
        let local_tree = if dest.id.0 == stamp.id.0 {
            control.local_tree(ops, path, *stamp, 0)
        } else {
            // 已知跨卷时不重复预扫, 实际提交后的凭据来自复制校验清单.
            Err(UndoIssue::Unverified)
        };
        dest.check(ops)?;
        verify(ops, path, *stamp, xfm_core::tr("源项目已改变"))?;
        control.check_cancelled(path)?;
        // 先尝试系统的同卷排他改名, 仅明确的跨设备错误允许切换到复制流程
        match ops.rename_exclusive(path, &target) {
            Ok(()) => {
                control.record_local(ops, path, &target, *stamp, local_tree, LocalChange::Move)
            }
            Err(e)
                if e.kind() == io::ErrorKind::CrossesDevices
                    || (cfg!(windows) && matches!(e.raw_os_error(), Some(17 | -2147024879))) =>
            {
                if plan.local_only {
                    return Err(OperationError::at(
                        xfm_core::tr("目标卷已改变, 请重新操作"),
                        path,
                        e,
                    ));
                }
                worker.cross_volume(path, *stamp, &dest, &target, plan.restore_name.is_some())?;
            }
            Err(e) => return Err(OperationError::at(xfm_core::tr("无法移动项目"), path, e)),
        };
        control.committed(original, || {
            target.file_name().map(|name| plan.parent.join(name))
        });
        if stamp.kind == ObjectKind::Directory {
            worker.report.directories += 1
        } else {
            worker.report.files += 1
        }
        control.update(|p| p.processed_files = index as u64 + 1);
    }
    Ok(worker.report)
}

#[cfg(windows)]
impl Node {
    pub(super) fn read_zone(
        &self,
        ops: &dyn FileOps,
        path: &Path,
        stamp: FileStamp,
    ) -> Result<Vec<u8>> {
        let failed = xfm_core::tr("文件来源标记校验失败, 已保留原件");
        let bytes = ops
            .move_zone(path, stamp)
            .at(failed, path)?
            .ok_or_else(|| changed(failed, path))?;
        if self.zone_digest.as_deref().map(|h| h.as_slice()) != Some(&Sha256::digest(&bytes)[..]) {
            return Err(changed(failed, path));
        }
        Ok(bytes)
    }

    // 临时副本通过校验后仍要核对发布后的标记, 尤其是提交会改变时间戳的根文件.
    fn verify_published_zones(
        &self,
        ops: &dyn FileOps,
        target: &Path,
        control: &TaskControl,
    ) -> Result<()> {
        control.check(&self.source)?;
        if self.zone_digest.is_some() {
            let stamp = ops
                .inspect(target)
                .at(xfm_core::tr("目标检查失败, 已保留源项目"), target)?
                .stamp;
            self.read_zone(ops, target, stamp)?;
            self.read_zone(ops, &self.source, self.stamp)?;
        }
        for child in &self.children {
            if child.zone_digest.is_some() || !child.children.is_empty() {
                child.verify_published_zones(ops, &target.join(child.name()), control)?;
            }
        }
        Ok(())
    }
}

impl<F: FnMut(&Conflict) -> Answer> Copier<'_, F> {
    fn cross_volume(
        &mut self,
        path: &Path,
        stamp: FileStamp,
        parent: &CheckedDirectory,
        target: &Path,
        replay: bool,
    ) -> Result<()> {
        verify(self.ops, path, stamp, xfm_core::tr("移动源已改变"))?;
        let mut node = Node::scan(
            self.ops,
            path.to_owned(),
            stamp,
            &mut HashSet::new(),
            Scan::Ordinary,
            self.control,
        )?;
        let extra = self.check_attributes(&mut node)?;
        check_space(
            &parent.path,
            node.bytes.saturating_add(extra),
            self.ops.available_bytes(&parent.path),
        )?;
        self.buffer.resize(CHUNK, 0);
        let stage = tempfile::Builder::new()
            .prefix(".xfm-transfer-")
            .tempdir_in(&parent.path)
            .at(xfm_core::tr("无法准备跨盘移动"), target)?;
        let payload = stage.path().join("item");
        self.control.update(|p| {
            p.total_bytes = Some(node.bytes);
            p.phase = TransferPhase::Copying;
            p.started = Some(std::time::Instant::now());
        });
        let mut hashes = Vec::new();
        self.stage(&node, &payload, &mut Staging::Move(&mut hashes))?;
        self.control.update(|p| {
            p.phase = TransferPhase::Verifying;
            p.started = Some(std::time::Instant::now());
        });
        #[cfg(target_os = "macos")]
        self.copy_move_metadata(&node, &payload)?;
        let mut verified = Vec::new();
        let mut hashes = hashes.into_iter();
        self.compare_at(&node, &payload, Path::new(""), &mut verified, &mut hashes)?;
        if hashes.next().is_some() {
            return Err(changed(xfm_core::tr("校验数量不一致"), path));
        }
        self.control.update(|p| p.phase = TransferPhase::Publishing);
        node.verify_tree(self.ops, self.control)?;
        self.control.check(path)?;
        parent.check(self.ops)?;
        verify(self.ops, path, stamp, xfm_core::tr("移动源已改变"))?;
        self.control.check_cancelled(path)?;
        self.ops
            .rename_exclusive(&payload, target)
            .at(xfm_core::tr("无法提交移动目标"), target)?;
        self.finish_published_move(&node, parent, target, verified)
            // 目标已可见, 不按普通取消自动关闭或继续下一个任务
            .map_err(|error| {
                // 回放失败的原记录仍在待重试栈中, 不能让未完成项污染成功项的反向记录.
                if !replay {
                    self.control.unverified_commit();
                }
                error.after_move_commit(target)
            })
    }

    fn finish_published_move(
        &self,
        node: &Node,
        parent: &CheckedDirectory,
        target: &Path,
        mut verified: Vec<(PathBuf, FileStamp)>,
    ) -> Result<()> {
        let path = &node.source;
        self.control.check(path)?;
        let published = self
            .ops
            .inspect(target)
            .at(xfm_core::tr("目标检查失败, 已保留源项目"), target)?
            .stamp;
        self.control.update(|p| {
            p.phase = TransferPhase::Recycling;
            p.current = Some(path.clone());
        });
        self.control.check_cancelled(path)?;
        // 通知及暂停都可能让出执行权. 在最后一次通知之后完整核对两棵树,
        // 如果检查期间暂停过, 恢复后不能沿用暂停前检查过的部分.
        loop {
            let epoch = self.control.pause_epoch();
            // 提交改变根的时间戳, 用文件身份检查根, 再检查每个子项
            for (relative, expected) in &verified {
                self.control.check(path)?;
                let dst = if relative.as_os_str().is_empty() {
                    target.to_owned()
                } else {
                    target.join(relative)
                };
                let now = self
                    .ops
                    .inspect(&dst)
                    .at(xfm_core::tr("目标检查失败, 已保留源项目"), &dst)?
                    .stamp;
                if !super::super::safety::same_data(now, *expected)
                    || (!relative.as_os_str().is_empty() && now != *expected)
                {
                    return Err(changed(xfm_core::tr("目标已改变, 已保留源项目"), &dst));
                }
            }
            #[cfg(windows)]
            node.verify_published_zones(self.ops, target, self.control)?;
            node.verify_tree(self.ops, self.control)?;
            self.control.check(path)?;
            parent.check(self.ops)?;
            verify(self.ops, path, node.stamp, xfm_core::tr("移动源已改变"))?;
            verify(
                self.ops,
                target,
                published,
                xfm_core::tr("目标已改变, 已保留源项目"),
            )?;
            self.control.check_cancelled(path)?;
            if epoch == self.control.pause_epoch() {
                break;
            }
        }
        self.ops.recycle(path).at(
            xfm_core::tr("目标已通过校验, 源项目无法安全回收, 请检查两处"),
            path,
        )?;
        self.control
            .record_verified_move(self.ops, path, target, published, &mut verified);
        Ok(())
    }
    #[cfg(target_os = "macos")]
    fn copy_move_metadata(&self, node: &Node, target: &Path) -> Result<()> {
        for child in &node.children {
            self.copy_move_metadata(child, &target.join(child.name()))?;
        }
        self.control.check(&node.source)?;
        verify(
            self.ops,
            &node.source,
            node.stamp,
            xfm_core::tr("移动源已改变"),
        )?;
        self.ops.copy_move_metadata(&node.source, target).at(
            xfm_core::tr("无法保留扩展属性或 ACL, 已保留原件"),
            &node.source,
        )
    }
    fn check_attributes(&self, node: &mut Node) -> Result<u64> {
        self.control.check(&node.source)?;
        // EFS 加密或链接不能降级为普通文件
        if !matches!(node.stamp.kind, ObjectKind::File | ObjectKind::Directory)
            || (cfg!(windows) && node.stamp.attributes & 0x4000 != 0)
        {
            return Err(OperationError::at(
                xfm_core::tr("不跨盘移动链接或加密文件"),
                &node.source,
                io::ErrorKind::Unsupported.into(),
            ));
        }
        let mut extra = 0u64;
        #[cfg(windows)]
        if let Some(zone) = self
            .ops
            .move_zone(&node.source, node.stamp)
            .at(xfm_core::tr("无法安全保留跨盘属性"), &node.source)?
        {
            extra = zone.len() as u64;
            node.zone_digest = Some(Box::new(Sha256::digest(&zone).into()));
        }
        #[cfg(not(windows))]
        self.ops
            .check_move_attributes(&node.source)
            .at(xfm_core::tr("无法安全保留跨盘属性"), &node.source)?;
        for child in &mut node.children {
            extra = extra.saturating_add(self.check_attributes(child)?);
        }
        Ok(extra)
    }
    fn compare_at(
        &mut self,
        node: &Node,
        base: &Path,
        relative: &Path,
        verified: &mut Vec<(PathBuf, FileStamp)>,
        hashes: &mut impl Iterator<Item = [u8; 32]>,
    ) -> Result<()> {
        self.control.check(&node.source)?;
        let target = if relative.as_os_str().is_empty() {
            base.to_owned()
        } else {
            base.join(relative)
        };
        let copy = self
            .ops
            .inspect(&target)
            .at(xfm_core::tr("无法校验副本"), &target)?
            .stamp;
        if copy.kind == ObjectKind::File {
            self.control
                .update(|p| p.current = Some(node.source.clone()));
        }
        if copy.kind != node.stamp.kind
            || (copy.kind == ObjectKind::File
                && (copy.bytes != node.stamp.bytes
                    || hashes
                        .next()
                        .ok_or_else(|| changed(xfm_core::tr("缺少源文件校验值"), &node.source))?
                        != self.fingerprint(&target, copy, true)?))
        {
            return Err(changed(
                xfm_core::tr("副本校验未通过, 已保留源项目"),
                &target,
            ));
        }
        #[cfg(windows)]
        if node.zone_digest.is_some() {
            node.read_zone(self.ops, &target, copy)?;
        }
        verified.push((relative.to_owned(), copy));
        for child in &node.children {
            self.compare_at(child, base, &relative.join(child.name()), verified, hashes)?
        }
        Ok(())
    }
}
