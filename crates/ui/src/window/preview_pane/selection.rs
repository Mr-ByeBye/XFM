use super::*;
use crate::{
    preview::{Origin, Preview, same_file},
    tab::Listing,
};
use gpui::{Focusable, Task};
use std::{collections::HashSet, sync::Weak, time::Duration};
use xfm_core::{Entry, Kind};

// 选择集写入使用 Arc::make_mut, 保存弱引用即可识别同样数量但不同内容的选择.
// 不让锁定的预览阻止旧标签和大型目录快照释放.
#[derive(Clone)]
struct Source {
    origin: (PaneId, usize),
    root: PathBuf,
    // 只记上一个单项的路径. 取消选择不修改文件操作目标, 也不持有旧目录列表.
    single: Option<PathBuf>,
    listing: Weak<()>,
    selection: Weak<HashSet<PathBuf>>,
    hidden: bool,
}

impl Source {
    fn belongs_to(&self, id: PaneId, tab: &DirectoryTab) -> bool {
        self.origin == (id, tab.id)
            && self.hidden == tab.sort.show_hidden
            && self.root == tab.preview_root()
    }
}

// Ctrl+F 先把文件命令交给独立结果区. 预览只有在结果区确有选择时才跟过去.
fn preview_target(
    target: PaneId,
    active: PaneId,
    results: &DirectoryTab,
    editing: bool,
    old: Option<&Source>,
) -> PaneId {
    if target != PaneId::Results {
        return target;
    }
    if editing && old.is_some_and(|s| s.origin.0 != PaneId::Results) {
        return active;
    }
    if results.selection_count() > 0
        || (results.listing.is_some()
            && old.is_some_and(|s| s.belongs_to(target, results) && s.single.is_some()))
    {
        target
    } else {
        active
    }
}

enum Follow {
    Keep,
    Clear,
    Check(Source, Arc<HashSet<PathBuf>>),
}

