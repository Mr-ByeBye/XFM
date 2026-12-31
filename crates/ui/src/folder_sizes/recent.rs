//! 窗口内共享完整结果. 被标记为过期的数字只供列表展示, 不得参与父目录求和.
use super::activity::Activity;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime},
};
use xfm_core::Entry;
use xfm_filesystem::folder_size::{FolderSize, SizeChanges};

const LIMIT: usize = 4096;
const PROJECTS: usize = 32;
const BRANCHES: usize = 256;

type Parts = HashMap<OsString, (SystemTime, u64)>;

struct Value {
    version: u64,
    data: Option<(SystemTime, u64)>,
    dirty: bool,
}

// 小计独立限额, 防止一个很宽的项目挤掉可见行. 扫描期间记录变动的分支,
// 允许其余分支即使在持续写入时也能被复用.
struct Project {
    root: PathBuf,
    id: u64,
    parts: Arc<Parts>,
    touched: HashSet<OsString>,
}

pub(super) struct Scan {
    version: u64,
    id: u64,
    known: Arc<Parts>,
    added: Parts,
}

impl Scan {
    pub fn cached(&self, path: &Path, modified: SystemTime) -> Option<u64> {
        let (stamp, bytes) = self.known.get(path.file_name()?)?;
        (*stamp == modified).then_some(*bytes)
    }
}

#[derive(Default)]
struct Store {
    values: HashMap<Arc<Path>, Value>,
    fifo: VecDeque<Arc<Path>>,
    activity: HashMap<PathBuf, Activity>,
    projects: VecDeque<Project>,
    serial: u64,
}

impl Store {
    fn reserve(&mut self, path: &Path) -> u64 {
        if let Some(row) = self.values.get(path) {
            return row.version;
        }
        if self.values.len() >= LIMIT
            && let Some(old) = self.fifo.pop_front()
        {
            self.values.remove(&old);
            self.activity.remove(old.as_ref());
            self.projects.retain(|p| p.root != old.as_ref());
        }
        self.serial += 1;
        let key: Arc<Path> = path.into();
        self.fifo.push_back(key.clone());
        self.values.insert(
            key,
            Value {
                version: self.serial,
                data: None,
                dirty: false,
            },
        );
        self.serial
    }

    fn mark(&mut self, path: &Path, now: Instant) -> bool {
        let Some(row) = self.values.get_mut(path) else {
            return false;
        };
        self.serial += 1;
        row.version = self.serial;
        row.dirty = true;
        self.activity
            .entry(path.to_owned())
            .or_insert_with(|| Activity::new(now))
            .change(now);
        true
    }

    fn forget(&mut self, path: &Path, ancestors: bool) {
        let related = |key: &Path| key.starts_with(path) || (ancestors && path.starts_with(key));
        self.values.retain(|k, _| !related(k));
        self.fifo.retain(|k| !related(k));
        self.projects.retain(|p| !related(&p.root));
        self.activity.retain(|p, _| !related(p));
    }

