//! 单独存放网络对象副本. 仅在后台任务中初始化和访问, 不触碰用户选定的下载目录.
use super::*;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::PathBuf,
    sync::{Condvar, OnceLock},
    time::{Instant, SystemTime},
};

const MAX_FILES: usize = 2048;
const PREFIX: &str = "xfm-v1-";

#[derive(Clone, Copy)]
pub struct Policy {
    pub mib: u32,
    pub days: u32,
}
impl Policy {
    fn limits(self) -> (u64, Duration) {
        (
            u64::from(self.mib.clamp(64, 4096)) << 20,
            Duration::from_secs(u64::from(self.days.clamp(1, 30)) * 86400),
        )
    }
}

pub struct Cached {
    pub file: xfm_core::Entry,
    pub hit: bool,
    // 预览加载期间和外部程序启动前不允许回收.
    _lease: Arc<()>,
}

#[derive(Clone)]
struct Record {
    file: PathBuf,
    hash: String,
    size: u64,
    used: SystemTime,
    lease: Arc<()>,
    recent: Option<Instant>,
}

#[derive(Default)]
struct Index {
    entries: HashMap<String, Record>,
    active: HashMap<String, u64>,
    purging: bool,
}
pub struct Cache {
    root: PathBuf,
    index: Mutex<Index>,
    ready: Condvar,
}

fn safe_metadata(path: &Path, dir: bool) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    if crate::blocked(&meta)
        || meta.is_symlink()
        || (if dir { !meta.is_dir() } else { !meta.is_file() })
    {
        return Err(invalid());
    }
    Ok(meta)
}

fn content(file: &Path, progress: &Progress) -> io::Result<String> {
    let mut f = File::open(file)?;
    let mut digest = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    loop {
        progress.check()?;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(hex(&digest.finalize()))
}

fn key(c: &Connection, o: &Object) -> io::Result<String> {
    if !o.downloadable()
        || o.requires_mapping()
        || o.owner != c.profile.id
        || !o.key.starts_with(&c.profile.prefix)
        || o.key.rsplit('/').next() != Some(&o.name)
        || !o.key.split('/').all(component)
    {
        return Err(input());
    }
    let mut h = Sha256::new();
    for s in [
        target(&c.profile).as_str(),
        c.keys.access.as_str(),
        &o.key,
        o.etag.as_deref().ok_or_else(input)?,
    ] {
        h.update(s.as_bytes());
        h.update([0]);
    }
    h.update(o.size.to_le_bytes());
    Ok(hex(&h.finalize()))
}

impl Record {
    fn read(path: PathBuf) -> io::Result<(String, Self)> {
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix(PREFIX))
            .ok_or_else(invalid)?;
        let (id, digest) = label.split_once('-').ok_or_else(invalid)?;
        if [id, digest]
            .iter()
            .any(|s| s.len() != 64 || !s.bytes().all(|v| v.is_ascii_hexdigit()))
        {
            return Err(invalid());
        }
        let used = safe_metadata(&path, true)?.modified()?;
        let mut it = path.read_dir()?;
        let file = it.next().ok_or_else(invalid)??.path();
        if it.next().is_some() {
            return Err(invalid());
        }
        let size = safe_metadata(&file, false)?.len();
        Ok((
            id.to_owned(),
            Self {
                file,
                hash: digest.to_owned(),
                size,
                used,
                lease: Arc::new(()),
                recent: None,
            },
        ))
    }

    // 外部程序可能编辑副本. 即使大小和时间相同也不得删除改过的内容.
    fn verify(&self, progress: &Progress) -> io::Result<File> {
        let dir = self.file.parent().ok_or_else(invalid)?;
        safe_metadata(dir, true)?;
        let guard = directory_guard(dir)?;
        if safe_metadata(&self.file, false)?.len() != self.size
            || content(&self.file, progress)? != self.hash
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(guard)
    }

    fn erase(&self, progress: &Progress) -> io::Result<()> {
        let guard = self.verify(progress)?;
        fs::remove_file(&self.file)?;
        drop(guard);
        // 非空目录永不递归删除.
        fs::remove_dir(self.file.parent().ok_or_else(invalid)?)
    }

    fn cached(&self, hit: bool) -> io::Result<Cached> {
        let meta = safe_metadata(&self.file, false)?;
        Ok(Cached {
            hit,
            _lease: self.lease.clone(),
            file: xfm_core::Entry {
                path: self.file.clone(),
                label: xfm_core::EntryLabel::custom(
                    self.file.file_name().ok_or_else(invalid)?.to_owned(),
                    self.file.extension().map(ToOwned::to_owned),
                ),
                kind: xfm_core::Kind::File,
                symlink: false,
                hidden: false,
                details: Default::default(),
                modified: meta.modified().ok(),
                size: Some(meta.len()),
            },
        })
    }
}

