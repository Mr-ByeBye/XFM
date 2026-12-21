//! 独占会话目录下的单层缩略图缓存. 只处理带有本程序标识,名称匹配的常规文件.
//! 单个后台写入者维护容量, 清理和裁剪不递归, 不沿目录链接访问其他位置.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;

const MAGIC: &[u8; 8] = b"XFMTHM01";
const MAX: u64 = 5 * 1024 * 1024;
pub type Key = [u8; 32];

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::MetadataExt::file_attributes(meta) & 0x400 == 0
    }
    #[cfg(unix)]
    {
        !meta.is_symlink()
    }
}
fn location(root: &Path, create: bool) -> io::Result<PathBuf> {
    let dir = root.join("thumbs-v1");
    for p in [root, dir.as_path()] {
        if create && !p.try_exists()? && p == dir {
            fs::create_dir(p)?;
        }
        let m = fs::symlink_metadata(p)?;
        if !m.is_dir() || !plain(&m) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    Ok(dir)
}
fn name(key: &Key) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(73);
    s.push_str("xfm-");
    for b in key {
        let _ = write!(s, "{b:02x}");
    }
    s.push_str(".xtb");
    s
}
fn owned(path: &Path) -> io::Result<(fs::File, fs::Metadata)> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() || !plain(&m) || !(72..=MAX).contains(&m.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut f = fs::File::open(path)?;
    let mut head = [0u8; 40];
    f.read_exact(&mut head)?;
    let key: Key = head[8..]
        .try_into()
        .map_err(|_| io::ErrorKind::InvalidData)?;
    if &head[..8] != MAGIC || path.file_name() != Some(std::ffi::OsStr::new(&name(&key))) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((f, m))
}
pub fn read(root: &Path, key: &Key) -> Option<Vec<u8>> {
    let (mut f, m) = owned(&location(root, false).ok()?.join(name(key))).ok()?;
    let mut hash = [0u8; 32];
    f.read_exact(&mut hash).ok()?;
    let mut data = Vec::with_capacity(m.len() as usize - 72);
    f.take(MAX).read_to_end(&mut data).ok()?;
    (data.len() + 72 == m.len() as usize && Sha256::digest(&data)[..] == hash).then_some(data)
}

#[derive(Default)]
pub struct Catalog {
    files: Vec<(SystemTime, PathBuf, u64)>,
    bytes: u64,
    ready: bool,
}
impl Catalog {
    // 首次写入或用户主动清理时重建清单. 自有文件上限同时约束极小缩略图.
    fn refresh(&mut self, dir: &Path) -> io::Result<()> {
        self.ready = false;
        self.files.clear();
        self.bytes = 0;
        for e in fs::read_dir(dir)? {
            let e = e?;
            let filename = e.file_name();
            let Some(s) = filename.to_str() else { continue };
            if s.len() != 72 || !s.starts_with("xfm-") || !s.ends_with(".xtb") {
                continue;
            }
            let path = e.path();
            match owned(&path) {
                Ok((_, m)) => {
                    self.files.push((
                        m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                        path,
                        m.len(),
                    ));
                    self.bytes += m.len();
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::InvalidData
                            | io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::NotFound
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        self.files.sort_unstable_by_key(|v| std::cmp::Reverse(v.0));
        self.ready = true;
        Ok(())
    }
    fn prune(&mut self, cap: u64) -> io::Result<()> {
        while self.bytes > cap || self.files.len() > 32768 {
            let Some((_, path, len)) = self.files.last() else {
                break;
            };
            if path.try_exists()? {
                let (file, _) = owned(path)?;
                drop(file);
                fs::remove_file(path)?;
            }
            self.bytes -= len;
            self.files.pop();
        }
        Ok(())
    }
    pub fn trim(&mut self, root: &Path, cap: u64) -> io::Result<()> {
        let dir = match location(root, false) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                *self = Self::default();
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        self.refresh(&dir)?;
        self.prune(cap)
    }
    pub fn write(&mut self, root: &Path, key: &Key, body: &[u8], cap: u64) -> io::Result<()> {
        let size = 72 + body.len() as u64;
        if size > MAX.min(cap) {
            return Ok(());
        }
        let dir = location(root, true)?;
        if !self.ready {
            self.refresh(&dir)?;
        }
        let path = dir.join(name(key));
        let replace = path.try_exists()?;
        if replace {
            owned(&path)?;
        }
        let mut tmp = NamedTempFile::new_in(&dir)?;
        tmp.write_all(MAGIC)?;
        tmp.write_all(key)?;
        tmp.write_all(&Sha256::digest(body))?;
        tmp.write_all(body)?;
        if replace {
            tmp.persist(&path).map_err(|e| e.error)?;
        } else {
            tmp.persist_noclobber(&path).map_err(|e| e.error)?;
        }
        if replace && let Some(i) = self.files.iter().position(|v| v.1 == path) {
            self.bytes -= self.files.remove(i).2;
        }
        self.files.insert(0, (SystemTime::now(), path, size));
        self.bytes += size;
        self.prune(cap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_replacement_and_clear_keep_unrelated_data() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut c = Catalog::default();
        c.write(root, &[1; 32], b"test", 150).unwrap();
        assert_eq!(read(root, &[1; 32]).unwrap(), b"test");
        c.write(root, &[2; 32], b"test", 150).unwrap();
        assert_eq!(read(root, &[1; 32]), None);
        c.write(root, &[2; 32], b"updated", 150).unwrap();
        assert_eq!(read(root, &[2; 32]).unwrap(), b"updated");
        let unrelated = root.join("thumbs-v1").join(name(&[4; 32]));
        fs::write(&unrelated, [0; 128]).unwrap();
        let bad = root.join("thumbs-v1").join(name(&[2; 32]));
        fs::OpenOptions::new()
            .append(true)
            .open(bad)
            .unwrap()
            .write_all(b"x")
            .unwrap();
        assert!(read(root, &[2; 32]).is_none());
        c.trim(root, 0).unwrap();
        assert_eq!(fs::read(unrelated).unwrap(), vec![0; 128]);
        assert_eq!(c.bytes, 0);
    }
}
