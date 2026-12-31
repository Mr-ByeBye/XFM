//! 虚拟对象只用不透明身份定位. 显示名称绝不直接传给文件系统.
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::{Entry, Kind};
use xfm_platform::{FileId, Platform, PortableEntry};
mod exchange;
pub use exchange::{DeviceExport, MemoryExport, resolve_shell, stage_export};
pub trait VirtualFile: Send + Sync {
    fn descriptor(&self) -> Entry;
    fn stream(
        &self,
        platform: &dyn Platform,
        cancel: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()>;
}
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceFile {
    pub device: String,
    pub object: PortableEntry,
}
impl DeviceFile {
    pub fn id(&self) -> FileId {
        let mut h = Sha256::new();
        h.update(self.device.as_bytes());
        h.update([0]);
        h.update(self.object.id.as_bytes());
        let b = h.finalize();
        let mut a = [0; 8];
        a.copy_from_slice(&b[..8]);
        let mut c = [0; 8];
        c.copy_from_slice(&b[8..16]);
        FileId(u64::from_le_bytes(a), u64::from_le_bytes(c))
    }
    fn read(
        &self,
        p: &dyn Platform,
        c: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
        thumb: bool,
    ) -> io::Result<()> {
        let mut result = Err(io::ErrorKind::NotConnected.into());
        p.file_ops()
            .ok_or(io::ErrorKind::Unsupported)?
            .preview_session(&self.device, c.clone(), &mut |io| {
                result = if thumb {
                    io.preview_thumbnail(&self.object, out)
                } else {
                    io.download(&self.object, out)
                }
            })?;
        if c.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        result
    }
}
impl VirtualFile for DeviceFile {
    fn descriptor(&self) -> Entry {
        let e = &self.object;
        let id = self.id();
        let ext = Path::new(&e.name).extension().map(ToOwned::to_owned);
        Entry {
            path: PathBuf::from(format!("wpd:{:016x}{:016x}", id.0, id.1)),
            label: xfm_core::EntryLabel::custom(e.name.clone().into(), ext),
            kind: if e.folder {
                Kind::Directory
            } else {
                Kind::File
            },
            size: e.bytes,
            modified: e.modified,
            details: Default::default(),
            symlink: false,
            hidden: false,
        }
    }
    fn stream(
        &self,
        p: &dyn Platform,
        c: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        let mut result = Err(io::ErrorKind::NotConnected.into());
        let ops = p.file_ops().ok_or(io::ErrorKind::Unsupported)?;
        // Shell 可并发索取多个流, 或在尚未释放旧请求时 Seek. 只重试尚未进入会话的忙状态.
        let start = std::time::Instant::now();
        loop {
            let mut entered = false;
            let status = ops.portable_session(&self.device, false, c.clone(), &mut |io| {
                entered = true;
                result = io.download(&self.object, out);
            });
            if !entered
                && status
                    .as_ref()
                    .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
                && !c.load(Ordering::Acquire)
                && start.elapsed() < std::time::Duration::from_secs(60)
            {
                std::thread::sleep(std::time::Duration::from_millis(40));
                continue;
            }
            status?;
            break;
        }
        result
    }
}
// 前缀只是阅读样本. 只有明确碰到上限才允许提前结束, 其它短读一律报错.
struct Prefix<'a> {
    file: &'a mut fs::File,
    left: usize,
    reached: bool,
}
impl Write for Prefix<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = b.len().min(self.left);
        self.file.write_all(&b[..n])?;
        self.left -= n;
        if n < b.len() {
            self.reached = true;
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
pub struct LocalCopy {
    pub partial: bool,
    pub entry: Entry,
    pub source: DeviceFile,
    _dir: tempfile::TempDir,
}
impl LocalCopy {
    pub fn create(
        source: DeviceFile,
        platform: &dyn Platform,
        cancel: Arc<AtomicBool>,
        thumbnail: bool,
    ) -> io::Result<Self> {
        Self::stage(source, platform, cancel, thumbnail, None)
    }
    pub fn stage(
        source: DeviceFile,
        platform: &dyn Platform,
        cancel: Arc<AtomicBool>,
        thumbnail: bool,
        prefix: Option<usize>,
    ) -> io::Result<Self> {
        let mut entry = source.descriptor();
        let ext = entry.extension().and_then(|x| x.to_str()).unwrap_or("");
        if ext.len() > 24
            || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
            || source.object.folder
            || !source.object.available
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let dir = tempfile::Builder::new().prefix("xfm-device-").tempdir()?;
        let path = dir.path().join("preview").with_extension(ext);
        let mut f = fs::File::create_new(&path)?;
        let partial = prefix.is_some_and(|n| entry.size.is_some_and(|len| len > n as u64));
        if let Some(n) = prefix.filter(|_| partial) {
            let mut sink = Prefix {
                file: &mut f,
                left: n,
                reached: false,
            };
            let result = source.read(platform, cancel.clone(), &mut sink, false);
            if !sink.reached || !result.is_err_and(|e| e.kind() == io::ErrorKind::WriteZero) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            // 尽量在完整行结束, 防止切断 UTF-8 或 UTF-16 字符.
            use std::io::{Read, Seek, SeekFrom};
            let mut buf = [0u8; 4096];
            let mut tail = fs::File::open(&path)?;
            if n >= buf.len() {
                tail.seek(SeekFrom::End(-(buf.len() as i64)))?;
                tail.read_exact(&mut buf)?;
                if let Some(i) = buf.iter().rposition(|b| *b == 10) {
                    let end = i + 1 + usize::from(buf.get(i + 1) == Some(&0));
                    f.set_len((n - buf.len() + end) as u64)?;
                }
            }
        } else if thumbnail {
            source.read(platform, cancel.clone(), &mut f, true)?
        } else {
            source.read(platform, cancel.clone(), &mut f, false)?
        }
        f.flush()?;
        let m = f.metadata()?;
        if cancel.load(Ordering::Acquire) || (!partial && !thumbnail && Some(m.len()) != entry.size)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        entry.size = Some(m.len());
        entry.modified = m.modified().ok();
        entry.details = crate::entry_details(&m, false);
        let name = path
            .file_name()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned();
        entry.label = xfm_core::EntryLabel::custom(name, entry.extension().map(ToOwned::to_owned));
        entry.path = path;
        Ok(Self {
            partial,
            entry,
            source,
            _dir: dir,
        })
    }
    pub fn valid(&self) -> bool {
        fs::symlink_metadata(&self.entry.path).is_ok_and(|m| {
            m.is_file()
                && Some(m.len()) == self.entry.size
                && m.modified().ok() == self.entry.modified
        })
    }
}
#[derive(Default)]
pub struct Cache(VecDeque<Arc<LocalCopy>>);
impl Cache {
    pub fn get(&mut self, key: &DeviceFile) -> Option<Arc<LocalCopy>> {
        let idx = self
            .0
            .iter()
            .position(|v| v.source == *key && key.object.modified.is_some())?;
        let item = self.0.remove(idx)?;
        self.0.push_front(item.clone());
        Some(item)
    }
    pub fn retain_devices(&mut self, ids: &[xfm_platform::PortableDevice]) {
        self.0
            .retain(|x| ids.iter().any(|d| d.id == x.source.device))
    }
    pub fn put(&mut self, item: Arc<LocalCopy>, limit: u32) {
        if item.partial || item.source.object.modified.is_none() {
            return;
        }
        self.0.retain(|v| v.source != item.source);
        if limit > 0 {
            self.0.push_front(item)
        }
        self.trim(limit);
    }
    pub fn trim(&mut self, limit: u32) {
        let mut n = 0;
        let mut left = u64::from(limit.min(4096)) << 20;
        self.0.retain(|v| {
            let bytes = v.entry.size.unwrap_or(u64::MAX);
            if limit > 0 && n < 128 && bytes <= left {
                left -= bytes;
                n += 1;
                true
            } else {
                false
            }
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_names_never_resolve_as_host_paths() {
        let mut a = DeviceFile {
            device: "tablet".into(),
            object: PortableEntry {
                id: "one".into(),
                name: "../other.jpg".into(),
                available: true,
                folder: false,
                bytes: Some(1),
                modified: None,
                capacity: None,
                free: None,
            },
        };
        let e = a.descriptor();
        assert!(!e.path.to_string_lossy().contains("other"));
        a.device = "another".into();
        assert_ne!(e.path, a.descriptor().path);
    }

    #[test]
    fn bounded_text_writer_distinguishes_limit_and_short_reads() {
        let mut f = tempfile::tempfile().unwrap();
        let mut prefix = Prefix {
            file: &mut f,
            left: 4,
            reached: false,
        };
        prefix.write_all(b"ab").unwrap();
        assert!(!prefix.reached);
        assert_eq!(
            prefix.write_all(b"cde").unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert!(prefix.reached);
        assert_eq!(f.metadata().unwrap().len(), 4);
    }
    #[test]
    fn disconnect_and_zero_budget_release_cache() {
        let mut cache = Cache::default();
        let source = DeviceFile {
            device: "a".into(),
            object: PortableEntry {
                id: "1".into(),
                name: "a.txt".into(),
                folder: false,
                bytes: Some(7),
                available: true,
                modified: Some(std::time::UNIX_EPOCH),
                capacity: None,
                free: None,
            },
        };
        let make = || {
            Arc::new(LocalCopy {
                entry: source.descriptor(),
                partial: false,
                source: source.clone(),
                _dir: tempfile::tempdir().unwrap(),
            })
        };
        cache.put(make(), 1);
        assert!(cache.get(&source).is_some());
        cache.retain_devices(&[]);
        assert!(cache.get(&source).is_none());
        cache.put(make(), 0);
        assert!(cache.get(&source).is_none());
    }
}