static CACHE: OnceLock<io::Result<Cache>> = OnceLock::new();

// 仅查询内存索引. 本地文件打开时不初始化缓存, 不在 UI 线程等待磁盘操作.
pub fn pin(file: &Path) -> Option<Arc<()>> {
    let cache = CACHE.get()?.as_ref().ok()?;
    let folder = file.parent()?;
    if folder.parent()? != cache.root {
        return None;
    }
    let (id, _) = folder
        .file_name()?
        .to_str()?
        .strip_prefix(PREFIX)?
        .split_once('-')?;
    let index = cache.index.try_lock().ok()?;
    let entry = index.entries.get(id)?;
    (entry.file == file).then(|| entry.lease.clone())
}

pub fn local() -> io::Result<&'static Cache> {
    CACHE.get_or_init(||{
        let base = std::env::var_os("XFM_SESSION_DIR").map(PathBuf::from);
        #[cfg(target_os = "macos")]
        let base = base.or_else(||std::env::var_os("HOME").map(|p|PathBuf::from(p).join("Library/Caches/XFM"))).ok_or_else(input)?;
        #[cfg(windows)]
        let base = base.or_else(||std::env::var_os("LOCALAPPDATA").map(|p|PathBuf::from(p).join("XFM"))).ok_or_else(input)?;
        #[cfg(windows)]
        if !base.is_absolute() || !matches!(base.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),std::path::Prefix::Disk(_))) {return Err(input());}
        Cache::new(base.join("ObjectCache"))
    }).as_ref().map_err(|e|e.kind().into())
}

impl Cache {
    pub(super) fn new(root: PathBuf) -> io::Result<Self> {
        if !root.is_absolute() {
            return Err(input());
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&root)?;
        safe_metadata(&root, true)?;
        let mut index = Index::default();
        for file in root.read_dir()?.take(MAX_FILES * 2) {
            if let Ok((id, rec)) = Record::read(file?.path()) {
                index.entries.insert(id, rec);
            }
        }
        Ok(Self {
            root,
            index: Mutex::new(index),
            ready: Condvar::new(),
        })
    }

    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, Index>> {
        self.index.lock().map_err(|_| invalid())
    }

