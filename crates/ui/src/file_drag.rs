use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    Bounds, Context, Corner, IntoElement, Pixels, Point, Window, anchored, div, point, prelude::*,
    px,
};
use xfm_core::{Entry, Kind};
use xfm_filesystem::Operation;

use crate::{
    operations::{transfer_directory, transfer_root},
    tab::DirectoryTab,
    theme,
    window::{PaneId, Workspace},
};

pub type ListBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

mod application;
mod intent;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
mod preview_folder;
mod tabs;

#[cfg(windows)]
#[derive(Clone, Copy)]
enum DropTarget {
    Zip(u64),
    Collection,
    Favorites,
    Terminal(usize),
    Pane(PaneId, usize),
    Tab(PaneId, usize),
}

#[cfg(windows)]
impl DropTarget {
    fn offer(
        self,
        event: xfm_platform::DropEvent,
        submit: impl FnOnce(xfm_platform::DropFiles) -> bool,
    ) -> bool {
        if !matches!(self, Self::Pane(..) | Self::Tab(..))
            && event.kind() != xfm_platform::DropKind::Paths
        {
            return false;
        }
        match event {
            xfm_platform::DropEvent::Leave(_) | xfm_platform::DropEvent::Rejected(..) => false,
            xfm_platform::DropEvent::Hover(_) => true,
            xfm_platform::DropEvent::Drop(files) => submit(files),
        }
    }
}

#[cfg(windows)]
pub(crate) fn setup_window(window: &Window, platform: &dyn xfm_platform::Platform) {
    if let Some(handle) = crate::title_bar::native_handle(window)
        && let Err(error) = platform.disable_native_file_drop(handle)
    {
        eprintln!("无法注销默认文件拖放接收器: {error}");
    }
}

#[cfg(windows)]
type ZipBounds = Rc<Cell<Option<(u64, Bounds<Pixels>)>>>;

#[cfg(windows)]
#[derive(Default)]
pub(crate) struct DropState {
    hover: Option<(PaneId, Option<usize>)>,
    tabs: Rc<std::cell::RefCell<[tabs::ShellTabs; 2]>>,
    directories: Rc<std::cell::RefCell<[Option<PathBuf>; 2]>>,
    pub(crate) zip: ZipBounds,
    scale: Rc<Cell<f32>>,
    targets: Rc<Cell<[Option<usize>; 2]>>,
}

