//! 每个独立窗口只写一个固定编号的布局快照, 不取得主配置写锁
use super::*;
use serde::{Deserialize, Serialize};
use xfm_core::{WindowState, WorkspaceLayout};

const SLOTS: u8 = 8;
#[derive(Serialize, Deserialize)]
struct Record {
    generation: u64,
    placement: Option<WindowState>,
    layout: WorkspaceLayout,
}
pub struct WindowSlot {
    _lease: File,
    root: PathBuf,
    index: u8,
    generation: u64,
}
impl WindowSlot {
    // 在重启准备期间持有全部副窗口槽, 有任一窗口在用时放弃本次重启
    pub fn reserve_for_restart(root: &Path) -> io::Result<Vec<Self>> {
        (0..SLOTS).map(|index| Self::lock(root, index, 0)).collect()
    }
    fn lock(root: &Path, index: u8, generation: u64) -> io::Result<Self> {
        if index >= SLOTS {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(format!("window-{index}.lock")))?;
        lease.try_lock()?;
        Ok(Self {
            _lease: lease,
            root: root.into(),
            index,
            generation,
        })
    }
    fn path(&self) -> PathBuf {
        self.root.join(format!("window-{}.json", self.index))
    }
    fn read(&self) -> io::Result<Option<Record>> {
        let Some(bytes) = read_bytes(&self.path())? else {
            return Ok(None);
        };
        let value: Option<Record> =
            serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        let Some(record) = value.filter(|v| v.generation == self.generation) else {
            return Ok(None);
        };
        let l = &record.layout;
        if l.active > 1
            || l.panes.iter().any(|p| {
                p.tabs.is_empty()
                    || p.current >= p.tabs.len()
                    || p.tabs
                        .iter()
                        .any(|t| !t.path.is_absolute() && !xfm_core::is_virtual_location(&t.path))
            })
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(record))
    }
    fn inspect(&self) -> io::Result<Option<Record>> {
        match self.read() {
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                #[cfg(windows)]
                use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
                let source = self.path();
                if !std::fs::symlink_metadata(&source)?.file_type().is_file() {
                    return Err(e);
                }
                let backup = self.root.join(format!(
                    "window-{}.invalid-{}.json",
                    self.index,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                ));
                #[cfg(target_os = "macos")]
                {
                    // 已持有槽位锁, 同一目录内先建立不覆盖的备份, 失败时保留原文件
                    fs::hard_link(&source, &backup)?;
                    fs::remove_file(&source)?;
                }
                #[cfg(windows)]
                // SAFETY: 已持有该槽位的独占锁. 同目录重命名, 字符串在同步调用期间有效, 已有备份不会被替换.
                unsafe {
                    MoveFileW(
                        &HSTRING::from(source.as_os_str()),
                        &HSTRING::from(backup.as_os_str()),
                    )
                }?;
                eprintln!("XFM: 副窗口 {} 布局无效, 已保留原文件", self.index);
                Ok(None)
            }
            result => result,
        }
    }
    // 主窗口已经退出时保留最后的有效快照. 仍在运行的副窗口持有锁, 不会被再次拉起
    pub fn pending(root: &Path, generation: u64) -> Vec<u8> {
        (0..SLOTS)
            .filter(|&n| {
                root.join(format!("window-{n}.json")).is_file()
                    && Self::lock(root, n, generation)
                        .is_ok_and(|s| matches!(s.inspect(), Ok(Some(_))))
            })
            .collect()
    }
    pub fn create(root: &Path, generation: u64) -> io::Result<Self> {
        (0..SLOTS)
            .find_map(|n| {
                let slot = Self::lock(root, n, generation).ok()?;
                matches!(slot.inspect(), Ok(None)).then_some(slot)
            })
            .ok_or(io::ErrorKind::WouldBlock.into())
    }
    pub fn restore(root: &Path, index: u8, session: &mut Session) -> io::Result<Self> {
        let slot = Self::lock(root, index, session.desktop.view.window_generation)?;
        let record = slot.read()?.ok_or(io::ErrorKind::NotFound)?;
        let l = record.layout;
        session.panes = l.panes;
        session.active = l.active;
        session.window = record.placement;
        session.dual = l.dual;
        session.stacked = l.stacked;
        session.split = l.split;
        session.stacked_split = l.stacked_split;
        Ok(slot)
    }
    pub fn save(&self, s: &Session) -> io::Result<()> {
        let bytes = serde_json::to_vec(&Record {
            generation: self.generation,
            placement: s.window,
            layout: WorkspaceLayout {
                panes: s.panes.clone(),
                active: s.active,
                dual: s.dual,
                stacked: s.stacked,
                split: s.split,
                stacked_split: s.stacked_split,
            },
        })?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        atomic_write(&self.root, &self.path(), &bytes)
    }
    pub fn finish(&self) -> io::Result<()> {
        // 单独关闭的副窗口不应在下次启动时复活. 主窗口先退出时保留
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.root.join("session.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                atomic_write(&self.root, &self.path(), b"null")
            }
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_slots_keep_originals_without_exhausting_window_capacity() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        for n in 0..SLOTS {
            std::fs::write(dir.path().join(format!("window-{n}.json")), b"{bad")?;
        }
        let slot = WindowSlot::create(dir.path(), 1)?;
        assert!(!slot.path().exists());
        assert!(std::fs::read_dir(dir.path())?.flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("window-0.invalid")
                && std::fs::read(e.path()).unwrap() == b"{bad"
        }));
        Ok(())
    }
    #[test]
    fn isolated_slots_never_restore_live_or_closed_windows() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let (owner, _) = SessionStore::open(root)?;
        let mut s = Session::default();
        s.desktop.view.window_generation = 17;
        for p in &mut s.panes {
            p.tabs.push(xfm_core::TabState {
                path: root.to_owned(),
                split_pair: Some((5, true)),
                ..Default::default()
            });
        }
        let a = WindowSlot::create(root, 17)?;
        let b = WindowSlot::create(root, 17)?;
        a.save(&s)?;
        b.save(&s)?;
        assert!(WindowSlot::pending(root, 17).is_empty());
        a.finish()?;
        drop(a);
        drop(owner);
        b.finish()?;
        drop(b);
        assert_eq!(WindowSlot::pending(root, 17), vec![1]);
        assert!(WindowSlot::pending(root, 18).is_empty());
        let mut restored = Session::default();
        restored.desktop.view.window_generation = 17;
        let _live = WindowSlot::restore(root, 1, &mut restored)?;
        assert_eq!(restored.panes, s.panes);
        assert!(WindowSlot::restore(root, 1, &mut restored).is_err());
        assert!(WindowSlot::restore(root, 8, &mut restored).is_err());
        assert!(!root.join("session.json").exists());
        Ok(())
    }
}
