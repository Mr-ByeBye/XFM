#[cfg(windows)]
mod portable;
use std::{
    cell::Cell,
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{Context, UniformListScrollHandle, Window, prelude::*};
use xfm_core::{Directory, Intent, ReadRequest, Sort};
use xfm_platform::{Place, Platform};

use crate::{
    tab::{DirectoryTab, Listing},
    window::{PaneId, Workspace},
};

const PARALLEL_READS: usize = 2;

#[derive(Debug, PartialEq, Eq)]
enum ProbeStep {
    Start,
    Wait,
    Cancel,
}

fn refresh_probe(tab: &DirectoryTab, id: usize, path: &std::path::Path) -> ProbeStep {
    if tab.id != id
        || tab.path().as_os_str() != path.as_os_str()
        || tab.listing.is_none()
        || tab.error.is_some()
        || tab.search.active()
    {
        return ProbeStep::Cancel;
    }
    match tab.navigation.pending() {
        Some(read) if read.path.as_os_str() == path.as_os_str() => ProbeStep::Wait,
        Some(_) => ProbeStep::Cancel,
        None => ProbeStep::Start,
    }
}

#[test]
fn refresh_probe_waits_for_same_path_only() {
    let path = std::path::Path::new("fixture");
    let mut tab = DirectoryTab::new(9, path.to_owned());
    assert_eq!(refresh_probe(&tab, 9, path), ProbeStep::Cancel);
    tab.listing = Some(Listing::new(Directory::default(), tab.sort));
    let request = tab.navigation.begin(Intent::Refresh).unwrap();
    assert_eq!(refresh_probe(&tab, 9, path), ProbeStep::Wait);
    assert_eq!(refresh_probe(&tab, 8, path), ProbeStep::Cancel);
    assert!(tab.navigation.complete(request.id, true));
    assert_eq!(refresh_probe(&tab, 9, path), ProbeStep::Start);
    let other = tab.navigation.begin(Intent::Open("other".into())).unwrap();
    assert_eq!(refresh_probe(&tab, 9, path), ProbeStep::Cancel);
    assert!(tab.navigation.complete(other.id, true));
    assert_eq!(refresh_probe(&tab, 9, path), ProbeStep::Cancel);
}

#[derive(Default)]
struct PendingOpen(Vec<PathBuf>);

impl PendingOpen {
    fn begin(&mut self, path: &std::path::Path) -> Result<(), &'static str> {
        if self.0.iter().any(|p| p == path) {
            return Err("此文件正在打开, 请稍候");
        }
        // 单个关联程序无响应时仍可打开其他文件. 不排队, 防止用户稍后意外打开一批项目
        if self.0.len() >= if cfg!(windows) { 3 } else { 1 } {
            return Err("正在等待系统打开文件, 请稍后重试");
        }
        self.0.push(path.to_owned());
        Ok(())
    }

    fn finish(&mut self, path: &std::path::Path) {
        self.0.retain(|p| p != path);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TabKey(PaneId, usize);

pub(crate) struct TabNotice {
    pub(crate) text: String,
    pub(crate) retry: Option<(u64, Intent)>,
    // 后续提示替换它或重新导航时, 一并取消旧计时器
    _dismiss: gpui::Task<()>,
}

impl DirectoryTab {
    pub(crate) fn select_revealed(&mut self, path: PathBuf) -> bool {
        let Some(list) = &self.listing else {
            return false;
        };
        let Some(row) = list.row_for(&path) else {
            return false;
        };
        self.selection
            .select(list.paths(), row, xfm_core::SelectionMode::Replace);
        if self.display.preset() == crate::display::Display::Photos {
            self.photos.restore = Some(path);
        } else {
            self.scroll
                .scroll_to_item(row / self.grid().cols, gpui::ScrollStrategy::Center);
        }
        true
    }
    pub(crate) fn show_error(&mut self, pane: PaneId, text: String, cx: &mut Context<Workspace>) {
        self.show_notice(pane, text, None, cx)
    }

    fn show_notice(
        &mut self,
        pane: PaneId,
        text: String,
        retry: Option<(u64, Intent)>,
        cx: &mut Context<Workspace>,
    ) {
        let id = self.id;
        let seconds = if retry.is_some() { 15 } else { 3 };
        let timer = cx.background_executor().timer(Duration::from_secs(seconds));
        let dismiss = cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                let pane = &mut this.panes[pane.index()];
                if let Some(tab) = pane.tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.error = None;
                    cx.notify();
                }
            });
        });
        self.error = Some(TabNotice {
            text,
            retry,
            _dismiss: dismiss,
        });
        cx.notify();
    }
}

struct Job {
    initial: Option<xfm_filesystem::StartupRead<Listing>>,
    tree: crate::tree::Plan,
    key: TabKey,
    request: ReadRequest,
    sort: Sort,
    preview: bool,
    cached: Option<Directory>,
    cancelled: Arc<AtomicBool>,
    requested: Instant,
    measure: bool,
}

enum Event {
    Preview(Listing),
    Finished(std::io::Result<(Listing, Option<String>)>),
}

pub struct Browser {
    initial_read: Option<xfm_filesystem::StartupRead<Listing>>,
    deferred_pane: Option<TabKey>,
    pub(crate) search_watches: [Option<crate::search::SearchWatch>; 3],
    pub(crate) searches: crate::search::Workers,
    pub(crate) platform: Arc<dyn Platform>,
    pub places: Vec<Place>,

