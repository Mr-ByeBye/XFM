//! 仅验证本配置的 XFM 界面访问, 不加密会话或用户文件
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;

// 版本固定算法,代价及字段长度, 不接受外部指定的迭代次数
const HEADER: &[u8; 4] = b"XFL1";
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const SIZE: usize = 4 + 16 + 32;
pub(crate) const RECORD: &str = "app-lock.dat";

#[derive(Clone)]
pub struct AppLock {
    root: PathBuf,
    enabled: bool,
    // 只读副窗口持有共享锁, 主窗口首次设密时独占, 避免已有窗口遗漏
    secondary: Option<Arc<File>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    Incorrect,
    OtherWindow,
    Storage,
    Length,
}

impl AppLock {
    pub fn primary_profile(root: &Path) -> Self {
        // 损坏,拒绝访问,悬空链接都不能当作未开启
        let enabled = !matches!(fs::symlink_metadata(root.join(RECORD)),
            Err(e) if e.kind()==io::ErrorKind::NotFound);
        Self {
            root: root.into(),
            enabled,
            secondary: None,
        }
    }

    pub fn open(root: &Path, owner: bool) -> io::Result<Self> {
        if owner {
            return Ok(Self::primary_profile(root));
        }
        let guard = lease(root)?;
        guard.try_lock_shared()?;
        let mut access = Self::primary_profile(root);
        if access.enabled {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        access.secondary = Some(Arc::new(guard));
        Ok(access)
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn primary(&self) -> bool {
        self.secondary.is_none()
    }

    pub fn verify(&self, password: &str) -> Result<(), Failure> {
        let path = self.root.join(RECORD);
        let info = fs::symlink_metadata(&path).map_err(|_| Failure::Storage)?;
        if !info.is_file() || info.len() != SIZE as u64 {
            return Err(Failure::Storage);
        }
        let mut record = [0u8; SIZE];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut record))
            .map_err(|_| Failure::Storage)?;
        if &record[..4] != HEADER {
            return Err(Failure::Storage);
        }
        pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            &record[4..20],
            password.as_bytes(),
            &record[20..],
        )
        .map_err(|_| Failure::Incorrect)
    }

    pub fn update(mut self, current: &str, new: Option<&str>) -> Result<Self, Failure> {
        if !self.primary() {
            return Err(Failure::OtherWindow);
        }
        let _guard = if self.enabled {
            self.verify(current)?;
            None
        } else {
            let file = lease(&self.root).map_err(|_| Failure::Storage)?;
            file.try_lock().map_err(|_| Failure::OtherWindow)?;
            Some(file)
        };
        let path = self.root.join(RECORD);
        if let Some(password) = new {
            if password.trim().chars().count() < 8 || password.len() > 1024 {
                return Err(Failure::Length);
            }
            let mut record = [0u8; SIZE];
            let (prefix, key) = record.split_at_mut(20);
            prefix[..4].copy_from_slice(HEADER);
            SystemRandom::new()
                .fill(&mut prefix[4..])
                .map_err(|_| Failure::Storage)?;
            pbkdf2::derive(
                pbkdf2::PBKDF2_HMAC_SHA256,
                ROUNDS,
                &prefix[4..],
                password.as_bytes(),
                key,
            );
            let mut tmp = NamedTempFile::new_in(&self.root).map_err(|_| Failure::Storage)?;
            tmp.write_all(&record)
                .and_then(|_| tmp.as_file().sync_all())
                .map_err(|_| Failure::Storage)?;
            if self.enabled {
                tmp.persist(path)
            } else {
                tmp.persist_noclobber(path)
            }
            .map_err(|_| Failure::Storage)?;
        } else if self.enabled {
            fs::remove_file(path).map_err(|_| Failure::Storage)?;
        }
        self.enabled = new.is_some();
        Ok(self)
    }
}

fn lease(root: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("windows.lock"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_and_isolation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lock = AppLock::open(root, true).unwrap();
        assert!(!lock.enabled());
        let second = AppLock::open(root, false).unwrap();
        let sample = "仅供测试的长密码甲";
        assert!(matches!(
            lock.clone().update("", Some(sample)),
            Err(Failure::OtherWindow)
        ));
        drop(second);
        assert!(matches!(
            lock.clone().update("", Some("short")),
            Err(Failure::Length)
        ));
        let lock = lock.update("", Some(sample)).unwrap();
        assert!(AppLock::open(root, false).is_err());
        assert!(AppLock::open(root, true).unwrap().enabled());
        let first = fs::read(root.join(RECORD)).unwrap();
        assert!(!first.windows(sample.len()).any(|b| b == sample.as_bytes()));
        assert!(matches!(
            lock.clone().update("bad", None),
            Err(Failure::Incorrect)
        ));
        assert!(matches!(
            lock.clone().update("bad", Some(sample)),
            Err(Failure::Incorrect)
        ));
        let lock = lock.update(sample, Some(sample)).unwrap();
        assert_ne!(first, fs::read(root.join(RECORD)).unwrap());
        let lock = lock.update(sample, Some("long test phrase")).unwrap();
        assert_eq!(lock.verify(sample), Err(Failure::Incorrect));
        assert!(!lock.update("long test phrase", None).unwrap().enabled());
        assert!(!AppLock::open(root, true).unwrap().enabled());
    }
    #[test]
    fn damaged_record_is_not_disabled_or_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(RECORD), b"broken").unwrap();
        let lock = AppLock::open(tmp.path(), true).unwrap();
        assert!(lock.enabled());
        assert_eq!(lock.verify(""), Err(Failure::Storage));
        assert!(lock.update("", None).is_err());
        assert_eq!(fs::read(tmp.path().join(RECORD)).unwrap(), b"broken");
    }
}