    fn touch(&mut self, root: &Path, branch: &std::ffi::OsStr) {
        if let Some(p) = self.projects.iter_mut().find(|p| p.root == root) {
            Arc::make_mut(&mut p.parts).remove(branch);
            if p.id != 0 {
                p.touched.insert(branch.to_owned());
                if p.touched.len() >= BRANCHES {
                    p.id = 0;
                    p.touched.clear();
                }
            }
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct Recent(Arc<Mutex<Store>>);

impl Recent {
    pub(super) fn clear(&self) {
        if let Ok(mut store) = self.0.lock() {
            *store = Store::default();
        }
    }

    pub(super) fn get(&self, entry: &Entry) -> Option<FolderSize> {
        self.bytes(&entry.path, entry.modified?)
            .map(FolderSize::Complete)
    }

    pub(super) fn display(&self, entry: &Entry) -> Option<FolderSize> {
        let store = self.0.lock().ok()?;
        let row = store.values.get(entry.path.as_path())?;
        let (stamp, bytes) = row.data?;
        (row.dirty || Some(stamp) == entry.modified).then_some(FolderSize::Complete(bytes))
    }

    pub(super) fn bytes(&self, path: &Path, modified: SystemTime) -> Option<u64> {
        let store = self.0.lock().ok()?;
        let row = store.values.get(path)?;
        let (stamp, bytes) = row.data?;
        (!row.dirty && modified == stamp).then_some(bytes)
    }

    pub(super) fn dirty(&self, path: &Path) -> bool {
        self.0
            .lock()
            .is_ok_and(|s| s.values.get(path).is_some_and(|v| v.dirty))
    }

    pub(super) fn waiting(&self, entry: &Entry) -> bool {
        let Ok(s) = self.0.lock() else { return false };
        s.values
            .get(entry.path.as_path())
            .is_some_and(|v| v.dirty && v.data.is_some())
            && s.activity.get(&entry.path).is_some_and(Activity::waiting)
    }

    pub(super) fn start(&self, path: &Path) -> Option<Scan> {
        let mut s = self.0.lock().ok()?;
        let version = s.reserve(path);
        if let Some(activity) = s.activity.get_mut(path) {
            activity.started();
        }
        s.serial += 1;
        let id = s.serial;
        let known = s
            .projects
            .iter()
            .position(|p| p.root == path)
            .and_then(|pos| s.projects.remove(pos))
            .map(|p| p.parts)
            .unwrap_or_default();
        if s.projects.len() == PROJECTS {
            s.projects.pop_front();
        }
        s.projects.push_back(Project {
            root: path.to_owned(),
            id,
            parts: known.clone(),
            touched: HashSet::new(),
        });
        Some(Scan {
            version,
            id,
            known,
            added: Parts::new(),
        })
    }

    pub(super) fn measure(
        &self,
        scanner: &xfm_filesystem::folder_size::LocalFolders,
        entry: &Entry,
        cancel: &AtomicBool,
    ) -> Option<FolderSize> {
        let Some(mut scan) = self.start(&entry.path) else {
            return scanner.measure(&entry.path, cancel);
        };
        let mut added = Parts::new();
        let result = scanner.measure_branches(
            &entry.path,
            cancel,
            |p, t| scan.cached(p, t).or_else(|| self.bytes(p, t)),
            |p, t, bytes| {
                if added.len() < BRANCHES
                    && let Some(name) = p.file_name()
                {
                    added.insert(name.to_owned(), (t, bytes));
                }
            },
        )?;
        scan.added = added;
        self.finish(entry, result, scan, cancel);
        Some(result)
    }

    fn finish(&self, entry: &Entry, result: FolderSize, scan: Scan, cancel: &AtomicBool) {
        let Ok(mut s) = self.0.lock() else { return };
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if let Some(p) = s.projects.iter_mut().find(|p| p.id == scan.id) {
            drop(scan.known);
            let parts = Arc::make_mut(&mut p.parts);
            for (key, value) in scan.added {
                if parts.len() >= BRANCHES {
                    break;
                }
                if !p.touched.contains(&key) {
                    parts.insert(key, value);
                }
            }
            p.id = 0;
            p.touched.clear();
        }
        if let Some(row) = s.values.get_mut(entry.path.as_path()) {
            if row.version == scan.version {
                row.data = entry.modified.zip(result.bytes());
                row.dirty = false;
            } else if row.dirty
                && let Some(data) = entry.modified.zip(result.bytes())
            {
                // 扫描中收到了变更, 只展示本轮结果, 下轮仍需核对.
                row.data = Some(data);
            }
        }
    }

    pub(super) fn rollup(
        &self,
        scanner: &xfm_filesystem::folder_size::LocalFolders,
        parent: &Path,
        cancel: &AtomicBool,
    ) {
        let Ok(mut store) = self.0.lock() else { return };
        let version = store.reserve(parent);
        drop(store);
        if let Some(total) = scanner.cached_total(cancel, |p, t| self.bytes(p, t))
            && let Ok(mut store) = self.0.lock()
            && !cancel.load(Ordering::Relaxed)
            && let Some(row) = store.values.get_mut(parent)
            && row.version == version
        {
            row.data = Some(total);
            row.dirty = false;
        }
    }

    #[cfg(test)]
    pub(super) fn save(&self, entry: &Entry, result: FolderSize, cancel: &AtomicBool) {
        let scan = self.start(&entry.path).unwrap();
        self.finish(entry, result, scan, cancel);
    }

    pub(super) fn changed(&self, parent: &Path, batch: &SizeChanges) -> bool {
        let Ok(mut s) = self.0.lock() else {
            return true;
        };
        if batch.all {
            s.forget(parent, true);
            return true;
        }
        let now = Instant::now();
        let mut changed = s.mark(parent, now);
        for name in &batch.children {
            let path = parent.join(name);
            s.touch(parent, name);
            if batch.replaced.contains(name) {
                if s.values.contains_key(path.as_path())
                    || s.projects.iter().any(|p| p.root.starts_with(&path))
                {
                    s.forget(&path, false);
                    changed = true;
                }
            } else {
                changed |= s.mark(&path, now);
                if batch.branches.is_empty() || batch.branches.contains(Path::new(name)) {
                    s.projects.retain(|p| p.root != path);
                }
            }
        }
        for branch in &batch.branches {
            if let Some(dir) = branch.parent().filter(|dir| !dir.as_os_str().is_empty())
                && let Some(name) = branch.file_name()
            {
                let root = parent.join(dir);
                s.touch(&root, name);
                // 子目录也可能在另一个面板中单独统计过.
                changed |= s.mark(&root.join(name), now);
            }
        }
        changed
    }

    pub(super) fn next(&self) -> Option<Instant> {
        self.0
            .lock()
            .ok()?
            .activity
            .values()
            .map(Activity::deadline)
            .min()
    }

    pub(super) fn due(&self, now: Instant) -> HashSet<PathBuf> {
        let mut paths = HashSet::new();
        if let Ok(mut store) = self.0.lock() {
            store.activity.retain(|path, a| {
                if a.tick(now) {
                    paths.insert(path.clone());
                }
                a.deadline() > now
            });
        }
        paths
    }

    pub(super) fn invalidate(&self, path: &Path) {
        if let Ok(mut store) = self.0.lock() {
            store.forget(path, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};
    use xfm_core::Kind;

    fn entry(path: &str) -> Entry {
        Entry {
            path: path.into(),
            label: xfm_core::EntryLabel::custom(path.into(), None),
            kind: Kind::Directory,
            symlink: false,
            hidden: false,
            size: None,
            modified: Some(UNIX_EPOCH),
            details: Default::default(),
        }
    }

    #[test]
    fn only_recent_matching_completed_values_are_reusable() {
        let cache = Recent::default();
        let cancel = AtomicBool::new(false);
        let mut dir = entry("root/a");
        cache.save(&dir, FolderSize::Incomplete, &cancel);
        assert_eq!(cache.get(&dir), None);
        let value = FolderSize::Complete(0);
        cache.save(&dir, value, &cancel);
        assert_eq!(cache.get(&dir), Some(value));
        assert_eq!(cache.get(&entry("other/a")), None);
        dir.modified = Some(UNIX_EPOCH + Duration::from_secs(1));
        assert_eq!(cache.get(&dir), None);
        dir.modified = Some(UNIX_EPOCH);
        cache.clear();
        cancel.store(true, Ordering::Relaxed);
        cache.save(&dir, value, &cancel);
        assert_eq!(cache.get(&dir), None);
    }

    #[test]
    fn a_change_only_invalidates_the_reported_child_and_eviction_drops_its_scope() {
        let cache = Recent::default();
        let stop = AtomicBool::new(false);
        let dirs = ["root/a", "root/b", "other/a"].map(entry);
        for dir in &dirs {
            cache.save(dir, FolderSize::Complete(42), &stop);
        }
        let mut batch = xfm_filesystem::folder_size::SizeChanges::default();
        batch.children.insert("a".into());
        assert!(cache.changed(Path::new("root"), &batch));
        assert_eq!(cache.get(&dirs[0]), None);
        assert!(cache.get(&dirs[1]).is_some());
        batch.all = true;
        assert!(cache.changed(Path::new("root"), &batch));
        assert_eq!(cache.get(&dirs[1]), None);
        assert!(cache.get(&dirs[2]).is_some());
    }

    #[test]
    fn changes_expire_the_total_even_if_only_a_direct_file_changed() {
        let cache = Recent::default();
        let stop = AtomicBool::new(false);
        let root = entry("root");
        let sub = entry("root/sub");
        let mut batch = xfm_filesystem::folder_size::SizeChanges::default();
        batch.children.insert("file".into());
        cache.save(&root, FolderSize::Complete(123), &stop);
        cache.save(&sub, FolderSize::Complete(100), &stop);
        assert!(cache.changed(&root.path, &batch));
        assert_eq!(cache.get(&root), None);
        assert_eq!(cache.get(&sub), Some(FolderSize::Complete(100)));
        cache.save(&root, FolderSize::Complete(456), &stop);
        batch.all = true;
        assert!(cache.changed(&root.path, &batch));
        assert_eq!(cache.get(&root), None);
        assert_eq!(cache.get(&sub), None);
    }

    #[test]
    fn refresh_drops_ancestors_and_subtree_but_not_siblings() {
        let cache = Recent::default();
        let stop = AtomicBool::new(false);
        let dirs = ["root", "root/a", "root/a/nested", "root/ab"].map(entry);
        for dir in &dirs {
            cache.save(dir, FolderSize::Complete(12), &stop);
        }
        cache.invalidate(&dirs[1].path);
        assert!(dirs[..3].iter().all(|dir| cache.get(dir).is_none()));
        assert_eq!(cache.get(&dirs[3]), Some(FolderSize::Complete(12)));
        cache.clear();
        assert_eq!(cache.get(&dirs[3]), None);
    }

    #[test]
    fn writes_during_a_scan_only_publish_a_display_value_and_preserve_clean_parts() {
        let cache = Recent::default();
        let stop = AtomicBool::new(false);
        let dir = entry("root/project");
        let mut scan = cache.start(&dir.path).unwrap();
        scan.added.insert("src".into(), (UNIX_EPOCH, 75));
        scan.added.insert("out".into(), (UNIX_EPOCH, 25));
        let mut batch = SizeChanges::default();
        batch.children.insert("project".into());
        batch.branches.insert("project/out".into());
        cache.changed(Path::new("root"), &batch);
        // 首次结果未产生时, 热度不能推迟首次统计.
        assert!(!cache.waiting(&dir));
        cache.finish(&dir, FolderSize::Complete(100), scan, &stop);
        assert_eq!(cache.display(&dir), Some(FolderSize::Complete(100)));
        assert!(cache.get(&dir).is_none());
        assert!(cache.waiting(&dir));
        let due = cache.next().unwrap();
        assert!(cache.due(due).contains(&dir.path));
        assert!(!cache.waiting(&dir));
        let next = cache.start(&dir.path).unwrap();
        assert_eq!(
            next.cached(Path::new("root/project/src"), UNIX_EPOCH),
            Some(75)
        );
        assert_eq!(
            next.cached(
                Path::new("root/project/src"),
                UNIX_EPOCH + Duration::from_millis(1)
            ),
            None
        );
        assert_eq!(next.cached(Path::new("root/project/out"), UNIX_EPOCH), None);
        cache.finish(&dir, FolderSize::Complete(120), next, &stop);
        assert_eq!(cache.get(&dir), Some(FolderSize::Complete(120)));
        assert!(cache.due(due + Duration::from_secs(16)).is_empty());
        assert!(cache.next().is_none());
    }

    #[test]
    fn deleting_a_directory_does_not_lend_its_size_to_a_replacement() {
        let cache = Recent::default();
        let dir = entry("root/config");
        let stop = AtomicBool::new(false);
        cache.save(&dir, FolderSize::Complete(42), &stop);
        let scan = cache.start(&dir.path).unwrap();
        let mut batch = SizeChanges::default();
        batch.children.insert("config".into());
        batch.replaced.insert("config".into());
        cache.changed(Path::new("root"), &batch);
        cache.finish(&dir, FolderSize::Complete(57), scan, &stop);
        assert!(cache.display(&dir).is_none());
    }

    #[test]
    fn history_is_bounded_and_refreshing_a_key_does_not_consume_another_slot() {
        let cache = Recent::default();
        let stop = AtomicBool::new(false);
        for i in 0..=LIMIT {
            let dir = entry(&format!("dir{i}"));
            cache.save(&dir, FolderSize::Complete(0), &stop);
            cache.save(&dir, FolderSize::Complete(1), &stop);
        }
        assert!(cache.get(&entry("dir0")).is_none());
        assert_eq!(cache.get(&entry("dir1")), Some(FolderSize::Complete(1)));
        assert_eq!(cache.0.lock().unwrap().fifo.len(), LIMIT);
        assert_eq!(cache.0.lock().unwrap().projects.len(), PROJECTS);
    }
}