fn follow(id: PaneId, tab: &DirectoryTab, list: &Listing, old: Option<&Source>) -> Follow {
    let previous = old.filter(|s| s.belongs_to(id, tab));
    let listing = Arc::downgrade(&list.snapshot);
    let same_list = previous.is_some_and(|s| s.listing.ptr_eq(&listing));
    let mut paths = tab.visible_selection().snapshot();
    let selection = Arc::downgrade(&paths);
    if paths.is_empty() {
        let Some(last) = previous.and_then(|s| s.single.as_ref()) else {
            return Follow::Clear;
        };
        if same_list {
            return Follow::Keep;
        }
        // 目录已刷新, 在后台重新核对原条目是否仍可见. 不直接从旧路径读文件.
        paths = Arc::new(HashSet::from([last.clone()]));
    } else if same_list && previous.is_some_and(|s| s.selection.ptr_eq(&selection)) {
        return Follow::Keep;
    }
    let source = Source {
        origin: (id, tab.id),
        root: tab.preview_root().to_owned(),
        single: if paths.len() == 1 {
            paths.iter().next().cloned()
        } else {
            None
        },
        hidden: tab.sort.show_hidden,
        listing,
        selection,
    };
    Follow::Check(source, paths)
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Totals {
    pub files: usize,
    pub folders: usize,
    pub bytes: Option<u64>,
}

enum Resolved {
    One(Box<Entry>),
    Many(Totals),
    Empty,
}

fn resolve(list: &Listing, paths: &HashSet<PathBuf>) -> Resolved {
    if paths.len() == 1 {
        return paths
            .iter()
            .next()
            .and_then(|path| list.row_for(path))
            .and_then(|row| list.entry(row))
            .map_or(Resolved::Empty, |file| {
                Resolved::One(Box::new(file.clone()))
            });
    }
    let mut stats = Totals::default();
    for &index in list.order.iter() {
        let entry = list.by_index(index);
        if !paths.contains(&entry.path) {
            continue;
        }
        if entry.kind == Kind::Directory {
            stats.folders += 1;
        } else {
            stats.files += 1;
            if let Some(size) = entry.size {
                stats.bytes = Some(stats.bytes.unwrap_or_default().saturating_add(size));
            }
        }
        if stats.files + stats.folders == paths.len() {
            return Resolved::Many(stats);
        }
    }
    Resolved::Empty
}

#[derive(Default)]
pub(super) enum Content {
    #[default]
    Empty,
    Waiting,
    Single,
    Many(Totals),
}

struct SearchReturn {
    source: Source,
    file: Entry,
    position: crate::preview::Bookmark,
}

// 点击另一栏的空白处会先转移焦点, 松开时才清选区. 这两个事件之间
// 不能跟随该栏旧选区, 之后也不能把空选区当成新的预览请求.
struct BlankFocus {
    pane: PaneId,
    tab: usize,
    path: PathBuf,
    selection: Weak<HashSet<PathBuf>>,
}

impl BlankFocus {
    fn capture(pane: PaneId, tab: &DirectoryTab) -> Self {
        Self {
            pane,
            tab: tab.id,
            path: tab.path().to_owned(),
            selection: Arc::downgrade(&tab.selection.snapshot()),
        }
    }

    fn applies(&self, pane: PaneId, tab: &DirectoryTab) -> bool {
        self.pane == pane
            && self.tab == tab.id
            && self.path == tab.path()
            && tab.navigation.pending().is_none_or(|r| r.path == self.path)
            && (tab.selection_count() == 0
                || self
                    .selection
                    .ptr_eq(&Arc::downgrade(&tab.selection.snapshot())))
    }
}

#[derive(Default)]
pub(in crate::window) struct PaneState {
    // 用户取消后, 仅新的选择再询问. 刷新同一帧或原目录时不重复打断编辑.
    zip_prompted: Option<(PaneId, usize, Weak<HashSet<PathBuf>>)>,
    // 独立记录两栏当前标签, 避免把切换焦点,搜索或同一标签内导航当成换页.
    directory_tabs: Option<[usize; 2]>,
    blank: Option<BlankFocus>,
    search_return: Option<Box<SearchReturn>>,
    pub(super) locked: bool,
    pub(super) content: Content,
    pub(super) viewer: Option<Entity<Preview>>,
    source: Option<Source>,
    pending: Option<Task<()>>,
    last_change: Option<std::time::Instant>,
}

fn selection_delay(single: bool, since: Option<Duration>) -> u32 {
    if single && since.is_none_or(|d| d >= Duration::from_millis(150)) {
        16
    } else {
        80
    }
}

impl PaneState {
    pub(in crate::window) fn dismiss_on_tab_change(&mut self, tabs: [usize; 2]) -> bool {
        // 锁定期间也更新基准, 解锁时立即跟随当前选择, 不补执行之前的切换.
        let previous = self.directory_tabs.replace(tabs);
        !self.locked && previous.is_some_and(|old| old != tabs)
    }

    pub(super) fn origin(&self) -> Option<PaneId> {
        self.source
            .as_ref()
            .filter(|_| !matches!(self.content, Content::Empty))
            .map(|s| s.origin.0)
    }

    pub(super) fn current<'a>(&self, cx: &'a App) -> Option<&'a Entry> {
        if !matches!(self.content, Content::Single) {
            return None;
        }
        Some(self.viewer.as_ref()?.read(cx).pane_file())
    }

    fn clear(&mut self, win: &mut Window, cx: &mut Context<Workspace>) {
        self.locked = false;
        self.source = None;
        self.pending = None;
        if matches!(self.content, Content::Single)
            && let Some(viewer) = &self.viewer
        {
            viewer.update(cx, |v, _| v.cancel_pane(win));
            if matches!(viewer.read(cx).pane_origin(), Origin::Station(_)) {
                self.viewer = None;
            }
        }
        self.content = Content::Empty;
    }

    pub(in crate::window) fn release(&mut self, win: &mut Window, cx: &mut Context<Workspace>) {
        self.clear(win, cx);
        self.directory_tabs = None;
        self.blank = None;
        self.search_return = None;
        self.viewer = None;
    }
}