    pub(crate) clouds: crate::window::cloud::State,
    #[cfg(windows)]
    pub(crate) portable: Vec<xfm_platform::PortableDevice>,
    #[cfg(windows)]
    devices: portable::Monitor,
    pub loading_places: bool,
    pub(crate) volumes: crate::sidebar::Volumes,
    #[cfg(windows)]
    pub(crate) drives: crate::window::computer::Drives,
    pub(crate) network: crate::window::network::Storage,
    queue: VecDeque<Job>,
    running: usize,
    opening: PendingOpen,
    measure_initial: bool,
}

#[cfg(target_os = "macos")]
pub(crate) fn drive_for(
    places: &[Place],
    path: &std::path::Path,
) -> Option<xfm_platform::DriveKind> {
    places
        .iter()
        .filter(|v| v.drive_kind.is_some() && path.starts_with(&v.path))
        .max_by_key(|v| v.path.as_os_str().len())
        .and_then(|v| v.drive_kind)
}
#[cfg(windows)]
pub(crate) fn drive_for(
    places: &[Place],
    path: &std::path::Path,
) -> Option<xfm_platform::DriveKind> {
    use std::path::{Component, Prefix};
    use xfm_platform::DriveKind;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => Some(DriveKind::Network),
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) if path.is_absolute() => {
            places.iter().find_map(|place| {
                let kind = place.drive_kind?;
                match place.path.components().next()? {
                    Component::Prefix(p) if p.kind() == Prefix::Disk(letter) => Some(kind),
                    _ => None,
                }
            })
        }
        _ => None,
    }
}

fn next_read(queue: &mut VecDeque<Job>, running: usize, places: &[Place]) -> Option<Job> {
    if running < PARALLEL_READS {
        return queue.pop_front();
    }
    // 两个目录读取都可能卡在系统调用里. 只允许缓存重排和已知固定盘使用
    // 一个额外名额, 不能凭盘符猜测是本地盘, 也不在前台查询挂载状态
    if running > PARALLEL_READS {
        return None;
    }
    #[cfg(not(windows))]
    let _ = places;
    let index = queue.iter().position(|job| {
        #[cfg(windows)]
        if drive_for(places, &job.request.path) == Some(xfm_platform::DriveKind::Fixed) {
            return true;
        }
        job.cached.is_some()
    })?;
    queue.remove(index)
}

impl Browser {
    pub fn new(
        platform: Arc<dyn Platform>,
        measure_initial: bool,
        index_path: Option<PathBuf>,
        #[cfg(windows)] _search: &xfm_core::SearchSettings,
        initial_read: Option<xfm_filesystem::StartupRead<Listing>>,
    ) -> Self {
        Self {
            initial_read,
            platform,
            search_watches: Default::default(),
            searches: Default::default(),
            network: crate::window::network::Storage::new(index_path.as_deref()),
            places: Vec::new(),

            clouds: Default::default(),
            #[cfg(windows)]
            portable: Vec::new(),
            #[cfg(windows)]
            devices: Default::default(),
            loading_places: true,
            volumes: Default::default(),
            #[cfg(windows)]
            drives: Default::default(),
            deferred_pane: None,
            queue: VecDeque::new(),
            running: 0,
            opening: PendingOpen::default(),
            measure_initial,
        }
    }
}

