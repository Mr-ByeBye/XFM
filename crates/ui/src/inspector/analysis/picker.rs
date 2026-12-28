//! 空间分析使用独立的本地目录选择器. 地址编辑和浏览不修改主窗口导航
use super::*;
use crate::tab::path_title;
use gpui_component::Theme;
use xfm_platform::{DriveKind, PlaceKind, VolumeSpace};
mod view;

fn local_path(path: &Path) -> bool {
    use std::path::Component;
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return false;
    }
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

fn directory(tab: &DirectoryTab) -> bool {
    !tab.virtual_location()
        && !tab.search.active()
        && tab
            .navigation
            .pending()
            .is_none_or(|r| r.path == tab.path())
        && local_path(tab.path())
}

pub(in crate::inspector) fn command_target(id: PaneId, tab: &DirectoryTab) -> Option<PathBuf> {
    if tab.virtual_location()
        || !local_path(tab.path())
        || tab
            .navigation
            .pending()
            .is_some_and(|r| r.path != tab.path())
    {
        return None;
    }
    match tab.selection_count() {
        0 if id != PaneId::Results && !tab.search.active() => Some(tab.path().to_owned()),
        1 => {
            let path = tab.selection.single_path()?;
            let visible = tab.visible()?;
            let entry = visible.entry(visible.row_for(path)?)?;
            (entry.kind == xfm_core::Kind::Directory && !entry.symlink).then(|| path.to_owned())
        }
        _ => None,
    }
}

struct Location {
    path: PathBuf,
    label: String,
    pane: Option<&'static str>,
    space: Option<VolumeSpace>,
}

struct Picker {
    owner: WeakEntity<Workspace>,
    parent: AnyWindowHandle,
    pane: PaneId,
    platform: Arc<dyn Platform>,
    hidden: bool,
    tabs: Vec<Location>,
    disks: Vec<Location>,
    focus: FocusHandle,
    address: Entity<InputState>,
    filter: Entity<InputState>,
    _subscriptions: [Subscription; 2],
    current: PathBuf,
    history: VecDeque<PathBuf>,
    folders: Arc<Vec<PathBuf>>,
    visible: Vec<usize>,
    selected: Option<usize>,
    rail: ScrollHandle,
    disk_scroll: ScrollHandle,
    scroll: UniformListScrollHandle,
    stop: Arc<AtomicBool>,
    filtering: Option<Arc<()>>,
    loading: bool,
    confirming: bool,
    error: Option<&'static str>,
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Workspace {
    pub(crate) fn choose_usage(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let tab = self.pane(id).tab();
        let hidden = tab.sort.show_hidden;
        let local = |path: &Path| {
            local_path(path)
                && !self.browser.places.iter().any(|p| {
                    p.kind == PlaceKind::Volume
                        && p.drive_kind == Some(DriveKind::Network)
                        && path.starts_with(&p.path)
                })
        };
        let current = ((tab.analysis.is_some() || directory(tab)) && local(tab.path()))
            .then(|| tab.path().to_owned());
        let mut tabs = Vec::new();
        for side in [id, id.other()] {
            if side != id && !self.dual {
                continue;
            }
            for t in &self.pane(side).tabs {
                if directory(t) && local(t.path()) {
                    tabs.push(Location {
                        path: t.path().to_owned(),
                        label: t.title(),
                        pane: self.dual.then(|| side.label(self.stacked)),
                        space: None,
                    });
                }
            }
        }
        let disks = self
            .browser
            .places
            .iter()
            .filter(|p| p.kind == PlaceKind::Volume && local(&p.path))
            .map(|p| Location {
                path: p.path.clone(),
                label: crate::sidebar::place_label(p).1,
                pane: None,
                space: self.browser.volumes.cached_space(&p.path),
            })
            .collect();
        let owner = cx.weak_entity();
        let parent = w.window_handle();
        let platform = self.browser.platform.clone();
        crate::tool_window::open(
            "analysis-location",
            "选择磁盘或文件夹",
            [758., 536.],
            [576., 346.],
            w,
            cx,
            move |w, cx| {
                let address =
                    cx.new(|cx| InputState::new(w, cx).placeholder(tr("输入本地文件夹路径")));
                let filter = cx.new(|cx| InputState::new(w, cx).placeholder(tr("筛选子文件夹")));
                cx.new(|cx: &mut Context<Picker>| {
                    let focus = cx.focus_handle();
                    focus.focus(w);
                    let addr = cx.subscribe_in(&address, w, |v, _, event, w, cx| match event {
                        InputEvent::PressEnter { .. } => v.go(w, cx),
                        InputEvent::Change => {
                            v.error = None;
                            cx.notify();
                        }
                        _ => {}
                    });
                    let query = cx.subscribe_in(&filter, w, |v, _, event, w, cx| match event {
                        InputEvent::Change => v.filter_folders(cx),
                        InputEvent::PressEnter { .. } => {
                            if let Some(&i) = v.visible.first() {
                                v.enter(i, w, cx);
                            }
                        }
                        _ => {}
                    });
                    let mut picker = Picker {
                        parent,
                        owner,
                        platform,
                        pane: id,
                        hidden,
                        tabs,
                        disks,
                        focus,
                        address,
                        filter,
                        history: VecDeque::new(),
                        current: PathBuf::new(),
                        folders: Arc::default(),
                        visible: vec![],
                        selected: None,
                        rail: Default::default(),
                        disk_scroll: Default::default(),
                        scroll: Default::default(),
                        loading: false,
                        confirming: false,
                        stop: Arc::default(),
                        error: None,
                        filtering: None,
                        _subscriptions: [addr, query],
                    };
                    if let Some(path) = current {
                        picker.browse(path, false, w, cx);
                    }
                    picker
                })
            },
        );
    }
}

fn message(e: &io::Error) -> &'static str {
    tr(if e.kind() == io::ErrorKind::Unsupported {
        "请选择本地目录, 不支持网络路径或链接"
    } else {
        "无法打开文件夹"
    })
}

