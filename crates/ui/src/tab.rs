use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use gpui::{ScrollStrategy, UniformListScrollHandle};
use xfm_core::{Directory, Entry, Navigation, Selection, Sort};

pub(crate) type Hits = std::collections::HashMap<PathBuf, (String, String)>;
#[derive(Clone)]
pub struct Listing {
    pub directory: Directory,
    pub(crate) has_folders: bool,
    // 地址栏只遵循隐藏项设置, 不受列表的名称和类型筛选影响
    address_has_folders: bool,
    pub(crate) max_size: u64,
    pub(crate) hits: Option<Arc<Hits>>,
    pub(crate) branches: Option<Arc<crate::tree::Branches>>,
    // 同一根目录在展开/折叠后行号可复用, 文件夹大小结果必须匹配整个列表快照.
    pub(crate) snapshot: Arc<()>,
    pub order: Arc<[usize]>,
    pub(crate) normal_order: Arc<[usize]>,
    pub sort: Sort,
    pub(crate) sized: bool,
    last_row: Cell<Option<usize>>,
}

impl Listing {
    pub(crate) fn with_hits(mut self, hits: Hits) -> Self {
        self.hits = Some(Arc::new(hits));
        self
    }
    pub(crate) fn hit(&self, p: &Path) -> Option<&(String, String)> {
        self.hits.as_ref()?.get(p)
    }

    pub fn new(directory: Directory, sort: Sort) -> Self {
        Self::filtered(directory, sort, "")
    }
    pub fn filtered(directory: Directory, sort: Sort, text: &str) -> Self {
        let mut has_folders = false;
        let mut max_size = 0;
        let order: Arc<[usize]> = directory
            .filtered_order_with(sort, &xfm_core::NameFilter::new(text), |entry| {
                has_folders |= entry.kind == xfm_core::Kind::Directory;
                max_size = max_size.max(entry.size.unwrap_or_default());
            })
            .into();
        let address_has_folders = has_folders
            || (!text.is_empty()
                && directory.entries.iter().any(|e| {
                    e.kind == xfm_core::Kind::Directory && (sort.show_hidden || !e.hidden)
                }));
        Self {
            max_size,
            has_folders,
            address_has_folders,
            directory,
            hits: None,
            branches: None,
            snapshot: Arc::new(()),
            normal_order: order.clone(),
            order,
            sort,
            sized: false,
            last_row: Cell::new(None),
        }
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.order.get(row).map(|&index| self.by_index(index))
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> + Clone {
        self.order
            .iter()
            .map(|&index| self.by_index(index).path.as_path())
    }

    pub fn row_for(&self, path: &Path) -> Option<usize> {
        if let Some(row) = self.last_row.get()
            && self.entry(row).is_some_and(|entry| entry.path == path)
        {
            return Some(row);
        }
        let row = self.paths().position(|item| item == path);
        self.last_row.set(row);
        row
    }
}

// 首批内容只参与绘制和选择, 不能让未提交的路径成为文件操作来源.
pub struct InitialListing {
    pub list: Listing,
    pub selection: Selection,
}

impl From<Listing> for InitialListing {
    fn from(list: Listing) -> Self {
        Self {
            list,
            selection: Selection::default(),
        }
    }
}

pub struct DirectoryTab {
    pub(crate) dashboard_exclusive: Option<bool>,
    pub(crate) split_pair: Option<(u64, bool)>,
    pub(crate) incoming: Option<Box<xfm_core::TabTransfer>>,
    pub(crate) detaching: bool,
    pub(crate) analysis: Option<Box<crate::inspector::analysis::Analysis>>,
    pub(crate) network: crate::window::network::Page,
    pub(crate) bin: Option<crate::window::bin::Bin>,
    pub(crate) columns: Option<crate::inspector::columns::Columns>,
    pub(crate) display: crate::display::Display,
    pub(crate) photos: crate::photos::Projection,
    pub(crate) photo_group: u8,
    #[cfg(target_os = "macos")]
    pub(crate) history_swipe: crate::display::HistorySwipe,
    pub(crate) zoom_wheel: crate::display::ZoomWheel,
    pub(crate) tree: crate::tree::Tree,
    pub(crate) tree_override: Option<bool>,
    pub id: usize,
    pub locked: bool,
    pub locked_path: Option<PathBuf>,
    pub alias: String,
    pub group: String,
    pub group_member: Option<u64>,
    pub color: xfm_core::TabColor,
    pub navigation: Navigation,
    pub listing: Option<Listing>,
    pub preview: Option<InitialListing>,
    pub(crate) error: Option<crate::browser::TabNotice>,
    pub sort: Sort,
    pub search: crate::search::Search,
    // 切到独立结果时仅挂起各页查询条件, 不保留结果列表和后台扫描
    pub(crate) parked_search: Option<Box<(PathBuf, crate::search::Search)>>,
    pub scroll: UniformListScrollHandle,
    pub preview_scroll: UniformListScrollHandle,
    pub cancellation: Option<Arc<AtomicBool>>,
    pub selection: Selection,
    // 盘符选择独立于文件选择, 不能成为删除或移动的来源.
    #[cfg(windows)]
    pub(crate) selected_drive: Option<PathBuf>,
    #[cfg(windows)]
    pub(crate) selected_portable: Option<String>,
    // 设备标识只在当前连接中有效. 会话持久化仍为"此电脑", 不传给普通文件操作.
    #[cfg(windows)]
    pub(crate) portable: Option<Box<crate::window::computer::device::Page>>,
    pub pending_cached: bool,
    pub watch_dirty: bool,
    pub reveal: Option<PathBuf>,
    pub(crate) returned_from: Option<PathBuf>,
    pub watch_error: bool,
    pub restored_fallback: bool,
}

impl DirectoryTab {
    pub fn new(id: usize, path: PathBuf) -> Self {
        Self {
            network: Default::default(),
            bin: None,
            analysis: None,
            incoming: None,
            detaching: false,
            columns: None,
            id,
            display: Default::default(),
            photos: Default::default(),
            photo_group: 0,
            #[cfg(target_os = "macos")]
            history_swipe: Default::default(),
            zoom_wheel: Default::default(),
            tree: Default::default(),
            tree_override: None,
            dashboard_exclusive: None,
            split_pair: None,
            locked: false,
            locked_path: None,
            alias: String::new(),
            group: String::new(),
            group_member: None,
            color: Default::default(),
            navigation: Navigation::new(path),
            listing: None,
            preview: None,
            error: None,
            sort: Sort::default(),
            search: Default::default(),
            parked_search: None,
            scroll: UniformListScrollHandle::new(),
            preview_scroll: UniformListScrollHandle::new(),
            cancellation: None,
            selection: Selection::default(),
            #[cfg(windows)]
            selected_drive: None,
            #[cfg(windows)]
            selected_portable: None,
            #[cfg(windows)]
            portable: None,
            pending_cached: false,
            watch_dirty: false,
            reveal: None,
            returned_from: None,
            watch_error: false,
            restored_fallback: false,
        }
    }

