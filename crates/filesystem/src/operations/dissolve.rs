//! 批量解散默认只移动第一层, 仅展开明确勾选的子目录. 所有目标都使用同卷排他改名, 仅空目录进入回收站
use super::*;
use std::collections::HashSet;
use xfm_core::tr;
use xfm_platform::{FileId, Platform, PreviewAccess};

#[derive(Clone, Debug)]
pub struct DissolvePlan {
    parent: PathBuf,
    pub(super) affected: PathBuf,
    parent_id: FileId,
    groups: Vec<Folder>,
    rows: Vec<DissolveRow>,
    skip: bool,
}
#[derive(Clone, Debug)]
struct Folder {
    path: PathBuf,
    stamp: FileStamp,
    range: std::ops::Range<usize>,
}
#[derive(Clone, Debug)]
pub struct DissolveRow {
    pub source: PathBuf,
    pub target: PathBuf,
    pub conflict: bool,
    #[cfg(windows)]
    zone: Option<[u8; 32]>,
    stamp: FileStamp,
}
impl DissolvePlan {
    pub fn relative<'a>(&self, path: &'a Path) -> &'a Path {
        path.strip_prefix(&self.parent).unwrap_or(path)
    }
    pub fn rows(&self) -> &[DissolveRow] {
        &self.rows
    }
    pub fn folders(&self) -> impl Iterator<Item = (&Path, std::ops::Range<usize>)> {
        self.groups
            .iter()
            .map(|g| (g.path.as_path(), g.range.clone()))
    }
    pub fn with_skip(mut self, skip: bool) -> Self {
        self.skip = skip;
        self
    }
    pub fn prepare(
        api: &dyn Platform,
        parent: &Path,
        paths: Vec<PathBuf>,
        cancel: impl Fn() -> bool,
    ) -> Result<Self> {
        Self::prepare_selected(api, parent, paths, HashSet::new(), cancel)
    }
    pub fn prepare_selected(
        api: &dyn Platform,
        parent: &Path,
        paths: Vec<PathBuf>,
        expand: HashSet<PathBuf>,
        cancel: impl Fn() -> bool,
    ) -> Result<Self> {
        Self::prepare_tree(api, parent, paths, expand, 0, cancel)
    }
    /// 从每个选中的文件夹起算. 0 保留所有子目录, usize::MAX 表示全部层级
    pub fn prepare_depth(
        api: &dyn Platform,
        parent: &Path,
        paths: Vec<PathBuf>,
        depth: usize,
        cancel: impl Fn() -> bool,
    ) -> Result<Self> {
        Self::prepare_tree(api, parent, paths, HashSet::new(), depth, cancel)
    }
    fn prepare_tree(
        api: &dyn Platform,
        parent: &Path,
        mut paths: Vec<PathBuf>,
        mut expand: HashSet<PathBuf>,
        depth: usize,
        cancel: impl Fn() -> bool,
    ) -> Result<Self> {
        let fail = || changed(tr("仅支持同一目录下的本地普通文件夹"), parent);
        let ops = api.file_ops().ok_or_else(fail)?;
        if paths.is_empty()
            || paths.len() > history::MAX_ROOTS
            || api.preview_summary_access(parent) != PreviewAccess::Local
        {
            return Err(fail());
        }
        let dest = CheckedDirectory::resolve(ops, parent)?;
        #[cfg(windows)]
        for component in dest.path.components() {
            if let std::path::Component::Normal(name) = component {
                validate_component(name).at(tr("名称无效"), &dest.path)?;
            }
        }
        // 只在生成计划时使用普通文件的批量元数据接口. 未支持的路径回退到句柄查询, 提交前仍逐项复核
        let batch = ops.supports_batch_stamp(&dest.path);
        let mut names = HashSet::new();
        let mut folders = HashSet::new();
        let mut groups = Vec::new();
        let mut rows = Vec::new();
        paths.sort();
        let mut pending = std::collections::VecDeque::new();
        for requested in paths {
            if cancel() {
                return Err(OperationError::cancelled(&requested));
            }
            if requested.parent() != Some(parent) {
                return Err(fail());
            }
            let name = requested.file_name().ok_or_else(fail)?;
            validate_component(name).at(tr("名称无效"), &requested)?;
            let path = dest.path.join(name);
            pending.push_back((requested, path, 0usize));
        }
        while let Some((requested, path, level)) = pending.pop_front() {
            if cancel() {
                return Err(OperationError::cancelled(&requested));
            }
            if api.preview_summary_access(&requested) != PreviewAccess::Local {
                return Err(fail());
            }
            let stamp = ops.inspect(&path).at(tr("无法读取目录"), &path)?.stamp;
            if stamp.kind != ObjectKind::Directory
                || stamp.id.0 != dest.id.0
                || !folders.insert(stamp.id)
            {
                return Err(fail());
            }
            ops.check_move_attributes(&path)
                .at(tr("无法移动项目"), &path)?;
            let start = rows.len();
            let mut children = Vec::new();
            for item in fs::read_dir(&path).at(tr("无法读取目录"), &path)? {
                if cancel() {
                    return Err(OperationError::cancelled(&path));
                }
                if start + children.len() + groups.len() + pending.len() + 1 >= history::MAX_ROOTS {
                    return Err(OperationError::at(
                        tr("超过撤销记录上限, 请分批解散"),
                        &path,
                        io::ErrorKind::FileTooLarge.into(),
                    ));
                }
                children.push(item.at(tr("无法读取目录"), &path)?.path());
            }
            children.sort();
            for source in children {
                if cancel() {
                    return Err(OperationError::cancelled(&path));
                }
                let stamp = if batch {
                    ops.batch_stamp(&source)
                } else {
                    ops.inspect(&source).map(|i| i.stamp)
                }
                .at(tr("无法读取源项目"), &source)?;
                let name = source.file_name().ok_or_else(fail)?;
                validate_component(name).at(tr("名称无效"), &source)?;
                if !matches!(stamp.kind, ObjectKind::File | ObjectKind::Directory)
                    || stamp.id.0 != dest.id.0
                    || !api.preview_attributes_allowed(stamp.attributes)
                    || api.preview_summary_access(&requested.join(name)) != PreviewAccess::Local
                {
                    return Err(changed(tr("包含链接, 占位文件或跨卷项目"), &source));
                }
                let file = stamp.kind == ObjectKind::File;
                if (!file && level < depth) || expand.remove(&source) {
                    if file {
                        return Err(changed(tr("源项目已改变"), &source));
                    }
                    pending.push_back((requested.join(name), source, level + 1));
                    continue;
                }
                // 展开的目录会在出队时核对属性, 仅本层需要移动的项目在此核对
                #[cfg(windows)]
                let zone = source_zone(ops, &source, stamp)?;
                #[cfg(not(windows))]
                ops.check_move_attributes(&source)
                    .at(tr("无法移动项目"), &source)?;
                // 先预留所有原名, 防止自动改名占用随后一项的原名, 也让跳过模式只跳过真实冲突
                let target = dest.path.join(name);
                let conflict = !names.insert(name.to_string_lossy().to_lowercase())
                    || optional_stamp(ops, &target)?.is_some();
                rows.push(DissolveRow {
                    source,
                    target,
                    conflict,
                    #[cfg(windows)]
                    zone,
                    stamp,
                });
            }
            groups.push(Folder {
                path,
                stamp,
                range: start..rows.len(),
            });
        }
        if !expand.is_empty() {
            return Err(changed(tr("目录已改变"), parent));
        }
        let mut counters = std::collections::HashMap::new();
        for row in rows.iter_mut().filter(|row| row.conflict) {
            let name = row.source.file_name().ok_or_else(fail)?;
            let file = !row.folder();
            let stem = if file {
                row.source.file_stem().unwrap_or(name)
            } else {
                name
            };
            let ext = if file { row.source.extension() } else { None };
            let cursor = counters
                .entry((
                    stem.to_string_lossy().to_lowercase(),
                    ext.map(|v| v.to_string_lossy().to_lowercase()),
                ))
                .or_insert(2);
            loop {
                if cancel() {
                    return Err(OperationError::cancelled(&row.source));
                }
                if *cursor > 10002 {
                    return Err(changed(tr("无法生成可用名称"), &row.source));
                }
                let mut leaf = stem.to_owned();
                leaf.push(format!(" ({cursor})"));
                *cursor += 1;
                if let Some(ext) = ext {
                    leaf.push(".");
                    leaf.push(ext);
                }
                if !names.insert(leaf.to_string_lossy().to_lowercase()) {
                    continue;
                }
                validate_component(&leaf).at(tr("名称无效"), &row.source)?;
                let candidate = dest.path.join(leaf);
                if optional_stamp(ops, &candidate)?.is_none() {
                    row.target = candidate;
                    break;
                }
            }
        }
        Ok(Self {
            affected: parent.to_owned(),
            parent: dest.path,
            parent_id: dest.id,
            rows,
            groups,
            skip: false,
        })
    }
    pub(super) fn run(self, ops: &dyn FileOps, control: &TaskControl) -> Result<Report> {
        let destination = CheckedDirectory {
            path: self.parent.clone(),
            id: self.parent_id,
        };
        let _guard = ops
            .guard_directory(&self.parent)
            .at(tr("无法锁定目标目录"), &self.parent)?;
        destination.check(ops)?;
        let mut report = Report::default();
        let total = self.rows.len() + self.groups.len();
        control.update(|p| p.total_files = Some(total as u64));
        let mut trees = Vec::with_capacity(self.rows.len());
        // 在第一次写入前验证整个批次有足够的撤销凭据
        let mut descendants = 0usize;
        for group in &self.groups {
            control.check(&group.path)?;
            verify(ops, &group.path, group.stamp)?;
            for i in group.range.clone() {
                let row = &self.rows[i];
                control.check(&row.source)?;
                if self.skip && row.conflict {
                    trees.push(None);
                    continue;
                }
                row.check(ops)?;
                let tree = control
                    .local_tree(ops, &row.source, row.stamp, i)
                    .map_err(|e| {
                        OperationError::at(
                            e.message(),
                            &row.source,
                            io::ErrorKind::InvalidData.into(),
                        )
                    })?;
                descendants += tree.len();
                if descendants > history::MAX_CHILDREN {
                    return Err(changed(tr("超过撤销记录上限, 请分批解散"), &row.source));
                }
                trees.push(Some(tree));
            }
        }
        // 先处理最深的目录, 让撤销按相反顺序先还原父目录
        let mut groups = self.groups;
        groups.sort_by_key(|g| std::cmp::Reverse(g.path.components().count()));
        let mut modified = HashSet::new();
        let mut retained = HashSet::new();
        for group in groups {
            control.check(&group.path)?;
            let guard = ops
                .guard_directory(&group.path)
                .at(tr("无法锁定源目录"), &group.path)?;
            if modified.contains(&group.path) {
                // 本批已回收直接子目录, 父目录时间会变化. 仍检查标识, 类型和属性
                let now = ops
                    .inspect(&group.path)
                    .at(tr("无法读取目录"), &group.path)?
                    .stamp;
                if now.kind != ObjectKind::Directory
                    || now.id != group.stamp.id
                    || now.attributes != group.stamp.attributes
                {
                    return Err(changed(tr("目录已改变"), &group.path));
                }
            } else {
                verify(ops, &group.path, group.stamp)?;
            }
            let src = CheckedDirectory {
                path: group.path.clone(),
                id: group.stamp.id,
            };
            let mut keep = retained.contains(&group.path);
            for i in group.range {
                let row = &self.rows[i];
                control.check(&row.source)?;
                let Some(tree) = trees[i].take() else {
                    control.record_skip(&row.source, &row.target);
                    report.skipped += 1;
                    keep = true;
                    control.update(|p| p.processed_files += 1);
                    continue;
                };
                src.check(ops)?;
                destination.check(ops)?;
                row.check(ops)?;
                control.check_cancelled(&row.source)?;
                ops.rename_exclusive(&row.source, &row.target)
                    .at(tr("无法移动项目"), &row.source)?;
                control.record_local(
                    ops,
                    &row.source,
                    &row.target,
                    row.stamp,
                    Ok(tree),
                    history::LocalChange::Move,
                );
                control.committed(&row.source, || Some(row.target.clone()));
                control.update(|p| {
                    p.processed_files += 1;
                    p.completed_roots += 1;
                });
                let moved = ops
                    .inspect(&row.target)
                    .at(tr("无法核验移动结果"), &row.target)?
                    .stamp;
                #[cfg(windows)]
                row.verify_zone(ops, &row.target, moved)?;
                if !same_data(row.stamp, moved) {
                    return Err(changed(tr("无法核验移动结果"), &row.target));
                }
                if row.stamp.kind == ObjectKind::Directory {
                    report.directories += 1;
                } else {
                    report.files += 1;
                }
            }
            drop(guard);
            control.check(&group.path)?;
            let parent = group
                .path
                .parent()
                .ok_or_else(|| changed(tr("目录已改变"), &group.path))?
                .to_owned();
            if keep {
                retained.insert(parent);
            } else {
                modified.insert(parent);
                src.check(ops)?;
                destination.check(ops)?;
                if fs::read_dir(&group.path)
                    .at(tr("无法读取目录"), &group.path)?
                    .next()
                    .is_some()
                {
                    return Err(changed(tr("目录已改变"), &group.path));
                }
                let now = ops
                    .inspect(&group.path)
                    .at(tr("无法读取目录"), &group.path)?
                    .stamp;
                if now.id != src.id || now.kind != ObjectKind::Directory {
                    return Err(changed(tr("目录已改变"), &group.path));
                }
                control.check_cancelled(&group.path)?;
                let receipt = recycle_empty(ops, &group.path, now, control)?;
                control.record_shell(ops, &group.path, Some(&receipt), now);
                control.committed(&group.path, || None);
                report.directories += 1;
                control.update(|p| p.completed_roots += 1);
                if optional_stamp(ops, &group.path)?.is_some() {
                    return Err(changed(tr("无法核验空目录回收结果"), &group.path));
                }
            }
            control.update(|p| p.processed_files += 1);
        }
        Ok(report)
    }
}
// 先排他隔离, 避免按原路径回收后来创建的文件. 不用递归清理恢复目录
pub(super) fn recycle_empty(
    ops: &dyn FileOps,
    src: &Path,
    expected: FileStamp,
    control: &TaskControl,
) -> Result<PathBuf> {
    let changed_dir = || changed(tr("目录已改变"), src);
    let parent = src.parent().ok_or_else(changed_dir)?;
    let leaf = src.file_name().ok_or_else(changed_dir)?;
    let check_empty = |p: &Path| -> Result<()> {
        let stamp = ops.inspect(p).at(tr("无法读取目录"), p)?.stamp;
        if stamp.kind != ObjectKind::Directory
            || expected.id != stamp.id
            || fs::read_dir(p).at(tr("无法读取目录"), p)?.next().is_some()
        {
            return Err(changed_dir());
        }
        ops.check_move_attributes(p).at(tr("无法移动项目"), p)
    };
    check_empty(src)?;
    let directory = tempfile::Builder::new()
        .prefix("XFM-recovery-")
        .tempdir_in(parent)
        .at(tr("无法创建恢复目录"), parent)?
        .keep();
    let staged = directory.join(leaf);
    let result = (|| {
        let _guard = ops
            .guard_directory(&directory)
            .at(tr("无法锁定目标目录"), &directory)?;
        control.check_cancelled(src)?;
        ops.rename_exclusive(src, &staged)
            .at(tr("无法移动项目"), src)?;
        let recycle = (|| {
            check_empty(&staged)?;
            control.check_cancelled(src)?;
            ops.recycle_tracked(&staged)
                .at(tr("无法回收空目录, 已保留原目录"), src)?
                .ok_or_else(changed_dir)
        })();
        let rollback = |mut error: OperationError| {
            if ops
                .inspect(&staged)
                .is_ok_and(|f| f.stamp.id == expected.id)
            {
                if ops.rename_exclusive(&staged, src).is_err() {
                    error.action = tr("无法恢复原目录, 请检查恢复位置");
                    error.recovery = Some(staged.clone());
                }
            } else {
                error.action = tr("无法确认目录位置, 请检查原目录和回收站");
                error.path = src.to_owned();
            }
            error
        };
        let receipt = recycle.map_err(rollback)?;
        // 仍持有旧目录句柄的写入者可能越过隔离. 回执若包含内容, 先恢复再报告, 不污染之前的撤销记录
        if let Err(mut error) = check_empty(&receipt) {
            if ops
                .inspect(&receipt)
                .is_ok_and(|f| f.stamp.id == expected.id)
            {
                if ops.restore_recycled(&receipt, &staged).is_ok() {
                    return Err(rollback(changed_dir()));
                }
                error.action = tr("无法恢复原目录, 请检查恢复位置");
                error.recovery = Some(receipt);
            } else {
                error.action = tr("无法确认目录位置, 请检查原目录和回收站");
                error.path = src.to_owned();
            }
            return Err(error);
        }
        Ok(receipt)
    })();
    remove_recovery_parent(&staged);
    result
}

