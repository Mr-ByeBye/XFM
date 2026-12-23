mod activity;
mod recent;
mod watches;
use crate::{
    tab::Listing,
    window::{PaneId, Workspace},
};
use gpui::{Context, Window, prelude::*};
use recent::Recent;
use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
pub(crate) use watches::Watches;
use xfm_core::{Entry, Kind, SortKey};
use xfm_filesystem::folder_size::{FolderSize, LocalFolders};
use xfm_platform::Platform;

// 当前快照按行索引访问, 返回旧目录时再按完整路径复用近期结果
type Table = Arc<OnceLock<Box<[OnceLock<FolderSize>]>>>;
type Paths = Arc<HashSet<PathBuf>>;

pub(crate) struct Slot {
    recent: Recent,
    entries: Option<Arc<()>>,
    table: Table,
    request: Option<Arc<Request>>,
    running: bool,
    refresh_pending: bool,
    sorted: Option<Listing>,
}

struct Request {
    recent: Recent,
    cacheable: bool,
    returned_from: Option<PathBuf>,
    tab: usize,
    order: Arc<[usize]>,
    visible: Range<usize>,
    selected: Paths,
    pins: Arc<crate::marks::Priority>,
    cancel: AtomicBool,
    path: PathBuf,
    summary: OnceLock<FolderSize>,
}

impl Slot {
    pub fn pair() -> [Self; 2] {
        let recent = Recent::default();
        std::array::from_fn(|_| Self {
            recent: recent.clone(),
            entries: None,
            table: Arc::default(),
            request: None,
            running: false,
            refresh_pending: false,
            sorted: None,
        })
    }

    fn cancel(&mut self) {
        if let Some(request) = self.request.take() {
            request.cancel.store(true, Ordering::Relaxed);
        }
        self.sorted = None;
    }

    fn clear(&mut self) {
        self.refresh_pending = false;
        self.cancel();
        if self.entries.take().is_some() {
            self.table = Arc::default();
        }
    }

    pub fn get(&self, list: &Listing, row: usize) -> Option<FolderSize> {
        let index = *list.order.get(row)?;
        if self
            .entries
            .as_ref()
            .is_some_and(|entries| Arc::ptr_eq(entries, &list.snapshot))
            && let Some(value) = self.table.get().and_then(|values| values.get(index)?.get())
        {
            return Some(*value);
        }
        self.recent.display(list.entry(row)?)
    }

