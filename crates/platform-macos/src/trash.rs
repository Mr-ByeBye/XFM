//! Finder 不公开通用的原位置. 仅对本次 XFM 操作取得系统回执并能复核身份的项目开放放回
use super::*;
use std::{
    collections::VecDeque,
    fs,
    os::unix::fs::MetadataExt,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_platform::{BinItem, FileOps};
struct Receipt {
    original: PathBuf,
    dest: PathBuf,
    stamp: (u64, u64, i64, i64),
    parent: (u64, u64),
    deleted: u64,
}
static RECEIPTS: LazyLock<Mutex<VecDeque<Receipt>>> = LazyLock::new(Default::default);
fn stamp(m: &Metadata) -> (u64, u64, i64, i64) {
    (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
}
fn parent_id(path: &Path) -> Option<(u64, u64)> {
    let m = fs::symlink_metadata(path.parent()?).ok()?;
    m.is_dir().then(|| (m.dev(), m.ino()))
}
pub(super) fn record(path: &Path, dest: &Path) {
    let (Ok(m), Some(parent)) = (fs::symlink_metadata(dest), parent_id(path)) else {
        return;
    };
    let Ok(mut queue) = RECEIPTS.lock() else {
        return;
    };
    if queue.len() >= 4096 {
        queue.pop_front();
    }
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    queue.push_back(Receipt {
        original: path.into(),
        dest: dest.into(),
        stamp: stamp(&m),
        parent,
        deleted: 116444736000000000 + (elapsed.as_nanos() / 100) as u64,
    });
}
pub(super) fn items() -> io::Result<Vec<BinItem>> {
    let home = autoreleasepool(|_| {
        url_path(&NSFileManager::defaultManager().homeDirectoryForCurrentUser())
    });
    let mut dirs = vec![home.join(".Trash")];
    // 使用内核挂载表, 不访问网络或其他用户的废纸篓
    // getuid 无参数, 不借用外部内存
    let user = unsafe { libc::getuid() }.to_string();
    for (path, flags) in search::mounts()? {
        if path.starts_with("/Volumes") && flags & libc::MNT_LOCAL as u32 != 0 {
            let root = path.join(".Trashes");
            if fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
                dirs.push(root.join(&user))
            }
        }
    }
    let known = RECEIPTS
        .lock()
        .map_err(|_| io::ErrorKind::Other)?
        .iter()
        .map(|r| (r.dest.clone(), (r.stamp, r.original.clone(), r.deleted)))
        .collect::<std::collections::HashMap<_, _>>();
    let mut rows = Vec::new();
    for dir in dirs {
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => continue,
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_name() == ".DS_Store" {
                continue;
            }
            let item = entry.path();
            let m = match fs::symlink_metadata(&item) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let (original, deleted) = known.get(&item).filter(|v| v.0 == stamp(&m)).map_or_else(
                || (PathBuf::from(entry.file_name()), 0),
                |v| (v.1.clone(), v.2),
            );
            rows.push(BinItem {
                original,
                item,
                bytes: m.len(),
                folder: m.is_dir(),
                deleted,
            });
        }
    }
    Ok(rows)
}
fn put_back(item: &BinItem) -> io::Result<()> {
    let (expected, parent) = RECEIPTS
        .lock()
        .map_err(|_| io::ErrorKind::Other)?
        .iter()
        .rev()
        .find(|r| r.dest == item.item && r.original == item.original && r.deleted == item.deleted)
        .map(|r| (r.stamp, r.parent))
        .ok_or(io::ErrorKind::NotFound)?;
    if parent_id(&item.original) != Some(parent)
        || stamp(&fs::symlink_metadata(&item.item)?) != expected
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Mac.restore_recycled(&item.item, &item.original)
}
pub(super) fn restore(items: &[BinItem], stop: &AtomicBool) -> (usize, io::Result<()>) {
    for (i, item) in items.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return (i, Err(io::ErrorKind::Interrupted.into()));
        }
        if let Err(e) = put_back(item) {
            return (i, Err(e));
        }
    }
    (items.len(), Ok(()))
}

#[test]
fn restoration_needs_receipt_same_file_and_free_destination() -> io::Result<()> {
    let root = std::env::temp_dir().canonicalize()?.join(format!(
        "xfm-bin-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root)?;
    let original = root.join("原文件");
    let item = root.join("移出");
    fs::write(&item, b"old")?;
    record(&original, &item);
    let deleted = RECEIPTS
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.dest == item)
        .unwrap()
        .deleted;
    let row = BinItem {
        item,
        original,
        bytes: 3,
        folder: false,
        deleted,
    };
    fs::write(&row.original, b"new")?;
    assert!(put_back(&row).is_err());
    assert_eq!(fs::read(&row.original)?, b"new");
    fs::remove_file(&row.original)?;
    put_back(&row)?;
    assert_eq!(fs::read(&row.original)?, b"old");
    fs::rename(&row.original, &row.item)?;
    fs::write(&row.item, b"changed")?;
    assert!(put_back(&row).is_err());
    fs::remove_file(&row.item)?;
    fs::remove_dir(root)
}
