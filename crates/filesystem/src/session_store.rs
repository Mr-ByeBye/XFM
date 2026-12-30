use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use tempfile::{Builder, NamedTempFile};
use xfm_core::{SESSION_VERSION, Session};

#[cfg(windows)]
pub mod profile;
#[path = "session_store/windows.rs"]
mod window_slots;
pub use window_slots::WindowSlot;

pub mod menu_programs;
pub mod snapshots;
const PRIMARY: &str = "session.json";
const BACKUP: &str = "session.previous.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub struct SessionStore {
    root: PathBuf,
    write_lock: Option<File>,
    compatible: bool,
    pub menu_programs: menu_programs::Loaded,
}

#[derive(Default)]
pub struct SessionLoad {
    pub session: Session,
    pub warning: Option<&'static str>,
}

impl SessionStore {
    // 仅在首次启动且持有新目录写锁时导入旧配置. 不移动旧文件, 不导入索引或锁
    #[cfg(windows)]
    pub fn open_portable(root: &Path, legacy: Option<&Path>) -> io::Result<(Self, SessionLoad)> {
        let (store, mut load) = Self::open(root)?;
        if store.writable()
            && let Some(old) = legacy
            && !root.join(PRIMARY).try_exists()?
            && !root.join(BACKUP).try_exists()?
        {
            for name in [PRIMARY, BACKUP] {
                let Some(bytes) = read_bytes(&old.join(name))? else {
                    continue;
                };
                match decode(&bytes) {
                    Ok(session) => {
                        let mut temp = NamedTempFile::new_in(root)?;
                        temp.write_all(&bytes)?;
                        temp.as_file().sync_all()?;
                        temp.persist_noclobber(root.join(PRIMARY))
                            .map_err(|e| e.error)?;
                        load.session = session;
                        break;
                    }
                    Err(Decode::Invalid) => {
                        load.warning = Some(xfm_core::tr("旧配置损坏, 已尝试从备份导入"))
                    }
                    Err(Decode::Version) => {
                        load.warning = Some(xfm_core::tr("旧配置版本不受支持, 已保留原文件"));
                        break;
                    }
                }
            }
        }
        Ok((store, load))
    }