    pub fn total(&self, tab: &crate::tab::DirectoryTab) -> Option<FolderSize> {
        let request = self.request.as_ref()?;
        if request.tab != tab.id
            || !Arc::ptr_eq(&request.selected, &tab.selection.snapshot())
            || !Arc::ptr_eq(self.entries.as_ref()?, &tab.listing.as_ref()?.snapshot)
        {
            return None;
        }
        request.summary.get().copied()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn directory(entry: &Entry) -> bool {
    matches!(entry.kind, Kind::Directory | Kind::Application) && !entry.symlink
}

// 每个面板复用当前后台任务, 最多增加一个短生命周期的工作线程.
// 动态领取下一行, 使小目录无需等待排在前面的大项目.
fn measure_rows(rows: &[usize], measure: impl Fn(usize) -> Option<()> + Sync) -> Option<()> {
    if rows.len() < 2 {
        return rows.iter().try_for_each(|&i| measure(i));
    }
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some(&i) = rows.get(next.fetch_add(1, Ordering::Relaxed)) {
            measure(i)?;
        }
        Some(())
    };
    std::thread::scope(|scope| {
        // 线程资源不足时由原任务顺序完成全部工作.
        let _worker = std::thread::Builder::new()
            .name("xfm-size".into())
            .spawn_scoped(scope, work);
        work()
    })
}

impl Request {
    fn run(
        &self,
        mut list: Listing,
        parent: PathBuf,
        platform: &dyn Platform,
        table: &Table,
        progress: &async_channel::Sender<()>,
    ) -> Option<Listing> {
        let cancelled = || self.cancel.load(Ordering::Relaxed);
        let entries = list.entries();
        let values = table.get_or_init(|| (0..entries.len()).map(|_| OnceLock::new()).collect());
        let folders = OnceLock::new();
        let scanner = || folders.get_or_init(|| LocalFolders::new(platform, &parent));
        // 每个已展开的父目录独立校验挂载点和直接子项,未请求大小时不探测.
        let nested: std::collections::HashMap<_, _> = list
            .expanded_paths()
            .map(|path| (path, OnceLock::new()))
            .collect();
        let filled = AtomicBool::new(false);
        let measure = |i: usize| {
            if cancelled() {
                return None;
            }
            let file = &entries[i];
            if !directory(file) || values[i].get().is_some() {
                return Some(());
            }
            filled.store(true, Ordering::Relaxed);
            if self.cacheable {
                if let Some(value) = self.recent.get(file) {
                    let _ = values[i].set(value);
                    return Some(());
                }
                if self.recent.waiting(file)
                    && let Some(value) = self.recent.display(file)
                {
                    // 排序也使用本次固定快照, 不在比较函数内读取会变化的缓存.
                    let _ = values[i].set(value);
                    return Some(());
                }
            }
            let source = match file.path.parent().and_then(|p| nested.get_key_value(p)) {
                Some((path, slot)) => slot.get_or_init(|| LocalFolders::new(platform, path)),
                None => scanner(),
            };
            let result = match source {
                Ok(Some(scanner)) if self.cacheable => {
                    self.recent.measure(scanner, file, &self.cancel)?
                }
                Ok(Some(scanner)) => scanner.measure(&file.path, &self.cancel)?,
                Ok(None) => FolderSize::Skipped,
                Err(_) => FolderSize::Unavailable,
            };
            if !cancelled() {
                if result.bytes().is_some()
                    || !self.recent.dirty(&file.path)
                    || self.recent.display(file).is_none()
                {
                    let _ = values[i].set(result);
                }
                let _ = progress.try_send(());
            }
            Some(())
        };
        let sorting = list.sort.rank(SortKey::Size).is_some() && !list.sized;
        let visible = &self.order[self.visible.clone()];
        let mut rows = Vec::new();
        if let Some(path) = &self.returned_from
            && let Some(&i) = visible.iter().find(|&&i| entries[i].path == *path)
        {
            rows.push(i);
        }
        let priority = rows.first().copied();
        rows.extend(
            visible
                .iter()
                .copied()
                .filter(|&i| Some(i) != priority && directory(&entries[i])),
        );
        if sorting {
            rows.extend(self.order.iter().enumerate().filter_map(|(row, &i)| {
                (!self.visible.contains(&row) && directory(&entries[i])).then_some(i)
            }));
        }
        if !self.selected.is_empty() {
            let mut selected = Vec::new();
            for &i in self.order.iter() {
                if cancelled() {
                    return None;
                }
                if self.selected.contains(&entries[i].path) {
                    selected.push(i);
                    if selected.len() == self.selected.len() {
                        break;
                    }
                }
            }
            // 选中行优先进入同一队列, 避免同一路径重复派发.
            rows.retain(|&i| !self.selected.contains(&entries[i].path));
            let publish = || {
                let total = selected.iter().try_fold(0u64, |sum, &i| {
                    let entry = &entries[i];
                    let size = entry.size.or_else(|| {
                        if self.recent.dirty(&entry.path) {
                            return None;
                        }
                        values[i].get()?.bytes()
                    })?;
                    sum.checked_add(size)
                });
                let _ = self.summary.set(
                    total
                        .filter(|_| selected.len() == self.selected.len())
                        .map(FolderSize::Complete)
                        .unwrap_or(FolderSize::Incomplete),
                );
                let _ = progress.try_send(());
            };
            if selected.is_empty() {
                publish();
                measure_rows(&rows, measure)?;
            } else {
                // 选中项算完立即更新状态栏, 无需等待队列中其余的大目录.
                let remaining = AtomicUsize::new(selected.len());
                let mut queue = selected.clone();
                queue.extend(rows);
                measure_rows(&queue, |i| {
                    measure(i)?;
                    if self.selected.contains(&entries[i].path)
                        && remaining.fetch_sub(1, Ordering::AcqRel) == 1
                    {
                        publish();
                    }
                    Some(())
                })?;
            }
        } else {
            measure_rows(&rows, measure)?;
        }
        if cancelled() {
            return None;
        }
        // 先完成普通目录, 再补齐隐藏子目录. 不为预计算合计扫描屏外或被筛掉的普通目录.
        if filled.load(Ordering::Relaxed)
            && self.cacheable
            && parent.file_name().is_some()
            && list.directory.skipped == 0
            && list.directory.entries.iter().enumerate().all(|(i, file)| {
                !cancelled()
                    && (!directory(file)
                        || file.hidden
                        || matches!(values[i].get(), Some(FolderSize::Complete(_))))
            })
        {
            for (i, file) in list.directory.entries.iter().enumerate() {
                if file.hidden && directory(file) {
                    measure(i)?;
                }
            }
            if let Ok(Some(scanner)) = scanner() {
                self.recent.rollup(scanner, &parent, &self.cancel);
            }
        }
        if sorting {
            list.sort_by_sizes(|i| values[i].get()?.bytes());
            list.sized = true;
            Some(list.ranked(&self.pins))
        } else {
            None
        }
    }
}

impl Workspace {
    pub(crate) fn reset_size_cache(&mut self) {
        self.size_watches = Default::default();
        for slot in &mut self.folder_sizes {
            slot.clear();
        }
        self.folder_sizes[0].recent.clear();
    }

