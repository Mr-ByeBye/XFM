use crate::{
    tab::{DirectoryTab, Listing},
    window::{PaneId, Workspace},
};
use gpui::{Context, UniformListScrollHandle, Window, prelude::*};
mod advanced;
mod content;
mod instant;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use xfm_core::{Directory, Selection, Sort};
use xfm_filesystem::search::{Request, Source};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    #[default]
    Tree,
    List,
    Local,
}
impl Scope {
    pub fn label(self, restricted: bool, remote: bool) -> &'static str {
        match self {
            Self::Tree => xfm_core::tr("当前及子目录"),
            Self::List => xfm_core::tr("仅当前目录"),
            Self::Local if remote => xfm_core::tr("本地和网络磁盘"),
            Self::Local if restricted => xfm_core::tr("指定本地磁盘"),
            Self::Local => xfm_core::tr("全部本地磁盘"),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchRun {
    New,
    Recheck,
    Rescan,
}

impl SearchRun {
    #[cfg(test)]
    fn force_scan(self) -> bool {
        self == Self::Rescan
    }

    fn preserve(self, tab: &DirectoryTab) -> bool {
        self != Self::New && tab.search.started() && tab.listing.is_some()
    }
}

impl Listing {
    fn sorted_matches(mut self, sort: Sort) -> Self {
        // 快速筛选与原目录共享 entries, 只能重排命中行, 不能按整个目录重建
        let mut order = self.normal_order.to_vec();
        self.directory.sort_indices(&mut order, sort, |_| None);
        self.normal_order = order.into();
        self.order = self.normal_order.clone();
        self.sort = sort;
        self
    }
}

// 进度可能已经占满消息队列. 首批命中不可丢, 否则只有一个结果时要等最慢的盘结束
// 后续批次包含之前的所有命中, 繁忙时允许合并. 仅在搜索工作线程调用
fn publish_preview<T>(tx: &async_channel::Sender<T>, first: &mut bool, value: T) {
    if std::mem::take(first) {
        let _ = tx.send_blocking(value);
    } else {
        let _ = tx.try_send(value);
    }
}

enum Update {
    Partial(Listing),
    Finished(std::io::Result<Listing>),
}

struct Original {
    listing: Option<Listing>,
    scroll: UniformListScrollHandle,
    selection: Selection,
}
const REUSE_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

struct CompletedTree {
    directory: Directory,
    root: std::path::PathBuf,
    query: String,
    case_sensitive: bool,
    hidden: bool,
    scanned: std::time::Instant,
}

#[derive(Default)]
pub(crate) struct Search {
    quick: Option<instant::Quick>,
    criteria: Option<xfm_core::SearchCriteria>,
    pub scope: Scope,
    pub regex: bool,
    pub case_sensitive: bool,
    pub exact: bool,
    pub query: String,
    original: Option<Original>,
    completed: Option<Arc<CompletedTree>>,
    refining: bool,
    recheck: Option<gpui::Task<()>>,
    expiry: Option<gpui::Task<()>>,
    running: Option<Arc<AtomicBool>>,
    worker: Option<gpui::Task<()>>,
    pub empty_volumes: bool,
    pub error: Option<String>,
}
impl Search {
    pub(crate) fn active_tags(&self) -> &[String] {
        self.criteria
            .as_ref()
            .filter(|_| !self.query.is_empty())
            .map_or(&[], |criteria| &criteria.tags)
    }

    pub(crate) fn filter_mode(&self, id: PaneId) -> (Scope, bool) {
        // 独立结果与顶部搜索栏共用范围, 内联 Ctrl+F 仍是当前目录快速筛选
        if id == PaneId::Results {
            (self.scope, self.regex)
        } else {
            (Scope::List, false)
        }
    }

    pub fn started(&self) -> bool {
        self.original.is_some()
    }
    pub(crate) fn instant_open(&self) -> bool {
        self.quick.is_some()
    }
    pub fn active(&self) -> bool {
        !self.query.is_empty() || self.quick.as_ref().is_some_and(|q| q.enabled())
    }
    pub fn recursive(&self) -> bool {
        self.active() && self.scope != Scope::List
    }
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }
    pub(crate) fn drive_status(&self) -> String {
        String::new()
    }
    pub fn cancel(&mut self) {
        self.expiry = None;
        self.completed = None;
        self.refining = false;
        self.recheck = None;
        self.empty_volumes = false;
        if let Some(stop) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            self.worker.take();
        }
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel()
    }
}
impl DirectoryTab {
    pub(crate) fn listings_mut(&mut self) -> impl Iterator<Item = &mut Listing> {
        self.listing
            .iter_mut()
            .chain(self.preview.iter_mut().map(|first| &mut first.list))
            .chain(
                self.search
                    .original
                    .iter_mut()
                    .filter_map(|s| s.listing.as_mut()),
            )
    }
    pub fn normal_listing(&self) -> Option<&Listing> {
        match &self.search.original {
            Some(old) => old.listing.as_ref(),
            None => self.listing.as_ref(),
        }
    }
    // 批量切换树形模式时,搜索标签的原目录和选区保存在 original 中.
    // 只收起原目录,不能改变搜索结果或让已隐藏的子项仍然被选中.
    pub(crate) fn collapse_normal_tree(&mut self) {
        let (listing, selection) = match &mut self.search.original {
            Some(old) => (&mut old.listing, &mut old.selection),
            None => (&mut self.listing, &mut self.selection),
        };
        if let Some(list) = listing
            && list.branches.is_some()
        {
            list.collapse_tree();
            selection.retain_visible(list.paths());
        }
    }
    // 刷新期间搜索框可能已有文字,但列表仍是原目录树.只有 begin_results
    // 保存原列表后,行号才全部属于结果目录,能按平面列表排序.
    fn search_listing(&self) -> Option<&Listing> {
        self.search.original.as_ref()?;
        self.listing.as_ref()
    }
    // 递归搜索时原列表冻结, 监听给它留下的脏标记不能由搜索结果的刷新代为清除
    fn needs_fresh_filter(&mut self, detached: bool) -> bool {
        !detached
            && self.search.scope == Scope::List
            && self.search.active()
            && (std::mem::take(&mut self.watch_dirty) || self.watch_error)
    }
    fn plain_tree(&self) -> bool {
        self.search.scope == Scope::Tree
            && self.search.criteria.is_none()
            && !self.search.exact
            && !self.search.regex
            && !self.search.query.is_empty()
            && !self.search.query.trim().starts_with("tag:")
            && !xfm_filesystem::search::special(&self.search.query)
            && !self.search.query.contains(['*', '?'])
    }
    // 只基于原始完整结果筛选. 回删至原关键词也安全, 再短就必须重新枚举
    fn reusable_source(&self) -> Option<Directory> {
        let previous = self.search.completed.as_ref()?;
        let dir = &previous.directory;
        let text = &self.search.query;
        (self.plain_tree()
            && (!self.search.busy() || self.search.refining)
            && self.search.recheck.is_none()
            && !self.watch_error
            && self.search.error.is_none()
            && self.path() == previous.root
            && self.sort.show_hidden == previous.hidden
            && self.search.case_sensitive == previous.case_sensitive
            && text.contains(&previous.query)
            && previous.scanned.elapsed() < REUSE_WINDOW
            && dir.skipped == 0
            && dir.entries.len() < xfm_filesystem::search::LIMIT)
            .then(|| dir.clone())
    }