#[cfg(windows)]
fn incoming_copy(sources: Vec<PathBuf>, parent: PathBuf) -> Option<Operation> {
    use std::path::{Component, Prefix};

    // Shell 可能去掉扩展路径前缀.仅对齐盘符和 UNC 前缀, 保留大小写敏感目录的区别.
    fn prefix(p: Prefix<'_>) -> Prefix<'_> {
        match p {
            Prefix::VerbatimDisk(drive) => Prefix::Disk(drive),
            Prefix::VerbatimUNC(host, share) => Prefix::UNC(host, share),
            other => other,
        }
    }

    fn same_path(a: &Path, b: &Path) -> bool {
        if !a.is_absolute() || !b.is_absolute() {
            return false;
        }
        let mut a = a.components();
        let mut b = b.components();
        let (Some(Component::Prefix(x)), Some(Component::Prefix(y))) = (a.next(), b.next()) else {
            return false;
        };
        // 扩展 UNC 共享根没有尾部分隔符时不会产生 RootDir.
        let name = |c: &Component<'_>| *c != Component::RootDir;
        prefix(x.kind()) == prefix(y.kind()) && a.filter(name).eq(b.filter(name))
    }

    // 拖出窗口又折返松手会收到新的 OLE Drop.整批放回原处时不入队,
    // 混合来源按原样交给复制任务检查, 不擅自跳过任一项.
    if sources.iter().all(|source| {
        source.parent().is_some_and(|dir| same_path(dir, &parent)) || same_path(source, &parent)
    }) {
        return None;
    }
    Some(Operation::Copy { sources, parent })
}

#[cfg(windows)]
impl Workspace {
    pub(crate) fn sync_drop_state(&self, window: &Window, available: bool) {
        #[cfg(windows)]
        if !available || !self.tools.visible || self.tools.terminal().is_none() {
            self.consoles.target.set(None);
        }
        if !available
            || self.desktop.view.hide_collection
            || self.desktop.quick_tools.footer.collection == xfm_core::FooterStyle::Hidden
        {
            self.collection.button.set(None);
        }
        if !available
            || !(self.station_tab().is_some()
                || self.collection_in_sidebar()
                || self.tools.collection() && self.tools.visible)
        {
            self.collection.panel.set(None);
        }
        if !available {
            for footer in &self.footer_bounds {
                footer.set(None);
            }
        }
        *self.incoming.directories.borrow_mut() =
            [PaneId::Left, PaneId::Right].map(|id| Some(self.pane(id).tab().path().to_owned()));
        self.incoming.zip.set(None);
        self.incoming.scale.set(window.scale_factor());
        let enabled = available && !self.tools.maximized && self.operations.can_transfer();
        for id in [PaneId::Left, PaneId::Right] {
            self.incoming.tabs.borrow_mut()[id.index()].sync(
                if enabled && (self.dual_visible() || id == self.active) {
                    &self.pane(id).tabs
                } else {
                    &[]
                },
            );
        }
        self.incoming
            .targets
            .set([PaneId::Left, PaneId::Right].map(|id| {
                let tab = self.pane(id).tab();
                (enabled
                    && (self.dual_visible() || id == self.active)
                    && (tab.listing.is_some() || tab.device().is_some() || self.accepts_upload(id))
                    && tab.preview.is_none()
                    && tab.navigation.pending().is_none())
                .then_some(tab.id)
            }));
    }

    pub(crate) fn receive_files(&self, window: &Window, cx: &mut Context<Self>) {
        let Some(handle) = crate::title_bar::native_handle(window) else {
            return;
        };
        let bounds = self.list_bounds.clone();
        let footers = self.footer_bounds.clone();
        let directories = self.incoming.directories.clone();
        let tabs = self.incoming.tabs.clone();
        let strips = self.tab_targets.clone();
        let hovered_tab = std::cell::RefCell::new(None::<Location>);
        let (highlight, hover) = async_channel::bounded(1);
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(id) = hover.recv().await {
                if weak
                    .update_in(cx, |ws, _, cx| {
                        if ws.incoming.hover != id {
                            ws.incoming.hover = id;
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let targets = self.incoming.targets.clone();
        let zip = self.incoming.zip.clone();
        let scale = self.incoming.scale.clone();
        #[cfg(windows)]
        let terminal = self.consoles.target.clone();
        let favorites = self.favorite_bounds.clone();
        let collection = [
            self.collection.panel.clone(),
            self.collection.button.clone(),
        ];
        let (tx, rx) = async_channel::bounded(1);
        // OLE 回调可能嵌套消息循环,只读最近一次布局,退出回调后再访问 GPUI.
        let receive = Box::new(move |x: i32, y: i32, event: xfm_platform::DropEvent| {
            let pos = point(px(x as f32 / scale.get()), px(y as f32 / scale.get()));
            let over = [PaneId::Left, PaneId::Right].into_iter().find(|id| {
                targets.get()[id.index()].is_some()
                    && footers[id.index()].get().is_some_and(|b| b.contains(&pos))
            });
            if matches!(event, xfm_platform::DropEvent::Leave(_)) {
                hovered_tab.take();
                let _ = highlight.force_send(None);
                return false;
            }
            let tab_hit = [PaneId::Left, PaneId::Right].into_iter().find_map(|pane| {
                let tab = strips[pane.index()].try_borrow().ok()?.tab_at(pos)?;
                let path = tabs.try_borrow().ok()?[pane.index()].path(tab)?.to_owned();
                Some(Location { pane, tab, path })
            });
            let hovering = matches!(event, xfm_platform::DropEvent::Hover(_));
            let _ = highlight.force_send(if hovering {
                tab_hit
                    .as_ref()
                    .map(|t| (t.pane, Some(t.tab)))
                    .or_else(|| over.map(|id| (id, None)))
            } else {
                None
            });
            // 读取虚拟文件时系统可能嵌套处理窗口消息. 不把原目标改投到新标签或列表
            if hovering {
                hovered_tab.replace(tab_hit.clone());
            } else if matches!(event, xfm_platform::DropEvent::Drop(_))
                && hovered_tab.take() != tab_hit
            {
                return false;
            }
            let target = if let Some((s, b)) = zip.get()
                && b.contains(&pos)
            {
                DropTarget::Zip(s)
            } else if favorites.get().is_some_and(|b| b.contains(&pos)) {
                DropTarget::Favorites
            } else if collection
                .iter()
                .any(|target| target.get().is_some_and(|b| b.contains(&pos)))
            {
                DropTarget::Collection
            } else if let Some((id, b)) = terminal.get()
                && b.contains(&pos)
            {
                DropTarget::Terminal(id)
            } else if let Some(t) = &tab_hit {
                DropTarget::Tab(t.pane, t.tab)
            } else if let Some(target) =
                [PaneId::Left, PaneId::Right].into_iter().find_map(|pane| {
                    let tab = targets.get()[pane.index()]?;
                    (bounds[pane.index()].get().is_some_and(|b| b.contains(&pos))
                        || footers[pane.index()]
                            .get()
                            .is_some_and(|b| b.contains(&pos)))
                    .then_some(DropTarget::Pane(pane, tab))
                })
            {
                target
            } else {
                return false;
            };
            if let xfm_platform::DropEvent::Rejected(_, why) = event {
                let _ = tx.try_send((target, pos, None, Err(why)));
                return false;
            }
            target.offer(event, |files| {
                tx.try_send((
                    target,
                    pos,
                    tab_hit
                        .map(|t| t.path)
                        .or_else(|| over.and_then(|id| directories.borrow()[id.index()].clone())),
                    Ok(files),
                ))
                .is_ok()
            })
        });
        if let Err(error) = self.browser.platform.receive_files(handle, receive) {
            eprintln!("无法注册文件拖入: {error}");
            return;
        }
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok((target, pos, directory, sources)) = rx.recv().await {
                if weak
                    .update_in(cx, |this, window, cx| {
                        use gpui_component::WindowExt;
                        #[cfg(windows)]
                        if this.privacy.active() {
                            return;
                        }
                        let sources = match sources {
                            Ok(files) => files,
                            Err(reason) => {
                                use xfm_platform::DropFailure::*;
                                this.shell_menu_feedback(
                                    xfm_core::tr(match reason {
                                        Invalid => "拖入内容不完整或格式不受支持",
                                        Depth => "虚拟文件目录层级过深",
                                        Limit => "虚拟文件超过 4096 项或 1 GiB, 请分批拖入",
                                        Storage => "无法暂存拖入内容, 请检查临时目录和磁盘空间",
                                        Timeout => "拖入来源响应超时, 请先保存到本地",
                                    }),
                                    cx,
                                );
                                return;
                            }
                        };
                        let (pane, tab_id) = match target {
                            DropTarget::Zip(serial) => {
                                if let xfm_platform::DropFiles::Paths(sources) = sources
                                    && !window.has_active_dialog(cx)
                                {
                                    this.import_zip_pane(pos, serial, sources, window, cx)
                                }
                                return;
                            }
                            DropTarget::Favorites => {
                                if let xfm_platform::DropFiles::Paths(sources) = sources
                                    && this.over_favorites(pos)
                                {
                                    this.favorite_external(sources, window, cx);
                                }
                                return;
                            }
                            DropTarget::Collection => {
                                if let xfm_platform::DropFiles::Paths(sources) = sources
                                    && this.over_collection(pos)
                                    && !window.has_active_dialog(cx)
                                {
                                    this.collect_paths(sources, window, cx);
                                }
                                return;
                            }
                            DropTarget::Terminal(id) => {
                                if let xfm_platform::DropFiles::Paths(sources) = sources
                                    && this.tools.visible
                                    && this.tools.terminal() == Some(id)
                                    && !window.has_active_dialog(cx)
                                {
                                    this.insert_paths(&sources, window, cx);
                                }
                                return;
                            }
                            DropTarget::Pane(pane, tab) => (pane, tab),
                            DropTarget::Tab(pane, tab) => {
                                let Some(parent) = this.folder_tab_at(pos).filter(|t| {
                                    t.pane == pane
                                        && t.tab == tab
                                        && Some(&t.path) == directory.as_ref()
                                        && this.operations.can_transfer()
                                        && !window.has_active_dialog(cx)
                                }) else {
                                    this.shell_menu_feedback(
                                        xfm_core::tr("目标已改变或有操作正在执行, 未复制"),
                                        cx,
                                    );
                                    return;
                                };
                                this.receive_into_directory(sources, parent.path, None, window, cx);
                                return;
                            }
                        };
                        let tab = this.pane(pane).tab();
                        if tab.id != tab_id
                            || directory.as_ref().is_some_and(|dir| {
                                dir != tab.path() || !this.over_footer(pane, pos)
                            })
                            || !this.operations.can_transfer()
                            || window.has_active_dialog(cx)
                            || (this.drag_location(pane).is_none()
                                && tab.device().is_none()
                                && !this.accepts_upload(pane))
                        {
                            this.shell_menu_feedback(
                                xfm_core::tr("目标已改变或有操作正在执行, 未复制"),
                                cx,
                            );
                            return;
                        }
                        if this.accepts_upload(pane) {
                            if let xfm_platform::DropFiles::Paths(paths) = sources {
                                this.upload_objects(pane, paths, window, cx)
                            }
                            return;
                        }
                        if let Some(page) = tab.device() {
                            let Some(bounds) = this.list_bounds[pane.index()]
                                .get()
                                .filter(|b| b.contains(&pos))
                            else {
                                return;
                            };
                            let row = Some(
                                (f32::from(pos.y - bounds.top() - page.device_offset())
                                    / f32::from(theme::ROW))
                                .floor() as usize,
                            );
                            let Some(target) = page.destination(row) else {
                                this.shell_menu_feedback(xfm_core::tr("无法向此位置拖入文件"), cx);
                                return;
                            };
                            this.activate_pane(pane, window, cx);
                            match sources {
                                xfm_platform::DropFiles::Virtual(source) => {
                                    this.virtual_upload(source, pane, row, window, cx)
                                }
                                xfm_platform::DropFiles::Paths(paths) => {
                                    this.device_upload(target, paths, window, cx)
                                }
                                xfm_platform::DropFiles::Device(req) => {
                                    this.receive_shell(req, Err((pane, row)), window, cx)
                                }
                            }
                            return;
                        }
                        if let Some(app) = this.app_at(pane, pos)
                            && let xfm_platform::DropFiles::Paths(paths) = sources
                        {
                            this.offer_application(
                                app,
                                paths,
                                application::Origin::ExternalCopy,
                                window,
                                cx,
                            );
                            return;
                        }
                        let Some(parent) = this.folder_at(pane, pos) else {
                            this.shell_menu_feedback(xfm_core::tr("无法向此位置拖入文件"), cx);
                            return;
                        };
                        this.receive_into_directory(sources, parent, Some(pane), window, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn receive_into_directory(
        &mut self,
        sources: xfm_platform::DropFiles,
        parent: PathBuf,
        activate: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sources = match sources {
            xfm_platform::DropFiles::Virtual(source) => {
                self.queue_device(
                    xfm_filesystem::PortableCopy::virtual_files(source, parent),
                    window,
                    cx,
                );
                return;
            }
            xfm_platform::DropFiles::Paths(paths) => paths,
            xfm_platform::DropFiles::Device(req) => {
                self.receive_shell(req, Ok(parent), window, cx);
                return;
            }
        };
        let Some(copy) = incoming_copy(sources, parent) else {
            return;
        };
        if let Some(pane) = activate {
            self.activate_pane(pane, window, cx);
        }
        self.start_file_task(copy, xfm_core::tr("拖入复制").into(), window, cx);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Location {
    pane: PaneId,
    tab: usize,
    path: PathBuf,
}

pub struct FileDrag {
    pub(crate) right: bool,
    source: Location,
    file: Entry,
    target: Location,
    origin: Point<Pixels>,
    active: Option<ActiveDrag>,
}

// 同目录刷新和首屏读取期间允许预览, 但不能因此启动文件拖放
pub(crate) struct PreviewPress {
    source: Location,
    path: PathBuf,
    origin: Point<Pixels>,
    alternate: Option<bool>,
}

impl PreviewPress {
    pub(crate) fn new(
        pane: PaneId,
        tab: &DirectoryTab,
        path: &Path,
        origin: Point<Pixels>,
    ) -> Self {
        Self {
            source: Location {
                pane,
                tab: tab.id,
                path: tab.preview_root().to_owned(),
            },
            path: path.to_owned(),
            origin,
            alternate: None,
        }
    }

    fn matches(&self, pane: PaneId, tab: &DirectoryTab) -> bool {
        self.source.pane == pane
            && self.source.tab == tab.id
            && self.source.path == tab.preview_root()
            && tab.visible_selection().contains(&self.path)
            && tab
                .preview_listing()
                .is_some_and(|list| list.row_for(&self.path).is_some())
    }
}

fn crossed_drag_threshold(origin: Point<Pixels>, cursor: Point<Pixels>) -> bool {
    (cursor.x - origin.x).abs() >= px(5.) || (cursor.y - origin.y).abs() >= px(5.)
}

const PREVIEW_LIMIT: usize = 8;
const PREVIEW_ROW: Pixels = px(21.);
const PREVIEW_WIDTH: Pixels = px(320.);
const POINTER_GAP: Pixels = px(16.);

struct ActiveDrag {
    cursor: Point<Pixels>,
    paths: Arc<Vec<PathBuf>>,
    hover: Option<intent::Hover>,
    folder: Option<crate::preview::FolderTarget>,
    tabs: tabs::DragTabs,
    #[cfg(target_os = "macos")]
    directories: Vec<bool>,
    files: Vec<bool>,
    preview: Vec<Entry>,
    grabbed_row: usize,
}

impl ActiveDrag {
    fn begin(file: &Entry, tab: &DirectoryTab, cursor: Point<Pixels>) -> Option<Self> {
        let selection = &tab.selection;
        if selection.len() <= 1 || !selection.contains(&file.path) {
            return Some(Self {
                cursor,
                paths: Arc::new(vec![file.path.clone()]),
                hover: None,
                folder: None,
                tabs: Default::default(),
                #[cfg(target_os = "macos")]
                directories: vec![matches!(file.kind, Kind::Directory | Kind::Application)],
                files: vec![file.kind != Kind::Directory],
                preview: vec![file.clone()],
                grabbed_row: 0,
            });
        }

        // 只在超过拖动阈值时按当前排序固定一次选区.预览截断不影响实际投放.
        let listing = tab.listing.as_ref()?;
        let tree = tab.tree_active();
        let selected: Vec<_> = listing
            .order
            .iter()
            .map(|&index| listing.by_index(index))
            .filter(|entry| selection.contains(&entry.path))
            .take(selection.len())
            .filter(|entry| !tree || transfer_root(selection, &entry.path) == entry.path)
            .collect();
        let grabbed_path = if tree {
            transfer_root(selection, &file.path)
        } else {
            file.path.as_path()
        };
        let grabbed = selected
            .iter()
            .position(|entry| entry.path == grabbed_path)?;
        let count = selected.len().min(PREVIEW_LIMIT);
        let first = grabbed
            .saturating_sub(count / 2)
            .min(selected.len() - count);
        let preview = selected[first..first + count]
            .iter()
            .map(|&entry| entry.clone())
            .collect();
        Some(Self {
            cursor,
            #[cfg(target_os = "macos")]
            directories: selected
                .iter()
                .map(|entry| matches!(entry.kind, Kind::Directory | Kind::Application))
                .collect(),
            hover: None,
            folder: None,
            tabs: Default::default(),
            files: selected
                .iter()
                .map(|entry| entry.kind != Kind::Directory)
                .collect(),
            paths: Arc::new(
                selected
                    .into_iter()
                    .map(|entry| entry.path.clone())
                    .collect(),
            ),
            preview,
            grabbed_row: grabbed - first,
        })
    }

    fn into_paths(self) -> Vec<PathBuf> {
        drop(self.hover);
        Arc::unwrap_or_clone(self.paths)
    }

    fn overflow(&self) -> Option<String> {
        let total = self.paths.len();
        let more = total - self.preview.len();
        (more > 0).then(|| {
            xfm_core::i18n::render(
                "另有 {more} 项, 共 {total} 项",
                &[format!("{}", more), format!("{}", total)],
            )
        })
    }
}

impl FileDrag {
    pub(crate) fn blocks_preview(&self) -> bool {
        self.right || self.active.is_some()
    }

    fn update_cursor(&mut self, cursor: Point<Pixels>, tab: &DirectoryTab) {
        if let Some(active) = &mut self.active {
            active.cursor = cursor;
        } else if crossed_drag_threshold(self.origin, cursor) {
            self.active = ActiveDrag::begin(&self.file, tab, cursor);
        }
    }

    fn can_drop(&self, source: &Location, target: &Location, directory: &Path) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        let allowed = match &active.tabs.over {
            Some(over) => over == target && directory == target.path,
            None => {
                &self.target == target
                    || active.tabs.sibling.as_ref() == Some(target)
                    || (source.pane != PaneId::Results && source == target)
            }
        };
        // 树形列表可从子目录拖到另一栏的同一根目录, 按每个源项目的实际父目录判断
        &self.source == source
            && allowed
            && !active
                .paths
                .iter()
                .any(|path| directory.starts_with(path) || path.parent() == Some(directory))
    }

    fn can_duplicate(&self, source: &Location, target: &Location, dir: &Path) -> bool {
        &self.source == source
            && (source == target || &self.target == target)
            && source.pane != PaneId::Results
            && dir == target.path
            && self.active.as_ref().is_some_and(|a| {
                !a.paths.is_empty() && a.paths.iter().all(|p| p.parent() == Some(dir))
            })
    }

    fn copy_to(self, parent: PathBuf) -> Option<Operation> {
        Some(Operation::Copy {
            sources: self.active?.into_paths(),
            parent,
        })
    }
}

impl Workspace {
    fn drag_location(&self, pane: PaneId) -> Option<Location> {
        let tab = self.pane(pane).tab();
        (tab.listing.is_some() && tab.preview.is_none() && tab.navigation.pending().is_none())
            .then(|| self.tab_location(pane))
    }

    fn tab_location(&self, pane: PaneId) -> Location {
        let tab = self.pane(pane).tab();
        Location {
            pane,
            tab: tab.id,
            path: tab.path().to_owned(),
        }
    }

    pub fn start_file_drag(&mut self, pane: PaneId, entry: Entry, origin: Point<Pixels>) -> bool {
        self.file_drag = None;
        self.preview_press = None;
        if !matches!(entry.kind, Kind::File | Kind::Directory | Kind::Application)
            || (!cfg!(windows) && !self.operations.can_transfer())
        {
            return false;
        }
        if let Some(source) = self.drag_location(pane) {
            self.file_drag = Some(FileDrag {
                right: false,
                source,
                file: entry,
                target: self.tab_location(if pane == PaneId::Results {
                    self.active
                } else {
                    pane.other()
                }),
                origin,
                active: None,
            });
            return true;
        }
        false
    }

    // 普通点击复用已有的拖动候选, 仅在松开前按空格时才保存目标
    pub(crate) fn queue_click_preview(&mut self, alternate: bool) -> bool {
        if let Some(press) = &mut self.preview_press {
            press.alternate = Some(alternate);
            return true;
        }
        let Some(drag) = &self.file_drag else {
            return false;
        };
        if !drag.blocks_preview() {
            self.preview_press = Some(PreviewPress {
                source: drag.source.clone(),
                path: drag.file.path.clone(),
                origin: drag.origin,
                alternate: Some(alternate),
            });
        }
        true
    }

    pub(crate) fn dragging_single_row(&self, pane: PaneId) -> Option<&Path> {
        let drag = self.file_drag.as_ref()?;
        let [path] = drag.active.as_ref()?.paths.as_slice() else {
            return None;
        };
        (drag.source.pane == pane).then_some(path.as_path())
    }

    pub(crate) fn file_drop_target(&self, pane: PaneId) -> Option<PathBuf> {
        let drag = self.file_drag.as_ref()?;
        if let Some((id, path)) = self.application_target(drag, drag.active.as_ref()?.cursor) {
            return (pane == id).then_some(path);
        }
        let (target, path) = self.drop_directory(drag, drag.active.as_ref()?.cursor)?;
        (target == pane).then_some(path)
    }

    fn drag_image_row(&self, file: &Entry) -> gpui::Div {
        let native = self
            .file_icon_key(file)
            .and_then(|key| self.shell_icons.get(&key));
        div()
            .flex()
            .items_center()
            .h(PREVIEW_ROW)
            .max_w(PREVIEW_WIDTH)
            .px(theme::GAP)
            .gap(theme::GAP)
            .bg(self.palette.selected)
            .text_color(self.palette.text)
            .child(crate::file_list::entry_icon(
                file,
                self.palette,
                native,
                15.,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(file.name().to_string_lossy().into_owned()),
            )
    }

    pub(crate) fn file_drag_image(
        &self,
        window: &Window,
        _cx: &gpui::App,
    ) -> Option<impl IntoElement + use<>> {
        let width = window.viewport_size().width;
        let source = self.file_drag.as_ref()?;
        let drag = source.active.as_ref()?;
        let cursor = drag.cursor;
        #[cfg(windows)]
        let label = if let Some(hint) = self.zip_drop_hint(cursor, window, _cx) {
            Some(hint)
        } else if let Some(hint) = self.application_hint(source, cursor, window) {
            Some(hint)
        } else {
            self.device_drop_target(source, cursor)
                .map(|_| {
                    xfm_core::tr(if window.modifiers().shift && !window.modifiers().control {
                        "移动到便携设备"
                    } else {
                        "复制到便携设备"
                    })
                    .to_owned()
                })
                .or_else(|| {
                    self.drop_with_keys(source, cursor, window)
                        .map(|(_, target)| {
                            if self.operations.can_transfer() {
                                if source.right
                                    || window.modifiers().alt
                                    || (window.modifiers().control && window.modifiers().shift)
                                {
                                    xfm_core::tr("选择拖放操作").to_owned()
                                } else {
                                    drag.intent(window.modifiers(), &target).badge(&target)
                                }
                            } else {
                                xfm_core::tr("请先处理当前文件任务").to_owned()
                            }
                        })
                })
        };
        #[cfg(target_os = "macos")]
        let label = self
            .zip_drop_hint(cursor, window, _cx)
            .or_else(|| self.application_hint(source, cursor, window))
            .or_else(|| {
                self.drop_with_keys(source, cursor, window)
                    .map(|(_, target)| {
                        if source.right || (window.modifiers().alt && window.modifiers().platform) {
                            xfm_core::tr("选择拖放操作").to_owned()
                        } else {
                            drag.intent(window.modifiers(), &target).badge(&target)
                        }
                    })
            });
        // 多选时把指针留在列表外侧,对齐最初按下的那一行.单选沿用紧贴指针的布局.
        let image = anchored().position(cursor).snap_to_window();
        let image = if drag.paths.len() == 1 {
            let above = cursor.y
                >= theme::ROW + theme::GAP + if label.is_some() { PREVIEW_ROW } else { px(0.) };
            image
                .anchor(if above {
                    Corner::BottomLeft
                } else {
                    Corner::TopLeft
                })
                .offset(point(
                    -px(36.),
                    if above { -theme::GAP } else { theme::GAP },
                ))
        } else {
            let left = cursor.x + POINTER_GAP + PREVIEW_WIDTH > width;
            image
                .anchor(if left {
                    Corner::TopRight
                } else {
                    Corner::TopLeft
                })
                .offset(point(
                    if left { -POINTER_GAP } else { POINTER_GAP },
                    -PREVIEW_ROW * (drag.grabbed_row as f32 + 0.5),
                ))
        };
        Some(
            image.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    // 落点提示紧贴鼠标, 不能让原列表或表头的文字透过提示.
                    .when(label.is_none(), |image| image.opacity(0.66))
                    .children(drag.preview.iter().map(|file| self.drag_image_row(file)))
                    .when_some(drag.overflow(), |list, summary| {
                        list.child(
                            div()
                                .flex()
                                .items_center()
                                .h(PREVIEW_ROW)
                                .px(theme::GAP)
                                .bg(self.palette.selected)
                                .text_color(self.palette.text)
                                .text_size(theme::SMALL_TEXT)
                                .child(summary),
                        )
                    })
                    .when_some(label, |list, action| {
                        list.child(
                            div()
                                .flex()
                                .items_center()
                                .max_w(PREVIEW_WIDTH)
                                .h(PREVIEW_ROW)
                                .px(theme::GAP)
                                .bg(self.palette.canvas)
                                .border_1()
                                .border_color(self.palette.border)
                                .text_color(self.palette.accent)
                                .text_size(theme::SMALL_TEXT)
                                .child(div().min_w_0().truncate().child(action)),
                        )
                    }),
            ),
        )
    }

    pub fn move_file_drag(
        &mut self,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .preview_press
            .as_ref()
            .is_some_and(|press| crossed_drag_threshold(press.origin, cursor))
        {
            self.preview_press = None;
        }
        let Some(drag) = &mut self.file_drag else {
            return;
        };
        drag.update_cursor(cursor, self.panes[drag.source.pane.index()].tab());
        #[cfg(windows)]
        if drag.active.is_some() {
            self.menus.cancel_press();
        }
        if drag.active.is_none() {
            return;
        }
        if drag.source.pane == PaneId::Results
            && let Some(target) = [PaneId::Left, PaneId::Right].into_iter().find(|id| {
                (self.dual_visible() || self.active == *id)
                    && self.list_bounds[id.index()]
                        .get()
                        .is_some_and(|b| b.contains(&cursor))
            })
        {
            let next = self.tab_location(target);
            if let Some(d) = self.file_drag.as_mut() {
                d.target = next;
            }
        }
        self.track_drag_tab(cursor, window, cx);
        let folder = self
            .file_drag
            .as_ref()
            .and_then(|d| self.preview_drop_at(d, cursor, window, cx));
        if let Some(active) = self.file_drag.as_mut().and_then(|d| d.active.as_mut()) {
            active.folder = folder;
        }
        self.probe_drop(cursor, window, cx);
        cx.notify();
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn hand_off_file_drag(
        &mut self,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Some(drag) = &mut self.file_drag else {
            return;
        };
        drag.update_cursor(cursor, self.panes[drag.source.pane.index()].tab());
        if drag.active.is_none() {
            return;
        }
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let viewport = window.viewport_size();
        if cursor.x >= px(0.)
            && cursor.y >= px(0.)
            && cursor.x < viewport.width
            && cursor.y < viewport.height
        {
            // 批量窗口和第三方 Dock 都可能在主窗口矩形内, 按当前事件的物理坐标命中
            #[cfg(windows)]
            {
                let RawWindowHandle::Win32(source) = handle.as_raw() else {
                    return;
                };
                let physical = |v: Pixels| (f32::from(v) * window.scale_factor()).round() as i32;
                if !self.browser.platform.drag_over_other_window(
                    source.hwnd,
                    physical(cursor.x),
                    physical(cursor.y),
                ) {
                    return;
                }
            }
            #[cfg(not(windows))]
            return;
        }
        // 交给系统后, 左键可能在另一个窗口松开
        self.preview_press = None;
        let Some(drag) = self.file_drag.take().and_then(|drag| drag.active) else {
            return;
        };
        cx.notify();
        let platform = self.browser.platform.clone();
        match handle.as_raw() {
            #[cfg(windows)]
            RawWindowHandle::Win32(handle) => {
                // OLE 消息循环可能重入 GPUI,先结束此次输入事件和视图借用.
                cx.spawn_in(window, async move |view, cx| {
                    let result = platform.windows_drag_files(handle.hwnd, &drag.paths);
                    if let Err(error) = result {
                        let _ = view.update_in(cx, |this, _, cx| {
                            this.shell_menu_feedback(
                                &xfm_core::i18n::render(
                                    "无法拖出文件: {error}",
                                    &[format!("{}", error)],
                                ),
                                cx,
                            )
                        });
                    }
                })
                .detach();
            }
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(handle) => {
                let leader = drag
                    .paths
                    .iter()
                    .position(|path| *path == drag.preview[drag.grabbed_row].path)
                    .unwrap_or(0);
                // AppKit 必须收到当前左键拖动事件,使用仍在当前线程借用的视图启动会话.
                if let Err(error) = unsafe {
                    platform.mac_drag_files(handle.ns_view, &drag.paths, &drag.directories, leader)
                } {
                    self.shell_menu_feedback(
                        &xfm_core::i18n::render("无法拖出文件: {error}", &[format!("{}", error)]),
                        cx,
                    );
                }
            }
            _ => {}
        }
    }

    pub fn cancel_file_drag(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        self.menus.cancel_press();
        self.preview_press = None;
        let brush = self.marks.brush.take().is_some();
        if self.file_drag.take().is_some() || brush {
            cx.notify();
        }
    }

    pub(crate) fn over_favorites(&self, cursor: Point<Pixels>) -> bool {
        self.sidebar_visible
            && self
                .favorite_bounds
                .get()
                .is_some_and(|b| b.contains(&cursor))
    }

    pub(crate) fn dragging_to_favorites(&self) -> bool {
        self.file_drag.as_ref().is_some_and(|drag| {
            !drag.right
                && drag
                    .active
                    .as_ref()
                    .is_some_and(|active| self.over_favorites(active.cursor))
        })
    }

    fn favorite_paths(
        &mut self,
        paths: impl Iterator<Item = (PathBuf, bool)>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.favorites.extend_targets(paths.map(|(path, file)| {
            let title = crate::tab::path_title(&path);
            (path, title, file)
        })) {
            self.remember(w);
            cx.notify();
        }
    }

    pub(crate) fn favorite_external(
        &mut self,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_component::WindowExt;
        if self.privacy.active()
            || w.has_active_dialog(cx)
            || self.file_drag.is_some()
            || paths.is_empty()
        {
            return;
        }
        // 外部投放只有路径, 在后台核对类型, 任一项失效时保留原收藏夹
        let job = cx.background_spawn(async move {
            paths
                .into_iter()
                .map(|path| {
                    if !path.is_absolute() {
                        return None;
                    }
                    let metadata = std::fs::symlink_metadata(&path).ok()?;
                    let file = !metadata.is_dir();
                    Some((path, file))
                })
                .collect::<Option<Vec<_>>>()
        });
        cx.spawn_in(w, async move |weak, cx| {
            let targets = job.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                if ws.privacy.active() {
                    return;
                }
                if let Some(paths) = targets {
                    ws.favorite_paths(paths.into_iter(), w, cx);
                } else {
                    ws.shell_menu_feedback(xfm_core::tr("无法读取拖入的项目, 未添加到收藏夹"), cx);
                }
            });
        })
        .detach();
    }

    pub fn finish_file_drag(
        &mut self,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 由行点击提交选择, 松键后再按文件路径核对, 不使用之前的行号
        if let Some(press) = self.preview_press.take()
            && let Some(alternate) = press.alternate
            && !crossed_drag_threshold(press.origin, cursor)
            && !self
                .file_drag
                .as_ref()
                .is_some_and(FileDrag::blocks_preview)
        {
            let owner = cx.weak_entity();
            window.defer(cx, move |w, cx| {
                let _ = owner.update(cx, |ws, cx| {
                    let pane = ws.file_target();
                    if press.matches(pane, ws.pane(pane).tab()) {
                        if alternate {
                            ws.alternate_preview(w, cx)
                        } else {
                            ws.toggle_preview(w, cx)
                        }
                    }
                });
            });
        }
        let Some(drag) = self.file_drag.take() else {
            return;
        };
        #[cfg(windows)]
        if !drag.right && drag.active.is_none() && !crossed_drag_threshold(drag.origin, cursor) {
            self.plan_selected_menu(drag.source.pane, cursor, &drag.file, window, cx);
        }
        if !drag.right && self.over_favorites(cursor) {
            if !self.privacy.active()
                && self.drag_location(drag.source.pane).as_ref() == Some(&drag.source)
                && let Some(mut active) = drag.active
            {
                let files = std::mem::take(&mut active.files);
                self.favorite_paths(active.into_paths().into_iter().zip(files), window, cx);
            }
            cx.notify();
            return;
        }
        if !drag.right
            && drag.active.is_some()
            && let Some(tag) = self.tag_at(cursor)
        {
            if self.drag_location(drag.source.pane).as_ref() == Some(&drag.source)
                && let Some(active) = drag.active
            {
                self.mark_paths(&active.into_paths(), &[tag], true, window, cx);
            }
            cx.notify();
            return;
        }
        if !drag.right
            && let Some(active) = &drag.active
            && self.drag_location(drag.source.pane).as_ref() == Some(&drag.source)
            && self.manual_reorder(drag.source.pane, cursor, &active.paths, window, cx)
        {
            cx.notify();
            return;
        }
        if drag.right && drag.active.is_none() {
            if self.drag_location(drag.source.pane).as_ref() == Some(&drag.source) {
                self.open_platform_context_menu(
                    drag.source.pane,
                    drag.origin,
                    Some(&drag.file),
                    window,
                    cx,
                );
            }
            #[cfg(windows)]
            self.menus.cancel_press();
            return;
        }
        if drag.active.as_ref().is_some_and(|a| a.folder.is_some()) {
            self.finish_preview_drop(drag, cursor, window, cx);
            cx.notify();
            return;
        }
        if drag.right
            || (cfg!(windows)
                && (window.modifiers().alt
                    || (window.modifiers().control && window.modifiers().shift)))
            || (cfg!(target_os = "macos") && window.modifiers().platform && window.modifiers().alt)
        {
            if let Some((_, parent)) = self.drop_with_keys(&drag, cursor, window)
                && let Some(active) = drag.active
            {
                self.drop_choices(
                    active.into_paths(),
                    parent,
                    application::Origin::Internal,
                    window,
                    cx,
                );
            }
            cx.notify();
            return;
        }
        #[cfg(windows)]
        if let Some((s, b)) = self.incoming.zip.get()
            && b.contains(&cursor)
            && let Some(active) = drag.active
        {
            self.import_zip_pane(cursor, s, active.into_paths(), window, cx);
            cx.notify();
            return;
        }
        #[cfg(target_os = "macos")]
        if self.toolbar_settings.preview_pane.visible
            && let Some((serial, area)) = self
                .pane_preview_item(cx)
                .and_then(|v| v.zip_target(window))
            && area.contains(&cursor)
            && let Some(active) = drag.active
        {
            self.import_zip_pane(cursor, serial, active.into_paths(), window, cx);
            cx.notify();
            return;
        }
        if self.over_collection(cursor)
            && let Some(active) = drag.active
        {
            self.collect_paths(active.into_paths(), window, cx);
            return;
        }
        if let Some((id, b)) = self.consoles.target.get()
            && self.tools.visible
            && self.tools.terminal() == Some(id)
            && b.contains(&cursor)
            && let Some(active) = drag.active.as_ref()
        {
            self.insert_paths(&active.paths, window, cx);
            return;
        }
        if !self.tools.maximized
            && self.live_drag_source(&drag).is_some()
            && let Some((to, index)) = self.upload_target(cursor)
            && let Some(active) = drag.active
        {
            let serial = self.pane(to).tabs[index].id;
            if self.pane(to).current != index {
                self.switch_tab(to, index, window, cx);
            }
            if self.pane(to).tab().id == serial && self.accepts_upload(to) {
                self.upload_objects(to, active.into_paths(), window, cx);
            }
            cx.notify();
            return;
        }
        #[cfg(windows)]
        if let Some(target) = self.device_drop_target(&drag, cursor)
            && let Some(active) = drag.active
        {
            if window.modifiers().shift && !window.modifiers().control {
                self.device_push(target, active.into_paths(), None, window, cx)
            } else {
                self.device_upload(target, active.into_paths(), window, cx);
            }
            cx.notify();
            return;
        }
        if let Some((_, app)) = self.application_target(&drag, cursor)
            && let Some(active) = drag.active
        {
            self.offer_application(
                app,
                active.into_paths(),
                application::Origin::Internal,
                window,
                cx,
            );
            cx.notify();
            return;
        }
        if let Some((pane, parent)) = self.drop_with_keys(&drag, cursor, window) {
            #[cfg(windows)]
            if !self.operations.can_transfer() {
                self.blocked_drop_notice(cx);
                cx.notify();
                return;
            }
            let Some(intent) = drag
                .active
                .as_ref()
                .map(|a| a.intent(window.modifiers(), &parent))
            else {
                return;
            };
            self.submit_drag(drag, pane, parent, intent, window, cx);
        }
        cx.notify();
    }

    fn submit_drag(
        &mut self,
        drag: FileDrag,
        pane: PaneId,
        parent: PathBuf,
        intent: intent::Intent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let move_files = match intent {
            intent::Intent::Auto(hint) => {
                if let Some(active) = drag.active {
                    self.auto_drop(active.into_paths(), parent, hint, window, cx);
                }
                cx.notify();
                return;
            }
            intent::Intent::Shortcut => {
                self.shell_menu_feedback(xfm_core::tr(intent::SHORTCUT), cx);
                return;
            }
            intent::Intent::Copy => false,
            intent::Intent::Move => true,
        };
        if move_files {
            if let Some(active) = drag.active {
                self.confirm_move(active.into_paths(), parent, None, window, cx);
            }
            cx.notify();
            return;
        }
        let title = if pane == drag.source.pane {
            xfm_core::i18n::render("复制到{}", &[parent.display().to_string()])
        } else {
            let direction = format!(
                "{} -> {}",
                drag.source.pane.label(self.stacked),
                pane.label(self.stacked)
            );
            xfm_core::i18n::render("复制 {title}", &[direction])
        };
        if let Some(operation) = drag.copy_to(parent) {
            self.start_file_task(operation, title, window, cx);
        }
        cx.notify();
    }

    fn drop_choices(
        &mut self,
        sources: Vec<PathBuf>,
        parent: PathBuf,
        origin: application::Origin,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_component::WindowExt;
        let owner = cx.weak_entity();
        let p = self.palette;
        let sources = Arc::new(sources);
        let drag = crate::operations::dialog_drag::DialogDrag::named("drop-options", true, cx);
        w.open_dialog(cx, move |d, win, _| {
            drag.standard(
                d,
                win,
                xfm_core::tr("选择拖放操作"),
                444.,
                if origin == application::Origin::Internal {
                    295.
                } else {
                    222.
                },
            )
            .child(format!("{} -> {}", sources.len(), parent.display()))
            .children(
                [
                    "复制到此处",
                    "移动到此处",
                    if cfg!(windows) {
                        "在此处创建快捷方式"
                    } else {
                        "在此处创建替身"
                    },
                    "取消",
                ]
                .into_iter()
                .enumerate()
                .filter(move |(i, _)| origin.allows(*i))
                .map(|(i, title)| {
                    let owner = owner.clone();
                    let parent = parent.clone();
                    let sources = sources.clone();
                    div()
                        .id(i)
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.selected))
                        .child(xfm_core::tr(title))
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = owner.update(cx, |this, cx| {
                                if i == 3 {
                                    return;
                                }
                                if !this.operations.can_transfer() {
                                    this.blocked_drop_notice(cx);
                                    return;
                                }
                                let sources = (*sources).clone();
                                let parent = parent.clone();
                                match i {
                                    0 => this.start_file_task(
                                        Operation::Copy { sources, parent },
                                        xfm_core::tr("复制").to_owned(),
                                        w,
                                        cx,
                                    ),
                                    1 => this.confirm_move(sources, parent, None, w, cx),
                                    _ => {
                                        let platform = this.browser.platform.clone();
                                        cx.spawn(async move |weak, cx| {
                                            let result = cx
                                                .background_spawn(async move {
                                                    platform
                                                        .create_shortcuts(&sources, &parent)
                                                        .err()
                                                        .map(|e| e.to_string())
                                                })
                                                .await;
                                            if let Some(error) = result {
                                                let _ = weak.update(cx, |this, cx| {
                                                    this.shell_menu_feedback(&error, cx)
                                                });
                                            }
                                        })
                                        .detach();
                                    }
                                }
                            });
                        })
                }),
            )
        });
    }
    pub(crate) fn drag_action_label(&self, w: &Window) -> Option<&'static str> {
        let drag = self.file_drag.as_ref()?;
        if !drag.right && self.over_favorites(drag.active.as_ref()?.cursor) {
            return Some(xfm_core::tr("添加到收藏夹"));
        }
        if self.over_collection(drag.active.as_ref()?.cursor) {
            return Some(xfm_core::tr("加入文件驿站, 保留原文件"));
        }
        let active = drag.active.as_ref()?;
        if self.upload_target(active.cursor).is_some() {
            return Some(xfm_core::tr("上传"));
        }
        #[cfg(windows)]
        if self.device_drop_target(drag, active.cursor).is_some() {
            return Some(xfm_core::tr(
                if w.modifiers().shift && !w.modifiers().control {
                    "移动到便携设备"
                } else {
                    "复制到便携设备"
                },
            ));
        }
        if self.application_hint(drag, active.cursor, w).is_some() {
            return Some(xfm_core::tr("交给目标应用或快捷方式..."));
        }
        let (_, _target) = self.drop_with_keys(drag, active.cursor, w)?;
        #[cfg(windows)]
        if !self.operations.can_transfer() {
            return Some(xfm_core::tr("无法加入队列, 请先处理当前任务或等待队列空位"));
        }
        if drag.right
            || (cfg!(windows)
                && (w.modifiers().alt || (w.modifiers().control && w.modifiers().shift)))
            || (cfg!(target_os = "macos") && w.modifiers().platform && w.modifiers().alt)
        {
            return Some(xfm_core::tr("选择拖放操作"));
        }
        let moving = match active.intent(w.modifiers(), &_target) {
            intent::Intent::Shortcut => return Some(xfm_core::tr(intent::SHORTCUT)),
            intent::Intent::Auto(None) => {
                return Some(xfm_core::tr(if cfg!(target_os = "macos") {
                    "正在检查目标 | Option 复制, Command 移动"
                } else {
                    "正在检查目标 | Ctrl 复制, Shift 移动"
                }));
            }
            intent::Intent::Auto(Some(same)) => same,
            intent::Intent::Copy => false,
            intent::Intent::Move => true,
        };
        Some(if moving {
            #[cfg(windows)]
            if !w.modifiers().shift {
                return Some(xfm_core::tr("移动到目标目录 | 按住 Ctrl 复制"));
            }
            #[cfg(target_os = "macos")]
            if !w.modifiers().platform {
                return Some(xfm_core::tr("移动到目标目录 | 按住 Option 复制"));
            }
            if self.desktop.confirm_move {
                xfm_core::tr("移动到目标目录 (松开后确认)")
            } else {
                xfm_core::tr("移动到目标目录 (松开后移动)")
            }
        } else {
            xfm_core::tr(if cfg!(target_os = "macos") {
                "复制到目标目录 | 按住 Command 移动"
            } else {
                "复制到目标目录 | 按住 Shift 移动"
            })
        })
    }

    fn drop_directory(&self, drag: &FileDrag, cursor: Point<Pixels>) -> Option<(PaneId, PathBuf)> {
        self.resolve_drop(drag, cursor, false)
    }
    fn drop_with_keys(
        &self,
        drag: &FileDrag,
        cursor: Point<Pixels>,
        window: &Window,
    ) -> Option<(PaneId, PathBuf)> {
        let k = window.modifiers();
        #[cfg(windows)]
        let copy = drag.right || k.alt || k.control;
        #[cfg(target_os = "macos")]
        let copy = drag.right || k.alt;
        self.resolve_drop(drag, cursor, copy)
    }
    fn resolve_drop(
        &self,
        drag: &FileDrag,
        cursor: Point<Pixels>,
        _copy: bool,
    ) -> Option<(PaneId, PathBuf)> {
        if self.tools.maximized || (!cfg!(windows) && !self.operations.can_transfer()) {
            return None;
        }
        let source = self.live_drag_source(drag)?;
        if let Some(folder) = &drag.active.as_ref()?.folder {
            return Some((source.pane, folder.path.clone()));
        }
        if drag.active.as_ref()?.tabs.over.is_some() {
            let target = self.folder_tab_at(cursor)?;
            return drag
                .can_drop(source, &target, &target.path)
                .then_some((target.pane, target.path));
        }
        for id in [drag.source.pane, drag.target.pane] {
            if id != PaneId::Results
                && (self.dual_visible() || id == self.active)
                && self.pane(id).tab().columns_active()
                && let Some(target) = self
                    .pane(id)
                    .tab()
                    .columns
                    .as_ref()
                    .and_then(|c| c.drop_path(cursor))
            {
                return drag
                    .can_drop(source, &self.drag_location(id)?, &target)
                    .then_some((id, target));
            }
        }
        // 允许拖回源栏的子目录, 同时保留起拖时另一栏的标签和路径快照.
        // 隐藏栏的上次布局仍可能有坐标, 不可当成当前落点.
        let pane = [drag.source.pane, drag.target.pane]
            .into_iter()
            .find(|&id| {
                id != PaneId::Results
                    && (self.dual_visible() || id == self.active)
                    && (self.over_footer(id, cursor)
                        || self.list_bounds[id.index()].get().is_some_and(|b| {
                            b.contains(&cursor)
                                && (!cfg!(windows) || cursor.x < b.right() - px(12.))
                        }))
            })?;
        let target = self.drag_location(pane)?;
        let path = self.folder_at(pane, cursor)?;
        if _copy && drag.can_duplicate(source, &target, &path) {
            return Some((pane, path));
        }
        // 同栏内联搜索可能列出其他目录的文件. 在普通文件或空白处松开不能
        // 将这些文件移到搜索根目录. 展开树仍可从子目录拖回上层.
        if source == &target && path == target.path && !self.pane(pane).tab().tree_active() {
            return None;
        }
        drag.can_drop(source, &target, &path)
            .then_some((pane, path))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn drop_finder_files(
        &mut self,
        pane: PaneId,
        tab: usize,
        tab_path: Option<&Path>,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_component::WindowExt;
        // 外部拖入由 GPUI 以 NSDragOperationCopy 接收, 不得自动移走其他应用提供的路径.
        if self.privacy.active()
            || paths
                .iter()
                .any(|p| !p.is_absolute() || p.file_name().is_none())
            || self.file_drag.is_some()
            || !self.operations.can_transfer()
            || window.has_active_dialog(cx)
            || (!self.dual_visible() && pane != self.active)
            || match tab_path {
                Some(path) => !self
                    .folder_tab_at(window.mouse_position())
                    .is_some_and(|t| t.pane == pane && t.tab == tab && t.path == path),
                None => self.pane(pane).tab().id != tab || self.drag_location(pane).is_none(),
            }
        {
            self.shell_menu_feedback(xfm_core::tr("当前无法拖入, 未复制"), cx);
            return;
        }
        // Finder 协商的是复制. 不让明确要求移动或替身的手势悄悄降级成复制
        let Some((command, option)) = self.browser.platform.mac_drop_modifiers() else {
            self.shell_menu_feedback(xfm_core::tr("当前无法拖入, 未复制"), cx);
            return;
        };
        if command {
            self.shell_menu_feedback(
                xfm_core::tr(if option {
                    intent::SHORTCUT
                } else {
                    "从 Finder 拖入仅支持复制, 移动请使用 Command+Option+V"
                }),
                cx,
            );
            return;
        }
        let destination = |ws: &Self| {
            tab_path
                .map(Path::to_owned)
                .or_else(|| ws.folder_at(pane, window.mouse_position()))
        };
        if paths.is_empty() {
            if let Some(parent) = destination(self) {
                self.receive_attachments(pane, tab, parent, window, cx);
            } else {
                self.shell_menu_feedback(xfm_core::tr("无法向此位置拖入文件"), cx);
            }
            return;
        }
        if tab_path.is_none()
            && let Some(app) = self.app_at(pane, window.mouse_position())
        {
            self.offer_application(
                app,
                paths.to_vec(),
                application::Origin::ExternalCopy,
                window,
                cx,
            );
            return;
        }
        let Some(parent) = destination(self) else {
            self.shell_menu_feedback(xfm_core::tr("无法向此位置拖入文件"), cx);
            return;
        };
        if tab_path.is_none() {
            self.activate_pane(pane, window, cx);
        }
        self.start_file_task(
            Operation::Copy {
                sources: paths.to_vec(),
                parent,
            },
            xfm_core::tr("拖入复制").into(),
            window,
            cx,
        );
    }

    #[cfg(windows)]
    pub(crate) fn device_local_drop(&self, pane: PaneId, cursor: Point<Pixels>) -> Option<PathBuf> {
        self.drag_location(pane)?;
        let b = self.list_bounds[pane.index()].get()?;
        if cursor.x >= b.right() - px(12.) {
            return None;
        }
        self.folder_at(pane, cursor)
    }
    #[cfg(windows)]
    fn device_drop_target(
        &self,
        drag: &FileDrag,
        cursor: Point<Pixels>,
    ) -> Option<(String, String)> {
        if self.tools.maximized
            || (!self.dual_visible() && drag.source.pane != PaneId::Results)
            || self.drag_location(drag.source.pane)? != drag.source
        {
            return None;
        }
        let pane = drag.target.pane;
        if self.tab_location(pane) != drag.target || (!self.dual_visible() && self.active != pane) {
            return None;
        }
        let page = self.pane(pane).tab().device()?;
        let bounds = self.list_bounds[pane.index()].get()?;
        if !bounds.contains(&cursor) || cursor.x >= bounds.right() - px(12.) {
            return None;
        }
        let offset = page.device_offset();
        let row =
            (f32::from(cursor.y - bounds.top() - offset) / f32::from(theme::ROW)).floor() as usize;
        page.destination(Some(row))
    }
    pub(crate) fn highlight_footer(&self, id: PaneId) -> bool {
        #[cfg(windows)]
        if self.incoming.hover == Some((id, None)) {
            return true;
        }
        self.file_drag
            .as_ref()
            .and_then(|d| d.active.as_ref())
            .is_some_and(|a| self.over_footer(id, a.cursor))
            && self.file_drop_target(id).is_some()
    }
    pub(crate) fn over_footer(&self, pane: PaneId, cursor: Point<Pixels>) -> bool {
        self.footer_bounds[pane.index()]
            .get()
            .is_some_and(|b| b.contains(&cursor))
    }
    fn folder_at(&self, pane: PaneId, cursor: Point<Pixels>) -> Option<PathBuf> {
        if self.over_footer(pane, cursor) {
            let tab = self.pane(pane).tab();
            return (!tab.virtual_location()
                && !tab.search.active()
                && tab.navigation.pending().is_none())
            .then(|| tab.path().to_owned());
        }
        let bounds = self.list_bounds[pane.index()].get()?;
        if !bounds.contains(&cursor) {
            return None;
        }
        let tab = self.pane(pane).tab();
        if tab.virtual_location() {
            return None;
        }
        // 树内按整行命中,避免在目录名右边或缩进处松手时意外复制到根目录.
        let tree = tab.tree_active();
        if !tree && !self.item_hit(pane, cursor) {
            return Some(tab.path().to_owned());
        }
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        let row = tab.hit_index(
            cursor.x - bounds.left(),
            cursor.y - bounds.top() - scroll.offset().y,
        );
        let hit = tab.visible().and_then(|listing| listing.entry(row));
        transfer_directory(tab.path(), hit, tree).map(Path::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::Listing;
    use xfm_core::{Directory, Sort};

    #[cfg(windows)]
    #[test]
    fn shell_drop_checks_the_same_source_on_hover_and_release_before_queueing() {
        use xfm_platform::{
            DropEvent, DropFiles, DropKind, ExportFiles, ExportItem, PortableEntry,
        };
        struct VirtualMember;
        impl ExportFiles for VirtualMember {
            fn manifest(&self) -> std::io::Result<Vec<ExportItem>> {
                panic!("悬停和派发时不应枚举压缩包成员")
            }
            fn stream(
                &self,
                _: &PortableEntry,
                _: Arc<std::sync::atomic::AtomicBool>,
                _: &mut (dyn std::io::Write + Send),
            ) -> std::io::Result<()> {
                panic!("悬停和派发时不应解压")
            }
        }
        for target in [
            DropTarget::Collection,
            DropTarget::Favorites,
            DropTarget::Zip(1),
            DropTarget::Terminal(1),
            DropTarget::Pane(PaneId::Left, 1),
            DropTarget::Pane(PaneId::Right, 2),
            DropTarget::Tab(PaneId::Right, 3),
        ] {
            for (kind, files) in [
                (
                    DropKind::Virtual,
                    DropFiles::Virtual(Arc::new(VirtualMember)),
                ),
                (
                    DropKind::Device,
                    DropFiles::Device(Box::new(|| panic!("不应读取设备"))),
                ),
                (DropKind::Paths, DropFiles::Paths(vec!["local.txt".into()])),
            ] {
                let event = DropEvent::Drop(files);
                assert_eq!(event.kind(), kind);
                let allowed = matches!(target, DropTarget::Pane(..) | DropTarget::Tab(..))
                    || kind == DropKind::Paths;
                assert_eq!(
                    target.offer(DropEvent::Hover(kind), |_| panic!("悬停不应入队")),
                    allowed
                );
                let mut submitted = false;
                assert_eq!(
                    target.offer(event, |_| {
                        submitted = true;
                        true
                    }),
                    allowed
                );
                assert_eq!(submitted, allowed);
            }
        }
    }

    fn pending_drag() -> FileDrag {
        FileDrag {
            right: false,
            source: Location {
                pane: PaneId::Left,
                tab: 1,
                path: PathBuf::from("from"),
            },
            target: Location {
                pane: PaneId::Right,
                tab: 2,
                path: PathBuf::from("to"),
            },
            file: Entry {
                path: "from/report.txt".into(),
                label: Default::default(),
                kind: Kind::File,
                symlink: false,
                hidden: false,
                size: None,
                modified: None,
                details: Default::default(),
            },
            origin: point(px(10.), px(10.)),
            active: None,
        }
    }

    fn source_tab() -> DirectoryTab {
        let mut tab = DirectoryTab::new(1, "from".into());
        let mut folder = pending_drag().file;
        folder.kind = Kind::Directory;
        folder.path = tab.path().join("目录");
        let mut entries = vec![folder];
        for n in (1..=11).rev() {
            let mut file = pending_drag().file;
            file.path = tab.path().join(format!("文件 {n}.txt"));
            entries.push(file);
        }
        tab.listing = Some(Listing::new(
            Directory {
                entries: entries.into(),
                skipped: 0,
            },
            Sort::default(),
        ));
        tab
    }

    #[test]
    fn tree_drop_distinguishes_a_nested_directory_its_files_and_empty_space() {
        let root = Path::new("to");
        let mut entry = pending_drag().file;
        entry.path = root.join("config/search/item.txt");
        assert_eq!(
            transfer_directory(root, Some(&entry), true),
            Some(Path::new("to/config/search"))
        );
        assert_eq!(transfer_directory(root, Some(&entry), false), Some(root));
        assert_eq!(transfer_directory(root, None, true), Some(root));
        entry.kind = Kind::Directory;
        entry.path = root.join("config/search");
        assert_eq!(
            transfer_directory(root, Some(&entry), true),
            Some(entry.path.as_path())
        );
        entry.symlink = true;
        assert_eq!(transfer_directory(root, Some(&entry), true), None);
        entry.symlink = false;
        entry.details.set_attributes(Some(xfm_core::Attributes {
            link: true,
            ..Default::default()
        }));
        assert_eq!(transfer_directory(root, Some(&entry), true), None);
        entry.details = Default::default();
        assert_eq!(
            transfer_directory(Path::new("elsewhere"), Some(&entry), true),
            None
        );
    }

    #[test]
    fn preview_click_survives_same_directory_refresh_but_not_navigation() {
        use xfm_core::Intent;
        let mut tab = source_tab();
        let path = tab.listing.as_ref().unwrap().entry(1).unwrap().path.clone();
        tab.selection.add([path.as_path()]);
        let press = PreviewPress::new(PaneId::Left, &tab, &path, Point::default());
        tab.navigation.begin(Intent::Refresh).unwrap();
        assert!(press.matches(PaneId::Left, &tab));
        assert!(!press.matches(PaneId::Right, &tab));
        tab.selection.clear();
        assert!(!press.matches(PaneId::Left, &tab));
        tab.selection.add([path.as_path()]);
        tab.navigation
            .begin(Intent::Open("elsewhere".into()))
            .unwrap();
        assert!(!press.matches(PaneId::Left, &tab));
    }

    #[test]
    fn first_page_preview_click_keeps_identity_across_install() {
        let mut tab = source_tab();
        let list = tab.listing.take().unwrap();
        let path = list.entry(1).unwrap().path.clone();
        tab.preview = Some(list.clone().into());
        let press = PreviewPress::new(PaneId::Left, &tab, &path, Point::default());
        assert!(!press.matches(PaneId::Left, &tab));
        tab.select_initial(&path, xfm_core::SelectionMode::Replace);
        assert!(press.matches(PaneId::Left, &tab));
        tab.finish_read(list, true);
        assert!(press.matches(PaneId::Left, &tab));
        tab.id += 1;
        assert!(!press.matches(PaneId::Left, &tab));
    }

    #[test]
    fn moving_up_from_a_nested_row_is_not_a_same_parent_drop() {
        let mut drag = pending_drag();
        drag.target.path = drag.source.path.clone();
        drag.file.path = drag.source.path.join("config/item.txt");
        drag.update_cursor(point(px(80.), px(20.)), &source_tab());
        assert!(drag.can_drop(&drag.source, &drag.target, &drag.target.path));
        assert!(!drag.can_drop(&drag.source, &drag.target, &drag.target.path.join("config")));
    }

    #[test]
    fn mixed_selection_follows_visible_order_and_excludes_gaps() {
        let mut tab = source_tab();
        let listing = tab.listing.as_ref().unwrap();
        let selected = [0, 2, 4, 5, 6, 7, 10, 11].map(|i| &listing.entry(i).unwrap().path);
        tab.selection
            .add(selected.iter().rev().map(|path| path.as_path()));
        let drag = ActiveDrag::begin(listing.entry(5).unwrap(), &tab, Point::default()).unwrap();
        assert_eq!(drag.preview[0].kind, Kind::Directory);
        assert_eq!(drag.grabbed_row, 3);
        assert!(drag.overflow().is_none());
        assert!(drag.preview.iter().map(|entry| &entry.path).eq(selected));
        assert!(drag.paths.iter().eq(selected));
    }

    #[test]
    fn dragging_outside_the_selection_keeps_only_the_grabbed_item() {
        let mut tab = source_tab();
        let listing = tab.listing.as_ref().unwrap();
        tab.selection.add(listing.paths().skip(1));
        let folder = listing.entry(0).unwrap();
        let drag = ActiveDrag::begin(folder, &tab, Point::default()).unwrap();
        assert_eq!(drag.preview.len(), 1);
        assert_eq!(drag.paths.as_slice(), std::slice::from_ref(&folder.path));
    }

    #[test]
    fn capped_preview_keeps_grabbed_item_and_copy_uses_entire_snapshot() {
        for row in [0, 6, 11] {
            let mut tab = source_tab();
            let listing = tab.listing.as_ref().unwrap();
            let all: Vec<_> = listing.paths().map(Path::to_owned).collect();
            tab.selection.add(listing.paths());
            let mut drag = pending_drag();
            drag.file = listing.entry(row).unwrap().clone();
            drag.update_cursor(point(px(110.), px(12.)), &tab);
            tab.selection.clear();
            drag.update_cursor(point(px(225.), px(28.)), &tab);
            let active = drag.active.as_ref().unwrap();
            assert_eq!(active.preview.len(), 8);
            assert_eq!(active.overflow().as_deref(), Some("另有 4 项, 共 12 项"));
            assert_eq!(active.preview[active.grabbed_row].path, all[row]);
            assert!(!drag.can_drop(&drag.source, &drag.target, &all[0].join("子目录")));
            let Some(Operation::Copy { sources, .. }) = drag.copy_to("to".into()) else {
                panic!("expected copy")
            };
            assert_eq!(sources, all);
        }
    }

    #[test]
    fn drag_image_follows_pointer_only_after_crossing_threshold() {
        let mut drag = pending_drag();
        let tab = source_tab();
        assert!(!drag.blocks_preview());
        assert!(drag.active.is_none());
        drag.update_cursor(point(px(11.), px(14.)), &tab);
        assert!(drag.active.is_none());
        for cursor in [
            point(px(10.), px(15.)),
            point(px(410.), px(200.)),
            drag.origin,
        ] {
            drag.update_cursor(cursor, &tab);
            let active = drag.active.as_ref().unwrap();
            assert_eq!(active.preview[0].name(), "report.txt");
            assert_eq!(active.cursor, cursor);
        }
    }

    #[test]
    fn a_click_cannot_be_submitted_as_a_copy() {
        let mut drag = pending_drag();
        let tab = source_tab();
        drag.update_cursor(point(px(14.), px(10.)), &tab);
        assert!(!drag.can_drop(&drag.source, &drag.target, &drag.target.path));
        drag.update_cursor(point(px(15.), px(10.)), &tab);
        assert!(drag.can_drop(&drag.source, &drag.target, &drag.target.path));
    }

    #[test]
    fn direct_tab_drop_requires_the_same_pane_id_and_path_before_hover_switch() {
        let mut drag = pending_drag();
        drag.update_cursor(point(px(40.), px(40.)), &source_tab());
        for pane in [PaneId::Left, PaneId::Right] {
            let target = Location {
                pane,
                tab: 8,
                path: "background".into(),
            };
            drag.active.as_mut().unwrap().tabs.over = Some(target.clone());
            assert!(drag.can_drop(&drag.source, &target, &target.path));
            assert!(!drag.can_drop(&drag.source, &target, &target.path.join("folder")));
            for other in [
                drag.target.clone(),
                Location {
                    pane: pane.other(),
                    ..target.clone()
                },
                Location {
                    tab: 9,
                    ..target.clone()
                },
                Location {
                    path: "elsewhere".into(),
                    ..target.clone()
                },
            ] {
                assert!(!drag.can_drop(&drag.source, &other, &other.path));
            }
            for path in [
                drag.source.path.clone(),
                drag.file.path.clone(),
                drag.file.path.join("sub"),
            ] {
                let invalid = Location {
                    path,
                    ..target.clone()
                };
                drag.active.as_mut().unwrap().tabs.over = Some(invalid.clone());
                assert!(!drag.can_drop(&drag.source, &invalid, &invalid.path));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn shell_tabs_allow_restored_directories_and_forget_hidden_or_busy_targets() {
        let mut cache = tabs::ShellTabs::default();
        let folder = Path::new(r"C:\Folder");
        let mut items = [
            DirectoryTab::new(6, xfm_core::DASHBOARD.into()),
            DirectoryTab::new(7, folder.into()),
            DirectoryTab::new(8, r"D:\Folder".into()),
        ];
        cache.sync(&items);
        assert_eq!(cache.path(6), None);
        assert_eq!(cache.path(7), Some(folder));
        items.swap(1, 2);
        items[1].search.query = "data".into();
        cache.sync(&items);
        assert_eq!(cache.path(7), Some(folder));
        assert_eq!(cache.path(8), None);
        items[2]
            .navigation
            .begin(xfm_core::Intent::Open(r"C:\Changed".into()));
        cache.sync(&items);
        assert_eq!(cache.path(7), None);
        items[1].search.query.clear();
        cache.sync(&items);
        assert_eq!(cache.path(8), Some(Path::new(r"D:\Folder")));
        cache.sync(&[]);
        assert_eq!(cache.path(8), None);
    }

    #[test]
    fn same_pane_drop_requires_the_exact_tab_reached_by_hover() {
        let mut drag = pending_drag();
        drag.update_cursor(point(px(40.), px(40.)), &source_tab());
        let mut sibling = Location {
            pane: drag.source.pane,
            tab: 6,
            path: "sixth".into(),
        };
        let source = drag.source.clone();
        assert!(!drag.can_drop(&source, &sibling, &sibling.path));
        drag.active.as_mut().unwrap().tabs.sibling = Some(sibling.clone());
        assert!(drag.can_drop(&source, &sibling, &sibling.path));
        assert!(drag.can_drop(&source, &drag.target, &drag.target.path));
        assert!(!drag.can_drop(&sibling, &sibling, &sibling.path));
        assert!(!drag.can_drop(&source, &sibling, &source.path));
        sibling.tab += 1;
        assert!(!drag.can_drop(&source, &sibling, &sibling.path));
        sibling.tab -= 1;
        sibling.path = "different".into();
        assert!(!drag.can_drop(&source, &sibling, &sibling.path));
    }

    #[test]
    fn a_drop_is_bound_to_the_original_pane_tab_and_directory() {
        let mut drag = pending_drag();
        drag.update_cursor(point(px(80.), px(20.)), &source_tab());
        let mut current = drag.target.clone();
        current.tab += 1;
        assert!(!drag.can_drop(&drag.source, &current, &current.path));
        current.tab = drag.target.tab;
        current.path = "elsewhere".into();
        assert!(!drag.can_drop(&drag.source, &current, &current.path));
        let original_target = drag.target.path.clone();
        let original_source = drag.file.path.clone();
        let Some(Operation::Copy { sources, parent }) = drag.copy_to(original_target.clone())
        else {
            panic!("expected copy")
        };
        assert_eq!(sources, [original_source]);
        assert_eq!(parent, original_target);
    }

    #[test]
    fn a_drop_cannot_copy_a_file_into_its_own_parent() {
        let mut drag = pending_drag();
        drag.update_cursor(point(px(80.), px(20.)), &source_tab());
        assert!(!drag.can_drop(&drag.source, &drag.target, Path::new("from")));
        assert!(drag.can_drop(&drag.source, &drag.target, Path::new("to/child")));
    }

    #[test]
    fn drop_into_a_sibling_directory_requires_the_same_live_tab_and_a_real_target() {
        let mut drag = pending_drag();
        let child = drag.source.path.join("Folder");
        let source = drag.source.clone();
        assert!(!drag.can_drop(&source, &source, &child));
        drag.update_cursor(point(px(20.), px(22.)), &source_tab());
        assert!(drag.can_drop(&source, &source, &child));
        assert!(!drag.can_drop(&source, &source, &source.path));
        assert!(drag.can_duplicate(&source, &source, &source.path));
        assert!(!drag.can_duplicate(&source, &source, &drag.file.path));
        assert!(!drag.can_drop(&source, &source, &drag.file.path));
        assert!(!drag.can_drop(&source, &source, &drag.file.path.join("sub")));
        let mut changed = source.clone();
        changed.tab += 1;
        assert!(!drag.can_drop(&source, &changed, &child));
        assert!(!drag.can_drop(&changed, &changed, &child));
        changed = source.clone();
        changed.path = PathBuf::from("different");
        assert!(!drag.can_drop(&source, &changed, &child));
        assert!(drag.can_drop(&source, &drag.target, &drag.target.path));
    }

    #[cfg(windows)]
    #[test]
    fn shell_drop_back_into_source_does_not_create_a_task() {
        let sources = vec![r"E:\工具\XFM.exe".into(), r"E:\工具\配置".into()];
        assert!(incoming_copy(sources.clone(), r"E:\工具".into()).is_none());
        assert!(incoming_copy(sources, r"\\?\e:\工具".into()).is_none());
        assert!(incoming_copy(vec![r"E:\工具".into()], r"E:\工具".into()).is_none());
        assert!(
            incoming_copy(vec![r"\\nas\share\a".into()], r"\\?\UNC\nas\share".into()).is_none()
        );
        assert!(
            incoming_copy(
                vec![r"\\?\UNC\nas\share\项目\XFM.exe".into()],
                r"\\nas\share\项目".into()
            )
            .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn shell_drop_keeps_cross_directory_and_mixed_sources_intact() {
        let first = PathBuf::from(r"E:\工具\XFM.exe");
        for destination in [r"E:\工具\子目录", r"D:\工具", r"E:\其他"] {
            assert!(incoming_copy(vec![first.clone()], destination.into()).is_some());
        }
        let files = vec![first, r"D:\工具\XFM.exe".into()];
        let destination = PathBuf::from(r"E:\工具");
        let Some(Operation::Copy { sources, parent }) =
            incoming_copy(files.clone(), destination.clone())
        else {
            panic!("expected a copy task");
        };
        assert_eq!(sources, files);
        assert_eq!(parent, destination);
    }
}