impl Workspace {
    pub(crate) fn pane_preview_item<'a>(&self, cx: &'a App) -> Option<&'a Preview> {
        self.preview_pane.current(cx)?;
        Some(self.preview_pane.viewer.as_ref()?.read(cx))
    }

    pub(crate) fn refresh_preview_folder(
        &self,
        path: &std::path::Path,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = &self.preview_pane.viewer
            && self.preview_pane.current(cx).is_some()
        {
            v.update(cx, |v, cx| v.refresh_folder(path, w, cx));
        }
    }

    pub(crate) fn keep_locked_preview(&self) -> bool {
        self.preview_pane.locked
    }

    pub(crate) fn step_preview_photo(
        &self,
        delta: isize,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.toolbar_settings.preview_pane.visible
            || !self.pane(self.file_target()).list_focus.is_focused(win)
            || !self
                .pane_preview_item(cx)
                .is_some_and(|v| v.follows_photo(self))
        {
            return false;
        }
        let Some(viewer) = self.preview_pane.viewer.as_ref() else {
            return false;
        };
        // 翻图会回写列表选择, 等当前 Workspace 借用结束再执行
        let viewer = viewer.downgrade();
        win.defer(cx, move |win, cx| {
            let _ = viewer.update(cx, |v, cx| v.browse(delta, true, win, cx));
        });
        true
    }

    pub(crate) fn accept_preview(
        &mut self,
        from: Origin,
        entry: Entry,
        from_window: Option<crate::preview::Bookmark>,
        confirmed: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> crate::preview::DockResult {
        use crate::preview::DockResult;
        if self.zip_pane_pending(cx)
            || self.privacy.active()
            || win.has_active_dialog(cx)
            || self.file_drag.is_some()
        {
            return DockResult::Unavailable;
        }
        let locked = self.preview_pane.locked;
        let station = matches!(from, Origin::Station(_));
        let origin = match &from {
            Origin::List(id, tab) => (*id, *tab),
            Origin::Station(_) => {
                if self.desktop.view.hide_collection || self.collection_busy() {
                    return DockResult::Unavailable;
                }
                let id = self.file_target();
                (id, self.pane(id).tab().id)
            }
        };
        let same = self.pane_preview_item(cx).is_some_and(|old| {
            same_file(old.pane_file(), &entry)
                && (old.pane_origin().same_source(&from)
                    || matches!(
                        (old.pane_origin(), &from),
                        (Origin::List(..), Origin::List(..))
                    ))
        });
        if locked && !same && !confirmed {
            return DockResult::Confirm;
        }
        let docking = from_window.is_some();
        let position = from_window.unwrap_or_default();
        let tab = self.pane(origin.0).tab();
        let live =
            tab.id == origin.1 && tab.navigation.pending().is_none() && tab.preview.is_none();
        #[cfg(windows)]
        let virtual_selected = tab
            .device()
            .and_then(|p| p.preview_object())
            .is_some_and(|x| position.device.as_ref() == Some(&x));
        #[cfg(not(windows))]
        let virtual_selected = false;
        let current = !station
            && live
            && self.file_target() == origin.0
            && (virtual_selected || tab.selection.single_path() == Some(entry.path.as_path()));
        if !station && !live && !same {
            return DockResult::Unavailable;
        }
        let hidden = if live { tab.sort.show_hidden } else { false };
        let source = Source {
            origin,
            root: tab.path().to_owned(),
            single: current.then(|| entry.path.clone()),
            hidden,
            listing: tab
                .listing
                .as_ref()
                .map(|l| Arc::downgrade(&l.snapshot))
                .unwrap_or_default(),
            // 停靠的条目与列表选择不同时, 解锁后必须重新跟随真实选择.
            selection: if current {
                Arc::downgrade(&tab.selection.snapshot())
            } else {
                Weak::new()
            },
        };
        self.preview_pane.clear(win, cx);
        self.preview_pane.blank = None;
        self.preview_pane.search_return = None;
        // 父列表已切到别处时不改其选择, 把送回的文件锁定, 避免下一帧被当前选择顶掉.
        self.preview_pane.locked = locked || !current;
        self.preview_pane.source = Some(source);
        self.toolbar_settings.preview_pane.visible = true;
        // 驿站快捷键也会打开窗格, 只有独立窗口成功停靠才更新默认方式
        if docking {
            self.preview_handle = None;
            self.desktop.preview.prefer_pane = true;
        }
        if self.preview_pane.viewer.is_none() {
            self.preview_pane.viewer = Some(self.new_pane_viewer(entry.clone(), win, cx));
        }
        if let Some(viewer) = &self.preview_pane.viewer {
            viewer.update(cx, |view, cx| {
                view.show_in_pane(from, entry, hidden, position, win, cx)
            });
            self.preview_pane.content = Content::Single;
        }
        if !station {
            self.pane(self.file_target()).list_focus.focus(win);
        }
        win.activate_window();
        self.remember(win);
        cx.notify();
        DockResult::Done
    }

    pub(crate) fn preview_list_press(&mut self, pane: PaneId, blank: bool) {
        self.preview_pane.blank = (blank
            && self.toolbar_settings.preview_pane.visible
            && !self.preview_pane.locked
            && self
                .preview_pane
                .source
                .as_ref()
                .is_some_and(|s| s.origin.0 != pane && s.single.is_some()))
        .then(|| BlankFocus::capture(pane, self.pane(pane).tab()));
    }

    pub(in crate::window) fn sync_preview_pane(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.zip_pane_pending(cx) {
            if !self.preview_pane.locked
                && self.file_drag.is_none()
                && let Some(viewer) = self.preview_pane.viewer.as_ref()
                && !viewer.read(cx).zip_locked()
            {
                let id = self.file_target();
                let tab = self.pane(id).tab();
                let selected = tab.visible_selection().snapshot();
                let stamp = Arc::downgrade(&selected);
                let changed = self
                    .preview_pane
                    .source
                    .as_ref()
                    .is_some_and(|s| !s.belongs_to(id, tab))
                    || !selected.is_empty()
                        && (selected.len() != 1
                            || !selected.contains(&viewer.read(cx).pane_file().path));
                if !changed {
                    self.preview_pane.zip_prompted = None;
                } else if !self
                    .preview_pane
                    .zip_prompted
                    .as_ref()
                    .is_some_and(|(p, t, s)| *p == id && *t == tab.id && s.ptr_eq(&stamp))
                {
                    self.preview_pane.zip_prompted = Some((id, tab.id, stamp));
                    self.protect_zip_pane(win, cx, crate::preview::ZipLeave::Follow);
                }
            }
            return;
        }
        self.preview_pane.zip_prompted = None;
        if let Some(viewer) = &self.preview_pane.viewer {
            let single = matches!(self.preview_pane.content, Content::Single);
            viewer.update(cx, |v, cx| {
                v.pane_preferences(self, single, win, cx);
                v.hover_folder(self.preview_drag_path(), cx);
            });
        }
        if self.preview_pane.locked || self.file_drag.is_some() {
            return;
        }
        if self.preview_pane.search_return.as_ref().is_some_and(|s| {
            !s.source
                .belongs_to(self.active, self.pane(self.active).tab())
        }) {
            self.preview_pane.search_return = None;
        }
        let target = self.file_target();
        let results = self.pane(PaneId::Results);
        let old = self.preview_pane.source.as_ref();
        // 先分清搜索框焦点和实际选中的结果, 再判断空白点击是否仍有效.
        let candidate = preview_target(
            target,
            self.active,
            results.tab(),
            target == PaneId::Results && results.filter.read(cx).focus_handle(cx).is_focused(win),
            old,
        );
        let held = self
            .preview_pane
            .blank
            .as_ref()
            .filter(|focus| {
                focus.applies(candidate, self.pane(candidate).tab())
                    || (target == PaneId::Results && focus.applies(target, self.pane(target).tab()))
            })
            .and(self.preview_pane.source.as_ref())
            .filter(|s| {
                s.origin.0 != PaneId::Results || (self.tools.visible && self.tools.results())
            })
            .filter(|s| s.origin.0 == PaneId::Results || self.dual)
            .filter(|s| s.belongs_to(s.origin.0, self.pane(s.origin.0).tab()))
            .map(|s| s.origin.0);
        if held.is_none() {
            self.preview_pane.blank = None;
        }
        let id = held.unwrap_or(candidate);
        let tab = self.pane(id).tab();
        #[cfg(windows)]
        if let Some(page) = tab.device() {
            use xfm_filesystem::virtual_file::VirtualFile;
            let Some(device) = page.preview_object() else {
                if page.depth() < 2 && old.is_some_and(|s| s.origin.0 == id) {
                    self.preview_pane.clear(win, cx)
                }
                return;
            };
            let file = device.descriptor();
            if old.is_some_and(|s| s.origin == (id, tab.id))
                && self
                    .preview_pane
                    .current(cx)
                    .is_some_and(|e| same_file(e, &file))
            {
                return;
            }
            let pos = crate::preview::Bookmark::for_device(device);
            // 跟随选择时保留原焦点, 仅显式停靠才激活主窗口.
            let hidden = tab.sort.show_hidden;
            let from = Origin::List(id, tab.id);
            let source = Source {
                origin: (id, tab.id),
                root: tab.path().to_owned(),
                single: Some(file.path.clone()),
                listing: Weak::new(),
                selection: Weak::new(),
                hidden,
            };
            self.preview_pane.clear(win, cx);
            self.preview_pane.source = Some(source);
            if self.preview_pane.viewer.is_none() {
                self.preview_pane.viewer = Some(self.new_pane_viewer(file.clone(), win, cx));
            }
            if let Some(viewer) = &self.preview_pane.viewer {
                viewer.update(cx, |v, cx| v.show_in_pane(from, file, hidden, pos, win, cx));
                self.preview_pane.content = Content::Single;
            }
            return;
        }
        let saved = self.preview_pane.search_return.as_deref();
        let Some(list) = tab.preview_listing().filter(|_| !tab.computer()) else {
            if self.preview_pane.source.is_some() {
                self.preview_pane.clear(win, cx);
            }
            self.preview_pane.search_return = None;
            return;
        };

        let previous = old
            .filter(|s| s.belongs_to(id, tab))
            .or_else(|| saved.map(|s| &s.source).filter(|s| s.belongs_to(id, tab)));
        let (next, paths) = match follow(id, tab, list, previous) {
            Follow::Keep => return,
            Follow::Clear => {
                if old.is_some() {
                    self.preview_pane.clear(win, cx);
                }
                if id != PaneId::Results {
                    self.preview_pane.search_return = None;
                }
                return;
            }
            Follow::Check(next, paths) => (next, paths),
        };
        // 列表刷新时, 如果仍是同一个文件, 保留画面直到后台检查完新元数据.
        let retain = self
            .pane_preview_item(cx)
            .is_some_and(|v| matches!(v.pane_origin(), Origin::List(..)))
            && old.is_some_and(|s| s.belongs_to(id, tab))
            && self
                .preview_pane
                .current(cx)
                .is_some_and(|entry| paths.len() == 1 && paths.contains(&entry.path));
        let list = list.clone();
        // 只保存搜索所暂时替代的一个本地列表位置. 不保留控制器,文件句柄或解码后的内容.
        if id == PaneId::Results
            && let Some(source) = old.filter(|s| s.origin.0 == self.active && s.single.is_some())
            && let Some(v) = self.pane_preview_item(cx)
            && matches!(v.pane_origin(), Origin::List(..))
            && source.single.as_ref() == Some(&v.pane_file().path)
            && v.pane_file().kind == Kind::File
        {
            let mut source = source.clone();
            // 返回时重新核对条目, 即使同一目录的选择集引用未变也不能直接复用结果视图.
            source.listing = Weak::new();
            source.selection = Weak::new();
            self.preview_pane.search_return = Some(Box::new(SearchReturn {
                source,
                file: v.pane_file().clone(),
                position: v.reading_position(),
            }));
        }
        if !retain {
            self.preview_pane.clear(win, cx);
            self.preview_pane.content = Content::Waiting;
        }
        self.preview_pane.source = Some(next);
        let now = std::time::Instant::now();
        let since = self
            .preview_pane
            .last_change
            .replace(now)
            .map(|prev| now.duration_since(prev));
        let delay = selection_delay(paths.len() == 1 && !retain, since);
        let wait = cx
            .background_executor()
            .timer(Duration::from_millis(delay.into()));
        // 替换 Task 会取消等待和旧的回填. 只在停下后查找行或统计多选, 不在绘制路径遍历大目录.
        self.preview_pane.pending = Some(cx.spawn_in(win, async move |weak, cx| {
            wait.await;
            let resolved = cx
                .background_spawn(async move { resolve(&list, &paths) })
                .await;
            let _ = weak.update_in(cx, |this, win, cx| {
                if this.privacy.active() || !this.toolbar_settings.preview_pane.visible {
                    return;
                }
                // 解析选择期间用户可能已经在原预览上开始编辑
                if this.zip_pane_pending(cx) {
                    this.preview_pane.source = None;
                    return;
                }
                this.finish_pane_selection(resolved, delay, win, cx);
                cx.notify();
            });
        }));
    }

    fn finish_pane_selection(
        &mut self,
        resolved: Resolved,
        waited: u32,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = &self.preview_pane.source else {
            return;
        };
        let (origin, hidden) = (source.origin, source.hidden);
        let returning = if origin.0 != PaneId::Results {
            self.preview_pane.search_return.take()
        } else {
            None
        };
        match resolved {
            Resolved::Empty => {
                // 保留已检查的快照标识, 避免列表尚未同步时每帧重新安排查找.
                let mut source = self.preview_pane.source.take();
                if let Some(s) = &mut source {
                    s.single = None;
                }
                self.preview_pane.clear(win, cx);
                self.preview_pane.source = source;
            }
            Resolved::Many(stats) => {
                self.preview_pane.content = Content::Many(stats);
            }
            Resolved::One(file) => {
                if self.preview_pane.current(cx).is_some_and(|prev| {
                    same_file(prev, &file)
                        // 本地分块阅读器自行核对追加,重写和轮转. 列表刷新不能将它重置到第一行.
                        || (prev.path == file.path && prev.kind == file.kind && !file.symlink
                            && prev.details.attributes() == file.details.attributes()
                            && self.pane_preview_item(cx).is_some_and(|v| v.live_text()))
                }) {
                    return;
                }
                if self.preview_pane.viewer.is_none() {
                    self.preview_pane.viewer = Some(self.new_pane_viewer((*file).clone(), win, cx));
                }
                if let Some(viewer) = &self.preview_pane.viewer {
                    let from = Origin::List(origin.0, origin.1);
                    // 共享目录首次读取后可能收到同一选择的新元数据. 沿用阅读位置,
                    // 手动授权随原目录 ID 一同校验, 不给同名替换的目录自动授权.
                    let mut position = self
                        .pane_preview_item(cx)
                        .filter(|v| {
                            file.kind == Kind::Directory
                                && !file.symlink
                                && v.pane_file().kind == Kind::Directory
                                && v.pane_file().path == file.path
                                && v.pane_origin().same_source(&from)
                        })
                        .map(|v| v.bookmark())
                        .or_else(|| {
                            returning
                                .filter(|saved| {
                                    saved.source.origin == origin && same_file(&saved.file, &file)
                                })
                                .map(|s| s.position)
                        })
                        .unwrap_or_default();
                    position.waited = waited;
                    viewer.update(cx, |v, cx| {
                        v.show_in_pane(from, *file, hidden, position, win, cx)
                    });
                    self.preview_pane.content = Content::Single;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::{Directory, SelectionMode};

    #[test]
    fn isolated_selections_start_early_bursts_and_totals_wait() {
        assert_eq!(selection_delay(true, None), 16);
        assert_eq!(selection_delay(true, Some(Duration::from_millis(49))), 80);
        assert_eq!(selection_delay(false, None), 80);
        assert_eq!(selection_delay(true, Some(Duration::from_millis(200))), 16);
    }

    fn file(name: &str, bytes: Option<u64>) -> Entry {
        Entry {
            path: name.into(),
            label: Default::default(),
            kind: Kind::File,
            size: bytes,
            details: Default::default(),
            symlink: false,
            hidden: false,
            modified: None,
        }
    }

    #[test]
    fn only_unlocked_directory_tab_changes_close_the_pane() {
        let mut pane = PaneState::default();
        // 每栏的标签编号各自独立, 目录和当前焦点不参与判断.
        assert!(!pane.dismiss_on_tab_change([1, 1]));
        assert!(!pane.dismiss_on_tab_change([1, 1]));
        assert!(pane.dismiss_on_tab_change([2, 1]));
        assert!(pane.dismiss_on_tab_change([2, 3]));
        pane.locked = true;
        assert!(!pane.dismiss_on_tab_change([4, 3]));
        assert!(!pane.dismiss_on_tab_change([4, 5]));
        pane.locked = false;
        assert!(!pane.dismiss_on_tab_change([4, 5]));
        assert!(pane.dismiss_on_tab_change([1, 5]));
    }

    #[test]
    fn multi_counts_only_visible_selected_items_and_known_file_bytes() {
        let mut dir = file("folder", Some(20));
        dir.kind = Kind::Directory;
        let list = Listing::new(
            Directory {
                entries: vec![
                    dir,
                    file("file", Some(30)),
                    file("unknown", None),
                    file("skip", Some(90)),
                ]
                .into(),
                skipped: 0,
            },
            Default::default(),
        );
        let mut paths = HashSet::from([PathBuf::from("folder"), "file".into(), "unknown".into()]);
        let Resolved::Many(count) = resolve(&list, &paths) else {
            panic!()
        };
        assert_eq!(
            count,
            Totals {
                files: 2,
                folders: 1,
                bytes: Some(30)
            }
        );
        paths.remove(Path::new("file"));
        let Resolved::Many(count) = resolve(&list, &paths) else {
            panic!()
        };
        assert_eq!(count.bytes, None);
        paths.insert("removed".into());
        assert!(matches!(resolve(&list, &paths), Resolved::Empty));
    }

    fn pair() -> Listing {
        Listing::new(
            Directory {
                entries: vec![file("a", Some(2)), file("b", Some(3))].into(),
                skipped: 0,
            },
            Default::default(),
        )
    }

    fn selected(id: PaneId) -> (DirectoryTab, Source) {
        let list = pair();
        let mut tab = DirectoryTab::new(10, "folder".into());
        tab.selection
            .select(list.paths(), 0, SelectionMode::Replace);
        let Follow::Check(source, _) = follow(id, &tab, &list, None) else {
            panic!()
        };
        tab.listing = Some(list);
        (tab, source)
    }

    #[test]
    fn first_visible_page_uses_its_own_selection_and_skips_stale_navigation() {
        let (mut tab, old) = selected(PaneId::Left);
        tab.navigation
            .begin(xfm_core::Intent::Open("next".into()))
            .unwrap();
        assert!(tab.preview_listing().is_none());
        let first = pair();
        let entry = first.entry(1).unwrap().path.clone();
        tab.preview = Some(first.into());
        tab.select_initial(&entry, SelectionMode::Replace);
        let list = tab.preview_listing().unwrap();
        let Follow::Check(source, paths) = follow(PaneId::Left, &tab, list, Some(&old)) else {
            panic!()
        };
        assert!(paths.contains(&entry));
        assert_eq!(source.root, std::path::Path::new("next"));
        assert!(matches!(resolve(list,&paths), Resolved::One(file) if file.path == entry));
        assert_eq!(tab.selection_count(), 0);
    }

    #[test]
    fn navigation_and_equal_length_selections_invalidate_the_source() {
        use PaneId::{Left, Results};
        let (mut tab, old) = selected(Left);
        let list = tab.listing.as_ref().unwrap();
        assert!(matches!(follow(Left, &tab, list, Some(&old)), Follow::Keep));
        assert!(matches!(
            follow(Results, &tab, list, Some(&old)),
            Follow::Check(..)
        ));
        tab.id += 1;
        assert!(matches!(
            follow(Left, &tab, list, Some(&old)),
            Follow::Check(..)
        ));
        tab.id -= 1;
        tab.selection
            .select(list.paths(), 1, SelectionMode::Replace);
        let Follow::Check(new, _) = follow(Left, &tab, list, Some(&old)) else {
            panic!()
        };
        assert_eq!(new.single.as_deref(), Some(Path::new("b")));
    }

    #[test]
    fn blank_click_keeps_one_preview_without_restoring_the_file_selection() {
        use PaneId::{Left, Right};
        let (mut tab, old) = selected(Right);
        let list = tab.listing.as_ref().unwrap();
        tab.selection.clear();
        assert!(matches!(
            follow(Right, &tab, list, Some(&old)),
            Follow::Keep
        ));
        assert!(tab.selection.is_empty());
        assert!(matches!(
            follow(Left, &tab, list, Some(&old)),
            Follow::Clear
        ));
        tab.sort.show_hidden = !tab.sort.show_hidden;
        assert!(matches!(
            follow(Right, &tab, list, Some(&old)),
            Follow::Clear
        ));
        tab.sort.show_hidden = old.hidden;
        tab.id += 1;
        assert!(matches!(
            follow(Right, &tab, list, Some(&old)),
            Follow::Clear
        ));
        tab.id -= 1;
        tab.navigation = Navigation::new("other".into());
        assert!(matches!(
            follow(Right, &tab, list, Some(&old)),
            Follow::Clear
        ));
    }

    #[test]
    fn blank_focus_does_not_replay_another_tabs_previous_selection() {
        use PaneId::{Left, Right};
        for (from, to) in [(Left, Right), (Right, Left)] {
            let (mut target, _) = selected(to);
            let (source, old) = selected(from);
            let hold = BlankFocus::capture(to, &target);
            // 按下, 释放, 再次明确选择. 即使重选同一路径也要解除保持.
            assert!(hold.applies(to, &target));
            assert!(!hold.applies(from, &source));
            target.selection.clear();
            assert!(hold.applies(to, &target));
            assert!(matches!(
                follow(from, &source, source.listing.as_ref().unwrap(), Some(&old)),
                Follow::Keep
            ));
            target.selection.select(
                target.listing.as_ref().unwrap().paths(),
                0,
                SelectionMode::Replace,
            );
            assert!(!hold.applies(to, &target));
            target.selection.clear();
            target.id += 1;
            assert!(!hold.applies(to, &target));
        }
    }

    #[test]
    fn clearing_a_multi_selection_never_leaves_outdated_totals() {
        let (mut tab, old) = selected(PaneId::Left);
        let list = tab.listing.as_ref().unwrap();
        tab.selection.select(list.paths(), 1, SelectionMode::Toggle);
        let Follow::Check(next, _) = follow(PaneId::Left, &tab, list, Some(&old)) else {
            panic!()
        };
        tab.selection.clear();
        assert!(matches!(
            follow(PaneId::Left, &tab, list, Some(&next)),
            Follow::Clear
        ));
    }

    #[test]
    fn held_item_is_revalidated_on_refresh_and_forgotten_if_removed() {
        let (mut tab, old) = selected(PaneId::Left);
        tab.selection.clear();
        let refreshed = pair();
        let Follow::Check(next, paths) = follow(PaneId::Left, &tab, &refreshed, Some(&old)) else {
            panic!()
        };
        assert!(matches!(resolve(&refreshed, &paths), Resolved::One(f) if f.name() == "a"));
        assert!(matches!(
            follow(PaneId::Left, &tab, &refreshed, Some(&next)),
            Follow::Keep
        ));
        let mut removed = pair();
        removed.order = [1].into();
        let Follow::Check(_, paths) = follow(PaneId::Left, &tab, &removed, Some(&next)) else {
            panic!()
        };
        assert!(matches!(resolve(&removed, &paths), Resolved::Empty));
    }

    #[test]
    fn blank_focus_survives_search_focus_until_a_result_is_selected() {
        use PaneId::{Left, Results, Right};
        let (mut clicked, _) = selected(Left);
        let focus = BlankFocus::capture(Left, &clicked);
        clicked.selection.clear();
        let (_, shown) = selected(Right);
        let (mut results, _) = selected(Results);
        let active =
            |tab: &DirectoryTab, editing| preview_target(Results, Left, tab, editing, Some(&shown));
        assert!(focus.applies(active(&results, true), &clicked));
        assert_eq!(active(&results, false), Results);
        results.selection.clear();
        assert!(focus.applies(active(&results, false), &clicked));
    }

    #[test]
    fn separate_search_follows_the_file_until_a_result_is_selected() {
        use PaneId::{Results, Right};
        let (_, main) = selected(Right);
        let (mut tab, found) = selected(Results);
        let target = |tab: &DirectoryTab, editing, source: Option<&Source>| {
            preview_target(Results, Right, tab, editing, source)
        };
        assert_eq!(target(&tab, true, Some(&main)), Right);
        assert_eq!(target(&tab, false, Some(&main)), Results);
        tab.selection.clear();
        assert_eq!(target(&tab, true, Some(&main)), Right);
        assert_eq!(target(&tab, false, Some(&main)), Right);
        assert_eq!(target(&tab, false, Some(&found)), Results);
        tab.listing = None;
        assert_eq!(target(&tab, true, Some(&found)), Right);
    }

    #[test]
    fn same_name_with_changed_metadata_is_reloaded() {
        let original = file("note", Some(12));
        let mut next = original.clone();
        next.details.accessed = Some(std::time::UNIX_EPOCH);
        assert!(same_file(&original, &next));
        next.modified = Some(std::time::UNIX_EPOCH);
        assert!(!same_file(&original, &next));
        next.modified = None;
        next.size = Some(16);
        assert!(!same_file(&original, &next));
    }
}