    pub fn open(root: &Path) -> io::Result<(Self, SessionLoad)> {
        fs::create_dir_all(root)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("session.lock"))?;
        let write_lock = lock.try_lock().is_ok().then_some(lock);
        let mut compatible = true;
        let mut restored = SessionLoad::default();
        match read_bytes(&root.join(PRIMARY)) {
            Ok(Some(bytes)) => match decode(&bytes) {
                Ok(session) => restored.session = session,
                Err(Decode::Invalid) => {
                    restored.session = backup(root);
                    restored.warning = Some(xfm_core::tr("会话配置损坏, 已尝试从备份恢复"));
                }
                Err(Decode::Version) => {
                    compatible = false;
                    restored.session = backup(root);
                    restored.warning = Some(xfm_core::tr("会话配置版本不受支持, 本次仅加载"));
                }
            },
            Ok(None) => restored.session = backup(root),
            Err(_) => {
                compatible = false;
                restored.session = backup(root);
                restored.warning = Some(xfm_core::tr("无法读取会话配置, 本次仅加载"));
            }
        }
        if compatible && write_lock.is_some() && restored.warning.is_none() {
            restored.warning = snapshots::exit_warning(root);
            if restored.warning.is_some() && snapshots::save_exit_status(root, "seen").is_err() {
                eprintln!("XFM: cannot acknowledge exit backup warning");
            }
        }
        if write_lock.is_none() {
            restored.warning = Some(xfm_core::tr("会话配置已被另一个 XFM 实例占用"));
        }
        Ok((
            Self {
                root: root.to_path_buf(),
                write_lock,
                compatible,
                menu_programs: menu_programs::load(root),
            },
            restored,
        ))
    }

    pub fn instance_profile(&self) -> (&Path, bool) {
        (&self.root, self.write_lock.is_some())
    }

    pub fn search_index_path(&self) -> Option<PathBuf> {
        self.writable()
            .then(|| self.root.join("search").join("names-v2.idx"))
    }

    pub fn writable(&self) -> bool {
        self.write_lock.is_some() && self.compatible
    }

    /// 只导出会话快照, 不复制索引, 密码记录或锁. 由主实例在后台调用.
    pub fn export_snapshot(session: &Session, stamp: &str) -> io::Result<PathBuf> {
        let directory = session
            .desktop
            .backup
            .directory
            .as_deref()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, xfm_core::tr("请选择备份目录"))
            })?;
        if stamp.len() != 15
            || !stamp.bytes().enumerate().all(|(i, v)| {
                if i == 8 {
                    v == b'-'
                } else {
                    v.is_ascii_digit()
                }
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                xfm_core::tr("备份时间无效"),
            ));
        }
        let bytes = encode(session)?;
        // 临时文件与目标在同一目录, 同秒备份也不覆盖任何已有文件
        let mut temp = Builder::new().prefix(".xfm-").tempfile_in(directory)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        for n in 0..100 {
            let suffix = if n == 0 {
                String::new()
            } else {
                format!("-{n}")
            };
            let target = directory.join(format!("XFM-session-{stamp}{suffix}.json"));
            match temp.persist_noclobber(&target) {
                Ok(_) => {
                    #[cfg(unix)]
                    File::open(directory)?.sync_all()?;
                    return Ok(target);
                }
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.file,
                Err(e) => return Err(e.error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            xfm_core::tr("同名备份过多"),
        ))
    }

    pub fn save(&self, session: &Session) -> io::Result<()> {
        if !self.writable() || session.version != SESSION_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                xfm_core::tr("会话配置处于只读状态"),
            ));
        }
        let bytes = encode(session)?;
        let primary = self.root.join(PRIMARY);
        if let Some(previous) = read_bytes(&primary)? {
            match decode(&previous) {
                Ok(_) if previous == bytes => return Ok(()),
                Ok(_) => atomic_write(&self.root, &self.root.join(BACKUP), &previous)?,
                Err(Decode::Invalid) => {
                    let mut saved = Builder::new()
                        .prefix("session.damaged-")
                        .tempfile_in(&self.root)?;
                    saved.write_all(&previous)?;
                    saved.as_file().sync_all()?;
                    saved.keep().map_err(|error| error.error)?;
                }
                Err(Decode::Version) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        xfm_core::tr("会话配置版本不受支持"),
                    ));
                }
            }
        }
        atomic_write(&self.root, &primary, &bytes)
    }
}

fn encode(session: &Session) -> io::Result<Vec<u8>> {
    if session.version != SESSION_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            xfm_core::tr("会话配置版本不受支持"),
        ));
    }
    let bytes = serde_json::to_vec_pretty(session)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            xfm_core::tr("会话配置超过大小限制"),
        ));
    }
    Ok(bytes)
}

enum Decode {
    Version,
    Invalid,
}

fn decode(bytes: &[u8]) -> Result<Session, Decode> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Decode::Invalid)?;
    if value.get("version").and_then(serde_json::Value::as_u64) != Some(u64::from(SESSION_VERSION))
    {
        return Err(Decode::Version);
    }
    serde_json::from_value(value).map_err(|_| Decode::Invalid)
}

fn backup(root: &Path) -> Session {
    read_bytes(&root.join(BACKUP))
        .ok()
        .flatten()
        .and_then(|bytes| decode(&bytes).ok())
        .unwrap_or_default()
}

fn read_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            xfm_core::tr("会话配置超过大小限制"),
        ));
    }
    Ok(Some(bytes))
}

fn atomic_write(root: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = NamedTempFile::new_in(root)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(target).map_err(|error| error.error)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}
