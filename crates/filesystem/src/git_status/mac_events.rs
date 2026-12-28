//! 复用目录监听的 notify 后端. 仅在显示 Git 列时订阅当前仓库的 FSEvents
use super::cache::GitChanges;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const LIMIT: usize = 1024;

#[derive(Default)]
struct Pending {
    paths: HashSet<PathBuf>,
    lost: bool,
}

struct Events {
    _watcher: RecommendedWatcher,
    root: PathBuf,
    identity: (u64, u64),
    pending: Arc<Mutex<Pending>>,
}

fn identity(root: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((meta.dev(), meta.ino()))
}

impl GitChanges for Events {
    fn root_matches(&self) -> bool {
        identity(&self.root).is_ok_and(|id| id == self.identity)
    }
    fn drain(&mut self) -> io::Result<Vec<PathBuf>> {
        let mut batch = self
            .pending
            .lock()
            .map_err(|_| io::ErrorKind::Interrupted)?;
        if batch.lost {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(batch.paths.drain().collect())
    }
}

pub(super) fn open(root: &Path) -> io::Result<Box<dyn GitChanges>> {
    let id = identity(root)?;
    let prefix = root.canonicalize()?;
    if prefix.to_str().is_none() || prefix.parent().is_none() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let parent = root.to_owned();
    let pending = Arc::new(Mutex::new(Pending::default()));
    let updates = pending.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(mut batch) = updates.lock() else {
            return;
        };
        if batch.lost {
            return;
        }
        match event {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => (),
            Ok(event) if !event.need_rescan() && !event.paths.is_empty() => {
                for path in event.paths {
                    let Ok(relative) = path.strip_prefix(&prefix) else {
                        batch.lost = true;
                        break;
                    };
                    // 丢事件或大批写入时让缓存整体失效, 不积压路径
                    if relative.as_os_str().is_empty() || batch.paths.len() >= LIMIT {
                        batch.lost = true;
                        break;
                    }
                    batch.paths.insert(parent.join(relative));
                }
            }
            _ => batch.lost = true,
        }
    })
    .map_err(io::Error::other)?;
    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(io::Error::other)?;
    Ok(Box::new(Events {
        _watcher: watcher,
        root: root.to_owned(),
        identity: id,
        pending,
    }))
}
