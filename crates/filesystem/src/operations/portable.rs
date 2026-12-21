//! 设备传输复用任务控制器, 对象 ID 永远不参与本地路径拼接.
use super::*;
use std::{
    collections::HashSet,
    io::{Read, Write},
};
use xfm_core::tr;
use xfm_platform::{PortableEntry, PortableIo};

#[derive(Clone, Debug)]
pub enum PortableCopy {
    Virtual {
        batch: virtual_tree::Batch,
        parent: PathBuf,
    },
    Manage {
        device: String,
        action: DeviceAction,
    },
    Download {
        device: String,
        items: Vec<PortableEntry>,
        parent: PathBuf,
    },
    Upload {
        lease: Option<std::sync::Arc<xfm_platform::StagedFiles>>,
        device: String,
        parent: String,
        sources: Vec<PathBuf>,
    },
}

mod virtual_tree;
impl PortableCopy {
    pub fn virtual_upload(
        (device, parent): (String, String),
        lease: xfm_platform::StagedFiles,
    ) -> Self {
        Self::Upload {
            device,
            parent,
            sources: lease.paths.clone(),
            lease: Some(std::sync::Arc::new(lease)),
        }
    }
    pub fn virtual_files(
        source: std::sync::Arc<dyn xfm_platform::ExportFiles>,
        parent: PathBuf,
    ) -> Self {
        Self::Virtual {
            batch: virtual_tree::Batch { source, skip: 0 },
            parent,
        }
    }
    pub(super) fn destination(&self) -> Option<&Path> {
        match self {
            Self::Manage {
                action: DeviceAction::Pull { parent, .. },
                ..
            } => Some(parent),
            Self::Virtual { parent, .. } | Self::Download { parent, .. } => Some(parent),
            _ => None,
        }
    }
    pub fn remaining(&mut self, n: usize) {
        match self {
            Self::Virtual { batch, .. } => batch.skip = batch.skip.saturating_add(n),
            Self::Manage { action, .. } => action.remaining(n),
            Self::Download { items, .. } => {
                items.drain(..n.min(items.len()));
            }
            Self::Upload { sources, .. } => {
                sources.drain(..n.min(sources.len()));
            }
        }
    }
}

mod manage;
pub use manage::DeviceAction;
#[cfg(test)]
mod tests;

pub(super) fn run(ops: &dyn FileOps, job: PortableCopy, control: &TaskControl) -> Result<Report> {
    let (device, write) = match &job {
        PortableCopy::Virtual { batch, parent } => return batch.run(ops, control, parent),
        PortableCopy::Manage { device, action } => {
            return manage::execute_device(ops, control, device, action);
        }
        PortableCopy::Download { device, .. } => (device, false),
        PortableCopy::Upload { device, .. } => (device, true),
    };
    let mut result = None;
    let label = Path::new(tr("便携设备"));
    control.check(label)?;
    let status = ops.portable_session(device, write, control.cancelled.clone(), &mut |io| {
        result = Some(copy(ops, io, control, &job));
    });
    control.check_cancelled(label)?;
    status.at(
        tr("无法打开便携设备, 请解锁设备并选择文件传输后重试"),
        label,
    )?;
    result.ok_or_else(|| changed(tr("复制失败"), label))?
}

fn copy(
    ops: &dyn FileOps,
    io: &dyn PortableIo,
    control: &TaskControl,
    job: &PortableCopy,
) -> Result<Report> {
    let mut work = Work {
        ops,
        io,
        control,
        report: Report::default(),
        seen: HashSet::new(),
        nodes: 0,
    };
    match job {
        PortableCopy::Virtual { .. } | PortableCopy::Manage { .. } => {
            return Err(changed(tr("无法读取源项目"), Path::new("")));
        }
        PortableCopy::Download { items, parent, .. } => {
            let dir = CheckedDirectory::resolve(ops, parent)?;
            let total = items.iter().try_fold(0u64, |n, e| n.checked_add(e.bytes?));
            control.update(|p| {
                p.total_bytes = total;
                p.total_files = total.map(|_| items.len() as u64)
            });
            if let (Some(n), Some(free)) = (total, ops.available_bytes(&dir.path))
                && n > free
            {
                return Err(OperationError::at(
                    tr("磁盘空间不足"),
                    parent,
                    io::ErrorKind::StorageFull.into(),
                ));
            }
            for entry in items {
                let mut created = history::CreatedPaths::default();
                let result = work.download(entry, &dir, 0, Some(&mut created));
                created.finish(ops, control);
                result?;
                control.update(|p| p.completed_roots += 1);
            }
        }
        PortableCopy::Upload {
            sources, parent, ..
        } => {
            if parent.is_empty() {
                return Err(changed(tr("目标目录已改变"), Path::new("")));
            }
            let mut roots = Vec::new();
            let mut total = Some(0u64);
            for (i, source) in sources.iter().enumerate() {
                control.check(source)?;
                let path = checked_source(ops, source)?;
                let stamp = ops.inspect(&path).at(tr("无法读取源项目"), &path)?.stamp;
                if !control.queued_matches(i, stamp) {
                    return Err(changed(tr("源项目已改变"), &path));
                }
                total = total
                    .filter(|_| stamp.kind == ObjectKind::File)
                    .and_then(|n| n.checked_add(stamp.bytes));
                roots.push((path, stamp));
            }
            control.update(|p| {
                p.total_bytes = total;
                p.total_files = total.map(|_| roots.len() as u64)
            });
            let mut names = work.names(parent)?;
            for (path, stamp) in roots {
                work.upload(&path, stamp, parent, &mut names, 0)?;
                control.update(|p| p.completed_roots += 1);
            }
        }
    }
    Ok(work.report)
}

