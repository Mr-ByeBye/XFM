//! 详情列表按需展开.根目录与各子目录分别持有不可变快照,虚拟列表只投影可见的行号.
//! 这样当前层筛选始终只看根目录,复制,拖放,改名和选择却能拿到真实子项路径.
use crate::{
    display::Display,
    tab::{DirectoryTab, Listing},
    window::{PaneId, Workspace},
};
use gpui::{Context, Window};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    io,
    ops::{Index, Range},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::{Directory, Entry, Kind, NameFilter};
use xfm_platform::{ObjectKind, Platform};

const MAX_OPEN: usize = 64;

#[derive(Default)]
pub(crate) struct Tree {
    previous: Option<Display>,
    pub(crate) expanded: BTreeSet<PathBuf>,
}

impl Tree {
    pub(crate) fn enabled(&self) -> bool {
        self.previous.is_some()
    }
}

#[derive(Default)]
pub(crate) struct Plan {
    expanded: BTreeSet<PathBuf>,
    reuse: Option<Arc<Branches>>,
}

struct Branch {
    path: PathBuf,
    directory: Directory,
    offset: usize,
    rows: Range<usize>,
}

#[derive(Default)]
pub(crate) struct Branches {
    // 分支行号在根目录的 entries 之后连续编号,折叠即释放对应 Arc.
    folders: Vec<Branch>,
    children: HashMap<usize, usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct Entries<'a> {
    root: &'a [Entry],
    branches: Option<&'a Branches>,
}

impl<'a> Entries<'a> {
    pub(crate) fn len(&self) -> usize {
        self.branches
            .and_then(|b| b.folders.last())
            .map_or(self.root.len(), |f| f.offset + f.directory.entries.len())
    }

    fn at(&self, index: usize) -> &'a Entry {
        if index >= self.root.len()
            && let Some(tree) = self.branches
        {
            let folder = &tree.folders[tree.folders.partition_point(|f| f.offset <= index) - 1];
            return &folder.directory.entries[index - folder.offset];
        }
        &self.root[index]
    }
}

impl Index<usize> for Entries<'_> {
    type Output = Entry;
    fn index(&self, index: usize) -> &Entry {
        self.at(index)
    }
}

pub(crate) fn expandable(file: &Entry) -> bool {
    file.kind == Kind::Directory
        && !file.symlink
        && !file.details.attributes.is_some_and(|a| a.link)
}

impl Listing {
    // 保留根目录的排序和置顶顺序,同时令旧的文件夹大小任务失效.
    pub(crate) fn collapse_tree(&mut self) {
        if let Some(tree) = self.branches.take() {
            let root_len = self.directory.entries.len();
            self.normal_order = Arc::from(&self.normal_order[..tree.root_len()]);
            self.order = self
                .order
                .iter()
                .copied()
                .filter(|&i| i < root_len)
                .collect();
            self.snapshot = Arc::new(());
        }
    }

    pub(crate) fn entries(&self) -> Entries<'_> {
        Entries {
            root: &self.directory.entries,
            branches: self.branches.as_deref(),
        }
    }

    pub(crate) fn by_index(&self, index: usize) -> &Entry {
        self.entries().at(index)
    }

    pub(crate) fn sort_by_sizes(&mut self, size: impl Fn(usize) -> Option<u64>) {
        let mut order = self.normal_order.to_vec();
        let root = self.branches.as_ref().map_or(order.len(), |b| b.root_len());
        self.directory
            .sort_indices(&mut order[..root], self.sort, &size);
        if let Some(tree) = &self.branches {
            for f in &tree.folders {
                let rows = &mut order[f.rows.clone()];
                for i in rows.iter_mut() {
                    *i -= f.offset;
                }
                f.directory
                    .sort_indices(rows, self.sort, |i| size(i + f.offset));
                for i in rows {
                    *i += f.offset;
                }
            }
        }
        self.normal_order = order.into();
    }

    pub(crate) fn expanded_paths(&self) -> impl Iterator<Item = &Path> {
        self.branches
            .iter()
            .flat_map(|b| b.folders.iter().map(|f| f.path.as_path()))
    }

    pub(crate) fn skipped(&self) -> usize {
        self.directory.skipped
            + self
                .branches
                .iter()
                .flat_map(|b| &b.folders)
                .map(|f| f.directory.skipped)
                .sum::<usize>()
    }
}

