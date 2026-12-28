//! 每个窗口在单个后台任务内处理两个分栏, 不在 UI 线程打开或释放监听句柄
use super::*;
use std::collections::VecDeque;
pub(super) trait GitChanges: Send {
    fn root_matches(&self) -> bool {
        true
    }
    fn drain(&mut self) -> io::Result<Vec<PathBuf>>;
}
#[cfg(windows)]
struct GitWatch {
    _watch: notify::RecommendedWatcher,
    rx: std::sync::mpsc::Receiver<notify::Event>,
    lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
#[cfg(windows)]
impl GitWatch {
    fn open(root: &Path) -> io::Result<Box<dyn GitChanges>> {
        use notify::Watcher;
        let (tx, rx) = std::sync::mpsc::sync_channel(256);
        let lost = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let failed = lost.clone();
        let mut watch = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(e) = event
                && !e.need_rescan()
                && tx.try_send(e).is_ok()
            {
                return;
            }
            failed.store(true, std::sync::atomic::Ordering::Release);
        })
        .map_err(io::Error::other)?;
        watch
            .watch(root, notify::RecursiveMode::Recursive)
            .map_err(io::Error::other)?;
        Ok(Box::new(Self {
            _watch: watch,
            rx,
            lost,
        }))
    }
}
#[cfg(windows)]
impl GitChanges for GitWatch {
    fn drain(&mut self) -> io::Result<Vec<PathBuf>> {
        let paths = self
            .rx
            .try_iter()
            .take(256)
            .flat_map(|event| event.paths)
            .collect();
        if self.lost.load(std::sync::atomic::Ordering::Acquire) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(paths)
    }
}

const MAX_FOLDERS: usize = 12;
const MAX_ITEMS: usize = 4096;
const IDLE_LIMIT: Duration = Duration::from_secs(60);
const QUIET: Duration = Duration::from_millis(270);
const MAX_WAIT: Duration = Duration::from_secs(2);

struct Stream {
    root: PathBuf,
    events: Box<dyn GitChanges>,
    idle: Option<Instant>,
}

struct Saved {
    directory: PathBuf,
    root: PathBuf,
    files: bool,
    report: Arc<Report>,
    dirty: Option<(Instant, Instant)>,
    invalidate_base: bool,
    active: bool,
}

impl Saved {
    fn reusable(&self) -> bool {
        !self.due()
            && self.report.states.is_ok()
            && (!self.files || self.report.tip.is_none() || self.report.base.is_some())
    }

    fn mark(&mut self, branch: bool) {
        let now = Instant::now();
        self.dirty.get_or_insert((now, now)).1 = now;
        self.invalidate_base |= branch;
    }

    fn due(&self) -> bool {
        self.dirty
            .is_some_and(|(start, last)| last.elapsed() >= QUIET || start.elapsed() >= MAX_WAIT)
    }

    fn changed(&mut self, paths: &[PathBuf]) {
        let git = self.root.join(".git");
        let mut work = false;
        for path in paths {
            if path.starts_with(&git) {
                // 过滤对象写入, 日志和临时锁文件, 只关注本分支实际用到的引用
                if path == &git || self.report.watch.contains(path) {
                    self.mark(true);
                    return;
                }
                work |= self.files && self.report.work.contains(path);
            } else if self.files {
                if let Ok(relative) = path.strip_prefix(&self.directory) {
                    // 仅忽略 Git 明确报告的整目录内部事件, 删除目录本身和规则变化仍触发刷新
                    if !self.report.ignored.is_empty()
                        && relative
                            .parent()
                            .is_some_and(|p| p.ancestors().any(|a| self.report.ignored.contains(a)))
                    {
                        continue;
                    }
                    work = true;
                } else if self.report.work.contains(path) || self.directory.starts_with(path) {
                    work = true;
                }
            }
        }
        if work {
            self.mark(false);
        }
    }
}

impl Watch {
    fn contains(&self, path: &Path) -> bool {
        self.0.iter().any(|(p, _)| p == path)
    }
}

#[derive(Default)]
pub struct Cache {
    recent: VecDeque<Saved>,
    streams: Vec<Stream>,
    last_check: Option<Instant>,
}

#[test]
fn idle_stream_expires_without_another_directory_request() {
    struct Idle;
    impl GitChanges for Idle {
        fn drain(&mut self) -> io::Result<Vec<PathBuf>> {
            panic!("不应轮询空闲目录")
        }
    }
    let mut cache = Cache::default();
    cache.streams.push(Stream {
        root: "repo".into(),
        events: Box::new(Idle),
        idle: Some(Instant::now()),
    });
    cache.poll(false);
    assert_eq!(cache.streams.len(), 1);
    cache.streams[0].idle = Instant::now().checked_sub(IDLE_LIMIT);
    cache.last_check = None;
    cache.poll(false);
    assert!(cache.streams.is_empty());
}

impl Cache {
    fn expire_idle(&mut self, now: Instant) {
        self.streams.retain(|stream| {
            if stream
                .idle
                .is_some_and(|since| now.saturating_duration_since(since) >= IDLE_LIMIT)
            {
                self.recent
                    .retain(|item| !item.files || item.root != stream.root);
                return false;
            }
            true
        });
    }