fn unique(
    name: &str,
    folder: bool,
    mut exists: impl FnMut(&str) -> io::Result<bool>,
) -> io::Result<String> {
    validate_component(name.as_ref())?;
    if name.contains(['/', '\\', ':', '\0']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if !exists(name)? {
        return Ok(name.into());
    }
    let stem = if folder {
        name
    } else {
        Path::new(name)
            .file_stem()
            .and_then(OsStr::to_str)
            .unwrap_or(name)
    };
    for n in 2..=10001 {
        let candidate = format!("{stem} ({n}){}", &name[stem.len()..]);
        validate_component(candidate.as_ref())?;
        if !exists(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

struct Work<'a> {
    ops: &'a dyn FileOps,
    io: &'a dyn PortableIo,
    control: &'a TaskControl,
    report: Report,
    seen: HashSet<String>,
    nodes: usize,
}
impl Work<'_> {
    fn start(&mut self, path: &Path, depth: usize) -> Result<()> {
        self.control.check(path)?;
        self.nodes += 1;
        if depth > xfm_platform::PORTABLE_MAX_DEPTH || self.nodes > 500_000 {
            return Err(changed(tr("设备目录过大或内存不足"), path));
        }
        self.control.update(|p| {
            p.current = Some(path.to_owned());
            p.phase = TransferPhase::Copying
        });
        Ok(())
    }
    fn download(
        &mut self,
        e: &PortableEntry,
        dir: &CheckedDirectory,
        depth: usize,
        mut created: Option<&mut history::CreatedPaths>,
    ) -> Result<PathBuf> {
        let ops = self.ops;
        self.start(Path::new(&e.name), depth)?;
        if !e.available || e.id.is_empty() {
            return Err(changed(
                tr("设备未提供可靠的项目标识, 无法安全访问"),
                Path::new(&e.name),
            ));
        }
        dir.check(ops)?;
        let name = unique(&e.name, e.folder, |s| dir.path.join(s).try_exists())
            .at(tr("名称无效"), Path::new(&e.name))?;
        let target = dir.path.join(name);
        if e.folder {
            if !self.seen.insert(e.id.clone()) {
                return Err(changed(tr("源项目已改变"), &target));
            }
            let items = self.io.children(&e.id).at(tr("无法读取目录"), &target)?;
            self.control.check(&target)?;
            dir.check(ops)?;
            fs::create_dir(&target).at(tr("无法新建文件夹"), &target)?;
            if let Some(log) = created.as_deref_mut() {
                log.directory(ops, dir, &target);
            }
            let sub = CheckedDirectory::existing(ops, target.clone())?;
            self.report.directories += 1;
            for child in items {
                self.download(&child, &sub, depth + 1, created.as_deref_mut())?;
            }
            self.seen.remove(&e.id);
        } else {
            let size = e
                .bytes
                .ok_or_else(|| changed(tr("无法核对长度"), &target))?;
            let mut temp = tempfile::Builder::new()
                .prefix(".xfm-wpd-")
                .tempfile_in(&dir.path)
                .at(tr("无法新建临时文件"), &target)?;
            let mut sink = Meter {
                file: temp.as_file_mut(),
                control: self.control,
                path: &target,
                remaining: size,
                source: None,
            };
            self.io
                .download(e, &mut sink)
                .at(tr("设备传输中断, 未保存文件"), &target)?;
            if sink.remaining != 0 {
                return Err(changed(tr("写入长度不符"), &target));
            }
            self.control.update(|p| p.phase = TransferPhase::Flushing);
            temp.as_file().sync_all().at(tr("无法完成写入"), &target)?;
            if temp
                .as_file()
                .metadata()
                .at(tr("无法核对长度"), &target)?
                .len()
                != size
            {
                return Err(changed(tr("写入长度不符"), &target));
            }
            self.control.check(&target)?;
            dir.check(ops)?;
            let file = temp
                .persist_noclobber(&target)
                .map_err(|e| OperationError::at(tr("无法保存文件"), &target, e.error))?;
            if let Some(log) = created {
                log.file(ops, dir, &target, &file, size);
            }
            drop(file);
            self.report.files += 1;
            self.control.update(|p| p.processed_files += 1);
        }
        Ok(target)
    }
    fn names(&self, parent: &str) -> Result<HashSet<String>> {
        let items = self
            .io
            .children(parent)
            .at(tr("无法读取目录"), Path::new(tr("便携设备")))?;
        Ok(items.into_iter().map(|e| e.name.to_lowercase()).collect())
    }
    fn upload(
        &mut self,
        path: &Path,
        stamp: FileStamp,
        parent: &str,
        names: &mut HashSet<String>,
        depth: usize,
    ) -> Result<String> {
        self.start(path, depth)?;
        let ops = self.ops;
        let original = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| changed(tr("名称无效"), path))?;
        let name = unique(original, stamp.kind == ObjectKind::Directory, |s| {
            Ok(names.contains(&s.to_lowercase()))
        })
        .at(tr("名称无效"), path)?;
        names.insert(name.to_lowercase());
        if ops.inspect(path).at(tr("无法读取源项目"), path)?.stamp != stamp {
            return Err(changed(tr("源项目已改变"), path));
        }
        match stamp.kind {
            ObjectKind::Directory => {
                let dir = CheckedDirectory::existing(ops, path.to_path_buf())?;
                if dir.id != stamp.id {
                    return Err(changed(tr("源项目已改变"), path));
                }
                let children = fs::read_dir(path).at(tr("无法读取目录"), path)?;
                let token = self
                    .io
                    .create_folder(parent, &name)
                    .at(tr("无法新建文件夹"), path)?;
                self.report.directories += 1;
                let mut used = HashSet::new();
                for child in children {
                    self.control.check(path)?;
                    dir.check(ops)?;
                    let file = child.at(tr("无法读取目录"), path)?.path();
                    let info = ops.inspect(&file).at(tr("无法读取源项目"), &file)?;
                    self.upload(&file, info.stamp, &token, &mut used, depth + 1)?;
                }
                dir.check(ops)?;
            }
            ObjectKind::File => {
                let mut input = ops.open_source(path).at(tr("无法读取源项目"), path)?;
                if ops
                    .inspect_open_file(&input)
                    .at(tr("无法读取源项目"), path)?
                    .stamp
                    != stamp
                {
                    return Err(changed(tr("源项目已改变"), path));
                }
                let mut reader = Meter {
                    file: &mut input,
                    control: self.control,
                    path,
                    remaining: stamp.bytes,
                    source: Some((ops, stamp)),
                };
                self.io
                    .upload(parent, &name, stamp.bytes, &mut reader)
                    .at(tr("无法写入文件"), path)?;
                if reader.remaining != 0 {
                    return Err(changed(tr("写入长度不符"), path));
                }
                self.report.files += 1;
                self.control.update(|p| p.processed_files += 1);
            }
            _ => return Err(changed(tr("无法读取源项目"), path)),
        }
        Ok(name)
    }
}

struct Meter<'a> {
    file: &'a mut fs::File,
    control: &'a TaskControl,
    path: &'a Path,
    remaining: u64,
    source: Option<(&'a dyn FileOps, FileStamp)>,
}
impl Meter<'_> {
    fn check(&self) -> io::Result<()> {
        self.control
            .check(self.path)
            .map_err(|_| io::ErrorKind::ConnectionAborted.into())
    }
    fn advance(&mut self, n: usize) -> io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(n as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.control.update(|p| p.processed_bytes += n as u64);
        Ok(n)
    }
}
impl Write for Meter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        let n = self.file.write(buf)?;
        self.advance(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl Read for Meter<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        let n = self.file.read(buf)?;
        if n == 0
            && !buf.is_empty()
            && let Some((ops, stamp)) = self.source
            && (self.remaining != 0
                || ops.inspect_open_file(self.file)?.stamp != stamp
                || ops.inspect(self.path)?.stamp != stamp)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.advance(n)
    }
}
