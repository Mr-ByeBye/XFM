use super::*;
/// 最多保留两层相对路径, 用于丢弃发生变化的子树, 不记录更深的文件名.
#[derive(Default)]
pub struct SizeChanges {
    pub children: HashSet<std::ffi::OsString>,
    pub branches: HashSet<PathBuf>,
    pub replaced: HashSet<std::ffi::OsString>,
    pub all: bool,
    pub failed: bool,
}

impl SizeChanges {
    fn record(&mut self, relative: &Path, replaced: bool) {
        let mut parts = relative.iter();
        let Some(child) = parts.next() else {
            self.all = true;
            return;
        };
        self.children.insert(child.to_owned());
        let mut key = PathBuf::from(child);
        if let Some(sub) = parts.next() {
            if self.branches.contains(&key) {
                return;
            }
            key.push(sub);
        } else if replaced {
            self.replaced.insert(child.to_owned());
        }
        self.branches.insert(key);
        if self.children.len() >= 128 {
            self.all = true;
        } else if self.branches.len() >= 128 {
            // 同一个项目短时写入许多文件时, 最多退回到重算该项目,
            // 不让第二层的事件洪峰清空整个面板.
            self.branches = self.children.iter().map(PathBuf::from).collect();
        }
    }
}

pub struct SizeEvents {
    pending: std::sync::Arc<std::sync::Mutex<SizeChanges>>,
    wake: async_channel::Receiver<()>,
}

impl SizeEvents {
    pub async fn changed(&self) -> bool {
        self.wake.recv().await.is_ok()
    }
    pub fn take(&self) -> SizeChanges {
        if let Ok(mut pending) = self.pending.lock() {
            while self.wake.try_recv().is_ok() {}
            std::mem::take(&mut *pending)
        } else {
            SizeChanges {
                all: true,
                failed: true,
                ..Default::default()
            }
        }
    }
}

pub fn watch_sizes(
    platform: &dyn Platform,
    parent: &Path,
) -> Option<(impl Send + 'static, SizeEvents)> {
    use notify::{EventKind, RecursiveMode, Watcher};
    LocalFolders::new(platform, parent).ok()??;
    #[cfg(target_os = "macos")]
    let root = parent.canonicalize().ok()?;
    #[cfg(target_os = "macos")]
    root.to_str()?;
    #[cfg(not(target_os = "macos"))]
    let root = parent.to_owned();
    let prefix = root.clone();
    let (tx, wake) = async_channel::bounded(1);
    let pending = std::sync::Arc::new(std::sync::Mutex::new(SizeChanges::default()));
    let updates = pending.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(mut batch) = updates.lock() else {
            return;
        };
        match event {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
            Ok(event) if !event.need_rescan() && !event.paths.is_empty() => {
                let replaced = matches!(
                    event.kind,
                    EventKind::Create(_)
                        | EventKind::Remove(_)
                        | EventKind::Modify(notify::event::ModifyKind::Name(_))
                );
                for path in event.paths {
                    if batch.all {
                        break;
                    }
                    if let Ok(relative) = path.strip_prefix(&prefix) {
                        batch.record(relative, replaced);
                    } else {
                        batch.all = true;
                    }
                }
            }
            Ok(_) => batch.all = true,
            Err(_) => {
                batch.all = true;
                batch.failed = true;
            }
        }
        let _ = tx.try_send(());
    })
    .ok()?;
    watcher.watch(&root, RecursiveMode::Recursive).ok()?;
    Some((watcher, SizeEvents { pending, wake }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_events_keep_only_the_changed_branch_and_bound_bursts() {
        let mut batch = SizeChanges::default();
        batch.record(Path::new("app/lib/one.rs"), true);
        batch.record(Path::new("app/lib/two.rs"), false);
        assert_eq!(batch.branches, HashSet::from([PathBuf::from("app/lib")]));
        assert!(batch.replaced.is_empty());
        for i in 0..300 {
            batch.record(&PathBuf::from("app").join(i.to_string()), true);
        }
        assert!(!batch.all);
        assert_eq!(batch.branches, HashSet::from([PathBuf::from("app")]));
        batch.record(Path::new("app"), true);
        assert!(batch.replaced.contains(std::ffi::OsStr::new("app")));
    }
}