    // 同一仓库的分栏共用一个句柄. 临时离开时不处理事件, 最多保留两个句柄
    // 返回时再核验目录身份和积压事件, 溢出则作废. 关闭状态列立即释放
    pub fn retain(&mut self, active: &[(&Path, bool)]) {
        let now = Instant::now();
        self.expire_idle(now);
        self.streams.retain_mut(|s| {
            if active
                .iter()
                .any(|(p, files)| *files && p.starts_with(&s.root))
            {
                s.idle = None;
                return true;
            }
            s.idle.get_or_insert(now);
            !active.iter().any(|(p, _)| p.starts_with(&s.root))
        });
        let mut cost = 0;
        let mut count = 0;
        self.recent.retain_mut(|s| {
            s.active = active.contains(&(s.directory.as_path(), s.files));
            if s.active {
                return true;
            }
            if s.files && !self.streams.iter().any(|m| m.root == s.root) {
                return false;
            }
            let size = s.report.states.as_ref().map_or(0, Status::len)
                + s.report.base.as_ref().map_or(0, |b| b.len());
            if count >= MAX_FOLDERS || cost + size > MAX_ITEMS {
                return false;
            }
            count += 1;
            cost += size;
            true
        });
    }

    pub fn watching(&self) -> bool {
        self.streams.iter().any(|s| s.idle.is_none())
    }

    pub fn poll(&mut self, refresh: bool) {
        let verify = refresh
            || self
                .last_check
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(3));
        if verify {
            let now = Instant::now();
            self.expire_idle(now);
            self.last_check = Some(now);
        }
        self.streams.retain_mut(|s| {
            if s.idle.is_some() {
                return true;
            }
            let batch = if verify && !s.events.root_matches() {
                Err(InvalidData.into())
            } else {
                s.events.drain()
            };
            if batch.as_ref().is_ok_and(Vec::is_empty) {
                return true;
            }
            for saved in self.recent.iter_mut().filter(|r| r.root == s.root) {
                match &batch {
                    Ok(changes) => saved.changed(changes),
                    Err(_) => saved.mark(true),
                }
            }
            batch.is_ok()
        });
        if verify {
            for saved in self.recent.iter_mut().filter(|s| s.active) {
                let watched = self.streams.iter().any(|s| s.root == saved.root);
                if !watched || refresh {
                    if saved.report.watch.changed() {
                        saved.mark(true);
                    } else if saved.files && (saved.report.work.changed() || (!watched && refresh))
                    {
                        saved.mark(false);
                    }
                }
            }
        }
    }

    pub fn ready(&self, path: &Path, files: bool) -> bool {
        self.recent
            .iter()
            .any(|s| s.directory == path && s.files == files && s.reusable())
    }
    pub fn needs_update(&self, path: &Path, files: bool) -> bool {
        self.recent
            .iter()
            .any(|s| s.directory == path && s.files == files && s.due())
    }

    pub fn get(
        &mut self,
        api: &dyn Platform,
        path: &Path,
        files: bool,
        configured: Option<&Path>,
        stop: &(impl Fn() -> bool + Sync),
    ) -> io::Result<Arc<Report>> {
        let saved = self
            .recent
            .iter()
            .position(|s| s.directory == path && s.files == files)
            .and_then(|i| self.recent.remove(i));
        let root = repository_root(api, path)?;
        let saved = saved.filter(|s| s.root == root);
        if saved.as_ref().is_some_and(Saved::reusable)
            && let Some(s) = saved
        {
            let report = s.report.clone();
            self.recent.push_front(s);
            return Ok(report);
        }
        if files && root.parent().is_some() && !self.streams.iter().any(|s| s.root == root) {
            if self.streams.len() == 2
                && let Some(i) = self.streams.iter().position(|s| s.idle.is_some())
            {
                self.streams.swap_remove(i);
            }
            #[cfg(windows)]
            let subscribe = || GitWatch::open(root);
            #[cfg(target_os = "macos")]
            let subscribe = || super::mac_events::open(root);
            if self.streams.len() < 2
                && let Ok(events) = subscribe()
            {
                self.streams.push(Stream {
                    root: root.to_owned(),
                    events,
                    idle: None,
                });
            }
        }
        let previous = saved
            .as_ref()
            .filter(|s| !s.invalidate_base)
            .map(|s| s.report.as_ref());
        let report = match inspect_with(api, path, files, configured, previous, stop) {
            Ok(mut report) => {
                if let Some(old) = &saved
                    && let (Ok(a), Ok(b)) = (&old.report.states, &report.states)
                    && a == b
                {
                    report.row_version = old.report.row_version.clone();
                }
                Arc::new(report)
            }
            Err(error) => {
                if !self.recent.iter().any(|s| s.root == root && s.files) {
                    self.streams.retain(|s| s.root != root);
                }
                return Err(error);
            }
        };
        self.recent.push_front(Saved {
            directory: path.to_owned(),
            root: root.to_owned(),
            files,
            report: report.clone(),
            dirty: None,
            invalidate_base: false,
            active: true,
        });
        Ok(report)
    }
}