    pub(crate) fn invalidate_sizes(&mut self, path: &Path) {
        if !self.desktop.view.folder_sizes {
            return;
        }
        for (pane, slot) in self.panes.iter().zip(&mut self.folder_sizes) {
            let current = pane.tab().path();
            if current.starts_with(path) || path.starts_with(current) {
                slot.clear();
            }
        }
        self.folder_sizes[0].recent.invalidate(path);
    }

    pub(crate) fn refresh_directory(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if xfm_core::is_network(self.pane(pane).tab().path()) {
            self.refresh_network(pane, cx);
            return;
        }
        #[cfg(windows)]
        {
            self.refresh_portable_devices(true, cx);
            if self.pane(pane).tab().device().is_some() {
                self.read_device_directory(pane, cx);
                return;
            }
        }
        let path = self.pane(pane).tab().path().to_owned();
        self.invalidate_sizes(&path);
        self.request_directory(pane, xfm_core::Intent::Refresh, window, cx);
    }

    pub(crate) fn sync_folder_sizes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for pane in [PaneId::Left, PaneId::Right] {
            let tab = self.panes[pane.index()].tab();
            let slot = &mut self.folder_sizes[pane.index()];
            let visible =
                (self.dual || self.active == pane) && !(self.tools.visible && self.tools.maximized);
            if !visible
                || tab.search.active()
                || tab.listing.is_none()
                || tab
                    .navigation
                    .pending()
                    .is_some_and(|pending| pending.path != tab.path())
            {
                slot.clear();
                continue;
            }
            if !self.desktop.view.folder_sizes {
                slot.clear();
                if tab.listing.as_ref().is_some_and(|list| list.sized)
                    && tab.navigation.pending().is_none()
                {
                    self.change_view(pane, window, cx);
                }
                continue;
            }
            // 布局后读取滚动偏移, 避免虚拟列表测量第一行时错误派发扫描
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| this.request_sizes(pane, cx));
            });
        }
    }

    fn request_sizes(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let current = self.pane(pane).tab();
        if !self.desktop.view.folder_sizes
            || current.search.active()
            || current.preview.is_some()
            || (current.navigation.pending().is_some() && !current.pending_cached)
        {
            return;
        }
        let Some(list) = current
            .listing
            .as_ref()
            .filter(|list| !list.order.is_empty())
        else {
            return;
        };
        let scroll = current.scroll.0.borrow().base_handle.clone();
        let grid = current.display.grid(scroll.bounds().size.width.into());
        let start = grid.row(-scroll.offset().y) * grid.cols;
        let end = (grid.row(-scroll.offset().y + scroll.bounds().size.height) + 1) * grid.cols;
        let visible = start.min(list.order.len())..end.min(list.order.len());
        // 纯文件视口无需占用近期目录的监听名额
        if current.selection.is_empty()
            && list.sort.rank(SortKey::Size).is_none()
            && !list.order[visible.clone()]
                .iter()
                .any(|&i| directory(list.by_index(i)))
        {
            self.folder_sizes[pane.index()].cancel();
            return;
        }
        let path = current.path().to_owned();
        let Some(cacheable) = self.ensure_size_watch(&path, cx) else {
            return;
        };
        let tab = self.panes[pane.index()].tab_mut();
        let Some(list) = tab.listing.as_mut() else {
            return;
        };
        let slot = &mut self.folder_sizes[pane.index()];
        // 文件列表监听可能在首轮统计期间重新枚举同一路径. 允许旧快照完成,
        // 等它退出后再把仍有效的结果映射到新行号.
        if slot.running
            && slot
                .request
                .as_ref()
                .is_some_and(|req| req.tab == tab.id && req.path == path)
            && slot
                .entries
                .as_ref()
                .is_some_and(|old| !Arc::ptr_eq(old, &list.snapshot))
        {
            return;
        }
        if !slot
            .entries
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &list.snapshot))
        {
            slot.clear();
            slot.entries = Some(list.snapshot.clone());
            list.sized = false;
        }
        let selected = tab.selection.snapshot();
        let pins = self.marks.pins.clone();
        if let Some(current) = &slot.request
            && current.tab == tab.id
            && Arc::ptr_eq(&current.order, &list.order)
            && current.visible == visible
            && Arc::ptr_eq(&current.selected, &selected)
            && Arc::ptr_eq(&current.pins, &pins)
        {
            // 拖动和改名时保持行位置稳定
            if self.marquee.is_none()
                && self.file_drag.is_none()
                && self.operations.inline_rename(pane, tab.id).is_none()
                && let Some(sorted) = slot.sorted.take()
            {
                *list = sorted;
                cx.notify();
            }
            return;
        }
        slot.cancel();
        if slot.running || list.order.is_empty() {
            return;
        }
        let request = Arc::new(Request {
            recent: slot.recent.clone(),
            cacheable,
            returned_from: tab.returned_from.clone(),
            tab: tab.id,
            order: list.order.clone(),
            visible,
            selected,
            pins,
            cancel: AtomicBool::new(false),
            path: path.clone(),
            summary: OnceLock::new(),
        });
        slot.request = Some(request.clone());
        slot.running = true;
        let table = slot.table.clone();
        let listing = list.clone();
        let parent = path;
        let platform = self.browser.platform.clone();
        let executor = cx.background_executor().clone();
        let timer = executor.clone();
        let (send, receive) = async_channel::bounded(1);
        let job = request.clone();
        let worker = cx.background_spawn(async move {
            executor.timer(Duration::from_millis(65)).await;
            if job.cancel.load(Ordering::Relaxed) {
                return None;
            }
            job.run(listing, parent, platform.as_ref(), &table, &send)
        });
        cx.spawn(async move |weak, cx| {
            while receive.recv().await.is_ok() {
                timer.timer(Duration::from_millis(40)).await;
                if receive.is_closed() || request.cancel.load(Ordering::Relaxed) {
                    break;
                }
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let result = worker.await;
            let _ = weak.update(cx, |this, cx| {
                let slot = &mut this.folder_sizes[pane.index()];
                slot.running = false;
                if slot.refresh_pending {
                    slot.clear();
                } else if !request.cancel.load(Ordering::Relaxed) {
                    slot.sorted = result;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::Metadata, io, path::Path};
    use xfm_core::{Directory, Selection, Sort};
    use xfm_platform::Place;

    // 没有本地卷的模拟平台, 未缓存项必须跳过且不能读盘
    struct Remote;
    impl Platform for Remote {
        fn places(&self) -> Vec<Place> {
            unreachable!()
        }
        fn open(&self, _: &Path) -> io::Result<()> {
            unreachable!()
        }
        fn is_hidden(&self, _: &Path, _: Option<&Metadata>) -> bool {
            unreachable!()
        }
    }

    fn fixture() -> (Request, Listing, Table) {
        let parent = std::env::temp_dir();
        let entries = ["a", "b", "c", "d", "e"].map(|name| Entry {
            path: parent.join(name),
            name: name.into(),
            kind: if name == "e" {
                Kind::File
            } else {
                Kind::Directory
            },
            symlink: false,
            hidden: false,
            extension: None,
            modified: None,
            details: Default::default(),
            size: (name == "e").then_some(12),
        });
        let list = Listing::new(
            Directory {
                entries: entries.into(),
                skipped: 0,
            },
            Sort::default(),
        );
        let request = Request {
            recent: Recent::default(),
            cacheable: true,
            returned_from: None,
            tab: 1,
            order: list.order.clone(),
            visible: 0..1,
            selected: Arc::new(HashSet::from([parent.join("b"), parent.join("e")])),
            pins: Arc::default(),
            cancel: AtomicBool::new(false),
            path: parent.clone(),
            summary: OnceLock::new(),
        };
        let table: Table = Arc::default();
        let values = table.get_or_init(|| (0..5).map(|_| OnceLock::new()).collect());
        values[1].set(FolderSize::Complete(100)).unwrap();
        values[2].set(FolderSize::Complete(0)).unwrap();
        (request, list, table)
    }

    #[test]
    fn returning_to_new_snapshot_displays_and_reuses_completed_sizes_without_scan() {
        let (mut req, mut list, table) = fixture();
        let entries = Arc::make_mut(&mut list.directory.entries);
        entries[0].modified = Some(std::time::UNIX_EPOCH);
        let [mut left, right] = Slot::pair();
        let expected = FolderSize::Complete(8192);
        left.recent.save(&entries[0], expected, &req.cancel);
        left.clear();
        // 重新枚举后目录项的地址和行号均可能变化
        entries.swap(0, 3);
        let list = Listing::new(list.directory, list.sort);
        assert_eq!(left.get(&list, 0), Some(expected));
        assert_eq!(right.get(&list, 0), Some(expected));
        req.order = list.order.clone();
        req.selected = Arc::default();
        req.recent = right.recent.clone();
        let (sender, _) = async_channel::bounded(1);
        // Remote 无本地卷, 若重新请求统计会得到 Skipped
        req.run(list, std::env::temp_dir(), &Remote, &table, &sender);
        assert_eq!(table.get().unwrap()[3].get(), Some(&expected));
    }

    #[test]
    fn hidden_directories_wait_for_the_last_ordinary_subtree() {
        for ready in [false, true] {
            let (req, mut list, table) = fixture();
            let entries = Arc::make_mut(&mut list.directory.entries);
            entries[3].hidden = true;
            entries[3].modified = Some(std::time::UNIX_EPOCH);
            req.recent
                .save(&entries[3], FolderSize::Complete(7), &req.cancel);
            if ready {
                entries[0].modified = Some(std::time::UNIX_EPOCH);
                req.recent
                    .save(&entries[0], FolderSize::Complete(10), &req.cancel);
            }
            let (sender, _) = async_channel::bounded(1);
            req.run(list, std::env::temp_dir(), &Remote, &table, &sender);
            assert_eq!(
                table.get().unwrap()[3].get().copied(),
                ready.then_some(FolderSize::Complete(7))
            );
        }
    }

    #[test]
    fn ordinary_view_limits_work_and_sums_mixed_selection() {
        let (req, list, cache) = fixture();
        let (sender, _) = async_channel::bounded(1);
        req.run(list, std::env::temp_dir(), &Remote, &cache, &sender);
        assert_eq!(req.summary.get(), Some(&FolderSize::Complete(112)));
        let values = cache.get().unwrap();
        assert_eq!(values[0].get(), Some(&FolderSize::Skipped));
        assert!(values[3].get().is_none());
    }

    #[test]
    fn size_order_keeps_pins_and_unknowns_last_within_group() {
        for (descending, expected) in [(false, [3, 2, 1, 0, 4]), (true, [3, 1, 2, 0, 4])] {
            let (mut req, mut list, cache) = fixture();
            list.sort.key = SortKey::Size;
            list.sort.descending = descending;
            req.pins = Arc::new(crate::marks::Priority::for_test(
                std::env::temp_dir().join("d"),
            ));
            let (sender, _) = async_channel::bounded(1);
            let sorted = req
                .run(list, std::env::temp_dir(), &Remote, &cache, &sender)
                .unwrap();
            assert_eq!(&*sorted.order, &expected);
            assert!(sorted.sized);
        }
    }

    #[test]
    fn cancelled_snapshot_cannot_return_an_old_sort_or_total() {
        let (req, mut list, cache) = fixture();
        list.sort.key = SortKey::Size;
        let (sender, _) = async_channel::bounded(1);
        req.cancel.store(true, Ordering::Relaxed);
        assert!(
            req.run(list, std::env::temp_dir(), &Remote, &cache, &sender)
                .is_none()
        );
        assert!(req.summary.get().is_none());
        let mut selection = Selection::default();
        selection.add([Path::new("one")]);
        let old = selection.snapshot();
        selection.add([Path::new("two")]);
        assert_eq!(old.len(), 1);
        assert_eq!(selection.len(), 2);
    }
}