    pub(crate) fn grid(&self) -> crate::display::Grid {
        self.display.grid(
            self.scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .width
                .into(),
        )
    }

    pub fn path(&self) -> &Path {
        self.navigation.path()
    }

    pub(crate) fn show_child_arrow(&self) -> bool {
        self.normal_listing()
            .is_some_and(|list| list.address_has_folders)
    }

    pub(crate) fn virtual_location(&self) -> bool {
        self.analysis.is_some() || xfm_core::is_virtual_location(self.path())
    }
    pub(crate) fn computer(&self) -> bool {
        xfm_core::is_computer(self.path())
    }

    pub(crate) fn can_step(&self, forward: bool) -> bool {
        if xfm_core::is_network(self.path()) && self.network.is_child() {
            return !forward || self.network.can_forward();
        }
        #[cfg(windows)]
        if let Some(page) = &self.portable
            && (page.visible() || forward)
        {
            return !forward || page.has_forward();
        }
        if forward {
            self.navigation.can_forward()
        } else {
            self.navigation.can_back()
        }
    }

    pub(crate) fn can_go_up(&self) -> bool {
        if xfm_core::is_network(self.path()) {
            return self.network.is_child();
        }
        if self.analysis.is_some() {
            return self.path().parent().is_some();
        }
        #[cfg(windows)]
        if self.device().is_some() {
            return true;
        }
        !self.virtual_location()
            && (self.path().parent().is_some() || self.navigation.back_to_computer())
    }

    pub(crate) fn address(&self) -> String {
        if self.virtual_location() {
            path_title(self.path())
        } else {
            self.path().display().to_string()
        }
    }