    fn prune(&self, policy: Policy, clear: bool, progress: &Progress) -> io::Result<u64> {
        let (limit, ttl) = policy.limits();
        let (mut victims, mut used, mut count) = {
            let mut index = self.lock()?;
            if index.purging {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let pending = index.active.values().copied().sum::<u64>();
            let used = index
                .entries
                .values()
                .fold(pending, |n, e| n.saturating_add(e.size));
            let count = index.entries.len() + index.active.values().filter(|&&n| n > 0).count();
            let trim = clear || used > limit || count >= MAX_FILES;
            let now = SystemTime::now();
            let victims: Vec<_> = index
                .entries
                .iter()
                .filter(|(id, r)| {
                    (trim || now.duration_since(r.used).unwrap_or_default() >= ttl)
                        && !index.active.contains_key(*id)
                        && Arc::strong_count(&r.lease) == 1
                        && (clear
                            || r.recent
                                .is_none_or(|t| t.elapsed() > Duration::from_secs(60)))
                })
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect();
            index.purging = true;
            (victims, used, count)
        };
        victims.sort_unstable_by_key(|(_, r)| r.used);
        for (id, r) in victims {
            if progress.is_cancelled() {
                break;
            }
            if !clear
                && used <= limit
                && count < MAX_FILES
                && r.used.elapsed().unwrap_or_default() < ttl
            {
                break;
            }
            if r.erase(progress).is_ok() {
                self.lock()?.entries.remove(&id);
                count -= 1;
                used = used.saturating_sub(r.size);
            }
        }
        self.lock()?.purging = false;
        self.ready.notify_all();
        progress.check()?;
        if !clear && (used > limit || count >= MAX_FILES) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(used)
    }

    pub fn clean(&self, policy: Policy, clear: bool) -> io::Result<u64> {
        safe_metadata(&self.root, true)?;
        let _dir = directory_guard(&self.root)?;
        self.prune(policy, clear, &Progress::default())
    }

    pub fn get(
        &self,
        c: &Connection,
        o: &Object,
        policy: Policy,
        progress: &Progress,
    ) -> io::Result<Cached> {
        let id = key(c, o)?;
        if o.size > policy.limits().0 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        safe_metadata(&self.root, true)?;
        let _dir = directory_guard(&self.root)?;
        let prior = {
            let mut index = self.lock()?;
            while index.purging || index.active.contains_key(&id) {
                progress.check()?;
                index = self
                    .ready
                    .wait_timeout(index, Duration::from_millis(100))
                    .map_err(|_| invalid())?
                    .0;
            }
            let prior = index.entries.get(&id).cloned();
            index
                .active
                .insert(id.clone(), if prior.is_none() { o.size } else { 0 });
            prior
        };
        let result = (|| {
            progress.check()?;
            if let Some(mut r) = prior {
                if r.file.file_name() != Some(o.name.as_ref()) || o.size != r.size {
                    return Err(invalid());
                }
                if r.file.try_exists()? {
                    // 索引和当前请求各持有一份引用. 预览仍在使用时延后回收.
                    if r.used.elapsed().unwrap_or_default() < policy.limits().1
                        || Arc::strong_count(&r.lease) > 2
                    {
                        let guard = r.verify(progress)?;
                        r.used = SystemTime::now();
                        r.recent = Some(Instant::now());
                        let hit = r.cached(true)?;
                        drop(guard);
                        self.lock()?.entries.insert(id.clone(), r);
                        return Ok(hit);
                    }
                    r.erase(progress)?;
                }
                let mut index = self.lock()?;
                index.entries.remove(&id);
                index.active.insert(id.clone(), o.size);
            }
            // 网络 I/O 与内容校验均在锁外. 并发下载先预留磁盘预算.
            loop {
                match self.prune(policy, false, progress) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        progress.check()?;
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    other => {
                        other?;
                        break;
                    }
                }
            }
            let tmp = tempfile::Builder::new()
                .prefix(".xfm-part-")
                .tempdir_in(&self.root)?;
            let mut digest = Sha256::new();
            c.download_checked(o, tmp.path(), progress, Some(&mut digest))?;
            let hash = hex(&digest.finalize());
            let dir = self.root.join(format!("{PREFIX}{id}-{hash}"));
            progress.check()?;
            if dir.try_exists()? {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(tmp.path(), &dir)?;
            let _ = tmp.keep();
            let rec = Record {
                file: dir.join(&o.name),
                hash,
                size: o.size,
                lease: Arc::new(()),
                used: SystemTime::now(),
                recent: Some(Instant::now()),
            };
            let entry = rec.cached(false)?;
            self.lock()?.entries.insert(id.clone(), rec);
            Ok(entry)
        })();
        self.lock()?.active.remove(&id);
        self.ready.notify_all();
        result
    }
}
