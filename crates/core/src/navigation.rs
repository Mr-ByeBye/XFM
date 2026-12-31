use std::path::{Path, PathBuf};

// 旧会话和导航历史以原生路径存储位置. 此标记只在 Windows 识别,
// 使用 Windows 禁止的文件名字符, 在目录读取入口截获, 不解析为真实目录.
#[cfg(windows)]
pub const COMPUTER: &str = "<此电脑>";

pub const RECYCLE_BIN: &str = "<回收站>";
pub fn is_bin(path: &Path) -> bool {
    path.as_os_str() == RECYCLE_BIN
}
pub const DASHBOARD: &str = "<首页>";
pub const STATION: &str = "<文件驿站>";
pub fn is_station(path: &Path) -> bool {
    path.as_os_str() == STATION
}
pub fn is_dashboard(path: &Path) -> bool {
    path.as_os_str() == DASHBOARD
}
pub const NETWORK: &str = "<网络位置>";
pub fn is_network(path: &Path) -> bool {
    path.as_os_str() == NETWORK
}

pub fn is_virtual_location(path: &Path) -> bool {
    is_computer(path) || is_bin(path) || is_network(path) || is_dashboard(path) || is_station(path)
}

#[test]
fn station_is_a_virtual_location_not_a_child_path() {
    assert!(is_virtual_location(Path::new(STATION)));
    assert!(!is_virtual_location(&Path::new("files").join(STATION)));
}