    pub fn title(&self) -> String {
        if self.analysis.is_some() && self.alias.is_empty() {
            return format!("{} - {}", xfm_core::tr("空间分析"), path_title(self.path()));
        }
        if self.alias.is_empty() {
            #[cfg(windows)]
            if let Some(page) = self.device() {
                return page.title().to_owned();
            }
            path_title(self.path())
        } else {
            self.alias.clone()
        }
    }

    // 离开时只更新后台页状态, 下次激活再读取目录. 新 ID 隔离原目录迟到的异步结果
    pub(crate) fn reset_on_leave(&self, next_id: usize) -> Option<Self> {
        let path = self.locked_path.as_ref()?;
        if self.path() == path && self.navigation.pending().is_none() && !self.search.active() {
            #[cfg(windows)]
            self.device()?;
            #[cfg(not(windows))]
            return None;
        }
        let mut saved = self.snapshot();
        saved.path = path.clone();
        let mut next = Self::restored(next_id, saved, self.path());
        next.display = self.base_display();
        Some(next)
    }

    pub(crate) fn snapshot(&self) -> xfm_core::TabState {
        xfm_core::TabState {
            split_pair: self.split_pair,
            tree_override: self
                .columns
                .as_ref()
                .map_or(self.tree_override, |c| c.previous_tree),
            path: self.path().to_owned(),
            sort: self.sort,
            locked: self.locked,
            locked_path: self.locked_path.clone(),
            alias: self.alias.clone(),
            group: self.group.clone(),
            group_member: self.group_member,
            color: self.color,
        }
    }

    pub(crate) fn restored(id: usize, saved: xfm_core::TabState, fallback: &Path) -> Self {
        let mut tab = Self::new(id, saved.path.clone());
        tab.split_pair = saved.split_pair;
        tab.tree_override = saved.tree_override;
        tab.navigation = Navigation::restored(saved.path, fallback.to_owned());
        tab.sort = saved.sort;
        tab.locked = saved.locked;
        tab.locked_path = saved.locked_path;
        tab.alias = saved.alias;
        tab.group = saved.group;
        tab.group_member = saved.group_member;
        tab.color = saved.color;
        tab
    }

    pub(crate) fn hidden_count(&self) -> usize {
        // 普通目录的排序结果只排除了隐藏项, 搜索结果还会排除未命中项
        self.visible()
            .filter(|list| !self.search.active() && !list.sort.show_hidden)
            .map_or(0, |list| {
                let total = if self.photos.wall.is_some() {
                    self.photos.base.len()
                } else {
                    list.order.len()
                };
                list.entries().len().saturating_sub(total)
            })
    }

    // 同目录刷新保留当前统计和选区详情, 新目录才显示加载提示
    pub(crate) fn footer_loading(&self) -> bool {
        self.navigation
            .pending()
            .is_some_and(|r| self.listing.is_none() || r.path != self.path())
    }

    pub fn visible(&self) -> Option<&Listing> {
        self.preview
            .as_ref()
            .map(|first| &first.list)
            .or(self.listing.as_ref())
    }

    // 快速预览可以读取已经显示的首屏或正在刷新的同一目录.
    // 正在跳往别处且新首屏未到达时, 不能把上一目录的选择当作目标.
    pub(crate) fn preview_listing(&self) -> Option<&Listing> {
        if self.preview.is_none()
            && self
                .navigation
                .pending()
                .is_some_and(|r| r.path != self.path())
        {
            return None;
        }
        self.visible()
    }

    pub(crate) fn preview_root(&self) -> &Path {
        if self.preview.is_some()
            && let Some(request) = self.navigation.pending()
        {
            return &request.path;
        }
        self.path()
    }

    pub fn visible_selection(&self) -> &Selection {
        self.preview
            .as_ref()
            .map_or(&self.selection, |first| &first.selection)
    }

    pub fn is_selected(&self, row: usize) -> bool {
        self.visible()
            .and_then(|list| list.entry(row))
            .is_some_and(|entry| self.visible_selection().contains(&entry.path))
    }