    fn search_sort(&self) -> Sort {
        let mut sort = self.sort;
        if let Some(c) = self
            .search
            .criteria
            .as_ref()
            .filter(|_| self.search.active())
        {
            sort.show_hidden = c.hidden;
        }
        sort
    }
    fn search_request(&self, detached: bool, mode: SearchRun) -> Request {
        Request {
            tags: None,
            case_sensitive: self.search.case_sensitive,
            exact: self.search.exact,
            source: match self.search.scope {
                Scope::Tree
                    if mode == SearchRun::New
                        && let Some(dir) = self.reusable_source() =>
                {
                    Source::List(dir)
                }
                Scope::Tree => Source::Tree(self.path().to_owned()),
                Scope::Local => Source::Local,
                Scope::List
                    if detached
                        || self.search.criteria.is_some()
                            && self.search_sort().show_hidden != self.sort.show_hidden =>
                {
                    Source::Folder(self.path().to_owned())
                }
                Scope::List => Source::List(
                    self.normal_listing()
                        .map(|l| l.directory.clone())
                        .unwrap_or_default(),
                ),
            },
            regex: self.search.regex,
            text: self.search.query.clone(),
            hidden: self.search_sort().show_hidden,
        }
    }
    fn take_base(&mut self, request: &Request) -> Option<Arc<CompletedTree>> {
        let base = self.search.completed.take().filter(|_| {
            self.search.scope == Scope::Tree && matches!(request.source, Source::List(_))
        });
        self.search.cancel();
        // 连续键入时上次内存筛选可能还在排序, 保留已完成的原始全集, 不复用半成品
        self.search.refining = base.is_some();
        self.search.completed.clone_from(&base);
        base
    }

    fn finish_search(&mut self, base: Option<Arc<CompletedTree>>, result: Option<&Directory>) {
        self.search.completed = result
            .filter(|dir| {
                self.plain_tree()
                    && self.search.recheck.is_none()
                    && dir.skipped == 0
                    && dir.entries.len() < xfm_filesystem::search::LIMIT
            })
            .map(|dir| {
                base.unwrap_or_else(|| {
                    Arc::new(CompletedTree {
                        directory: dir.clone(),
                        root: self.path().to_owned(),
                        query: self.search.query.clone(),
                        case_sensitive: self.search.case_sensitive,
                        hidden: self.sort.show_hidden,
                        scanned: std::time::Instant::now(),
                    })
                })
            });
        self.search.refining = false;
        self.search.running = None;
        self.search.worker = None;
    }
    pub(crate) fn begin_results(&mut self) {
        // 原目录与结果各有自己的可见顺序, 暂存前先撤销照片流投影.
        self.leave_photos();
        if self.search.original.is_none() {
            self.search.original = Some(Original {
                listing: self.listing.take(),
                scroll: std::mem::replace(&mut self.scroll, UniformListScrollHandle::new()),
                selection: std::mem::take(&mut self.selection),
            });
        }
        self.listing = None;
        self.selection.clear();
        self.preview = None;
    }
    pub fn restore_listing(&mut self) {
        self.search.criteria = None;
        self.search.cancel();
        if let Some(old) = self.search.original.take() {
            self.leave_photos();
            self.listing = old.listing;
            self.scroll = old.scroll;
            self.selection = old.selection;
        }
        self.search.error = None;
    }

