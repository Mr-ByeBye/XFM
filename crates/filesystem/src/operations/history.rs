//! 窗口内撤销凭据. 不存放用户内容, 不执行覆盖或永久删除.
use super::*;
use std::sync::Arc;
use xfm_platform::FileId;

mod created;
mod replay;
pub(super) use created::CreatedPaths;

pub(super) const MAX_ROOTS: usize = 2048;
pub(super) const MAX_CHILDREN: usize = 8192;
type Tree = Vec<(PathBuf, FileStamp)>;
type Proof<T> = std::result::Result<T, UndoIssue>;
pub(super) type LocalTree = Proof<Tree>;

pub(super) enum LocalChange {
    Rename,
    BatchRename(i128),
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoIssue {
    Limit,
    Unverified,
    Cancelled,
    Unsupported,
    PermanentDelete,
}
impl UndoIssue {
    pub fn message(self) -> &'static str {
        xfm_core::tr(match self {
            Self::Limit => "撤销记录超过容量限制",
            Self::Unverified => "无法核实所有项目, 请检查文件是否已更改",
            Self::Cancelled => "已取消撤销记录核验",
            Self::Unsupported => "部分项目不支持安全撤销",
            Self::PermanentDelete => "永久删除",
        })
    }
}

/// 计数单位为独立的撤销根. 一棵新建树作为一项, 任一凭据缺失则不提供部分回放.
#[derive(Default, Debug)]
pub struct UndoBatch {
    pub items: Vec<Undo>,
    pub committed: usize,
    pub captured: usize,
    pub issue: Option<UndoIssue>,
}
impl UndoBatch {
    pub fn incomplete_reason(&self) -> Option<&'static str> {
        self.issue.map(UndoIssue::message)
    }
    fn push(&mut self, item: Proof<Undo>) {
        self.committed += 1;
        match item {
            Ok(item) if self.captured < MAX_ROOTS => {
                self.captured += 1;
                if self.issue.is_none() {
                    self.items.push(item);
                }
                return;
            }
            Ok(_) => {
                self.issue.get_or_insert(UndoIssue::Limit);
            }
            Err(reason) => {
                self.issue.get_or_insert(reason);
            }
        }
        self.items.clear();
    }
}
impl From<Vec<Undo>> for UndoBatch {
    fn from(items: Vec<Undo>) -> Self {
        let committed = items.len();
        if committed > MAX_ROOTS {
            return Self {
                committed,
                captured: MAX_ROOTS,
                issue: Some(UndoIssue::Limit),
                ..Self::default()
            };
        }
        Self {
            items,
            committed,
            captured: committed,
            issue: None,
        }
    }
}

#[derive(Clone, Debug)]
enum Reverse {
    RecycleShell,
    RestoreShell(PathBuf, FileId),
    Recycle,
    Rename(PathBuf, FileId),
    Move {
        to: PathBuf,
        parent: FileId,
        crossed_volume: bool,
    },
    Restore(PathBuf, FileId),
}
#[derive(Clone, Debug)]
pub struct Undo {
    path: PathBuf,
    stamp: FileStamp,
    parent: FileId,
    tree: Arc<Tree>,
    // 仅在还原同一对象时连接两次操作, 禁止用改名后的新时间覆盖中途发生的外部编辑.
    prior_changed: Option<i128>,
    replayed_from: Option<i128>,
    action: Reverse,
}
fn parent_id(ops: &dyn FileOps, p: &Path) -> Proof<FileId> {
    let dir = inspect(ops, p.parent().ok_or(UndoIssue::Unverified)?)?;
    (dir.kind == ObjectKind::Directory)
        .then_some(dir.id)
        .ok_or(UndoIssue::Unverified)
}
fn inspect(ops: &dyn FileOps, p: &Path) -> Proof<FileStamp> {
    ops.inspect(p)
        .map(|s| s.stamp)
        .map_err(|_| UndoIssue::Unverified)
}

fn snapshot(ops: &dyn FileOps, root: &Path, control: &TaskControl) -> Proof<Tree> {
    snapshot_with_workers(ops, root, control, 1)
}

fn snapshot_with_workers(
    ops: &dyn FileOps,
    root: &Path,
    control: &TaskControl,
    workers: u8,
) -> Proof<Tree> {
    let scan = Snapshot {
        ops,
        root,
        control,
        seen: std::sync::atomic::AtomicUsize::new(0),
    };
    let mut tree = scan.collect(vec![(PathBuf::new(), None)], Some(workers))?;
    control
        .check_cancelled(root)
        .map_err(|_| UndoIssue::Cancelled)?;
    tree.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(tree)
}