    pub(crate) fn select_context_target(&mut self, path: &Path) {
        // 右键命中多选中的一项时保留整组选区和 Shift 锚点.
        if self.visible_selection().contains(path) {
            return;
        }
        if self.preview.is_some() {
            self.select_initial(path, xfm_core::SelectionMode::Replace);
        } else if let Some(list) = &self.listing
            && let Some(row) = list.row_for(path)
        {
            self.selection
                .select(list.paths(), row, xfm_core::SelectionMode::Replace);
        }
    }

    pub(crate) fn select_initial(&mut self, path: &Path, mode: xfm_core::SelectionMode) {
        if let Some(first) = self.preview.as_mut()
            && let Some(row) = first.list.row_for(path)
        {
            first.selection.select(first.list.paths(), row, mode);
        }
    }

    pub(crate) fn finish_navigation(&mut self, listing: Listing, previous: &Path) {
        // 只在直接回到父目录时定位. 显式定位, 移入标签和加载期间的手动选择优先
        let returning = previous.parent() == Some(self.path())
            && self.reveal.is_none()
            && self.incoming.is_none()
            && !self
                .preview
                .as_ref()
                .is_some_and(|p| p.selection.cursor().is_some());
        self.finish_read(listing, previous == self.path());
        if returning
            && let Some(list) = &self.listing
            && let Some(entry) = list.row_for(previous).and_then(|row| list.entry(row))
            && entry.kind == xfm_core::Kind::Directory
        {
            self.select_revealed(previous.to_owned());
        }
    }

    // 仅在当前请求成功时接收临时选择, 不沿用可能在排序后指向其他文件的行号.
    pub(crate) fn finish_read(&mut self, listing: Listing, same_directory: bool) {
        let initial = self.preview.take();
        self.install(listing, same_directory);
        if let Some(mut first) = initial
            && first.selection.cursor().is_some()
            && let Some(list) = &self.listing
        {
            first.selection.retain_visible(list.paths());
            self.selection = first.selection;
            self.reveal = None;
        }
    }

    pub fn selection_count(&self) -> usize {
        if self.preview.is_some() {
            0
        } else {
            self.selection.len()
        }
    }

    // 跳转失败时导航仍指向原目录, 只有当前目录本身读取失败才需要丢弃旧条目
    pub(crate) fn read_failed(&mut self, target: &Path) -> bool {
        self.preview = None;
        self.reveal = None;
        if self.path() != target {
            return false;
        }
        if self.listing.is_none() && self.navigation.recover_restored(target) {
            self.restored_fallback = true;
            return true;
        }
        self.listing = None;
        self.tree.expanded.clear();
        self.selection.clear();
        self.scroll = UniformListScrollHandle::new();
        self.returned_from = None;
        // 读取期间已收到的目录变更仍交给调用方补刷一次
        self.watch_error = false;
        false
    }