    pub(crate) fn reset_query(&mut self, id: PaneId) {
        self.restore_listing();
        self.search.quick = None;
        if id == PaneId::Results {
            // 结果页可反复关闭, 仅结束这次查询, 保留当前窗口搜索栏的选项
            self.search.query.clear();
        } else {
            self.parked_search = None;
            self.search = Search::default();
        }
    }
}

// 两个并发槽位独立于普通目录读取, 即使远程 IO 正在阻塞也不无限创建工作线程
pub(crate) struct Workers(async_channel::Sender<()>, async_channel::Receiver<()>);
impl Default for Workers {
    fn default() -> Self {
        let (tx, rx) = async_channel::bounded(2);
        Self(tx, rx)
    }
}

pub(crate) struct SearchWatch {
    path: std::path::PathBuf,
    key: usize,
    scope: Scope,
    _task: gpui::Task<()>,
}
impl Workspace {
    fn schedule_search_recheck(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        let tab = self.panes[id.index()].tab_mut();
        if tab.search.recheck.is_some() {
            return;
        }
        let key = tab.id;
        let scope = tab.search.scope;
        let executor = cx.background_executor().clone();
        // 立即禁止复用旧结果.合并期内若用户已发起新的目录查询, cancel 会一并撤销
        // 这次补查.之后再到的变更仍会另行安排, 避免漏掉枚举期间的变化
        tab.search.recheck = Some(cx.spawn_in(window, async move |weak, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(350)).await;
                let busy = weak.update_in(cx, |this, window, cx| {
                    let tab = this.pane(id).tab();
                    if tab.id != key || !tab.search.active() || tab.search.scope != scope {
                        return false;
                    }
                    if tab.search.busy()
                        || tab.navigation.pending().is_some()
                        || this.operations.affects(tab.path())
                        || this.operations.inline_rename(id, key).is_some()
                    {
                        return true;
                    }
                    this.recheck_search(id, window, cx);
                    false
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        }));
    }

    pub(crate) fn sync_search_watches(&mut self, window: &Window, cx: &mut Context<Self>) {
        for id in [PaneId::Left, PaneId::Right, PaneId::Results] {
            let tab = self.pane(id).tab();
            let scope = tab.search.scope;
            if !tab.search.active()
                || scope == Scope::Local
                || (scope == Scope::List && id != PaneId::Results)
                || id != PaneId::Results && id != self.active && !self.dual
                || tab.search.error.is_some()
            {
                self.browser.search_watches[id.index()] = None;
                continue;
            }
            let key = tab.id;
            if self.browser.search_watches[id.index()]
                .as_ref()
                .is_some_and(|w| w.key == key && w.path == tab.path() && w.scope == scope)
            {
                continue;
            }
            let path = tab.path().to_owned();
            let root = path.clone();
            let platform = self.browser.platform.clone();
            let (profile, index_dir) = (None, None);
            let (signal, rx) = xfm_filesystem::ChangeSignal::channel();
            let watch = cx.background_spawn(async move {
                platform.search_volume(&root)?;
                xfm_filesystem::watch_search(
                    &root,
                    scope == Scope::Tree,
                    profile,
                    index_dir,
                    signal,
                )
                .ok()
            });
            let executor = cx.background_executor().clone();
            let task = cx.spawn_in(window, async move |weak, cx| {
                let Some(_watch) = watch.await else { return };
                while rx.recv().await.is_ok() {
                    let current = weak.update_in(cx, |this, window, cx| {
                        let tab = this.pane(id).tab();
                        if tab.id != key || !tab.search.active() || tab.search.scope != scope {
                            return false;
                        }
                        this.schedule_search_recheck(id, window, cx);
                        true
                    });
                    if !matches!(current, Ok(true)) {
                        break;
                    }
                    // 变更信号容量为一.批量写入时在后台合并, 防止 UI 在接收循环里空转
                    executor.timer(std::time::Duration::from_millis(30)).await;
                }
            });
            self.browser.search_watches[id.index()] = Some(SearchWatch {
                path,
                key,
                scope,
                _task: task,
            });
        }
    }
    pub(crate) fn reset_search(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let pane = &mut self.panes[id.index()];
        let tab = pane.tab_mut();
        let active = tab.search.active();
        tab.reset_query(id);
        pane.reveal_search = false;
        pane.sync_filter(window, cx);
        if active {
            cx.notify()
        }
    }
    pub fn close_filter(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = &mut self.panes[id.index()].tab_mut().analysis {
            a.filter("", cx);
            self.panes[id.index()].sync_filter(window, cx);
            self.pane(id).list_focus.focus(window);
            cx.notify();
            return;
        }
        if let Some(bin) = &mut self.panes[id.index()].tab_mut().bin {
            bin.filter("");
            self.panes[id.index()].sync_filter(window, cx);
            self.pane(id).list_focus.focus(window);
            cx.notify();
            return;
        }
        self.reset_search(id, window, cx);
        if id == PaneId::Results {
            self.tools.clear_results();
            self.remember(window);
            self.tools.focused = self.tools.maximized;
            self.pane(self.file_target()).list_focus.focus(window);
            cx.notify();
            return;
        }
        self.refresh_after_search(id, window, cx);
        self.pane(id).list_focus.focus(window);
        cx.notify();
    }