impl Branches {
    fn root_len(&self) -> usize {
        self.folders[0].rows.start
    }

    // normal_order 按目录分段,先在同级内置顶,再按深度优先顺序投影;绝不把子项排到父项外.
    pub(crate) fn project(&self, list: &Listing, pins: &HashSet<PathBuf>) -> Arc<[usize]> {
        let mut rows = Vec::with_capacity(list.normal_order.len());
        self.append(0..self.root_len(), list, pins, &mut rows);
        rows.into()
    }

    fn append(
        &self,
        range: Range<usize>,
        list: &Listing,
        pins: &HashSet<PathBuf>,
        rows: &mut Vec<usize>,
    ) {
        let siblings = &list.normal_order[range];
        let mut append = |&id: &usize| {
            rows.push(id);
            if let Some(&child) = self.children.get(&id) {
                self.append(self.folders[child].rows.clone(), list, pins, rows);
            }
        };
        if pins.is_empty() {
            siblings.iter().for_each(append);
        } else {
            for pinned in [true, false] {
                siblings
                    .iter()
                    .filter(|&&i| pins.contains(&list.by_index(i).path) == pinned)
                    .for_each(&mut append);
            }
        }
    }
}

impl Plan {
    pub(crate) fn new(tab: &DirectoryTab, path: &Path, cached: bool) -> Self {
        if tab.path() != path || tab.tree.expanded.is_empty() {
            return Self::default();
        }
        Self {
            expanded: tab.tree.expanded.clone(),
            reuse: if cached {
                tab.normal_listing().and_then(|l| l.branches.clone())
            } else {
                None
            },
        }
    }

    fn read(
        &self,
        path: &Path,
        platform: &dyn Platform,
        stop: &AtomicBool,
    ) -> io::Result<Directory> {
        if let Some(previous) = self
            .reuse
            .as_ref()
            .and_then(|b| b.folders.iter().find(|f| f.path == path))
        {
            return Ok(previous.directory.clone());
        }
        // 缓存的祖先目录可能被替换成联接点,枚举新分支前按从上到下的顺序复核.
        if let Some(ops) = platform.file_ops() {
            let mut chain = vec![path];
            if self.reuse.is_some() {
                chain.extend(
                    path.ancestors()
                        .skip(1)
                        .take_while(|p| self.expanded.contains(*p)),
                );
            }
            for folder in chain.into_iter().rev() {
                if ops.inspect(folder)?.stamp.kind != ObjectKind::Directory {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
            }
        }
        xfm_filesystem::read_directory(platform, path, stop, |_| {})
    }

    pub(crate) fn build(
        &self,
        mut list: Listing,
        platform: &dyn Platform,
        stop: &AtomicBool,
    ) -> io::Result<(Listing, Option<String>)> {
        if self.expanded.is_empty() {
            return Ok((list, None));
        }
        let mut pending = VecDeque::new();
        let queue = |dir: &Directory,
                     rows: &[usize],
                     offset: usize,
                     pending: &mut VecDeque<(usize, PathBuf)>| {
            for &id in rows {
                let file = &dir.entries[id];
                if expandable(file) && self.expanded.contains(&file.path) {
                    pending.push_back((offset + id, file.path.clone()));
                }
            }
        };
        queue(&list.directory, &list.order, 0, &mut pending);
        let mut offset = list.directory.entries.len();
        let mut order = list.normal_order.to_vec();
        let mut tree = Branches::default();
        let mut error = None;
        while let Some((parent, path)) = pending.pop_front() {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let directory = match self.read(&path, platform, stop) {
                Ok(dir) => dir,
                Err(e) => {
                    error.get_or_insert_with(|| {
                        xfm_core::i18n::render(
                            "无法读取目录: {error}",
                            &[format!("{}: {e}", path.display())],
                        )
                    });
                    continue;
                }
            };
            let local = directory.filtered_order(list.sort, &NameFilter::new(""));
            queue(&directory, &local, offset, &mut pending);
            let start = order.len();
            order.extend(local.iter().map(|i| i + offset));
            let next = offset + directory.entries.len();
            tree.children.insert(parent, tree.folders.len());
            tree.folders.push(Branch {
                path,
                directory,
                offset,
                rows: start..order.len(),
            });
            offset = next;
        }
        if !tree.folders.is_empty() {
            list.normal_order = order.into();
            list.branches = Some(Arc::new(tree));
        }
        Ok((list, error))
    }
}

impl DirectoryTab {
    pub(crate) fn update_display(&mut self, mode: Display) {
        self.display = mode;
        // 树形展开暂时使用详情. 只把缩放写回原本就使用详情的目录.
        if let Some(previous) = &mut self.tree.previous
            && previous.preset() == Display::Details
        {
            *previous = mode;
        }
    }