fn verify(ops: &dyn FileOps, path: &Path, expected: FileStamp) -> Result<()> {
    if optional_stamp(ops, path)? != Some(expected) {
        return Err(changed(tr("源项目已改变"), path));
    }
    Ok(())
}
// 解散只做同卷排他改名. 仅接受可完整核验的下载来源标记, 不删除或重建数据流
#[cfg(windows)]
fn source_zone(ops: &dyn FileOps, path: &Path, stamp: FileStamp) -> Result<Option<[u8; 32]>> {
    use sha2::{Digest, Sha256};
    if stamp.kind == ObjectKind::Directory {
        ops.check_move_attributes(path)
            .at(tr("无法移动项目"), path)?;
        return Ok(None);
    }
    Ok(ops
        .move_zone(path, stamp)
        .at(tr("无法移动项目"), path)?
        .map(|data| Sha256::digest(data).into()))
}
impl DissolveRow {
    #[cfg(windows)]
    fn verify_zone(&self, ops: &dyn FileOps, path: &Path, stamp: FileStamp) -> Result<()> {
        if source_zone(ops, path, stamp)? != self.zone {
            return Err(changed(tr("无法核验移动结果"), path));
        }
        Ok(())
    }
    pub fn folder(&self) -> bool {
        self.stamp.kind == ObjectKind::Directory
    }
    fn check(&self, ops: &dyn FileOps) -> Result<()> {
        verify(ops, &self.source, self.stamp)?;
        #[cfg(windows)]
        self.verify_zone(ops, &self.source, self.stamp)?;
        if optional_stamp(ops, &self.target)?.is_some() {
            return Err(changed(tr("目标已存在"), &self.target));
        }
        Ok(())
    }
}