    fn refresh_after_search(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.panes[id.index()].tab_mut();
        if id == PaneId::Results || tab.navigation.pending().is_some() {
            return;
        }
        if std::mem::take(&mut tab.watch_dirty)
            || tab.watch_error
            || tab.listing.as_ref().is_none_or(|l| l.sort != tab.sort)
        {
            self.request_directory(id, xfm_core::Intent::Refresh, window, cx);
        } else {
            self.watches[id.index()].verify_directory(cx.background_executor());
        }
    }

    pub fn update_filter(
        &mut self,
        id: PaneId,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.panes[id.index()].tab_mut();
        if let Some(a) = &mut tab.analysis {
            a.filter(value, cx);
            cx.notify();
            return;
        }
        if let Some(bin) = &mut tab.bin {
            bin.filter(value);
            cx.notify();
            return;
        }
        if tab.virtual_location() || tab.search.query == value {
            return;
        }
        if id == PaneId::Results && !tab.search.active() {
            self.bind_result_root();
        }
        let tab = self.panes[id.index()].tab_mut();
        tab.search.criteria = None;
        tab.search.quick = None;
        value.clone_into(&mut tab.search.query);
        if value.is_empty() {
            tab.restore_listing();
            if id == PaneId::Results {
                self.tools.clear_results();
                self.remember(window);
            }
            self.refresh_after_search(id, window, cx);
            cx.notify()
        } else {
            self.start_search(id, window, cx)
        }
    }
    pub(crate) fn focus_scope(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.search_target();
        let regex = self.pane(id).tab().search.regex;
        self.search_mode(id, scope, regex, w, cx);
    }

    pub(crate) fn search_mode(
        &mut self,
        id: PaneId,
        scope: Scope,
        regex: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane(id).tab().analysis.is_some() || xfm_core::is_bin(self.pane(id).tab().path()) {
            self.panes[id.index()].reveal_search = true;
            self.pane(id).filter.update(cx, |i, cx| i.focus(window, cx));
            cx.notify();
            return;
        }
        if self.pane(id).tab().virtual_location() {
            self.shell_menu_feedback(xfm_core::tr("请先进入磁盘或目录再搜索"), cx);
            return;
        }
        if self.leave_rename_before(window, cx, move |this, w, cx| {
            this.search_mode(id, scope, regex, w, cx)
        }) {
            return;
        }
        if id == PaneId::Results {
            self.reveal_tools(window);
        }
        self.cancel_inline_rename(cx);
        if self.pane(id).tab().search.quick.is_some() {
            self.reset_search(id, window, cx);
        }
        if scope == Scope::Local {
            self.shell_menu_feedback(xfm_core::tr("当前构建仅支持目录搜索"), cx);
            return;
        }
        let pane = &mut self.panes[id.index()];
        pane.reveal_search = self.toolbar_settings.hidden.contains("search-box");
        let s = &mut pane.tab_mut().search;
        let changed = s.scope != scope || s.regex != regex;
        if changed {
            s.criteria = None;
        }
        s.scope = scope;
        s.regex = regex;
        pane.sync_filter(window, cx);
        pane.filter.update(cx, |input, cx| input.focus(window, cx));
        if changed
            && self.panes[id.index()]
                .tab_mut()
                .needs_fresh_filter(id == PaneId::Results)
        {
            self.request_directory(id, xfm_core::Intent::Refresh, window, cx);
        } else if changed {
            self.start_search(id, window, cx)
        }
        cx.notify()
    }
    pub(crate) fn sort_changed(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pane(id).tab();
        if !tab.search.active() {
            self.change_view(id, window, cx);
            return;
        }
        self.sort_search_results(id, tab.id, cx);
    }

