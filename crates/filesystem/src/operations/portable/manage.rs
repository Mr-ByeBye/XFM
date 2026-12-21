//! 破坏性操作严格区分已核对的设备对象与显示名. 仅用户确认后构造这些任务.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use xfm_platform::PortableEntry as Entry;

#[derive(Clone, Debug)]
pub enum DeviceAction {
    Create {
        parent: String,
        name: String,
    },
    Rename {
        parent: String,
        item: Entry,
        name: String,
    },
    Delete {
        parent: String,
        items: Vec<Entry>,
    },
    Pull {
        from: String,
        items: Vec<Entry>,
        parent: PathBuf,
    },
    Push {
        parent: String,
        sources: Vec<PathBuf>,
    },
    Between {
        from: String,
        items: Vec<Entry>,
        target: String,
        parent: String,
        moving: bool,
        native: bool,
    },
}
impl DeviceAction {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Create { .. } => tr("新建文件夹"),
            Self::Rename { .. } => tr("重命名"),
            Self::Delete { .. } => tr("永久删除"),
            Self::Between { moving: false, .. } => tr("复制"),
            _ => tr("移动"),
        }
    }
    pub fn moving(&self) -> bool {
        matches!(
            self,
            Self::Pull { .. } | Self::Push { .. } | Self::Between { moving: true, .. }
        )
    }
    pub fn count(&self) -> usize {
        match self {
            Self::Delete { items, .. } | Self::Pull { items, .. } | Self::Between { items, .. } => {
                items.len()
            }
            Self::Push { sources, .. } => sources.len(),
            _ => 1,
        }
    }
    pub(super) fn remaining(&mut self, n: usize) {
        match self {
            Self::Delete { items, .. } | Self::Pull { items, .. } | Self::Between { items, .. } => {
                items.drain(..n.min(items.len()));
            }
            Self::Push { sources, .. } => {
                sources.drain(..n.min(sources.len()));
            }
            _ => {}
        }
    }
}
fn label() -> &'static Path {
    Path::new(tr("便携设备"))
}
fn session<T: Send>(
    ops: &dyn FileOps,
    control: &TaskControl,
    device: &str,
    write: bool,
    mut run: impl FnMut(&mut Work<'_>) -> Result<T> + Send,
) -> Result<T> {
    control.check(label())?;
    let mut result = None;
    let status = ops.portable_session(device, write, control.cancelled.clone(), &mut |io| {
        result = Some(run(&mut Work {
            ops,
            io,
            control,
            report: Report::default(),
            seen: HashSet::new(),
            nodes: 0,
        }));
    });
    control.check_cancelled(label())?;
    status.at(
        tr("无法打开便携设备, 请解锁设备并选择文件传输后重试"),
        label(),
    )?;
    result.ok_or_else(|| changed(tr("复制失败"), label()))?
}
fn check_name(name: &str) -> Result<()> {
    unique(name, false, |_| Ok(false)).at(tr("名称无效"), Path::new(name))?;
    Ok(())
}
fn bump(r: &mut Report, folder: bool) {
    if folder {
        r.directories += 1
    } else {
        r.files += 1
    }
}
fn merge(r: &mut Report, a: Report) {
    r.files += a.files;
    r.directories += a.directories
}
pub(super) fn execute_device(
    ops: &dyn FileOps,
    c: &TaskControl,
    device: &str,
    action: &DeviceAction,
) -> Result<Report> {
    use DeviceAction::*;
    if let Between {
        from,
        items,
        target,
        parent,
        moving,
        native,
    } = action
    {
        let mut report = Report::default();
        if device == target && from == parent && *moving {
            return Err(changed(tr("目标目录已改变"), label()));
        }
        // 先检查整组选区, 避免把祖先目录写入自身后才发现循环.
        session(ops, c, device, false, |w| {
            for e in items {
                w.confirm(from, e)?;
                if device == target {
                    w.io.validate_target(e, parent)
                        .at(tr("目标目录已改变"), Path::new(&e.name))?;
                }
            }
            Ok(())
        })?;
        for e in items {
            let path = Path::new(&e.name);
            if device == target
                && *moving
                && *native
                && session(ops, c, device, true, |w| {
                    w.start(path, 0)?;
                    w.io.relocate(from, e, parent).at(tr("移动"), path)
                })?
            {
                bump(&mut report, e.folder);
            } else {
                // 两个驱动不共享 COM 会话. 一次暂存一个顶层选择, 不把整个文件装入内存.
                let tmp = tempfile::Builder::new()
                    .prefix("xfm-wpd-")
                    .tempdir()
                    .at(tr("无法新建临时文件"), path)?;
                let dir = CheckedDirectory::resolve(ops, tmp.path())?;
                let local = session(ops, c, device, false, |w| {
                    w.confirm(from, e)?;
                    w.download(e, &dir, 0, None)
                })?;
                let stamp = ops.inspect(&local).at(tr("无法读取源项目"), &local)?.stamp;
                let verified = session(ops, c, target, true, |w| {
                    if device == target {
                        w.io.validate_target(e, parent)
                            .at(tr("目标目录已改变"), path)?
                    }
                    w.send_checked(&local, stamp, parent, *moving)
                })?;
                if *moving {
                    session(ops, c, device, true, |w| {
                        let proof = w.proof(from, e, &local)?;
                        if proof.local != verified.1 {
                            return Err(changed(tr("源项目已改变"), path));
                        }
                        w.erase_checked(proof)
                    })?;
                }
                merge(&mut report, verified.0);
            }
            c.update(|p| p.completed_roots += 1)
        }
        return Ok(report);
    }
    session(ops, c, device, true, |w| {
        match action {
            Create { parent, name } => {
                check_name(name)?;
                w.io.create_folder(parent, name)
                    .at(tr("无法新建文件夹"), Path::new(name))?;
                w.report.directories = 1;
            }
            Rename { parent, item, name } => {
                check_name(name)?;
                w.io.rename(parent, item, name)
                    .at(tr("重命名"), Path::new(&item.name))?;
                bump(&mut w.report, item.folder)
            }
            Delete { parent, items } => {
                for e in items {
                    let mut proof = Proof::default();
                    w.collect(parent, e, None, 0, &mut proof)?;
                    w.erase_checked(proof)?;
                    c.update(|p| p.completed_roots += 1)
                }
            }
            Pull {
                from,
                items,
                parent,
            } => {
                let dir = CheckedDirectory::resolve(ops, parent)?;
                for item in items {
                    w.confirm(from, item)?;
                    let path = w.download(item, &dir, 0, None)?;
                    let proof = w.proof(from, item, &path)?;
                    w.erase_checked(proof)?;
                    c.update(|p| p.completed_roots += 1)
                }
            }
            Push { parent, sources } => {
                for (i, source) in sources.iter().enumerate() {
                    let path = checked_source(ops, source)?;
                    let stamp = ops.inspect(&path).at(tr("无法读取源项目"), &path)?.stamp;
                    if !c.queued_matches(i, stamp) {
                        return Err(changed(tr("源项目已改变"), &path));
                    }
                    let (r, local) = w.send_checked(&path, stamp, parent, true)?;
                    c.check(&path)?;
                    if local != snapshot(ops, c, &path)? {
                        return Err(changed(tr("源项目已改变"), &path));
                    }
                    c.check(&path)?;
                    ops.recycle(&path)
                        .at(tr("无法移入回收站, 已保留原件"), &path)?;
                    merge(&mut w.report, r);
                    c.update(|p| p.completed_roots += 1)
                }
            }
            Between { .. } => return Err(changed(tr("目标目录已改变"), label())),
        }
        Ok(std::mem::take(&mut w.report))
    })
}

type Local = BTreeMap<PathBuf, FileStamp>;
fn snapshot(ops: &dyn FileOps, c: &TaskControl, path: &Path) -> Result<Local> {
    let mut map = Local::new();
    let mut todo = vec![(path.to_owned(), 0)];
    while let Some((file, depth)) = todo.pop() {
        c.check(&file)?;
        if depth > 96 || map.len() > 500_000 {
            return Err(changed(tr("设备目录过大或内存不足"), &file));
        }
        let stamp = ops.inspect(&file).at(tr("无法读取源项目"), &file)?.stamp;
        if !matches!(stamp.kind, ObjectKind::Directory | ObjectKind::File) {
            return Err(changed(tr("无法读取源项目"), &file));
        }
        ops.check_move_attributes(&file)
            .at(tr("无法安全保留跨盘属性"), &file)?;
        if stamp.kind == ObjectKind::Directory {
            for entry in fs::read_dir(&file).at(tr("无法读取目录"), &file)? {
                c.check(&file)?;
                todo.push((entry.at(tr("无法读取目录"), &file)?.path(), depth + 1));
            }
        }
        map.insert(file, stamp);
    }
    Ok(map)
}
#[derive(Default)]
struct Proof {
    local: Local,
    // 后序删除, 绝不调用驱动的递归删除.
    entries: Vec<(String, Entry, Option<PathBuf>)>,
}
struct HashSink<'a>(&'a TaskControl, &'a Path, Sha256, u64);
impl Write for HashSink<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .check(self.1)
            .map_err(|_| io::ErrorKind::ConnectionAborted)?;
        self.2.update(buf);
        self.3 += buf.len() as u64;
        self.0.update(|p| p.verified_bytes += buf.len() as u64);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Work<'_> {
    fn confirm(&self, parent: &str, e: &Entry) -> Result<()> {
        self.control.check(Path::new(&e.name))?;
        if !e.available || parent.is_empty() || e.capacity.is_some() {
            return Err(changed(tr("源项目已改变"), Path::new(&e.name)));
        }
        self.io
            .confirm(parent, e)
            .at(tr("源项目已改变"), Path::new(&e.name))
    }
    fn proof(&mut self, parent: &str, e: &Entry, path: &Path) -> Result<Proof> {
        let mut proof = Proof::default();
        self.collect(parent, e, Some(path), 0, &mut proof)?;
        if proof.local != snapshot(self.ops, self.control, path)? {
            return Err(changed(tr("源项目已改变"), path));
        }
        Ok(proof)
    }
    fn collect(
        &mut self,
        parent: &str,
        e: &Entry,
        local: Option<&Path>,
        depth: usize,
        proof: &mut Proof,
    ) -> Result<()> {
        self.confirm(parent, e)?;
        let path = local.unwrap_or_else(|| Path::new(&e.name));
        self.nodes += 1;
        if self.nodes > 1_000_000 || depth > 96 || !self.seen.insert(e.id.clone()) {
            return Err(changed(tr("源项目已改变"), path));
        }
        if let Some(path) = local {
            let info = self.ops.inspect(path).at(tr("无法读取源项目"), path)?.stamp;
            if info.kind
                != if e.folder {
                    ObjectKind::Directory
                } else {
                    ObjectKind::File
                }
                || proof.local.insert(path.to_owned(), info).is_some()
            {
                return Err(changed(tr("源项目已改变"), path));
            }
            if !e.folder {
                self.verify_bytes(e, path, info)?;
            }
        }
        if e.folder {
            let children = self.io.children(&e.id).at(tr("无法读取目录"), path)?;
            let mut names = HashSet::new();
            for child in children {
                check_name(&child.name)?;
                if !names.insert(child.name.to_lowercase()) {
                    return Err(changed(tr("名称已存在"), path));
                }
                let sub = local.map(|p| p.join(&child.name));
                self.collect(&e.id, &child, sub.as_deref(), depth + 1, proof)?;
            }
        }
        self.seen.remove(&e.id);
        proof
            .entries
            .push((parent.into(), e.clone(), local.map(Path::to_owned)));
        Ok(())
    }
    fn verify_bytes(&self, e: &Entry, path: &Path, info: FileStamp) -> Result<()> {
        let c = self.control;
        c.update(|p| {
            p.current = Some(path.into());
            p.phase = TransferPhase::Verifying
        });
        let mut hash = HashSink(c, path, Sha256::new(), 0);
        self.io.download(e, &mut hash).at(tr("校验副本"), path)?;
        let mut file = self.ops.open_source(path).at(tr("无法读取源项目"), path)?;
        let mut buf = vec![0; 256 * 1024];
        let mut digest = Sha256::new();
        loop {
            c.check(path)?;
            let n = file.read(&mut buf).at(tr("无法读取源项目"), path)?;
            if n == 0 {
                break;
            }
            digest.update(&buf[..n]);
        }
        if info.bytes != hash.3
            || e.bytes != Some(hash.3)
            || hash.2.finalize() != digest.finalize()
            || self
                .ops
                .inspect_open_file(&file)
                .at(tr("无法读取源项目"), path)?
                .stamp
                != info
        {
            return Err(changed(tr("校验失败, 已保留原件"), path));
        }
        Ok(())
    }
    fn erase_checked(&mut self, proof: Proof) -> Result<()> {
        let deleting = proof.local.is_empty();
        for (parent, e, _) in &proof.entries {
            self.confirm(parent, e)?;
        }
        for (parent, e, local) in proof.entries {
            let path = Path::new(&e.name);
            self.control.check(path)?;
            self.control.update(|p| p.current = Some(path.into()));
            if let Some(dest) = local {
                let now = self
                    .ops
                    .inspect(&dest)
                    .at(tr("校验失败, 已保留原件"), &dest)?
                    .stamp;
                if proof.local.get(&dest) != Some(&now) {
                    return Err(changed(tr("目标目录已改变"), &dest));
                }
            }
            self.io.remove_one(&parent, &e).at(tr("永久删除"), path)?;
            if deleting {
                bump(&mut self.report, e.folder);
                self.control.update(|p| p.processed_files += 1)
            }
        }
        Ok(())
    }
    fn send_checked(
        &mut self,
        path: &Path,
        stamp: FileStamp,
        parent: &str,
        verify: bool,
    ) -> Result<(Report, Local)> {
        let before = if verify {
            snapshot(self.ops, self.control, path)?
        } else {
            Local::new()
        };
        let mut names = self.names(parent)?;
        let name = self.upload(path, stamp, parent, &mut names, 0)?;
        if verify {
            let items = self.io.children(parent).at(tr("无法读取目录"), path)?;
            let mut candidates = items.iter().filter(|e| e.name == name);
            let item = candidates
                .next()
                .ok_or_else(|| changed(tr("校验失败, 已保留原件"), path))?;
            if candidates.next().is_some() || self.proof(parent, item, path)?.local != before {
                return Err(changed(tr("校验失败, 已保留原件"), path));
            }
        }
        Ok((std::mem::take(&mut self.report), before))
    }
}