struct Snapshot<'a> {
    ops: &'a dyn FileOps,
    root: &'a Path,
    control: &'a TaskControl,
    seen: std::sync::atomic::AtomicUsize,
}

impl Snapshot<'_> {
    // 只有待发布副本的根允许按子目录拆分.所有分支共享同一个凭据上限.
    fn collect(
        &self,
        mut todo: Vec<(PathBuf, Option<FileStamp>)>,
        workers: Option<u8>,
    ) -> Proof<Tree> {
        let mut tree = Vec::new();
        let scan = if workers.is_none() {
            metadata_batch::Scan::InGroup
        } else {
            metadata_batch::Scan::Ordinary
        };
        while let Some((relative, expected)) = todo.pop() {
            let dir = self.root.join(&relative);
            self.control.check(&dir).map_err(|_| UndoIssue::Cancelled)?;
            // 排队等待期间目录可能被替换成链接.进入前按句柄再核对一次.
            if let Some(expected) = expected
                && inspect(self.ops, &dir)? != expected
            {
                return Err(UndoIssue::Unverified);
            }
            let mut paths = Vec::new();
            for entry in fs::read_dir(&dir).map_err(|_| UndoIssue::Unverified)? {
                self.control.check(&dir).map_err(|_| UndoIssue::Cancelled)?;
                if self.seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= MAX_CHILDREN {
                    return Err(UndoIssue::Limit);
                }
                paths.push(entry.map_err(|_| UndoIssue::Unverified)?.path());
            }
            let stamps = metadata_batch::inspect_many(
                self.ops,
                self.control,
                &dir,
                &paths,
                scan,
                PathBuf::as_path,
            )
            .map_err(|_| {
                if self.control.check_cancelled(&dir).is_err() {
                    UndoIssue::Cancelled
                } else {
                    UndoIssue::Unverified
                }
            })?;
            for (path, stamp) in paths.into_iter().zip(stamps) {
                let child = relative.join(path.file_name().ok_or(UndoIssue::Unverified)?);
                match stamp.kind {
                    ObjectKind::Directory => todo.push((child.clone(), Some(stamp))),
                    ObjectKind::File => {}
                    _ => return Err(UndoIssue::Unsupported),
                }
                tree.push((child, stamp));
            }
            if let Some(n) = workers
                && n > 1
                && expected.is_none()
                && todo.len() > 1
            {
                for branch in metadata_batch::grouped(&todo, usize::from(n), |part| {
                    self.collect(part.to_vec(), None)
                })? {
                    tree.extend(branch);
                }
                break;
            }
        }
        Ok(tree)
    }
}
impl Undo {
    pub fn follow_replay(&mut self, latest: &Self) {
        // 还原改名会改变 NTFS ChangeTime. 只接受本轮实际提交的同一对象, 不重新采信外部修改.
        if self.path == latest.path
            && self.parent == latest.parent
            && latest.replayed_from == Some(self.stamp.changed)
            && same_data(self.stamp, latest.stamp)
            && self.tree == latest.tree
        {
            self.stamp = latest.stamp
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn is_rename(&self) -> bool {
        matches!(self.action, Reverse::Rename(..))
    }
    /// 供剪贴板等只产生单个文件的调用者使用. 新建目录必须提供逐项凭据.
    pub fn created(ops: &dyn FileOps, p: &Path) -> Option<Self> {
        let stamp = inspect(ops, p).ok()?;
        (stamp.kind == ObjectKind::File).then_some(Self {
            path: p.to_owned(),
            prior_changed: None,
            replayed_from: None,
            stamp,
            tree: Arc::default(),
            parent: parent_id(ops, p).ok()?,
            action: Reverse::Recycle,
        })
    }
    pub(super) fn created_verified(
        ops: &dyn FileOps,
        path: &Path,
        expected: FileStamp,
    ) -> Option<Self> {
        Self::created(ops, path).filter(|item| item.stamp == expected)
    }
    fn capture(ops: &dyn FileOps, p: &Path, action: Reverse, control: &TaskControl) -> Proof<Self> {
        Self::capture_with_workers(ops, p, action, control, 1)
    }
    fn capture_with_workers(
        ops: &dyn FileOps,
        p: &Path,
        action: Reverse,
        control: &TaskControl,
        workers: u8,
    ) -> Proof<Self> {
        let stamp = inspect(ops, p)?;
        let parent = parent_id(ops, p)?;
        let tree = match stamp.kind {
            ObjectKind::Directory => {
                let tree = snapshot_with_workers(ops, p, control, workers)?;
                if inspect(ops, p)? != stamp || parent_id(ops, p)? != parent {
                    return Err(UndoIssue::Unverified);
                }
                tree
            }
            ObjectKind::File => Vec::new(),
            _ => return Err(UndoIssue::Unsupported),
        };
        Ok(Self {
            path: p.to_owned(),
            prior_changed: None,
            replayed_from: None,
            stamp,
            tree: Arc::new(tree),
            parent,
            action,
        })
    }
}

impl TaskControl {
    pub fn take_undo(&self) -> UndoBatch {
        std::mem::take(
            &mut *self
                .history
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
    pub fn take_history(&self) -> Vec<Undo> {
        self.take_undo().items
    }
    fn has_room(&self) -> bool {
        self.history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .captured
            < MAX_ROOTS
    }
    // 先校验容量, 磁盘扫描不持有历史锁. 失败也计入已提交数.
    fn record(&self, capture: impl FnOnce() -> Proof<Undo>) {
        let item = if self.has_room() {
            capture()
        } else {
            Err(UndoIssue::Limit)
        };
        self.history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(item)
    }
    pub(super) fn unverified_commit(&self) {
        self.record(|| Err(UndoIssue::Unverified));
    }
    pub(super) fn non_reversible(&self) {
        self.record(|| Err(UndoIssue::Unsupported));
    }
    // 普通复制在临时目录完成写入. 发布后不能再把目标中的外来文件收入撤销快照.
    pub(super) fn staged_copy(
        &self,
        ops: &dyn FileOps,
        payload: &Path,
        objects: u64,
        workers: u8,
    ) -> Proof<Undo> {
        if !self.has_room() || objects > MAX_CHILDREN as u64 + 1 {
            return Err(UndoIssue::Limit);
        }
        // 目标卷独立于源卷, 不能复用源端的设备判断.
        let workers = if workers > 1 && ops.supports_parallel_copy(payload) {
            workers
        } else {
            1
        };
        let item = Undo::capture_with_workers(ops, payload, Reverse::Recycle, self, workers)?;
        if item.tree.len() as u64 + 1 != objects {
            return Err(UndoIssue::Unverified);
        }
        Ok(item)
    }
    pub(super) fn record_reserved_copy(
        &self,
        dst: &Path,
        parent: FileId,
        stamp: Option<FileStamp>,
    ) {
        self.record(|| {
            Ok(Undo {
                path: dst.to_owned(),
                prior_changed: None,
                replayed_from: None,
                stamp: stamp.ok_or(UndoIssue::Unverified)?,
                tree: Arc::new(Vec::new()),
                parent,
                action: Reverse::Recycle,
            })
        })
    }
    pub(super) fn record_copy(
        &self,
        ops: &dyn FileOps,
        dst: &Path,
        parent: FileId,
        staged: Proof<Undo>,
    ) {
        self.record(|| {
            let mut item = staged?;
            let published = inspect(ops, dst)?;
            if !same_data(published, item.stamp) || parent_id(ops, dst)? != parent {
                return Err(UndoIssue::Unverified);
            }
            item.path = dst.to_owned();
            item.stamp = published;
            item.parent = parent;
            Ok(item)
        })
    }
    // 同卷改名不改变后代身份. 把原来提交后的单次扫描移到提交前, 防止采信发布后夹入的文件.
    pub(super) fn local_tree(
        &self,
        ops: &dyn FileOps,
        src: &Path,
        expected: FileStamp,
        index: usize,
    ) -> LocalTree {
        match expected.kind {
            ObjectKind::File => Ok(Vec::new()),
            ObjectKind::Directory => {
                if index >= MAX_ROOTS || !self.has_room() {
                    return Err(UndoIssue::Limit);
                }
                if inspect(ops, src)? != expected {
                    return Err(UndoIssue::Unverified);
                }
                snapshot(ops, src, self)
            }
            _ => Err(UndoIssue::Unsupported),
        }
    }
    pub(super) fn record_local(
        &self,
        ops: &dyn FileOps,
        src: &Path,
        dst: &Path,
        expected: FileStamp,
        tree: LocalTree,
        change: LocalChange,
    ) {
        self.record(|| {
            let tree = tree?;
            let stamp = inspect(ops, dst)?;
            if !same_data(expected, stamp)
                || matches!(change, LocalChange::BatchRename(_)) && expected != stamp
            {
                return Err(UndoIssue::Unverified);
            }
            let parent = parent_id(ops, src)?;
            let action = match change {
                LocalChange::Move => Reverse::Move {
                    to: src.to_owned(),
                    parent,
                    crossed_volume: false,
                },
                LocalChange::Rename | LocalChange::BatchRename(_) => {
                    Reverse::Rename(src.to_owned(), parent)
                }
            };
            Ok(Undo {
                path: dst.to_owned(),
                stamp,
                prior_changed: Some(match change {
                    LocalChange::BatchRename(original) => original,
                    _ => expected.changed,
                }),
                replayed_from: None,
                parent: parent_id(ops, dst)?,
                tree: Arc::new(tree),
                action,
            })
        })
    }
    pub(super) fn record_verified_move(
        &self,
        ops: &dyn FileOps,
        src: &Path,
        dst: &Path,
        published: FileStamp,
        verified: &mut [(PathBuf, FileStamp)],
    ) {
        self.record(|| {
            // compare_at 按先根次序输出. 根的改名时间可能改变, 后代必须与逐项校验过的副本完全一致.
            let ((root, expected), children) =
                verified.split_first_mut().ok_or(UndoIssue::Unverified)?;
            if !root.as_os_str().is_empty() || !same_data(*expected, published) {
                return Err(UndoIssue::Unverified);
            }
            if children.len() > MAX_CHILDREN {
                return Err(UndoIssue::Limit);
            }
            let action = Reverse::Move {
                to: src.to_owned(),
                parent: parent_id(ops, src)?,
                crossed_volume: true,
            };
            let item = Undo::capture(ops, dst, action, self)?;
            children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            if item.stamp != published || item.tree.as_slice() != children {
                return Err(UndoIssue::Unverified);
            }
            Ok(item)
        })
    }
    pub(super) fn record_shell(
        &self,
        ops: &dyn FileOps,
        src: &Path,
        dst: Option<&Path>,
        expected: FileStamp,
    ) {
        self.record(|| {
            let dst = dst.ok_or(UndoIssue::Unsupported)?;
            let action = Reverse::RestoreShell(src.to_owned(), parent_id(ops, src)?);
            let mut item = Undo::capture(ops, dst, action, &TaskControl::default())?;
            if item.stamp.id != expected.id
                || item.stamp.kind != ObjectKind::Directory
                || !item.tree.is_empty()
            {
                return Err(UndoIssue::Unverified);
            }
            item.prior_changed = Some(expected.changed);
            Ok(item)
        })
    }
    pub(super) fn record_trash(
        &self,
        ops: &dyn FileOps,
        src: &Path,
        dst: Option<&Path>,
        expected: FileStamp,
    ) {
        self.record(|| {
            let dst = dst.ok_or(UndoIssue::Unsupported)?;
            let action = Reverse::Restore(src.to_owned(), parent_id(ops, src)?);
            let mut item = Undo::capture(ops, dst, action, self)?;
            item.prior_changed = Some(expected.changed);
            if item.stamp.id != expected.id {
                return Err(UndoIssue::Unverified);
            }
            Ok(item)
        })
    }
}

#[cfg(all(test, windows))]
mod snapshot_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use xfm_platform_windows::Windows;

    #[test]
    fn branches_share_limit_and_reject_replaced_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for i in 0..10 {
            let d = root.join(i.to_string());
            fs::create_dir(&d).unwrap();
            fs::write(d.join("data"), b"x").unwrap();
        }
        let task = TaskControl::default();
        let scan = |slots| Snapshot {
            ops: &Windows,
            root,
            control: &task,
            seen: AtomicUsize::new(MAX_CHILDREN - slots),
        };
        let read = |slots| scan(slots).collect(vec![(PathBuf::new(), None)], Some(6));
        assert_eq!(read(20).unwrap().len(), 20);
        assert_eq!(read(19).unwrap_err(), UndoIssue::Limit);
        let dir = root.join("8");
        let expected = inspect(&Windows, &dir).unwrap();
        fs::rename(&dir, root.join("before")).unwrap();
        fs::create_dir(&dir).unwrap();
        assert_eq!(
            scan(20)
                .collect(vec![("8".into(), Some(expected))], None)
                .unwrap_err(),
            UndoIssue::Unverified
        );
        assert_eq!(fs::read(root.join("before/data")).unwrap(), b"x");
        task.cancel();
        assert_eq!(read(20).unwrap_err(), UndoIssue::Cancelled);
    }
}