    fn sort_search_results(&self, id: PaneId, key: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.pane(id).tabs.iter().find(|tab| tab.id == key) else {
            return;
        };
        let Some(list) = tab.search_listing() else {
            return;
        };
        let sort = tab.search_sort();
        if list.sort == sort || list.sort.show_hidden != sort.show_hidden {
            return;
        }
        let snapshot = list.normal_order.clone();
        let list = list.clone();
        let pins = self.marks.pins.clone();
        let active = pins.clone();
        let task = cx.background_spawn(async move { list.sorted_matches(sort).ranked(&pins) });
        cx.spawn(async move |weak, cx| {
            let sorted = task.await;
            let _ = weak.update(cx, |this, cx| {
                let Some(tab) = this.panes[id.index()]
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == key)
                else {
                    return;
                };
                if tab.search_sort() == sort
                    && tab.search.active()
                    && tab
                        .search_listing()
                        .is_some_and(|l| Arc::ptr_eq(&l.normal_order, &snapshot))
                {
                    tab.install(sorted, true);
                    if !Arc::ptr_eq(&active, &this.marks.pins) {
                        this.reorder_marks(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(crate) fn start_search(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        if id == PaneId::Results && self.pane(id).tab().search.active() {
            self.reveal_tools(window);
        }
        self.run_search(id, SearchRun::New, window, cx)
    }
    pub(crate) fn recheck_search(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        self.run_search(id, SearchRun::Recheck, window, cx)
    }
    pub(crate) fn refresh_search(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        self.run_search(id, SearchRun::Rescan, window, cx)
    }
    fn run_search(&mut self, id: PaneId, mode: SearchRun, window: &Window, cx: &mut Context<Self>) {
        let tab = self.panes[id.index()].tab_mut();
        if tab.virtual_location() || !tab.search.active() || tab.navigation.pending().is_some() {
            return;
        }
        let key = tab.id;
        let sort = tab.search_sort();
        let quick = tab.search.quick.as_ref().map(|q| q.rule.clone());
        let criteria = tab.search.criteria.clone();
        let mut request = tab.search_request(id == PaneId::Results, mode);
        if criteria.as_ref().map_or_else(
            || !request.exact && !request.regex && request.text.trim().starts_with("tag:"),
            |c| !c.tags.is_empty(),
        ) {
            request.tags = Some(if self.desktop.quick_tools.disable_tags {
                Default::default()
            } else {
                self.marks.tags()
            });
        }
        let mut base = tab.take_base(&request);
        let refining = base.is_some();
        tab.search.error = None;
        let preserve = mode.preserve(tab);
        if !preserve {
            tab.begin_results();
        }
        let stop = Arc::new(AtomicBool::new(false));
        tab.search.running = Some(stop.clone());
        let cancel = stop.clone();
        let platform = self.browser.platform.clone();
        let slots = self.browser.searches.0.clone();
        let release = self.browser.searches.1.clone();
        let (tx, rx) = async_channel::bounded(2);
        let delay = 140;
        let wait = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(delay));
        let pins = self.marks.pins.clone();
        let active = pins.clone();
        tab.search.worker = Some(cx.background_spawn(async move {
            if !refining {
                wait.await;
            }
            if cancel.load(Ordering::Relaxed) || slots.send(()).await.is_err() {
                return;
            }
            let mut first = true;
            // 普通快速筛选只建立可见索引, 避免克隆整个大目录的路径和元数据
            let advanced =
                !request.regex && !request.exact && xfm_filesystem::search::special(&request.text);
            let result = if let (Some(rule), Source::List(dir)) = (&quick, &request.source) {
                Ok(rule.matches(dir.clone(), sort).ranked(&pins))
            } else if advanced || criteria.is_some() {
                let hits = std::cell::RefCell::new(crate::tab::Hits::new());
                xfm_filesystem::search::search_filtered(
                    platform.as_ref(),
                    criteria.as_ref(),
                    request,
                    &cancel,
                    |rows| {
                        if !preserve {
                            publish_preview(
                                &tx,
                                &mut first,
                                Update::Partial(
                                    Listing::new(
                                        Directory {
                                            entries: rows.into(),
                                            skipped: 0,
                                        },
                                        sort,
                                    )
                                    .ranked(&pins)
                                    .with_hits(hits.borrow().clone()),
                                ),
                            )
                        }
                    },
                    &|entry, query, sensitive| {
                        let body = content::read(platform.as_ref(), entry, &cancel)?;
                        let Some(hit) = content::snippet(&body, query, sensitive) else {
                            return Some(false);
                        };
                        let mut hits = hits.borrow_mut();
                        if hits.len() < 10000 {
                            hits.insert(entry.path.clone(), hit);
                        }
                        Some(true)
                    },
                )
                .map(|d| {
                    Listing::new(d, sort)
                        .ranked(&pins)
                        .with_hits(hits.into_inner())
                })
            } else if !advanced
                && request.tags.is_none()
                && !refining
                && let Source::List(dir) = &request.source
                && !request.case_sensitive
                && !request.exact
                && !request.regex
                && !request.text.contains(['*', '?'])
            {
                Ok(Listing::filtered(dir.clone(), sort, &request.text).ranked(&pins))
            } else {
                xfm_filesystem::search::run(platform.as_ref(), request, &cancel, |rows| {
                    if preserve {
                        return;
                    }
                    let preview = Directory {
                        entries: Arc::from(rows),
                        skipped: 0,
                    };
                    publish_preview(
                        &tx,
                        &mut first,
                        Update::Partial(Listing::new(preview, sort).ranked(&pins)),
                    );
                })
                .map(|d| Listing::new(d, sort).ranked(&pins))
            };
            let _ = release.try_recv();
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(Update::Finished(result)).await;
            }
        }));
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(update) = rx.recv().await {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let _ = weak.update_in(cx, |this, _window, cx| {
                    let Some(tab) = this.panes[id.index()].tabs.iter_mut().find(|t| t.id == key)
                    else {
                        return;
                    };
                    if !tab
                        .search
                        .running
                        .as_ref()
                        .is_some_and(|token| Arc::ptr_eq(token, &stop))
                    {
                        return;
                    }
                    let result = match update {
                        Update::Partial(listing) => Ok(listing),
                        Update::Finished(result) => {
                            tab.finish_search(
                                base.take(),
                                result.as_ref().ok().map(|l| &l.directory),
                            );
                            // 只保留一个共享的结果集. 后续输入不延长首次完整扫描的有效期
                            if let Some(saved) = &tab.search.completed {
                                let scanned = saved.scanned;
                                let timer = cx
                                    .background_executor()
                                    .timer(REUSE_WINDOW.saturating_sub(scanned.elapsed()));
                                tab.search.expiry = Some(cx.spawn(async move |weak, cx| {
                                    timer.await;
                                    let _ = weak.update(cx, |this, cx| {
                                        if let Some(tab) = this.panes[id.index()]
                                            .tabs
                                            .iter_mut()
                                            .find(|t| t.id == key)
                                            && tab
                                                .search
                                                .completed
                                                .as_ref()
                                                .is_some_and(|s| s.scanned == scanned)
                                        {
                                            let saved = tab.search.completed.take();
                                            cx.background_spawn(async move { drop(saved) })
                                                .detach();
                                        }
                                    });
                                }));
                            }
                            result
                        }
                    };
                    match result {
                        Ok(listing) => {
                            let resort = listing.sort != tab.search_sort();
                            tab.install(listing, tab.listing.is_some());
                            // 排序发生在扫描期间时, 对后来的批次应用新顺序, 不取消扫描
                            if resort {
                                this.sort_search_results(id, key, cx);
                            }
                            if !Arc::ptr_eq(&active, &this.marks.pins) {
                                this.reorder_marks(cx);
                            }
                        }
                        Err(e) => {
                            tab.search.error = Some(e.to_string());
                            tab.listing = None;
                        }
                    }
                    cx.notify()
                });
            }
        })
        .detach();
        cx.notify()
    }
}

impl Workspace {
    pub(crate) fn apply_search_settings(
        &mut self,
        settings: xfm_core::SearchSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.search = settings;
        self.remember(window);
        cx.notify();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::{Entry, Kind, SelectionMode};

    #[test]
    fn closing_detached_results_keeps_mode_for_click_and_ctrl_f() {
        for scope in [Scope::Local, Scope::List, Scope::Tree] {
            for queried in [false, true] {
                let mut tab = DirectoryTab::new(0, "folder".into());
                tab.search.scope = scope;
                tab.search.regex = true;
                tab.search.case_sensitive = true;
                tab.search.exact = true;
                let stop = Arc::new(AtomicBool::new(false));
                if queried {
                    tab.search.query = "abc".into();
                    tab.begin_results();
                    tab.listing = Some(Listing::new(Directory::default(), tab.sort));
                    tab.search.running = Some(stop.clone());
                }
                tab.reset_query(PaneId::Results);
                assert!(tab.search.scope == scope);
                assert!(tab.search.filter_mode(PaneId::Results) == (scope, true));
                assert!(tab.search.case_sensitive && tab.search.exact);
                assert!(!tab.search.active() && !tab.search.busy() && !tab.search.started());
                assert!(tab.listing.is_none());
                assert_eq!(stop.load(Ordering::Relaxed), queried);
                tab.search.query = "next".into();
                let request = tab.search_request(true, SearchRun::New);
                assert!(matches!(
                    (scope, request.source),
                    (Scope::Local, Source::Local)
                        | (Scope::List, Source::Folder(_))
                        | (Scope::Tree, Source::Tree(_))
                ));
            }
        }
    }

    #[test]
    fn inline_quick_filter_and_navigation_still_reset_the_mode() {
        let mut tab = DirectoryTab::new(0, "folder".into());
        tab.search.scope = Scope::Local;
        tab.search.regex = true;
        assert!(tab.search.filter_mode(PaneId::Left) == (Scope::List, false));
        tab.reset_query(PaneId::Left);
        assert!(tab.search.scope == Scope::Tree && !tab.search.regex);
    }

    #[test]
    fn inline_filter_refreshes_the_frozen_directory_only_when_dirty() {
        let mut tab = DirectoryTab::new(1, "folder".into());
        tab.search.query = "abc".into();
        tab.watch_dirty = true;
        for scope in [Scope::Tree, Scope::Local] {
            tab.search.scope = scope;
            assert!(!tab.needs_fresh_filter(false));
        }
        tab.search.scope = Scope::List;
        assert!(!tab.needs_fresh_filter(true));
        assert!(tab.needs_fresh_filter(false));
        assert!(!tab.needs_fresh_filter(false));
        tab.watch_error = true;
        assert!(tab.needs_fresh_filter(false));
        tab.search.query.clear();
        assert!(!tab.needs_fresh_filter(false));
    }

    #[test]
    fn quick_edits_use_only_the_original_clean_tree_snapshot() {
        let mut tab = DirectoryTab::new(1, "folder".into());
        tab.search.query = "ab".into();
        tab.finish_search(None, Some(&Directory::default()));
        tab.search.query = "abc".into();
        let first = tab.search_request(false, SearchRun::New);
        let base = tab.take_base(&first).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        tab.search.running = Some(cancel.clone());
        tab.search.query = "abcd".into();
        let second = tab.search_request(false, SearchRun::New);
        assert!(matches!(second.source, Source::List(_)));
        let original = tab.take_base(&second).unwrap();
        assert!(Arc::ptr_eq(&base, &original));
        assert!(cancel.load(Ordering::Acquire));
        tab.search.query = "ab".into();
        assert!(tab.reusable_source().is_some());
        tab.search.recheck = Some(gpui::Task::ready(()));
        assert!(tab.reusable_source().is_none());
        tab.finish_search(Some(original), Some(&Directory::default()));
        assert!(tab.search.completed.is_none());
        let fresh = tab.search_request(false, SearchRun::New);
        assert!(matches!(fresh.source, Source::Tree(_)));
        assert!(tab.take_base(&fresh).is_none());
        assert!(tab.search.recheck.is_none());
    }

    #[test]
    fn narrowing_a_completed_tree_does_not_enumerate_again() {
        use std::{io, path::Path, sync::atomic::AtomicUsize, time::Instant};
        struct Share(AtomicUsize);
        impl xfm_platform::Platform for Share {
            fn places(&self) -> Vec<xfm_platform::Place> {
                unreachable!()
            }
            fn open(&self, _: &Path) -> io::Result<()> {
                unreachable!()
            }
            fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
                self.0.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
        let root = std::env::temp_dir().join(format!(
            "xfm-refine-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let groups = if std::env::var_os("XFM_REFINE_BENCH").is_some() {
            2000
        } else {
            1
        };
        let files: Vec<_> = (0..groups)
            .flat_map(|i| ["童", "童童", "other"].map(|stem| format!("{stem}-{i}.txt")))
            .collect();
        for name in &files {
            std::fs::write(root.join(name), []).unwrap();
        }
        let mut tab = DirectoryTab::new(1, root.clone());
        let share = Share(AtomicUsize::new(0));
        let mut visits = Vec::new();
        for (text, expected) in [("童童", 1), ("童", 2), ("童童", 1), ("童", 2)] {
            tab.search.query = text.into();
            let request = tab.search_request(false, SearchRun::New);
            let base = tab.take_base(&request);
            tab.begin_results();
            let start = Instant::now();
            let dir = xfm_filesystem::search::run(&share, request, &AtomicBool::new(false), |_| {})
                .unwrap();
            let n = share.0.swap(0, Ordering::Relaxed);
            println!("{text}: {n} probes in {:?}", start.elapsed());
            visits.push(n);
            assert_eq!(dir.entries.len(), expected * groups);
            if visits.len() >= 3 {
                let start = Instant::now();
                let full = xfm_filesystem::search::run(
                    &share,
                    tab.search_request(false, SearchRun::Rescan),
                    &AtomicBool::new(false),
                    |_| {},
                )
                .unwrap();
                println!(
                    "full: {} probes in {:?}",
                    share.0.swap(0, Ordering::Relaxed),
                    start.elapsed()
                );
                let paths = |d: &Directory| {
                    d.entries
                        .iter()
                        .map(|e| e.path.clone())
                        .collect::<std::collections::BTreeSet<_>>()
                };
                assert_eq!(paths(&full), paths(&dir));
            }
            tab.finish_search(base, Some(&dir));
            tab.listing = Some(Listing::new(dir, tab.sort));
        }
        tab.search.query = "童童童".into();
        assert!(matches!(
            tab.search_request(false, SearchRun::Rescan).source,
            Source::Tree(_)
        ));
        assert!(matches!(
            tab.search_request(false, SearchRun::Recheck).source,
            Source::Tree(_)
        ));
        assert!(tab.reusable_source().is_some());
        for query in ["", "其他", "童童*", "童童?"] {
            tab.search.query = query.into();
            assert!(tab.reusable_source().is_none());
        }
        tab.search.query = "童童童".into();
        tab.search.exact = true;
        assert!(tab.reusable_source().is_none());
        tab.search.exact = false;
        tab.search.regex = true;
        assert!(tab.reusable_source().is_none());
        tab.search.regex = false;
        tab.search.case_sensitive = true;
        assert!(tab.reusable_source().is_none());
        tab.search.case_sensitive = false;
        tab.search.running = Some(Arc::default());
        assert!(tab.reusable_source().is_none());
        tab.search.running = None;
        Arc::get_mut(tab.search.completed.as_mut().unwrap())
            .unwrap()
            .scanned -= std::time::Duration::from_secs(31);
        assert!(tab.reusable_source().is_none());
        let mut partial = tab.listing.as_ref().unwrap().directory.clone();
        partial.skipped = 1;
        tab.finish_search(None, Some(&partial));
        assert!(tab.reusable_source().is_none());
        for name in files {
            std::fs::remove_file(root.join(name)).unwrap();
        }
        std::fs::remove_dir(root).unwrap();
        assert_eq!(visits, [3 * groups, 3 * groups, 0, 0]);
    }

    #[test]
    fn first_hit_survives_a_queue_full_of_progress() {
        let (tx, rx) = async_channel::bounded(2);
        tx.try_send("C").unwrap();
        tx.try_send("D").unwrap();
        let job = std::thread::spawn(move || {
            let mut first = true;
            publish_preview(&tx, &mut first, "hit");
            assert!(!first);
        });
        assert_eq!(rx.recv_blocking().unwrap(), "C");
        assert_eq!(rx.recv_blocking().unwrap(), "D");
        job.join().unwrap();
        assert_eq!(rx.try_recv().unwrap(), "hit");
    }

    #[test]
    fn returning_to_local_results_preserves_rows_without_forcing_a_rescan() {
        let mut tab = DirectoryTab::new(1, "test".into());
        tab.search.scope = Scope::Local;
        tab.search.query = "clash".into();
        tab.listing = Some(Listing::new(Directory::default(), tab.sort));
        assert!(!SearchRun::Recheck.preserve(&tab));
        tab.begin_results();
        assert!(!SearchRun::Recheck.preserve(&tab));
        tab.listing = Some(Listing::new(Directory::default(), tab.sort));
        assert!(SearchRun::Recheck.preserve(&tab));
        assert!(!SearchRun::Recheck.force_scan());
        assert!(SearchRun::Rescan.preserve(&tab));
        assert!(SearchRun::Rescan.force_scan());
        assert!(!SearchRun::New.preserve(&tab));
        assert!(!SearchRun::New.force_scan());
    }

    #[test]
    fn sorting_filtered_matches_keeps_the_filter_and_original_snapshot() {
        let entries = ["match1", "other", "match2"].map(|name| Entry {
            name: name.into(),
            path: name.into(),
            extension: None,
            kind: Kind::File,
            hidden: false,
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        });
        let directory = Directory {
            entries: entries.into(),
            skipped: 0,
        };
        let filtered = Listing::filtered(directory, Sort::default(), "match");
        let sorted = filtered.clone().sorted_matches(Sort {
            descending: true,
            ..filtered.sort
        });
        assert_eq!(&*filtered.order, &[0, 2]);
        assert_eq!(&*sorted.order, &[2, 0]);
        assert_eq!(sorted.normal_order, sorted.order);
        assert!(Arc::ptr_eq(
            &filtered.directory.entries,
            &sorted.directory.entries
        ));
        assert!(!Arc::ptr_eq(&filtered.normal_order, &sorted.normal_order));
    }

    #[test]
    fn sorting_during_filter_refresh_never_uses_the_directory_as_results() {
        let mut tab = DirectoryTab::new(1, "root".into());
        tab.listing = Some(Listing::new(Directory::default(), tab.sort));
        tab.search.query = "config".into();
        assert!(tab.search_listing().is_none());
        tab.begin_results();
        assert!(tab.search_listing().is_none());
        tab.listing = Some(Listing::new(Directory::default(), tab.sort));
        assert!(tab.search_listing().is_some());
        tab.restore_listing();
        assert!(tab.search.active());
        assert!(tab.normal_listing().is_some());
        assert!(tab.search_listing().is_none());
    }

    #[test]
    fn search_is_per_tab_and_cancel_restores_original_selection_and_scroll() {
        let mut tab = DirectoryTab::new(1, "test".into());
        let other = DirectoryTab::new(2, "other".into());
        let file = tab.path().join("one");
        tab.selection
            .select([file.as_path()], 0, SelectionMode::Replace);
        let scroll = tab.scroll.clone();
        tab.listing = Some(Listing::new(Directory::default(), tab.sort));
        tab.search.query = "one".into();
        tab.begin_results();
        assert!(tab.selection.is_empty());
        assert!(!other.search.active());
        assert!(tab.normal_listing().is_some());
        assert!(tab.listing.is_none());
        tab.begin_results();
        let stop = Arc::new(AtomicBool::new(false));
        tab.search.running = Some(stop.clone());
        tab.restore_listing();
        assert!(stop.load(Ordering::Relaxed));
        assert!(tab.listing.is_some());
        assert_eq!(tab.selection.single_path(), Some(file.as_path()));
        assert!(std::rc::Rc::ptr_eq(&scroll.0, &tab.scroll.0));
    }
}