    pub(crate) fn base_display(&self) -> Display {
        self.columns
            .as_ref()
            .map(|c| c.previous)
            .or(self.tree.previous)
            .unwrap_or(self.display)
    }

    pub(crate) fn tree_active(&self) -> bool {
        self.tree.previous.is_some() && !self.virtual_location() && !self.search.started()
    }

    pub(crate) fn tree_available(&self) -> bool {
        !self.virtual_location()
            && !self.search.active()
            && self.listing.is_some()
            && (self.navigation.pending().is_none() || self.pending_cached)
    }

    pub(crate) fn leave_tree(&mut self) {
        let Some(previous) = self.tree.previous.take() else {
            return;
        };
        self.tree.expanded.clear();
        self.display = previous;
        self.collapse_normal_tree();
    }

    pub(crate) fn apply_tree_default(&mut self, default: bool) {
        if self.virtual_location() {
            return;
        }
        if !self.tree_override.unwrap_or(default) {
            self.leave_tree();
        } else if !self.tree.enabled() {
            self.tree.previous = Some(self.display);
            if self.display.preset() != Display::Details {
                self.display = Display::Details;
            }
        }
    }

    fn follow_tree_default(&mut self, default: bool) {
        self.leave_columns();
        self.tree_override = None;
        self.apply_tree_default(default);
    }
}

impl Workspace {
    pub(crate) fn tree_arrow(
        &mut self,
        right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = self.file_target();
        let tab = self.panes[id.index()].tab_mut();
        if !tab.tree_active() {
            return false;
        }
        let Some(list) = tab.listing.as_ref() else {
            return true;
        };
        let Some(row) = tab.selection.cursor().and_then(|path| list.row_for(path)) else {
            return true;
        };
        let Some(entry) = list.entry(row) else {
            return true;
        };
        let open = tab.tree.expanded.contains(&entry.path);
        if expandable(entry) && right != open {
            let path = entry.path.clone();
            self.toggle_branch(id, &path, window, cx);
            return true;
        }
        let next = if right {
            list.entry(row + 1)
                .filter(|child| child.path.parent() == Some(&entry.path))
                .map(|_| row + 1)
        } else {
            entry.path.parent().and_then(|parent| list.row_for(parent))
        };
        if let Some(next) = next {
            tab.selection
                .select(list.paths(), next, xfm_core::SelectionMode::Replace);
            tab.scroll
                .scroll_to_item(next, gpui::ScrollStrategy::Center);
            cx.notify();
        }
        true
    }

    pub(crate) fn toggle_tree(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = !self.pane(id).tab().tree_active();
        self.set_tab_tree(id, Some(enabled), window, cx);
    }

    pub(crate) fn inherit_tree(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab_tree(id, None, window, cx);
    }

    fn set_tab_tree(
        &mut self,
        id: PaneId,
        value: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane(id).tab().tree_available() || self.file_drag.is_some() {
            return;
        }
        self.cancel_inline_rename(cx);
        self.activate_pane(id, window, cx);
        self.pane(id).list_focus.focus(window);
        let pane = &mut self.panes[id.index()];
        pane.column_scroll.set_offset(Default::default());
        let default = pane.tree_default;
        let tab = pane.tab_mut();
        tab.leave_columns();
        tab.tree_override = value;
        tab.apply_tree_default(default);
        self.sync_watch(id, window, cx);
        self.remember(window);
        cx.notify();
    }