pub fn is_computer(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.as_os_str() == COMPUTER
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[derive(Clone)]
pub enum Intent {
    Open(PathBuf),
    /// 临时浏览结束后复用进入时的历史位置, 原分支已被替换时按普通打开处理
    ReturnTo {
        path: PathBuf,
        cursor: usize,
    },
    Back,
    Forward,
    Refresh,
}

#[derive(Clone)]
pub struct ReadRequest {
    pub id: u64,
    pub path: PathBuf,
}

pub struct Navigation {
    history: Vec<PathBuf>,
    cursor: usize,
    next_id: u64,
    pending: Option<(ReadRequest, Option<usize>)>,
    restore_fallback: Option<PathBuf>,
    ghost: Option<PathBuf>,
}

impl Navigation {
    pub fn new(initial: PathBuf) -> Self {
        Self {
            history: vec![initial],
            cursor: 0,
            next_id: 0,
            pending: None,
            restore_fallback: None,
            ghost: None,
        }
    }

    pub fn restored(initial: PathBuf, home: PathBuf) -> Self {
        let fallback = (initial != home).then_some(home);
        Self {
            restore_fallback: fallback,
            ..Self::new(initial)
        }
    }

    // 替换虚拟首页时不改变导航游标, 也不复用正在读取的请求编号
    pub fn replace_dashboard(&mut self, home: &Path) {
        for path in &mut self.history {
            if is_dashboard(path) {
                *path = home.to_owned()
            }
        }
        if let Some((request, _)) = &mut self.pending
            && is_dashboard(&request.path)
        {
            request.path = home.to_owned()
        }
        if self.restore_fallback.as_deref().is_some_and(is_dashboard) {
            self.restore_fallback = Some(home.to_owned())
        }
    }
    pub fn recover_restored(&mut self, failed: &Path) -> bool {
        if self.pending.is_some() || self.path() != failed {
            return false;
        }
        let Some(fallback) = self.restore_fallback.take() else {
            return false;
        };
        self.ghost = None;
        self.history = vec![fallback];
        self.cursor = 0;
        true
    }

    pub fn path(&self) -> &Path {
        &self.history[self.cursor]
    }

    pub fn history(&self) -> (&[PathBuf], usize) {
        (&self.history, self.cursor)
    }

    pub fn restore_history(&mut self, history: Vec<PathBuf>, cursor: usize) -> bool {
        if self.pending.is_some() || history.get(cursor).map(PathBuf::as_path) != Some(self.path())
        {
            return false;
        }
        self.ghost = None;
        self.history = history;
        self.cursor = cursor;
        self.restore_fallback = None;
        true
    }

    pub fn ghost(&self) -> Option<&Path> {
        self.ghost.as_deref()
    }

    pub fn clear_ghost(&mut self) {
        self.ghost = None;
    }

    // 每个标签只记一个最深的后代, 不探测目录. 迟到的结果不能覆盖后来访问的分支
    fn track_branch(&mut self, dest: &Path, success: bool) {
        if dest == self.path() {
            return;
        }
        if !success {
            if self
                .ghost
                .as_ref()
                .is_some_and(|p| p.starts_with(dest) && dest.starts_with(self.path()))
            {
                self.ghost = None;
            }
            return;
        }
        if !dest.is_absolute() || !self.path().is_absolute() {
            self.ghost = None;
        } else if self.path().starts_with(dest) {
            if self.ghost.is_none() {
                self.ghost = Some(self.path().to_owned());
            }
        } else if self
            .ghost
            .as_ref()
            .is_some_and(|p| p == dest || !p.starts_with(dest))
        {
            self.ghost = None;
        }
    }

    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn back_to_computer(&self) -> bool {
        self.can_back() && is_computer(&self.history[self.cursor - 1])
    }

    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    pub fn pending(&self) -> Option<&ReadRequest> {
        self.pending.as_ref().map(|(request, _)| request)
    }

    // 失败后重试后退/前进时仍复用原历史位置, 避免把它当作新分支截断后续历史
    pub fn retry_intent(&self) -> Option<Intent> {
        let (request, index) = self.pending.as_ref()?;
        Some(match *index {
            Some(cursor) if cursor == self.cursor => Intent::Refresh,
            Some(cursor) => Intent::ReturnTo {
                path: request.path.clone(),
                cursor,
            },
            None => Intent::Open(request.path.clone()),
        })
    }

    pub fn begin(&mut self, intent: Intent) -> Option<ReadRequest> {
        let (path, index) = match intent {
            Intent::Open(path) => (path, None),
            Intent::ReturnTo { path, cursor } => {
                let saved = (self.history.get(cursor) == Some(&path)).then_some(cursor);
                (path, saved)
            }
            Intent::Refresh => (self.path().to_path_buf(), Some(self.cursor)),
            Intent::Back if self.can_back() => {
                (self.history[self.cursor - 1].clone(), Some(self.cursor - 1))
            }
            Intent::Forward if self.can_forward() => {
                (self.history[self.cursor + 1].clone(), Some(self.cursor + 1))
            }
            _ => return None,
        };
        self.next_id += 1;
        let request = ReadRequest {
            id: self.next_id,
            path,
        };
        self.pending = Some((request.clone(), index));
        Some(request)
    }

    pub fn is_current(&self, id: u64) -> bool {
        self.pending().is_some_and(|request| request.id == id)
    }

    pub fn restart_pending(&mut self) -> Option<ReadRequest> {
        let (request, _) = self.pending.as_mut()?;
        self.next_id += 1;
        request.id = self.next_id;
        Some(request.clone())
    }

    // 只在最新请求读取成功后移动游标或写入新的历史分支.
    pub fn complete(&mut self, id: u64, success: bool) -> bool {
        if !self.is_current(id) {
            return false;
        }
        if let Some((request, index)) = self.pending.take() {
            self.track_branch(&request.path, success);
            if !success {
                return true;
            }
            self.restore_fallback = None;
            if let Some(index) = index {
                self.cursor = index;
            } else if request.path != self.path() {
                self.history.truncate(self.cursor + 1);
                self.history.push(request.path);
                self.cursor += 1;
            }
        }
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{ExternalFolders, PaneState, TabState};

    #[test]
    fn disabled_dashboard_keeps_history_cursor() {
        let mut n = Navigation::new(DASHBOARD.into());
        let next = n.begin(Intent::Open("next".into())).unwrap();
        n.complete(next.id, true);
        n.replace_dashboard(Path::new("home"));
        assert_eq!(n.path(), Path::new("next"));
        assert_eq!(n.begin(Intent::Back).unwrap().path, Path::new("home"));
    }
    #[test]
    fn retry_after_failed_back_preserves_forward_history() {
        let mut nav = Navigation::new("a".into());
        let id = nav.begin(Intent::Open("b".into())).unwrap().id;
        assert!(nav.complete(id, true));
        let id = nav.begin(Intent::Back).unwrap().id;
        let retry = nav.retry_intent().unwrap();
        assert!(nav.complete(id, false));
        assert_eq!(nav.path(), Path::new("b"));
        let id = nav.begin(retry).unwrap().id;
        assert!(nav.complete(id, true));
        assert_eq!(nav.path(), Path::new("a"));
        assert!(nav.can_forward());
        assert_eq!(nav.history().0.len(), 2);
    }

    #[test]
    fn return_to_origin_preserves_history_and_rejects_late_reads() {
        let mut nav = Navigation::new("before".into());
        for dir in ["start", "start/a", "start/a/b"] {
            let r = nav.begin(Intent::Open(dir.into())).unwrap();
            assert!(nav.complete(r.id, true));
        }
        let late = nav.begin(Intent::Open("start/a/b/c".into())).unwrap();
        let origin = Intent::ReturnTo {
            path: "start".into(),
            cursor: 1,
        };
        let req = nav.begin(origin.clone()).unwrap();
        assert!(!nav.complete(late.id, true));
        assert!(nav.complete(req.id, false));
        assert_eq!(nav.path(), Path::new("start/a/b"));
        let req = nav.begin(origin.clone()).unwrap();
        assert!(nav.complete(req.id, true));
        assert_eq!(nav.history().1, 1);
        assert!(nav.can_forward());
        let req = nav.begin(Intent::Back).unwrap();
        assert_eq!(req.path, Path::new("before"));
        assert!(nav.complete(req.id, true));
        let req = nav.begin(Intent::Open("different".into())).unwrap();
        assert!(nav.complete(req.id, true));
        let req = nav.begin(origin).unwrap();
        assert!(nav.complete(req.id, true));
        assert_eq!(nav.path(), Path::new("start"));
        assert_eq!(nav.history().1, 2);
    }

    #[test]
    fn detached_history_requires_loaded_destination_and_matching_cursor() {
        let path = PathBuf::from(r"C:\B");
        let history = vec![PathBuf::from(r"C:\A"), path.clone(), PathBuf::from(r"C:\C")];
        let mut nav = Navigation::new(path);
        assert!(!nav.restore_history(history.clone(), 0));
        assert!(!nav.restore_history(Vec::new(), 0));
        let pending = nav.begin(Intent::Refresh).unwrap();
        assert!(!nav.restore_history(history.clone(), 1));
        assert!(nav.complete(pending.id, true));
        assert!(nav.restore_history(history.clone(), 1));
        assert!(nav.can_back() && nav.can_forward());
        let prev = nav.begin(Intent::Back).unwrap();
        assert_eq!(prev.path, history[0]);
    }

    #[test]
    fn computer_is_opt_in_and_survives_session_restore() {
        assert!(!ExternalFolders::default().computer_tab);
        let home = Path::new(r"C:\Users\Example");
        let mut pane = PaneState::default();
        for path in [COMPUTER, "relative", "此电脑", RECYCLE_BIN, "回收站"] {
            pane.tabs.push(TabState {
                path: path.into(),
                ..Default::default()
            });
        }
        let pane = pane.prepare(home);
        assert!(is_computer(&pane.tabs[0].path));
        assert_eq!(pane.tabs[1].path, home);
        assert_eq!(pane.tabs[2].path, home);
        assert!(is_bin(&pane.tabs[3].path));
        assert_eq!(pane.tabs[4].path, home);
    }

    #[test]
    fn drive_navigation_can_fail_and_go_back_to_computer() {
        let mut nav = Navigation::new(COMPUTER.into());
        let root = Path::new("D:\\");
        let failed = nav.begin(Intent::Open(root.into())).unwrap();
        assert!(nav.complete(failed.id, false));
        assert!(is_computer(nav.path()));
        assert!(!nav.can_back());
        let open = nav.begin(Intent::Open(root.into())).unwrap();
        assert!(nav.complete(open.id, true));
        assert!(nav.back_to_computer());
        let back = nav.begin(Intent::Back).unwrap();
        assert!(is_computer(&back.path));
        assert!(nav.complete(back.id, true));
        assert!(nav.can_forward());
        let forward = nav.begin(Intent::Forward).unwrap();
        assert!(nav.complete(forward.id, true));
        assert_eq!(nav.path(), root);
    }
}

#[test]
fn ghosts_keep_the_deepest_child_and_discard_failed_or_unrelated_targets() {
    let root = std::env::temp_dir();
    let child = root.join("Fonts");
    let deep = child.join("Black");
    let mut n = Navigation::new(deep.clone());
    let open = |n: &mut Navigation, p: &Path, ok| {
        let req = n.begin(Intent::Open(p.to_owned())).unwrap();
        assert!(n.complete(req.id, ok));
    };
    open(&mut n, &child, true);
    open(&mut n, &root, true);
    assert_eq!(n.ghost(), Some(deep.as_path()));
    let stale = n.begin(Intent::Open(deep.clone())).unwrap();
    open(&mut n, &child, true);
    assert!(!n.complete(stale.id, false));
    assert_eq!(n.ghost(), Some(deep.as_path()));
    open(&mut n, &deep, false);
    assert_eq!(n.ghost(), None);
    assert_eq!(n.path(), child);
    open(&mut n, &root, true);
    open(&mut n, &root.join("Fonts2"), true);
    assert_eq!(n.ghost(), None);
    open(&mut n, &root, true);
    open(&mut n, Path::new(DASHBOARD), true);
    assert_eq!(n.ghost(), None);
}