    pub fn install(&mut self, listing: Listing, same_directory: bool) {
        if same_directory {
            self.selection.retain_visible(listing.paths());
            let offset = self.scroll.0.borrow().base_handle.offset().y;
            let grid = self.grid();
            let top = grid.row(-offset) * grid.cols;
            if let Some(wall) = self.photos.wall.as_ref() {
                if top > 0 {
                    self.photos.restore = self
                        .listing
                        .as_ref()
                        .and_then(|list| list.entry(wall.anchor((-offset).into())))
                        .map(|e| e.path.clone());
                }
            } else if top > 0
                && let Some(previous) = self.listing.as_ref().and_then(|old| old.entry(top))
                && let Some(row) = listing.row_for(&previous.path)
                && row != top
            {
                self.scroll
                    .scroll_to_item_strict(row / grid.cols, ScrollStrategy::Top);
            }
        } else {
            self.selection.clear();
            self.photos = Default::default();
            self.scroll = UniformListScrollHandle::new();
        }
        self.preview = None;
        self.listing = Some(listing);
    }
}

pub(crate) fn volume_root(path: &Path) -> bool {
    let parent = path.parent();
    (path.has_root() && parent.is_none())
        || (cfg!(target_os = "macos") && parent == Some(Path::new("/Volumes")))
}

pub fn path_title(path: &Path) -> String {
    if xfm_core::is_station(path) {
        return xfm_core::tr("文件驿站").into();
    }
    if xfm_core::is_dashboard(path) {
        return xfm_core::tr("首页").into();
    }
    if xfm_core::is_network(path) {
        return xfm_core::tr("网络位置").into();
    }
    if xfm_core::is_bin(path) {
        return xfm_core::tr(if cfg!(windows) {
            "回收站"
        } else {
            "废纸篓"
        })
        .into();
    }
    if xfm_core::is_computer(path) {
        return xfm_core::tr("此电脑").into();
    }
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed_tab() -> DirectoryTab {
        let mut tab = DirectoryTab::new(0, "project".into());
        let path = tab.path().join("file.txt");
        tab.listing = Some(Listing::new(Directory::default(), tab.sort));
        tab.selection
            .select([path.as_path()], 0, xfm_core::SelectionMode::Replace);
        tab.reveal = Some(path);
        tab
    }

    fn pending_list(names: &[&str]) -> Listing {
        let entries = names
            .iter()
            .map(|name| Entry {
                path: Path::new("next").join(name),
                name: (*name).into(),
                extension: None,
                kind: xfm_core::Kind::File,
                hidden: false,
                symlink: false,
                size: None,
                modified: None,
                details: Default::default(),
            })
            .collect::<Vec<_>>();
        Listing::new(
            Directory {
                entries: entries.into(),
                skipped: 0,
            },
            Sort::default(),
        )
    }

    #[test]
    fn parent_return_selects_the_direct_child_and_preserves_later_choices() {
        let mut tab = DirectoryTab::new(0, "next".into());
        let mut dir = pending_list(&["alpha", "folder", "z"]).directory;
        Arc::make_mut(&mut dir.entries)[1].kind = xfm_core::Kind::Directory;
        let list = Listing::new(dir, tab.sort);
        let child = Path::new("next/folder");
        tab.finish_navigation(list.clone(), child);
        assert_eq!(tab.selection.single_path(), Some(child));
        assert_eq!(tab.selection.cursor(), Some(child));
        tab.selection.clear();
        tab.finish_navigation(list.clone(), Path::new("next"));
        assert_eq!(tab.selection_count(), 0);
        tab.preview = Some(list.clone().into());
        tab.select_initial(Path::new("next/z"), xfm_core::SelectionMode::Replace);
        tab.finish_navigation(list.clone(), child);
        assert_eq!(tab.selection.single_path(), Some(Path::new("next/z")));
        tab.reveal = Some("next/alpha".into());
        tab.finish_navigation(list, child);
        assert_eq!(tab.selection_count(), 0);
        assert_eq!(tab.reveal.as_deref(), Some(Path::new("next/alpha")));
    }

    #[test]
    fn parent_return_never_guesses_a_missing_filtered_or_replaced_folder() {
        let mut tab = DirectoryTab::new(0, "next".into());
        let mut dir = pending_list(&["file", "folder"]).directory;
        Arc::make_mut(&mut dir.entries)[1].kind = xfm_core::Kind::Directory;
        for old in [
            "next/gone",
            "next/file",
            "other/folder",
            "next/folder/nested",
        ] {
            tab.finish_navigation(Listing::new(dir.clone(), tab.sort), Path::new(old));
            assert_eq!(tab.selection_count(), 0);
        }
        tab.finish_navigation(
            Listing::filtered(dir, tab.sort, "file"),
            Path::new("next/folder"),
        );
        assert_eq!(tab.selection_count(), 0);
    }

    #[test]
    fn visible_size_ignores_hidden_and_filtered_entries() {
        let mut dir = pending_list(&["a", "ab", "ac", "b"]).directory;
        let entries = Arc::make_mut(&mut dir.entries);
        entries[0].size = None;
        entries[1].size = Some(5);
        entries[2].size = Some(7);
        entries[2].hidden = true;
        entries[3].size = Some(9);
        let mut sort = Sort {
            show_hidden: false,
            ..Default::default()
        };
        assert_eq!(Listing::filtered(dir.clone(), sort, "a").max_size, 5);
        assert_eq!(Listing::filtered(dir.clone(), sort, "missing").max_size, 0);
        sort.show_hidden = true;
        assert_eq!(Listing::filtered(dir.clone(), sort, "a").max_size, 7);
        assert_eq!(Listing::new(dir, sort).max_size, 9);
    }

    #[test]
    fn child_arrow_follows_the_directory_even_when_the_list_is_filtered() {
        let mut tab = DirectoryTab::new(0, "next".into());
        tab.sort.show_hidden = false;
        assert!(!tab.show_child_arrow());
        tab.finish_read(pending_list(&[]), false);
        assert!(!tab.show_child_arrow());
        let files = pending_list(&["file.txt"]);
        tab.finish_read(files.clone(), true);
        assert!(!tab.show_child_arrow());

        let mut dir = pending_list(&["file.txt", "folder"]).directory;
        Arc::make_mut(&mut dir.entries)[1].kind = xfm_core::Kind::Directory;
        let filtered = Listing::filtered(dir.clone(), tab.sort, "file.txt");
        assert!(!filtered.has_folders);
        tab.finish_read(filtered, true);
        assert!(tab.show_child_arrow());
        Arc::make_mut(&mut dir.entries)[1].hidden = true;
        tab.finish_read(Listing::new(dir.clone(), tab.sort), true);
        assert!(!tab.show_child_arrow());
        tab.sort.show_hidden = true;
        tab.finish_read(Listing::new(dir, tab.sort), true);
        assert!(tab.show_child_arrow());
        tab.finish_read(files, true);
        assert!(!tab.show_child_arrow());
    }

    #[cfg(windows)]
    #[test]
    fn context_target_keeps_existing_group_or_selects_the_clicked_row() {
        let mut tab = listed_tab();
        tab.finish_read(pending_list(&["a", "b", "c"]), false);
        tab.select_context_target(Path::new("next/a"));
        assert!(tab.is_selected(0));
        tab.selection.add([Path::new("next/b")]);
        tab.select_context_target(Path::new("next/b"));
        assert_eq!(tab.selection_count(), 2);
        assert_eq!(tab.selection.cursor(), Some(Path::new("next/a")));
        tab.select_context_target(Path::new("next/c"));
        tab.finish_read(pending_list(&["b", "c"]), true);
        assert_eq!(tab.selection.single_path(), Some(Path::new("next/c")));
        tab.preview = Some(pending_list(&["d"]).into());
        tab.select_context_target(Path::new("next/d"));
        assert!(tab.is_selected(0));
        assert_eq!(tab.selection.single_path(), Some(Path::new("next/c")));
    }

    #[test]
    fn first_page_clicks_follow_paths_across_resort_and_discard_missing_items() {
        let mut tab = listed_tab();
        tab.preview = Some(pending_list(&["2", "3", "4"]).into());
        tab.select_initial(Path::new("next/3"), xfm_core::SelectionMode::Replace);
        assert!(tab.is_selected(1));
        assert_eq!(
            tab.visible_selection().single_path(),
            Some(Path::new("next/3"))
        );
        assert_eq!(tab.selection_count(), 0);
        assert_eq!(
            tab.selection.single_path(),
            Some(Path::new("project/file.txt"))
        );
        tab.select_initial(Path::new("next/4"), xfm_core::SelectionMode::Toggle);
        assert_eq!(tab.visible_selection().len(), 2);
        tab.finish_read(pending_list(&["1", "2", "3", "5"]), false);
        assert!(!tab.is_selected(1));
        assert!(tab.is_selected(2));
        assert_eq!(tab.selection.single_path(), Some(Path::new("next/3")));
        assert!(tab.reveal.is_none());
        tab.preview = Some(pending_list(&["4"]).into());
        tab.select_initial(Path::new("next/4"), xfm_core::SelectionMode::Replace);
        tab.finish_read(pending_list(&["3"]), false);
        assert_eq!(tab.selection_count(), 0);
    }

    #[test]
    fn failed_navigation_drops_early_clicks_without_changing_old_selection() {
        let mut tab = listed_tab();
        let req = tab
            .navigation
            .begin(xfm_core::Intent::Open("next".into()))
            .unwrap();
        tab.preview = Some(pending_list(&["2", "3"]).into());
        tab.select_initial(Path::new("next/2"), xfm_core::SelectionMode::Replace);
        tab.navigation.complete(req.id, false);
        assert!(!tab.read_failed(&req.path));
        assert!(tab.preview.is_none());
        assert_eq!(
            tab.selection.single_path(),
            Some(Path::new("project/file.txt"))
        );
    }

    #[test]
    fn footer_keeps_counts_while_refreshing_only_the_same_directory() {
        let mut tab = listed_tab();
        let req = tab.navigation.begin(xfm_core::Intent::Refresh).unwrap();
        assert!(!tab.footer_loading());
        tab.navigation.complete(req.id, true);
        tab.navigation
            .begin(xfm_core::Intent::Open("another".into()))
            .unwrap();
        assert!(tab.footer_loading());
    }

    #[test]
    fn failed_refresh_discards_stale_rows_and_selection_until_retry() {
        let mut tab = listed_tab();
        let req = tab.navigation.begin(xfm_core::Intent::Refresh).unwrap();
        tab.preview = tab.listing.clone().map(Into::into);
        tab.watch_dirty = true;
        tab.navigation.complete(req.id, false);
        assert!(!tab.read_failed(&req.path));
        assert_eq!(tab.path(), req.path);
        assert!(tab.visible().is_none() && tab.selection.is_empty());
        assert!(tab.reveal.is_none() && tab.watch_dirty);
        let retry = tab.navigation.begin(xfm_core::Intent::Refresh).unwrap();
        assert_eq!(retry.path, req.path);
        tab.navigation.complete(retry.id, true);
        tab.install(Listing::new(Directory::default(), tab.sort), true);
        assert!(tab.visible().is_some());
    }

    #[test]
    fn failed_navigation_keeps_source_listing_selection_and_history() {
        let mut tab = listed_tab();
        let req = tab
            .navigation
            .begin(xfm_core::Intent::Open("missing".into()))
            .unwrap();
        tab.preview = tab.listing.clone().map(Into::into);
        tab.navigation.complete(req.id, false);
        assert!(!tab.read_failed(&req.path));
        assert_eq!(tab.path(), Path::new("project"));
        assert!(!tab.navigation.can_back());
        assert!(tab.listing.is_some() && tab.preview.is_none());
        assert_eq!(tab.selection_count(), 1);
        assert!(tab.reveal.is_none());
    }

    #[test]
    fn failed_session_restore_still_uses_home_once() {
        let mut tab = DirectoryTab::new(1, "gone".into());
        tab.navigation = Navigation::restored("gone".into(), "home".into());
        let req = tab.navigation.begin(xfm_core::Intent::Refresh).unwrap();
        tab.navigation.complete(req.id, false);
        assert!(tab.read_failed(&req.path));
        assert!(tab.restored_fallback);
        assert_eq!(tab.path(), Path::new("home"));
        assert!(!tab.read_failed(Path::new("home")));
    }

    #[test]
    fn saved_tab_keeps_its_path_separate_from_its_title() {
        let mut tab = DirectoryTab::new(3, PathBuf::from("project").join("source"));
        tab.alias = "项目".into();
        tab.color = xfm_core::TabColor::Purple;
        assert!(tab.reset_on_leave(5).is_none());
        tab.locked_path = Some("downloads".into());
        let reset = tab.reset_on_leave(5).unwrap();
        assert_eq!(reset.path(), Path::new("downloads"));
        assert_eq!(reset.title(), "项目");
        assert!(!reset.locked && reset.reset_on_leave(6).is_none());
        tab.locked = true;
        let mut restored = DirectoryTab::restored(9, tab.snapshot(), Path::new("home"));
        assert_eq!(restored.path(), tab.path());
        assert_eq!(restored.title(), "项目");
        assert_eq!(restored.id, 9);
        assert_eq!(restored.locked_path, tab.locked_path);
        assert!(restored.locked && restored.listing.is_none());
        assert_eq!(restored.color, tab.color);
        restored.alias.clear();
        assert_eq!(restored.title(), "source");
    }

    #[test]
    fn hidden_count_excludes_skipped_and_search_misses() {
        let entries = [("a", false), ("b", false), ("c", true)].map(|(name, hidden)| Entry {
            name: name.into(),
            path: name.into(),
            extension: None,
            kind: xfm_core::Kind::File,
            hidden,
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        });
        let dir = Directory {
            entries: entries.into(),
            skipped: 7,
        };
        let mut tab = DirectoryTab::new(0, "test".into());
        tab.listing = Some(Listing::new(dir.clone(), tab.sort));
        assert_eq!(tab.hidden_count(), 1);
        tab.search.query = "a".into();
        tab.listing = Some(Listing::filtered(dir.clone(), tab.sort, "a"));
        assert_eq!(tab.hidden_count(), 0);
        tab.search.query.clear();
        tab.sort.show_hidden = true;
        tab.listing = Some(Listing::new(dir, tab.sort));
        assert_eq!(tab.hidden_count(), 0);
    }
}
