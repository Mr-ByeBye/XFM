//! Finder 决定最终名称.仅在收到写入请求后, 在同一目录内暂存一个根项目.
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use xfm_platform::{ExportFiles, ExportItem, MacPromise, ObjectKind, Platform};

fn leaf(name: &str) -> io::Result<()> {
    if name.contains(['/', '\\', ':', '\0']) || name == "." || name == ".." || name.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    crate::validate_component(name.as_ref())
}

fn promise(
    api: Arc<dyn Platform>,
    name: String,
    folder: bool,
    write: impl Fn(&Path) -> io::Result<()> + Send + Sync + 'static,
) -> io::Result<MacPromise> {
    leaf(&name)?;
    Ok(MacPromise {
        name,
        folder,
        write: Box::new(move |target| {
            let parent = target
                .parent()
                .filter(|p| p.is_absolute())
                .ok_or(io::ErrorKind::InvalidInput)?;
            if target.file_name().is_none() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let ops = api.file_ops().ok_or(io::ErrorKind::Unsupported)?;
            // 只解析接收方明确给出的父目录, 不跟随最终文件或包内成员的链接.
            let parent = fs::canonicalize(parent)?;
            let guard = ops.guard_directory(&parent)?;
            let id = ops.inspect_open_file(&guard)?.stamp.id;
            let target = parent.join(target.file_name().ok_or(io::ErrorKind::InvalidInput)?);
            match fs::symlink_metadata(&target) {
                Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let private = tempfile::Builder::new()
                .prefix(".xfm-export-")
                .tempdir_in(&parent)?;
            let root = private.path().join("item");
            write(&root)?;
            let expected = if folder {
                ObjectKind::Directory
            } else {
                ObjectKind::File
            };
            if ops.inspect(&root)?.stamp.kind != expected || ops.inspect(&parent)?.stamp.id != id {
                return Err(io::ErrorKind::InvalidData.into());
            }
            ops.rename_exclusive(&root, &target)
        }),
    })
}

/// 缓存和 ICO 的字节在写入队列中获取, 取消拖放不触发解码.
pub fn bytes(
    api: Arc<dyn Platform>,
    name: String,
    read: impl Fn() -> io::Result<Arc<[u8]>> + Send + Sync + 'static,
) -> io::Result<MacPromise> {
    promise(api, name, false, move |path| {
        let data = read()?;
        let mut f = File::create_new(path)?;
        f.write_all(&data)?;
        finish(&f, Some(data.len() as u64))
    })
}

fn finish(file: &File, length: Option<u64>) -> io::Result<()> {
    if Some(file.metadata()?.len()) != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    file.sync_all()
}

fn extract(source: &dyn ExportFiles, items: &[ExportItem], root: &Path) -> io::Result<()> {
    for item in items {
        let mut path = root.to_path_buf();
        for part in item.relative.split('\\').skip(1) {
            leaf(part)?;
            path.push(part);
        }
        if item.entry.folder {
            fs::create_dir(&path)?;
        } else {
            let mut file = File::create_new(&path)?;
            source.stream(&item.entry, Default::default(), &mut file)?;
            finish(&file, item.entry.bytes)?;
        }
    }
    Ok(())
}

/// 清单为父项在前的深度优先序.每个顶层项目一个承诺, 接收方可单独改名.
pub fn archive(
    api: Arc<dyn Platform>,
    source: Arc<dyn ExportFiles>,
) -> io::Result<Vec<MacPromise>> {
    let mut roots = Vec::new();
    let mut unique = HashSet::new();
    let mut current = Vec::<ExportItem>::new();
    let mut total = 0u64;
    let group = |items: Vec<ExportItem>| -> io::Result<MacPromise> {
        let first = items.first().ok_or(io::ErrorKind::InvalidData)?;
        let reader = source.clone();
        promise(
            api.clone(),
            first.relative.clone(),
            first.entry.folder,
            move |root| extract(reader.as_ref(), &items, root),
        )
    };
    for item in source.manifest()? {
        let mut parts = item.relative.split('\\');
        let first = parts.next().ok_or(io::ErrorKind::InvalidData)?;
        leaf(first)?;
        if !item.entry.available || !unique.insert(item.relative.to_uppercase()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !item.entry.folder {
            total = total
                .checked_add(item.entry.bytes.ok_or(io::ErrorKind::InvalidData)?)
                .filter(|s| *s <= 1 << 30)
                .ok_or(io::ErrorKind::FileTooLarge)?;
        }
        if first == item.relative {
            if !current.is_empty() {
                roots.push(group(std::mem::take(&mut current))?);
            }
        } else if current
            .first()
            .is_none_or(|i| !i.entry.folder || i.relative != first)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for part in parts {
            leaf(part)?;
        }
        current.push(item);
    }
    roots.push(group(current)?);
    Ok(roots)
}

/// Finder 剪贴板读取文件 URL.由调用者保留目录至剪贴板序号发生变化.
pub fn clipboard(items: Vec<MacPromise>) -> io::Result<(tempfile::TempDir, Vec<PathBuf>)> {
    let lease = tempfile::Builder::new().prefix("xfm-share-").tempdir()?;
    let mut paths = Vec::with_capacity(items.len());
    for item in items {
        leaf(&item.name)?;
        let target = lease.path().join(&item.name);
        (item.write)(&target)?;
        paths.push(target);
    }
    Ok((lease, paths))
}

pub struct Staged {
    _lease: tempfile::TempDir,
    pub paths: Vec<PathBuf>,
}
pub fn stage_archive(items: Vec<MacPromise>) -> io::Result<Staged> {
    let (lease, paths) = clipboard(items)?;
    let base = lease.path().canonicalize()?;
    let paths = paths
        .into_iter()
        .map(|path| Ok(base.join(path.file_name().ok_or(io::ErrorKind::InvalidData)?)))
        .collect::<io::Result<Vec<_>>>()?;
    Ok(Staged {
        _lease: lease,
        paths,
    })
}

pub struct Incoming {
    lease: tempfile::TempDir,
    root: PathBuf,
}
impl Incoming {
    pub fn create() -> io::Result<Self> {
        let lease = tempfile::Builder::new().prefix("xfm-receive-").tempdir()?;
        let root = lease.path().canonicalize()?;
        Ok(Self { lease, root })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// 承诺接收器只交付当前私有目录中的普通文件. 绝不使用提供方的任意源路径
    pub fn finish(self, paths: Vec<PathBuf>) -> io::Result<Staged> {
        use std::os::unix::fs::MetadataExt;
        if paths.is_empty() || paths.len() > 64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut unique = HashSet::new();
        let mut total = 0u64;
        for path in &paths {
            if path.parent() != Some(self.root()) || !unique.insert(path) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let meta = fs::symlink_metadata(path)?;
            if !meta.is_file() || meta.nlink() != 1 || crate::blocked(&meta) {
                return Err(io::ErrorKind::Unsupported.into());
            }
            total = total
                .checked_add(meta.len())
                .filter(|n| *n <= 1 << 30)
                .ok_or(io::ErrorKind::FileTooLarge)?;
        }
        Ok(Staged {
            _lease: self.lease,
            paths,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn incoming_never_accepts_other_files_or_links() -> std::io::Result<()> {
        let dest = Incoming::create()?;
        let outside = tempfile::NamedTempFile::new()?;
        assert!(dest.finish(vec![outside.path().into()]).is_err());
        let dest = Incoming::create()?;
        let link = dest.root().join("link");
        std::os::unix::fs::symlink(outside.path(), &link)?;
        assert!(dest.finish(vec![link]).is_err());
        let dest = Incoming::create()?;
        let file = dest.root().join("中文.txt");
        fs::write(&file, b"ok")?;
        let files = dest.finish(vec![file.clone()])?;
        assert_eq!(fs::read(&files.paths[0])?, b"ok");
        drop(files);
        assert!(!file.exists());
        Ok(())
    }
    use super::*;
    use xfm_platform_macos::Mac;

    #[test]
    fn promises_wait_for_drop_and_never_publish_partial_or_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("接收方新名称.txt");
        let item = bytes(Arc::new(Mac), "原名.txt".into(), || {
            Ok(Arc::from(&b"text"[..]))
        })
        .unwrap();
        assert!(!out.exists());
        (item.write)(&out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"text");
        fs::write(&out, b"keep").unwrap();
        assert!((item.write)(&out).is_err());
        assert_eq!(fs::read(&out).unwrap(), b"keep");
        let fail = promise(Arc::new(Mac), "bad".into(), false, |p| {
            fs::write(p, b"partial")?;
            Err(io::ErrorKind::Interrupted.into())
        })
        .unwrap();
        assert!((fail.write)(&dir.path().join("bad")).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        for name in ["../outside", ".", "..", "a\\b", "/root", "a:b"] {
            assert!(leaf(name).is_err());
        }
    }
}