impl Picker {
    fn typed(&self, cx: &App) -> Option<PathBuf> {
        let text = self.address.read(cx).value();
        // 文本框是有损显示, 未编辑时必须沿用原生路径
        (text.as_ref() != self.current.to_string_lossy())
            .then(|| PathBuf::from(text.trim().trim_matches('"')))
    }
    fn target(&self, cx: &App) -> PathBuf {
        self.typed(cx).unwrap_or_else(|| {
            self.selected
                .and_then(|i| self.visible.get(i))
                .map(|&i| &self.folders[i])
                .unwrap_or(&self.current)
                .clone()
        })
    }
    fn go(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let path = self.typed(cx).unwrap_or_else(|| self.current.clone());
        self.browse(path, true, w, cx);
    }
    fn enter(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.folders.get(i) {
            self.browse(path.clone(), true, w, cx);
        }
    }
    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.history.pop_back() {
            self.browse(path, false, w, cx);
        }
    }
    fn up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.current.parent() {
            self.browse(parent.to_owned(), true, w, cx);
        }
    }
    fn browse(&mut self, path: PathBuf, push: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !local_path(&path) {
            self.error = Some(tr("请选择本地目录, 不支持网络路径或链接"));
            cx.notify();
            return;
        }
        if push && self.current != path && !self.current.as_os_str().is_empty() {
            if self.history.len() == 64 {
                self.history.pop_front();
            }
            self.history.push_back(self.current.clone());
        }
        self.stop.store(true, Ordering::Release);
        self.stop = Arc::default();
        self.confirming = false;
        self.focus.focus(w);
        self.current = path.clone();
        self.address.update(cx, |f, cx| {
            f.set_value(path.to_string_lossy().to_string(), w, cx)
        });
        self.filter.update(cx, |f, cx| f.set_value("", w, cx));
        self.loading = true;
        self.error = None;
        self.selected = None;
        self.filtering = None;
        self.folders = Arc::default();
        self.visible.clear();
        self.scroll = Default::default();
        let (stop, api, hidden) = (self.stop.clone(), self.platform.clone(), self.hidden);
        let check = stop.clone();
        let job = cx.background_spawn(async move {
            let platform = api.as_ref();
            xfm_filesystem::folder_size::LocalFolders::new(platform, &path)?
                .ok_or(io::ErrorKind::Unsupported)?;
            xfm_filesystem::address::child_folders(platform, &path, hidden, None, &check)
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |v, cx| {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                v.loading = false;
                match result {
                    Ok(items) => {
                        v.folders = Arc::new(items);
                        v.filter_folders(cx);
                    }
                    Err(e) => v.error = Some(message(&e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn filter_folders(&mut self, cx: &mut Context<Self>) {
        self.filtering = None;
        self.selected = None;
        self.scroll = Default::default();
        self.visible.clear();
        let query = self.filter.read(cx).value().trim().to_lowercase();
        if query.is_empty() || self.folders.is_empty() {
            self.visible.extend(0..self.folders.len());
        } else {
            let token = Arc::downgrade(self.filtering.insert(Arc::new(())));
            let check = token.clone();
            let folders = self.folders.clone();
            let job = cx.background_spawn(async move {
                folders
                    .iter()
                    .enumerate()
                    .take_while(|_| check.strong_count() > 0)
                    .filter_map(|(i, path)| {
                        path.file_name()?
                            .to_string_lossy()
                            .to_lowercase()
                            .contains(&query)
                            .then_some(i)
                    })
                    .collect()
            });
            cx.spawn(async move |weak, cx| {
                let rows = job.await;
                let _ = weak.update(cx, |v, cx| {
                    if token.strong_count() > 0 {
                        v.visible = rows;
                        v.filtering = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }
    fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.confirming {
            return;
        }
        let path = self.target(cx);
        if !local_path(&path) {
            self.error = Some(tr("请选择本地目录, 不支持网络路径或链接"));
            cx.notify();
            return;
        }
        self.confirming = true;
        self.error = None;
        let stop = self.stop.clone();
        let api = self.platform.clone();
        let target = path.clone();
        // 在点击确认后再次检查卷及链接边界. 选择器不做递归统计
        let job = cx.background_spawn(async move { Scan::open(api.as_ref(), &target).map(drop) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                v.confirming = false;
                cx.notify();
                if v.target(cx) != path {
                    return;
                }
                if let Err(e) = result {
                    v.error = Some(message(&e));
                    return;
                }
                let id = v.pane;
                if crate::tool_window::with_main(v.parent, &v.owner, cx, move |ws, main, cx| {
                    let pane = if ws.dual { id } else { ws.active };
                    ws.open_usage_in(pane, path, main, cx);
                    main.activate_window();
                })
                .is_some()
                {
                    w.remove_window();
                } else {
                    v.error = Some(tr("请先关闭主窗口中的对话框"));
                }
            });
        })
        .detach();
        cx.notify();
    }
}
#[cfg(test)]
mod tests {
    use super::{DirectoryTab, Intent, PaneId, Path, PathBuf, command_target, local_path};
    use crate::tab::Listing;
    use xfm_core::{Directory, Entry, Kind, SelectionMode};

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\Projects")
        } else {
            PathBuf::from("/Projects")
        }
    }

    #[test]
    fn empty_selection_analyzes_the_directory_but_not_search_or_virtual_pages() {
        let mut tab = DirectoryTab::new(1, root());
        assert_eq!(command_target(PaneId::Right, &tab), Some(root()));
        assert!(command_target(PaneId::Results, &tab).is_none());
        assert!(
            tab.navigation
                .begin(Intent::Open(root().join("Other")))
                .is_some()
        );
        assert!(command_target(PaneId::Left, &tab).is_none());
        let tab = DirectoryTab::new(2, xfm_core::DASHBOARD.into());
        assert!(command_target(PaneId::Left, &tab).is_none());
    }
    #[test]
    fn one_folder_wins_and_clearing_the_selection_restores_the_parent() {
        for (kind, symlink) in [
            (Kind::Directory, false),
            (Kind::Directory, true),
            (Kind::File, false),
        ] {
            let mut tab = DirectoryTab::new(1, root());
            let path = root().join("Test");
            tab.listing = Some(Listing::new(
                Directory {
                    entries: vec![Entry {
                        path: path.clone(),
                        name: "Test".into(),
                        extension: None,
                        kind,
                        hidden: false,
                        symlink,
                        size: None,
                        modified: None,
                        details: Default::default(),
                    }]
                    .into(),
                    skipped: 0,
                },
                tab.sort,
            ));
            tab.selection
                .select([path.as_path()], 0, SelectionMode::Replace);
            assert_eq!(
                command_target(PaneId::Left, &tab),
                (kind == Kind::Directory && !symlink).then_some(path)
            );
            tab.selection.clear();
            assert_eq!(command_target(PaneId::Left, &tab), Some(root()));
        }
    }
    #[test]
    fn picker_rejects_nonlocal_or_ambiguous_input() {
        assert!(local_path(&root()));
        assert!(!local_path(Path::new("relative")));
        assert!(!local_path(&root().join("..").join("Other")));
        #[cfg(windows)]
        for path in [
            r"\\server\share\dir",
            r"C:relative",
            r"\\.\PhysicalDrive0",
            r"\\?\UNC\server\share",
        ] {
            assert!(!local_path(Path::new(path)));
        }
    }
}
