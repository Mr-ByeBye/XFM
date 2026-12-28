//! 属性和空间分析共用同一套本地目录遍历. 按目录项累计逻辑大小,
//! 不跨挂载点, 不打开文件内容, 读取失败始终显示为部分结果.
use super::check;
use crate::folder_size::LocalFolders;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use xfm_platform::Platform;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: u64,
    pub directories: u64,
    pub bytes: u64,
    pub denied: u64,
    pub skipped: u64,
}
impl Totals {
    pub fn merge(&mut self, b: Self) {
        self.files += b.files;
        self.directories += b.directories;
        self.bytes = self.bytes.saturating_add(b.bytes);
        self.denied += b.denied;
        self.skipped += b.skipped;
    }
    pub fn failed(&mut self, error: &io::Error) {
        if error.kind() == io::ErrorKind::PermissionDenied {
            self.denied += 1
        } else {
            self.skipped += 1
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn incremental_sizes_include_empty_folders_and_stop_on_cancel() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("nested/empty")).unwrap();
        fs::write(root.join("nested/data"), [5; 42]).unwrap();
        fs::write(root.join("peer"), [2; 10]).unwrap();
        let mut scan = Scan::open(&xfm_platform_windows::Windows, root).unwrap();
        let stop = AtomicBool::new(true);
        assert_eq!(
            scan.step(&stop).err().unwrap().kind(),
            io::ErrorKind::Interrupted
        );
        stop.store(false, std::sync::atomic::Ordering::Relaxed);
        let mut rows = vec![];
        while !scan.done() {
            rows.extend(scan.step(&stop).unwrap())
        }
        assert_eq!(rows.len(), 2);
        assert_eq!(
            scan.totals(),
            Totals {
                files: 2,
                directories: 2,
                bytes: 52,
                ..Default::default()
            }
        );
        assert_eq!(rows.iter().find(|e| e.folder).unwrap().totals.bytes, 42);
    }
}

#[derive(Clone)]
pub struct Usage {
    pub path: PathBuf,
    pub folder: bool,
    pub totals: Totals,
}
pub struct Scan {
    local: LocalFolders,
    stack: Vec<fs::ReadDir>,
    current: Option<Usage>,
    completed: Totals,
}
impl Scan {
    pub fn open(api: &dyn Platform, path: &Path) -> io::Result<Self> {
        let local = LocalFolders::new(api, path)?.ok_or(io::ErrorKind::Unsupported)?;
        Self::start(local, path)
    }
    fn start(local: LocalFolders, path: &Path) -> io::Result<Self> {
        Ok(Self {
            local,
            stack: vec![fs::read_dir(path)?],
            current: None,
            completed: Totals::default(),
        })
    }
    pub fn done(&self) -> bool {
        self.stack.is_empty()
    }
    pub fn totals(&self) -> Totals {
        let mut total = self.completed;
        if let Some(row) = &self.current {
            total.merge(row.totals)
        }
        total
    }
    // 以时间和条目数分片. 返回 UI 后可以暂停, 不占用执行器线程等待恢复.
    pub fn step(&mut self, cancel: &AtomicBool) -> io::Result<Vec<Usage>> {
        let start = Instant::now();
        let mut rows = Vec::new();
        for index in 0..8192 {
            check(cancel)?;
            if index != 0 && index % 16 == 0 && start.elapsed() >= Duration::from_millis(85) {
                break;
            }
            let Some(entries) = self.stack.last_mut() else {
                break;
            };
            if let Some(item) = entries.next() {
                match item {
                    Err(e) => self
                        .current
                        .as_mut()
                        .map(|r| &mut r.totals)
                        .unwrap_or(&mut self.completed)
                        .failed(&e),
                    Ok(entry) => self.visit(entry),
                }
            } else {
                self.stack.pop();
            }
            if self.stack.len() == 1
                && let Some(row) = self.current.take()
            {
                self.completed.merge(row.totals);
                rows.push(row);
            }
        }
        Ok(rows)
    }
    fn visit(&mut self, entry: fs::DirEntry) {
        let path = entry.path();
        let row = self.current.get_or_insert_with(|| Usage {
            path: path.clone(),
            folder: false,
            totals: Totals::default(),
        });
        if self.local.excludes(&path) {
            row.totals.skipped += 1;
            return;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(e) => {
                row.totals.failed(&e);
                return;
            }
        };
        if crate::blocked(&meta) || meta.is_symlink() {
            row.totals.skipped += 1;
        } else if meta.is_file() {
            row.totals.files += 1;
            row.totals.bytes = row.totals.bytes.saturating_add(meta.len());
        } else if meta.is_dir() && self.stack.len() < 128 {
            if self.stack.len() == 1 {
                row.folder = true
            }
            row.totals.directories += 1;
            match fs::read_dir(path) {
                Ok(entries) => self.stack.push(entries),
                Err(e) => row.totals.failed(&e),
            }
        } else {
            row.totals.skipped += 1
        }
    }
}