    pub(crate) fn set_tree_default(
        &mut self,
        id: PaneId,
        both: bool,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.file_drag.is_some() {
            return;
        }
        self.cancel_inline_rename(cx);
        for target in [PaneId::Left, PaneId::Right] {
            if !both && target != id {
                continue;
            }
            let pane = &mut self.panes[target.index()];
            pane.tree_default = enabled;
            pane.column_scroll.set_offset(Default::default());
            for tab in &mut pane.tabs {
                // 批量命令覆盖当前已开的例外,不改动保存的其他工作区.
                tab.follow_tree_default(enabled);
            }
            self.sync_watch(target, window, cx);
        }
        self.remember(window);
        cx.notify();
    }

    pub(crate) fn toggle_branch(
        &mut self,
        id: PaneId,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        if !tab.tree_active()
            || !tab.tree_available()
            || self.file_drag.is_some()
            || !tab.listing.as_ref().is_some_and(|l| {
                l.row_for(path)
                    .and_then(|i| l.entry(i))
                    .is_some_and(expandable)
            })
        {
            return;
        }
        self.cancel_inline_rename(cx);
        self.activate_pane(id, window, cx);
        self.pane(id).list_focus.focus(window);
        let tab = self.panes[id.index()].tab_mut();
        if tab.tree.expanded.contains(path) {
            tab.tree.expanded.retain(|p| !p.starts_with(path));
        } else if tab.tree.expanded.len() >= MAX_OPEN {
            tab.show_error(
                id,
                xfm_core::tr("已达展开上限, 请先折叠部分文件夹").to_owned(),
                cx,
            );
            return;
        } else {
            tab.tree.expanded.insert(path.to_owned());
        }
        self.change_view(id, window, cx);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;
    use xfm_core::{SelectionMode, Sort, SortKey};
    use xfm_platform_windows::Windows;

    fn names(list: &Listing) -> Vec<String> {
        list.paths()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn tree_zoom_keeps_expanded_items_and_the_prior_layout() {
        for previous in [Display::Large.at_size(40), Display::Details.at_size(20)] {
            let mut tab = DirectoryTab::new(1, "root".into());
            tab.display = previous;
            tab.apply_tree_default(true);
            if previous.preset() == Display::Details {
                assert_eq!(tab.display, previous);
            }
            let child = tab.path().join("nested");
            tab.tree.expanded.insert(child);
            let zoom = Display::Details.at_size(32);
            tab.update_display(zoom);
            assert!(tab.tree_active());
            assert_eq!(tab.tree.expanded.len(), 1);
            assert_eq!(tab.display, zoom);
            tab.leave_tree();
            assert_eq!(
                tab.display,
                if previous.preset() == Display::Details {
                    zoom
                } else {
                    previous
                }
            );
        }
    }

    #[test]
    fn pane_defaults_and_exceptions_restore_the_view_but_not_open_branches() {
        let path = Path::new("root");
        let mut tab = DirectoryTab::new(1, path.to_owned());
        tab.display = Display::Large;
        tab.apply_tree_default(true);
        assert!(tab.tree_active());
        assert_eq!(tab.display, Display::Details);
        tab.tree.expanded.insert(path.join("nested"));
        let mut fresh = DirectoryTab::restored(2, tab.snapshot(), path);
        fresh.apply_tree_default(true);
        assert!(fresh.tree_active());
        assert!(fresh.tree.expanded.is_empty());
        fresh.apply_tree_default(false);
        assert!(!fresh.tree_active());
        tab.tree_override = Some(false);
        tab.apply_tree_default(true);
        assert!(!tab.tree_active());
        assert_eq!(tab.display, Display::Large);
        let mut restored = DirectoryTab::restored(3, tab.snapshot(), path);
        restored.apply_tree_default(true);
        assert!(!restored.tree_active());
        restored.follow_tree_default(true);
        assert!(restored.tree_active());
        assert_eq!(restored.snapshot().tree_override, None);
    }

    #[test]
    fn nested_snapshots_preserve_parents_sorting_selection_and_scope() {
        let root = std::env::temp_dir().join(format!(
            "xfm-outline-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let config = root.join("config");
        let search = config.join("search");
        let other = root.join("other");
        fs::create_dir_all(&search).unwrap();
        fs::create_dir(&other).unwrap();
        let a = search.join("a.txt");
        let b = search.join("b.txt");
        let c = config.join("配置.json");
        fs::write(&a, b"aa").unwrap();
        fs::write(&b, b"b").unwrap();
        fs::write(&c, b"").unwrap();
        let run = AtomicBool::new(false);
        let top = xfm_filesystem::read_directory(&Windows, &root, &run, |_| {}).unwrap();
        let mut tab = DirectoryTab::new(10, root.clone());
        tab.tree.previous = Some(Display::Large);
        tab.tree
            .expanded
            .extend([other.clone(), config.clone(), search.clone()]);
        let read = |tab: &DirectoryTab, cached| {
            let (listing, err) = Plan::new(tab, &root, cached)
                .build(Listing::new(top.clone(), Sort::default()), &Windows, &run)
                .unwrap();
            assert!(err.is_none());
            listing.pinned(&HashSet::new())
        };
        let mut list = read(&tab, false);
        assert_eq!(
            names(&list),
            ["config", "search", "a.txt", "b.txt", "配置.json", "other"]
        );
        assert!(Arc::ptr_eq(&list.directory.entries, &top.entries));
        assert_eq!(list.directory.entries.len(), 2);
        let pinned = list
            .clone()
            .pinned(&HashSet::from([other.clone(), b.clone()]));
        assert_eq!(
            names(&pinned),
            ["other", "config", "search", "b.txt", "a.txt", "配置.json"]
        );
        assert_eq!(pinned.row_for(&a), Some(4));
        list.sort.key = SortKey::Size;
        list.sort_by_sizes(|_| None);
        list = list.pinned(&HashSet::new());
        assert_eq!(list.row_for(&b).unwrap() + 1, list.row_for(&a).unwrap());
        let row = list.row_for(&a).unwrap();
        tab.selection
            .select(list.paths(), row, SelectionMode::Replace);
        tab.install(list, true);
        tab.search.query = "config".into();
        assert!(tab.tree_active());
        assert!(!tab.tree_available());
        tab.search.query.clear();
        fs::remove_file(&a).unwrap();
        let cached = read(&tab, true);
        assert!(cached.row_for(&a).is_some());
        let refreshed = read(&tab, false);
        assert!(refreshed.row_for(&a).is_none());
        assert!(refreshed.row_for(&b).is_some());
        tab.install(refreshed, true);
        assert!(tab.selection.is_empty());
        tab.tree.expanded.remove(&config);
        let collapsed = read(&tab, true);
        assert_eq!(names(&collapsed), ["config", "other"]);
        assert_eq!(collapsed.expanded_paths().count(), 1);
        tab.leave_tree();
        assert!(!tab.tree_active());
        assert_eq!(tab.display, Display::Large);
        assert_eq!(names(tab.listing.as_ref().unwrap()), ["config", "other"]);
        fs::remove_file(b).unwrap();
        fs::remove_file(c).unwrap();
        for dir in [search, config, other, root] {
            fs::remove_dir(dir).unwrap();
        }
    }

    #[test]
    fn links_and_non_directories_are_not_expandable() {
        let mut item = Entry {
            details: Default::default(),
            path: "folder".into(),
            name: "folder".into(),
            extension: None,
            kind: Kind::Directory,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
        };
        assert!(expandable(&item));
        item.symlink = true;
        assert!(!expandable(&item));
        item.symlink = false;
        item.details.attributes = Some(xfm_core::Attributes {
            link: true,
            ..Default::default()
        });
        assert!(!expandable(&item));
        item.details.attributes = None;
        item.kind = Kind::File;
        assert!(!expandable(&item));
    }
}