impl Workspace {
    pub fn start_browser(
        &mut self,
        initial: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.browser.measure_initial {
            self.schedule_backups(window, cx);
            self.check_zip_recovery(window, cx);
            #[cfg(windows)]
            self.watch_portable_devices(cx);

            self.watch_clouds(window, cx);

            self.watch_bucket_profiles(window, cx);
        }
        if initial.is_some() {
            self.active = PaneId::Left;
        }
        let platform = self.browser.platform.clone();
        let measure = self.browser.measure_initial;
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |weak, cx| {
            let mut previous = None;
            let mut reconcile = true;
            let mut ticks = 0;
            loop {
                if weak.upgrade().is_none() {
                    break;
                }
                let api = platform.clone();
                let (mounts, places, changed) = executor
                    .spawn(async move {
                        let mounts = api.mount_points();
                        let changed = mounts != previous;
                        let places = (reconcile || changed || ticks >= 30).then(|| api.places());
                        (mounts, places, changed)
                    })
                    .await;
                previous = mounts;
                // 挂载通知与系统卷名称列表可能不同步, 下一次再核对一遍
                reconcile = changed;
                if let Some(places) = places {
                    ticks = 0;
                    if weak
                        .update_in(cx, |this, window, cx| {
                            let initial = this.browser.loading_places;

                            if changed && !initial && !measure {
                                this.refresh_clouds(false, cx);
                            }
                            if !initial && this.browser.places == places {
                                return;
                            }
                            this.browser.places = places;
                            #[cfg(all(target_os = "macos", feature = "perf-probe"))]
                            if let Some(volume) = std::env::var_os("XFM_TEST_VOLUME") {
                                let visible = this.browser.places.iter().any(|p| {
                                    p.kind == xfm_platform::PlaceKind::Volume
                                        && p.path == std::path::Path::new(&volume)
                                });
                                eprintln!("XFM_TEST_VOLUME visible={visible}");
                            }
                            this.browser.loading_places = false;
                            this.browser.volumes.mounts_changed();
                            if initial {
                                this.pump(window, cx);
                            }
                            #[cfg(windows)]
                            if !initial && this.panes.iter().any(|pane| pane.tab().computer()) {
                                this.refresh_drives(cx);
                            }
                            if !measure {
                                this.refresh_space(cx);
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                if measure {
                    break;
                }
                executor.timer(Duration::from_secs(2)).await;
                ticks += 1;
            }
        })
        .detach();
        self.request_directory(
            PaneId::Left,
            initial.map_or(Intent::Refresh, Intent::Open),
            window,
            cx,
        );
        self.request_directory(PaneId::Right, Intent::Refresh, window, cx);
        // 没有被这两次初始请求接收的任务不留给随后的导航或手动刷新.
        self.browser.initial_read.take();
    }

    pub(crate) fn set_dual_layout(
        &mut self,
        dual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !dual {
            self.reset_dual_tools();
        }
        self.dual = dual;
        if dual
            && let Some(TabKey(pane, id)) = self.browser.deferred_pane.take()
            && self.pane(pane).tab().id == id
        {
            self.request_directory(pane, Intent::Refresh, window, cx);
        }
    }

    pub fn request_directory(
        &mut self,
        pane: PaneId,
        intent: Intent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if pane == PaneId::Results {
            self.refresh_search(pane, window, cx);
            return;
        }
        if self.pane(pane).tab().analysis.is_some() {
            match intent {
                Intent::Open(path) => self.new_tab_at(pane, path, window, cx),
                other => self.run_usage(pane, other, window, cx),
            }
            return;
        }
        if matches!(intent, Intent::Refresh)
            && let Some(c) = &mut self.panes[pane.index()].tab_mut().columns
        {
            c.location = None;
        }
        // 单栏会话和工作区都保留另一侧路径, 首次显示前不枚举它或启动其监听.
        // 已经打开的标签继续保留选择,滚动位置和变化监听.
        let current = self.pane(pane).tab();
        let key = TabKey(pane, current.id);
        if !self.dual
            && self.active != pane
            && matches!(intent, Intent::Refresh)
            && current.listing.is_none()
            && current.navigation.pending().is_none()
            && !current.search.active()
        {
            self.browser.deferred_pane = Some(key);
            return;
        }
        if self.browser.deferred_pane == Some(key) {
            self.browser.deferred_pane = None;
        }
        if matches!(intent, Intent::Refresh) && self.pane(pane).tab().search.active() {
            let tab = self.panes[pane.index()].tab_mut();
            if tab.search.recursive() {
                tab.watch_dirty = true;
                self.refresh_search(pane, window, cx);
                return;
            }
            // F5 或监听事件需要重新读取目录, 不能反复筛选上一次快照
            tab.restore_listing();
        }
        if !matches!(intent, Intent::Refresh) {
            if self.operations.rename_recognizes_click() {
                let deferred = intent.clone();
                if self.leave_rename_before(window, cx, move |this, w, cx| {
                    this.request_directory(pane, deferred, w, cx)
                }) {
                    return;
                }
            }
            self.reset_search(pane, window, cx);
        }
        if matches!(intent, Intent::Refresh) && !self.browser.measure_initial {
            self.refresh_space(cx);
        }
        if !matches!(&intent, Intent::Refresh)
            && self
                .operations
                .inline_rename(pane, self.pane(pane).tab().id)
                .is_some()
        {
            self.cancel_inline_rename(cx);
        }
        let tab = self.panes[pane.index()].tab_mut();
        if let Some(mut request) = tab.navigation.begin(intent) {
            if !self.desktop.dashboard.enabled && xfm_core::is_dashboard(&request.path) {
                let home = self.home_directory.as_deref().unwrap_or(&self.system_home);
                tab.navigation.replace_dashboard(home);
                request.path = home.to_owned();
            }
            tab.reveal = None;
            if xfm_core::is_network(tab.path()) && !xfm_core::is_network(&request.path) {
                // 不等慢目录读完才取消. 若打开失败, 原页面仍能显示取消结果.
                tab.network.cancel_transfer();
            }
            if xfm_core::is_virtual_location(&request.path) {
                self.enter_computer(pane, request.id, window, cx);
                return;
            }
            self.enqueue(pane, request, None, window, cx);
        }
    }

    pub fn change_view(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.panes[pane.index()].tab_mut();
        if tab.search.active() {
            self.recheck_search(pane, window, cx);
            return;
        }
        // 正在读盘时使用该次读取的缓存重排,不因输入筛选文字重复读取.
        if tab.navigation.pending().is_none() || tab.pending_cached {
            let cached = tab
                .listing
                .as_ref()
                .map(|listing| listing.directory.clone());
            if let Some(cached) = cached
                && let Some(request) = tab.navigation.begin(Intent::Refresh)
            {
                self.enqueue(pane, request, Some(cached), window, cx);
            }
        }
    }

    fn enqueue(
        &mut self,
        pane: PaneId,
        request: ReadRequest,
        cached: Option<Directory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_at(
            pane,
            self.panes[pane.index()].current,
            request,
            cached,
            window,
            cx,
        );
    }

    // 跨栏后旧任务仍然指向原面板和原标签 ID. 只重排被中断的读取, 未打开的后台页保持懒加载
    pub(crate) fn resume_moved_background(
        &mut self,
        pane: PaneId,
        start: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.panes[pane.index()].current;
        for index in start..self.panes[pane.index()].tabs.len() {
            if index != current
                && let Some(request) = self.panes[pane.index()].tabs[index]
                    .navigation
                    .restart_pending()
            {
                self.enqueue_at(pane, index, request, None, window, cx);
            }
        }
    }

    fn enqueue_at(
        &mut self,
        pane: PaneId,
        index: usize,
        request: ReadRequest,
        cached: Option<Directory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.panes[pane.index()].tabs[index];
        let key = TabKey(pane, tab.id);
        if let Some(cancelled) = tab.cancellation.take() {
            cancelled.store(true, Ordering::Relaxed);
        }
        self.browser.queue.retain(|job| job.key != key);
        let mut initial = self
            .browser
            .initial_read
            .take_if(|task| cached.is_none() && task.matches(&request.path));
        let cancelled = initial
            .as_ref()
            .map(|t| t.cancellation())
            .unwrap_or_default();

        tab.cancellation = Some(cancelled.clone());
        tab.pending_cached = cached.is_some();
        if !tab.pending_cached {
            tab.error = None;
        }
        tab.preview = None;
        let measure = pane == PaneId::Left && std::mem::take(&mut self.browser.measure_initial);
        let mut sort = tab.sort;
        if !tab.pending_cached && (request.path != tab.path() || tab.listing.is_none()) {
            if let Some(view) = self.desktop.view.directory_view(&request.path) {
                sort.key = view.key;
                sort.descending = view.descending;
                sort.extra = view.extra;
            } else if request.path != tab.path()
                && self.desktop.view.directory_view(tab.path()).is_some()
            {
                sort.key = xfm_core::SortKey::Name;
                sort.descending = false;
                sort.extra = Default::default();
            }
        }
        let requested = Instant::now();
        if let Some(page) = initial.as_mut().and_then(|read| read.take_first_page()) {
            tab.preview = Some(Listing::new(page, sort).ranked(&self.marks.pins).into());
            tab.preview_scroll = UniformListScrollHandle::new();
            window.request_initial_presentation();
            if measure {
                eprintln!(
                    "XFM_BROWSE preview_ms={} preloaded=1",
                    requested.elapsed().as_millis()
                );
            }
        }
        self.browser.queue.push_back(Job {
            initial,
            tree: crate::tree::Plan::new(tab, &request.path, cached.is_some()),
            key,
            request,
            sort,
            preview: tab.preview.is_none()
                && (tab.listing.is_none()
                    || tab
                        .navigation
                        .pending()
                        .is_some_and(|target| target.path != tab.path())),
            cached,
            cancelled,
            requested,
            measure,
        });
        self.pump(window, cx);
        cx.notify();
    }

    pub(crate) fn cancel_batch_reads(
        &mut self,
        pane: PaneId,
        keys: &std::collections::BTreeSet<usize>,
    ) {
        let discard = |key: TabKey| key.0 == pane && keys.contains(&key.1);
        if self.browser.deferred_pane.is_some_and(discard) {
            self.browser.deferred_pane = None
        }
        self.browser.queue.retain(|job| !discard(job.key));
        for tab in &self.panes[pane.index()].tabs {
            if keys.contains(&tab.id)
                && let Some(cancelled) = tab.cancellation.as_ref()
            {
                cancelled.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn cancel_tab(&mut self, pane: PaneId, tab_id: usize) {
        if self.browser.deferred_pane == Some(TabKey(pane, tab_id)) {
            self.browser.deferred_pane = None;
        }
        self.browser
            .queue
            .retain(|job| job.key != TabKey(pane, tab_id));
        if let Some(cancelled) = self.panes[pane.index()]
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| tab.cancellation.as_ref())
        {
            cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn refresh_activated_tab(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.panes[pane.index()].tab_mut();
        // 切回时仅更新本窗口已修改的对象目录, 普通网络页不重复查询.
        if xfm_core::is_network(tab.path()) && tab.navigation.pending().is_none() {
            self.refresh_dirty_bucket(pane, cx);
            return;
        }
        if tab.analysis.is_some()
            || tab.navigation.pending().is_some()
            || xfm_core::is_network(tab.path())
        {
            return;
        }
        if tab.search.recursive() {
            tab.watch_dirty = true;
            self.recheck_search(pane, window, cx);
        } else {
            self.request_directory(pane, Intent::Refresh, window, cx);
        }
    }

    pub(crate) fn resume_moved_tab(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(request) = self.panes[pane.index()]
            .tab_mut()
            .navigation
            .restart_pending()
        {
            self.enqueue(pane, request, None, window, cx);
        } else {
            self.refresh_activated_tab(pane, window, cx);
        }
    }

    fn pump(&mut self, window: &Window, cx: &mut Context<Self>) {
        while let Some(job) = next_read(
            &mut self.browser.queue,
            self.browser.running,
            &self.browser.places,
        ) {
            self.browser.running += 1;
            let key = job.key;
            let request_id = job.request.id;
            let requested = job.requested;
            let pins = self.marks.pins.clone();
            let active = pins.clone();
            let measure = job.measure;
            let options = self
                .desktop
                .view
                .folders
                .rule(&job.request.path)
                .map(|r| r.options.clone());
            let previous = self.panes[key.0.index()]
                .tabs
                .iter()
                .find(|t| {
                    t.id == key.1 && t.path() == job.request.path && job.sort.extra.append_new
                })
                .and_then(|t| t.listing.clone());
            let opening = job.preview || job.initial.is_some();
            let platform = self.browser.platform.clone();
            let (send, receive) = async_channel::bounded(2);
            // 有界并发包含网络盘阻塞的时间,取消不会等待 OS I/O 返回.
            cx.background_spawn(async move {
                let mut pending = job.preview;
                let mut preview = |dir| {
                    if std::mem::take(&mut pending) {
                        let _ = send.send_blocking(Event::Preview(
                            Listing::new(dir, job.sort)
                                .folder_order(options.as_ref(), None)
                                .ranked(&pins),
                        ));
                    }
                };
                let initial = match &job.initial {
                    Some(task) if !job.cancelled.load(Ordering::Relaxed) => {
                        task.receive(&mut preview).await
                    }
                    _ => None,
                };

                let result = match (initial, job.cached) {
                    (Some(list), _) if list.sort == job.sort => Ok(list),
                    (Some(Listing { directory, .. }), _) | (_, Some(directory)) => {
                        Ok(Listing::new(directory, job.sort))
                    }
                    _ => xfm_filesystem::read_directory(
                        platform.as_ref(),
                        &job.request.path,
                        &job.cancelled,
                        |first| {
                            preview(Directory {
                                entries: Arc::from(first),
                                skipped: 0,
                            })
                        },
                    )
                    .map(|dir| Listing::new(dir, job.sort)),
                };
                send.send_blocking(Event::Finished(result.and_then(|list| {
                    job.tree
                        .build(
                            list.folder_order(options.as_ref(), previous.as_ref()),
                            platform.as_ref(),
                            &job.cancelled,
                        )
                        .map(|(list, error)| (list.ranked(&pins), error))
                })))
                .ok();
            })
            .detach();
            // 只在诊断启动时采样 UI 执行器轮询间隔,常规浏览不启动计时器.
            let repeat = measure && opening && std::env::var_os("XFM_BROWSE_REFRESH").is_some();
            let probe = measure.then(|| Rc::new((Cell::new(false), Cell::new(Duration::ZERO))));
            if let Some(probe) = probe.clone() {
                let background = cx.background_executor().clone();
                cx.spawn_in(window, async move |weak, _| {
                    let mut previous = Instant::now();
                    while !probe.0.get() && weak.upgrade().is_some() {
                        background.timer(Duration::from_millis(16)).await;
                        let now = Instant::now();
                        probe.1.set(probe.1.get().max(now.duration_since(previous)));
                        previous = now;
                    }
                })
                .detach();
            }
            cx.spawn_in(window, async move |weak, cx| {
                while let Ok(event) = receive.recv().await {
                    weak.update_in(cx, |this, window, cx| {
                        let preview = matches!(&event, Event::Preview(_));
                        this.apply_directory(key, request_id, event, window, cx);
                        if !Arc::ptr_eq(&active, &this.marks.pins) {
                            this.reorder_marks(cx);
                        }
                        if let Some(probe) = probe.clone() {
                            let tab = this.pane(key.0).tab();
                            if preview && tab.preview.is_some() {
                                eprintln!(
                                    "XFM_BROWSE preview_ms={}",
                                    requested.elapsed().as_millis()
                                );
                            } else if !preview
                                && tab.id == key.1
                                && tab.navigation.pending().is_none()
                                && tab.error.is_none()
                            {
                                let count = tab.visible().map_or(0, |listing| listing.order.len());
                                if repeat {
                                    let path = tab.path().to_owned();
                                    cx.spawn_in(window, async move |weak, cx| {
                                        let timer = cx.background_executor().clone();
                                        timer.timer(Duration::from_millis(500)).await;
                                        // 监听注册后的补读可能仍在执行. 仅诊断模式等它交接,
                                        // 不取消正常读取, 也不把等待时间算进刷新耗时
                                        let deadline = Instant::now() + Duration::from_secs(5);
                                        loop {
                                            let state = weak.update_in(cx, |this, win, cx| {
                                                let step = refresh_probe(
                                                    this.pane(key.0).tab(),
                                                    key.1,
                                                    &path,
                                                );
                                                if step == ProbeStep::Start {
                                                    eprintln!("XFM_BROWSE refresh");
                                                    this.browser.measure_initial = true;
                                                    this.request_directory(
                                                        key.0,
                                                        Intent::Refresh,
                                                        win,
                                                        cx,
                                                    );
                                                }
                                                step
                                            });
                                            match state {
                                                Ok(ProbeStep::Start) => break,
                                                Ok(ProbeStep::Wait)
                                                    if Instant::now() < deadline =>
                                                {
                                                    timer.timer(Duration::from_millis(50)).await;
                                                }
                                                Ok(ProbeStep::Wait) => {
                                                    eprintln!("XFM_BROWSE refresh_timeout");
                                                    break;
                                                }
                                                _ => {
                                                    eprintln!("XFM_BROWSE refresh_cancelled");
                                                    break;
                                                }
                                            }
                                        }
                                    })
                                    .detach();
                                }
                                window.on_next_frame(move |_, _| {
                                    probe.0.set(true);
                                    eprintln!(
                                        "XFM_BROWSE ready_ms={} entries={count} max_ui_tick_ms={}",
                                        requested.elapsed().as_millis(),
                                        probe.1.get().as_millis(),
                                    );
                                });
                            } else if !preview {
                                probe.0.set(true);
                                eprintln!("XFM_BROWSE cancelled_or_failed");
                            }
                        }
                    })
                    .ok();
                }
                weak.update_in(cx, |this, window, cx| {
                    this.browser.running -= 1;
                    this.pump(window, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    pub(crate) fn use_column_listing(
        &mut self,
        id: PaneId,
        dir: PathBuf,
        list: Listing,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.panes[id.index()].tab_mut();
        let key = TabKey(id, tab.id);
        if let Some(request) = tab.navigation.begin(Intent::Open(dir)) {
            tab.pending_cached = false;
            self.apply_directory(key, request.id, Event::Finished(Ok((list, None))), w, cx)
        }
    }
    fn apply_directory(
        &mut self,
        key: TabKey,
        request: u64,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.panes[key.0.index()];
        let Some((index, tab)) = pane
            .tabs
            .iter_mut()
            .enumerate()
            .find(|(_, tab)| tab.id == key.1)
        else {
            return;
        };
        if !tab.navigation.is_current(request) {
            return;
        }
        let mut apply_latest_view = false;
        let mut refresh_again = false;
        let mut path_changed = false;
        let finished = matches!(&event, Event::Finished(_));
        match event {
            Event::Preview(listing) => {
                tab.preview = Some(listing.into());
                tab.preview_scroll = UniformListScrollHandle::new();
            }
            Event::Finished(result) => {
                let previous = tab.path().to_path_buf();
                let cached = tab.pending_cached;
                let target = tab.navigation.pending().map(|request| request.path.clone());
                let retry = result
                    .is_err()
                    .then(|| tab.navigation.retry_intent())
                    .flatten();
                tab.navigation.complete(request, result.is_ok());
                tab.cancellation = None;
                tab.pending_cached = false;
                match result {
                    Ok((mut listing, branch_error)) => {
                        #[cfg(windows)]
                        {
                            tab.portable = None;
                        }
                        {
                            if xfm_core::is_network(&previous) && !xfm_core::is_network(tab.path())
                            {
                                tab.network = Default::default();
                            }
                        }
                        if !cached && (previous != tab.path() || tab.listing.is_none()) {
                            if tab.path().is_absolute() && !tab.virtual_location() {
                                let prefs = &mut self.desktop.view;
                                let category =
                                    prefs.folders.detect(tab.path(), &listing.directory.entries);
                                if let Some(n) = category {
                                    apply_latest_view =
                                        prefs.folders.rule(tab.path()).is_some_and(|r| {
                                            matches!(r.scope, xfm_core::ViewScope::Category(_))
                                        });
                                    if prefs.folders.auto
                                        && prefs
                                            .folders
                                            .rule(tab.path())
                                            .is_none_or(|r| r.scope == xfm_core::ViewScope::Global)
                                        && !prefs
                                            .directory_views
                                            .iter()
                                            .any(|v| v.path == tab.path())
                                    {
                                        prefs.save_directory_view(
                                            crate::folder_views::detected_view(tab.path(), n),
                                        );
                                    }
                                }
                            }
                            tab.photo_group = 0;
                            tab.display = tab.base_display();
                            tab.zoom_wheel = Default::default();
                            if previous != tab.path() {
                                tab.tree = Default::default();
                            }
                            if let Some(view) = self.desktop.view.directory_view(tab.path()) {
                                tab.photo_group = view.photo_group.min(3);
                                tab.display = crate::display::Display::restored(view);
                                tab.sort.key = view.key;
                                tab.sort.descending = view.descending;
                                tab.sort.extra = view.extra;
                            } else if previous != tab.path()
                                && self.desktop.view.directory_view(&previous).is_some()
                            {
                                tab.display = Default::default();
                                tab.sort.key = xfm_core::SortKey::Name;
                                tab.sort.descending = false;
                                tab.sort.extra = Default::default();
                            }
                            if let Some(cols) = &mut tab.columns {
                                cols.previous = tab.display;
                            }
                            if index == pane.current {
                                pane.column_scroll.set_offset(Default::default());
                            }
                        }
                        if previous != tab.path() {
                            tab.retain_column(&previous);
                        }
                        {
                            tab.dashboard_exclusive = None;
                            tab.bin = None;
                        }
                        if tab.columns.is_some() {
                            tab.display = crate::display::Display::Details;
                        }
                        tab.apply_tree_default(pane.tree_default);
                        // 在等待子目录返回期间,用户可能已在另一页关闭整栏树形模式.
                        if tab.tree.expanded.is_empty() {
                            listing.collapse_tree();
                        } else if let Some(error) = branch_error {
                            tab.show_error(key.0, error, cx);
                        }
                        tab.tree.expanded =
                            listing.expanded_paths().map(ToOwned::to_owned).collect();
                        apply_latest_view |= listing.sort != tab.sort;
                        // 换出十万项时, 最后一份引用释放会逐一析构路径和文件名.
                        // 保留原列表直到滚动锚点和选择已迁移, 再交给现有后台执行器释放.
                        let retired = tab
                            .listing
                            .as_ref()
                            .filter(|old| {
                                old.directory.entries.len() >= 8192
                                    && !Arc::ptr_eq(
                                        &old.directory.entries,
                                        &listing.directory.entries,
                                    )
                            })
                            .cloned();
                        if !cached
                            && self
                                .desktop
                                .network_locations
                                .iter()
                                .any(|p| p == tab.path())
                            && drive_for(&self.browser.places, tab.path())
                                == Some(xfm_platform::DriveKind::Network)
                        {
                            self.browser.network.update(
                                tab.path().to_owned(),
                                Some(listing.directory.clone()),
                                cx,
                            );
                        }
                        tab.finish_navigation(listing, &previous);
                        #[cfg(target_os = "macos")]
                        if tab.restore_transfer() {
                            let api = self.browser.platform.clone();
                            window.on_next_frame(move |_, _| api.mac_tab_ready());
                        }
                        #[cfg(windows)]
                        if tab.restore_transfer()
                            && let Some(handle) = crate::title_bar::native_handle(window)
                        {
                            let api = self.browser.platform.clone();
                            window.on_next_frame(move |_, _| api.tab_window_ready(handle));
                        }
                        if let Some(old) = retired {
                            cx.background_spawn(async move {
                                drop(old);
                            })
                            .detach();
                        }
                        if let Some(path) = tab.reveal.take()
                            && !tab.select_revealed(path.clone())
                        {
                            tab.selection.clear();
                            // 仅未命中时请文件系统核对名称, 不在区分大小写的目录里猜选近似项.
                            let platform = self.browser.platform.clone();
                            let snapshot = tab
                                .listing
                                .as_ref()
                                .map(|list| Arc::downgrade(&list.snapshot));
                            let corrected = cx.background_spawn(async move {
                                platform
                                    .corrected_search_name(&path)
                                    .ok()
                                    .flatten()
                                    .map(|name| path.with_file_name(name))
                            });
                            cx.spawn(async move |weak, cx| {
                                let path = corrected.await;
                                let _ = weak.update(cx, |ws, cx| {
                                    let Some(tab) = ws.panes[key.0.index()]
                                        .tabs
                                        .iter_mut()
                                        .find(|tab| tab.id == key.1)
                                    else {
                                        return;
                                    };
                                    if tab.navigation.pending().is_some()
                                        || tab.selection.cursor().is_some()
                                        || !snapshot
                                            .and_then(|s| s.upgrade())
                                            .zip(tab.listing.as_ref())
                                            .is_some_and(|(s, l)| Arc::ptr_eq(&s, &l.snapshot))
                                    {
                                        return;
                                    }
                                    if !path.is_some_and(|p| tab.select_revealed(p)) {
                                        tab.show_error(
                                            key.0,
                                            xfm_core::tr("未找到目标文件或文件已被筛选").into(),
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                });
                            })
                            .detach();
                        }
                    }
                    Err(error) => {
                        tab.incoming = None;
                        if target.as_deref().is_some_and(|path| tab.read_failed(path)) {
                            refresh_again = true;
                        } else {
                            let message = || {
                                xfm_core::i18n::render(
                                    "无法读取目录: {error}",
                                    &[error.to_string()],
                                )
                            };
                            let text =
                                if let Some(path) = target.as_deref().filter(|p| p.is_absolute()) {
                                    let drive = drive_for(&self.browser.places, path);
                                    let hint =
                                        xfm_filesystem::access::directory_hint(path, drive, &error);
                                    format!("{} | {} | {error}", xfm_core::tr(hint), path.display())
                                } else {
                                    message()
                                };
                            tab.show_notice(key.0, text, retry.map(|intent| (request, intent)), cx);
                        }
                    }
                }
                path_changed = previous != tab.path();
                if path_changed && !refresh_again {
                    tab.restored_fallback = false;
                }
                if index == pane.current && tab.error.is_none() && !cached && previous != tab.path()
                {
                    pane.sync_address(window, cx);
                    pane.sync_filter(window, cx);
                }
                let tab = &mut pane.tabs[index];
                refresh_again |= previous == tab.path() && std::mem::take(&mut tab.watch_dirty);
                if path_changed {
                    tab.returned_from = (previous.parent() == Some(tab.path())).then_some(previous);
                }
            }
        }
        if index == pane.current && finished {
            self.after_comparison_navigation(key.0, path_changed, window, cx);
            self.check_inline_rename(key.0, cx);
            if !refresh_again {
                self.rename_new_folder(key.0, window, cx);
            }
            self.sync_watch(key.0, window, cx);
            if refresh_again {
                self.request_directory(key.0, Intent::Refresh, window, cx);
            } else if self.pane(key.0).tab().search.active() {
                self.start_search(key.0, window, cx);
            } else if apply_latest_view {
                self.change_view(key.0, window, cx);
            } else {
                self.sort_metadata(key.0, cx);
            }
        }
        if path_changed {
            let tab = self.pane(key.0).tab();
            if key.0 != PaneId::Results
                && tab.id == key.1
                && tab.error.is_none()
                && tab.listing.is_some()
                && self.desktop.dashboard.enabled
                && self.desktop.dashboard.remember_dirs
                && !self.privacy.active()
            {
                let path = tab.path().to_owned();
                self.desktop.dashboard.visit(path);
            }
            self.remember(window);
        }
        cx.notify();
    }

    fn track_file_use(&self) -> bool {
        let view = &self.desktop.view;
        !self.privacy.active() && view.remember_files && self.desktop.dashboard.enabled
    }
    pub fn open_entry(
        &mut self,
        pane: PaneId,
        path: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(message) = self.browser.opening.begin(&path) {
            self.open_wait_feedback(xfm_core::tr(message), cx);
            return;
        }
        let key = TabKey(pane, self.pane(pane).tab().id);
        let platform = self.browser.platform.clone();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let entries = self
            .pane(pane)
            .tab()
            .visible()
            .filter(|_| self.track_file_use())
            .map(|l| l.directory.entries.clone());
        #[cfg(windows)]
        let preferred = self.preferred_program(pane, &path);
        let open = cx.background_spawn(async move {
            #[cfg(windows)]
            let result = if let Some((cmd, input)) = preferred {
                cmd.expand(
                    &[xfm_core::menu_apps::Target {
                        path: &path,
                        folder: false,
                    }],
                    false,
                )
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))
                .and_then(|args| {
                    platform.launch_menu_program(&cmd.program, &cmd.digest, &args, &[input])
                })
            } else {
                platform.open(&path)
            };
            #[cfg(not(windows))]
            let result = platform.open(&path);
            let size = entries
                .and_then(|entries| entries.iter().find(|e| e.path == path).and_then(|e| e.size));
            (path, result, size)
        });
        let timer = cx.background_executor().timer(Duration::from_secs(2));
        let slow = cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                let waiting = xfm_core::tr("正在等待系统响应, 可继续浏览其他文件");
                this.open_wait_feedback(&format!("{waiting} | {name}"), cx);
            });
        });
        cx.spawn_in(window, async move |weak, cx| {
            let (path, result, size) = open.await;
            drop(slow);
            weak.update_in(cx, |this, w, cx| {
                this.browser.opening.finish(&path);
                if result.is_ok()
                    && this.track_file_use()
                    && !this.desktop.dashboard.excluded(&path)
                {
                    this.marks.opened_with_size(path.clone(), size);
                    this.remember(w);
                    cx.notify();
                }
                if let Err(error) = result
                    && !this.privacy.active()
                    && let Some(tab) = this.panes[key.0.index()]
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.id == key.1)
                {
                    tab.show_error(
                        key.0,
                        xfm_core::i18n::render(
                            "无法打开文件: {error}",
                            &[format!(
                                "{} | {error}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            )],
                        ),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        for pane in &self.panes {
            for tab in &pane.tabs {
                if let Some(cancelled) = &tab.cancellation {
                    cancelled.store(true, Ordering::Relaxed);
                }
            }
        }
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use std::path::Path;
    use xfm_platform::{DriveKind, PlaceKind};

    #[test]
    fn stalled_open_cannot_block_other_files_or_queue_duplicate_launches() {
        let mut pending = PendingOpen::default();
        let a = Path::new(r"D:\a.txt");
        let b = Path::new(r"D:\b.txt");
        let c = Path::new(r"D:\c.txt");
        let d = Path::new(r"D:\d.txt");
        assert!(pending.begin(a).is_ok());
        assert!(pending.begin(a).is_err());
        assert!(pending.begin(b).is_ok());
        assert!(pending.begin(c).is_ok());
        assert!(pending.begin(d).is_err());
        pending.finish(b);
        assert!(pending.begin(d).is_ok());
        assert!(pending.begin(a).is_err());
        pending.finish(a);
        assert!(pending.begin(a).is_ok());
    }

    fn job(id: u64, path: &str) -> Job {
        Job {
            initial: None,
            tree: Default::default(),
            key: TabKey(PaneId::Left, id as usize),
            request: ReadRequest {
                id,
                path: path.into(),
            },
            sort: Sort::default(),
            preview: false,
            cached: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            requested: Instant::now(),
            measure: false,
        }
    }

    #[test]
    fn reserve_one_slot_for_local_reads_or_cached_sorts_without_probing_paths() {
        let places =
            [(r"C:\", DriveKind::Fixed), (r"Z:\", DriveKind::Network)].map(|(path, kind)| Place {
                drive_kind: Some(kind),
                kind: PlaceKind::Volume,
                volume_name: None,
                path: path.into(),
            });
        for path in [r"\\host\share", r"\\?\UNC\host\share", r"z:\test"] {
            assert_eq!(
                drive_for(&places, Path::new(path)),
                Some(DriveKind::Network)
            );
        }
        let mut queue = VecDeque::from([
            job(1, r"Z:\share"),
            job(2, r"\\host\share"),
            job(3, r"U:\unknown"),
            job(4, r"C:\local"),
            job(5, r"\\?\C:\another"),
        ]);
        assert!(next_read(&mut queue, 2, &[]).is_none());
        assert_eq!(next_read(&mut queue, 2, &places).unwrap().request.id, 4);
        assert!(next_read(&mut queue, 3, &places).is_none());
        assert_eq!(next_read(&mut queue, 2, &places).unwrap().request.id, 5);
        assert!(next_read(&mut queue, 2, &places).is_none());
        queue[1].cached = Some(Directory {
            entries: Arc::from([]),
            skipped: 0,
        });
        assert_eq!(next_read(&mut queue, 2, &places).unwrap().request.id, 2);
        assert_eq!(next_read(&mut queue, 1, &places).unwrap().request.id, 1);
    }
}
