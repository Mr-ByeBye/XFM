mod archive;
mod export;
mod zip;
pub(crate) use zip::Leave as ZipLeave;

mod clip;
mod compare;
mod copy_menu;
#[cfg(windows)]
mod device;
mod document;
mod gallery;
mod inspect;
mod loading;
mod media;
mod network;
mod office;
mod pane;
mod pdf;

mod media_info;
mod photo_info;

mod photo_menu;
mod picture;
mod sizing;
mod table;
mod transfer;

mod waterfall;
use archive::ArchiveView;
use pdf::Pdf;
pub(crate) use transfer::{Bookmark, DockResult};
#[cfg(all(test, windows))]
mod probe;
pub(crate) use xfm_preview::StationSource;
#[cfg(target_os = "macos")]
pub(crate) mod quick_look;

mod summary;
pub(crate) use summary::FolderTarget;

use crate::{
    file_list::{format_size, modified_text},
    icons::icon,
    theme,
    window::{PaneId, Workspace},
};
use gpui::{
    AnyWindowHandle, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Render, RenderImage, ScrollStrategy, ScrollWheelEvent,
    Subscription, Task, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div, img,
    point, prelude::*, px, size,
};
use gpui_component::WindowExt;
use std::sync::Arc;
use xfm_core::{Entry, SelectionMode, WindowState};
use xfm_preview::{Output, Provider};

pub(crate) fn render(pixels: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
}

const FOOTER_HEIGHT: f32 = 42.;

// 访问时间会因读取而变化. 其余来源属性变化时不复用已有画面或阅读位置.
pub(crate) fn same_file(a: &Entry, b: &Entry) -> bool {
    a.path == b.path
        && a.kind == b.kind
        && a.size == b.size
        && a.modified == b.modified
        && a.symlink == b.symlink
        && a.details.created == b.details.created
        && a.details.attributes() == b.details.attributes()
}

fn picture_edge(area: gpui::Size<Pixels>, scale: f32) -> u32 {
    ((f32::from(area.width.max(area.height)) * scale) as u32).clamp(1024, 2048)
}

fn detail_edge(source: Option<(u32, u32)>, physical_scale: f32, zoomed: bool) -> u32 {
    // 适应窗口只需覆盖实际显示的物理像素. 分档避免每次拖动窗口都重新解码
    // 主动放大时仍一次取得原有的最高精度, 避免每个滚轮刻度都触发解码
    match source {
        Some((w, h)) if !zoomed && physical_scale.is_finite() && physical_scale > 0. => {
            let edge = (w.max(h) as f32 * physical_scale)
                .ceil()
                .clamp(1024., 4096.) as u32;
            edge.next_multiple_of(256)
        }
        _ => 4096,
    }
}

#[test]
fn fit_decode_covers_pixels_and_manual_zoom_keeps_full_detail() {
    let src = Some((6000, 4000));
    assert_eq!(detail_edge(src, 2674. / 6000., false), 2816);
    assert_eq!(detail_edge(Some((4000, 6000)), 0.5, false), 3072);
    assert_eq!(detail_edge(src, 0.3, true), 4096);
    assert_eq!(detail_edge(src, 1., false), 4096);
    assert_eq!(detail_edge(None, 0., false), 4096);
}

#[derive(Clone)]
pub(crate) enum Origin {
    List(PaneId, usize),
    Station(StationSource),
}

impl Origin {
    pub(crate) fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::List(a, t), Self::List(b, u)) => a == b && t == u,
            (Self::Station(StationSource::Path(a)), Self::Station(StationSource::Path(b))) => {
                a == b
            }
            (
                Self::Station(StationSource::Clipboard(a)),
                Self::Station(StationSource::Clipboard(b)),
            ) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Standard,
    Folder,
    Audio,
    Video,
    Compare,
}
impl Layout {
    #[cfg(windows)]
    fn for_device(self, device: bool) -> Self {
        if device && self == Self::Video {
            Self::Standard
        } else {
            self
        }
    }

    fn for_file(file: &Entry, _origin: &Origin) -> Self {
        #[cfg(target_os = "macos")]
        if matches!(_origin, Origin::Station(StationSource::Clipboard(_)))
            || xfm_core::is_iwork_package(file)
        {
            return Self::Standard;
        }
        if file.kind == xfm_core::Kind::Directory {
            return Self::Folder;
        }
        if file.kind != xfm_core::Kind::File {
            return Self::Standard;
        }
        let ext = file
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if media::is_video(&ext) {
            Self::Video
        } else if media::mime(&ext).is_some() {
            Self::Audio
        } else {
            Self::Standard
        }
    }
    fn saved(self, owner: &Workspace) -> Option<WindowState> {
        match self {
            Self::Standard => owner.preview_window,
            Self::Folder => owner.popup_windows.get("folder-preview").copied(),
            Self::Audio => owner.media_windows[0],
            Self::Video => owner.media_windows[1],
            Self::Compare => owner.popup_windows.get("compare-preview").copied(),
        }
    }
    fn minimum(self) -> gpui::Size<Pixels> {
        match self {
            Self::Compare => size(px(620.), px(270.)),
            _ => size(px(400.), px(136.)),
        }
    }

    fn default_size(self) -> (f32, f32) {
        match self {
            Self::Standard => (850., 610.),
            Self::Folder => (700., 540.),
            Self::Audio => (490., 182.),
            Self::Video => (860., 550.),
            Self::Compare => (1120., 690.),
        }
    }

    fn save(
        self,
        owner: &WeakEntity<Workspace>,
        parent: AnyWindowHandle,
        window: &Window,
        cx: &mut gpui::App,
    ) {
        if window.is_fullscreen() {
            return;
        }
        let b = window.window_bounds().get_bounds();
        let state = WindowState {
            x: b.origin.x.into(),
            y: b.origin.y.into(),
            width: b.size.width.into(),
            height: b.size.height.into(),
            maximized: window.is_maximized(),
        };
        if !self.valid(state) {
            return;
        }
        let _ = parent.update(cx, |_, main, cx| {
            let _ = owner.update(cx, |this, _| {
                if self.saved(this) == Some(state) {
                    return;
                }
                match self {
                    Layout::Folder => {
                        this.popup_windows.insert("folder-preview".into(), state);
                    }
                    Layout::Compare => {
                        this.popup_windows.insert("compare-preview".into(), state);
                    }
                    Layout::Standard => this.preview_window = Some(state),
                    Layout::Audio => this.media_windows[0] = Some(state),
                    Layout::Video => this.media_windows[1] = Some(state),
                }
                this.remember(main);
            });
        });
    }
}

impl Workspace {
    pub(crate) fn mask_zip(&self, hidden: bool, cx: &mut Context<Self>) -> bool {
        self.preview_handle.as_ref().is_some_and(|h| {
            h.update(cx, |root, w, cx| {
                root.view().clone().downcast::<Preview>().is_ok_and(|view| {
                    view.update(cx, |v, cx| {
                        if !(v.zip_hidden || v.zip_pending()) {
                            return false;
                        }
                        v.zip_hidden = hidden;
                        if hidden {
                            w.set_window_title("XFM");
                        } else {
                            w.set_window_title(&preview_title(v.displayed_entry()));
                        }
                        cx.notify();
                        true
                    })
                })
            })
            .unwrap_or(false)
        })
    }
    // 保留请求的原始动作, 只有用户明确放弃或保存成功才继续切换 / 关闭.
    pub(crate) fn protect_zip(
        &self,
        pane: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> bool {
        let mut action = Some(action);
        if self.preview_handle.as_ref().is_some_and(|h| {
            h.update(cx, |root, win, cx| {
                root.view().clone().downcast::<Preview>().is_ok_and(|view| {
                    view.read(cx).zip_pending()
                        && action.take().is_some_and(|resume| {
                            view.update(cx, |v, cx| {
                                v.guard_leave(ZipLeave::Owner(Box::new(resume)), win, cx)
                            })
                        })
                })
            })
            .unwrap_or(false)
        }) {
            return true;
        }
        pane && action
            .is_some_and(|resume| self.protect_zip_pane(w, cx, ZipLeave::Owner(Box::new(resume))))
    }
    pub(crate) fn zip_window_blocked(&self, cx: &mut Context<Self>) -> bool {
        self.preview_handle.as_ref().is_some_and(|h| {
            h.update(cx, |root, w, cx| {
                root.view()
                    .clone()
                    .downcast::<Preview>()
                    .is_ok_and(|view| view.update(cx, |v, cx| v.guard_zip(w, cx)))
            })
            .unwrap_or(false)
        })
    }
    pub(crate) fn close_preview(&mut self, cx: &mut Context<Self>) {
        if self.zip_window_blocked(cx) {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            self.quick_look.cancel();
        }
        if let Some(h) = self.preview_handle.take() {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
    }
    pub(crate) fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.route_preview(false, window, cx);
    }

    pub(crate) fn alternate_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.route_preview(true, window, cx);
    }

    fn route_preview(&mut self, alternate: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active()
            || !self.desktop.quick_preview
            || window.has_active_dialog(cx)
            || !self.operations.can_drag()
        {
            return;
        }
        if self.queue_click_preview(alternate) {
            return;
        }
        let pane_mode = self.desktop.preview.prefer_pane != alternate;
        // 收起不依赖选中项. 选择为空时, 普通空格也能收起从工具栏打开的窗格
        let visible = self.toolbar_settings.preview_pane.visible;
        let close_pane = |selected: bool| visible && (pane_mode || (!alternate && !selected));
        if self.station_focused(window) {
            let selection = self.collection.selected_preview();
            if close_pane(selection.is_some()) {
                self.toggle_preview_pane(window, cx);
                return;
            }
            if let Some((entry, source)) = selection {
                let origin = Origin::Station(source);
                if !pane_mode {
                    self.preview_entry(entry, origin, None, window, cx);
                } else if !matches!(
                    self.accept_preview(origin, entry, None, false, window, cx),
                    DockResult::Done
                ) {
                    self.shell_menu_feedback(xfm_core::tr("无法停靠此项目"), cx);
                }
            } else {
                self.shell_menu_feedback(xfm_core::tr("请选中可预览的驿站项目或重新核对来源"), cx);
            }
            return;
        }
        let pane = self.file_target();

        if self.preview_bucket(pane, window, cx) {
            return;
        }
        let panel = self.pane(pane);
        let tab = panel.tab();
        if !panel.list_focus.is_focused(window) {
            return;
        }
        #[cfg(windows)]
        if let Some(page) = tab.device() {
            use xfm_filesystem::virtual_file::VirtualFile;
            let selection = page.preview_object();
            if close_pane(selection.is_some()) {
                self.toggle_preview_pane(window, cx);
                return;
            }
            if let Some(file) = selection {
                if pane_mode {
                    self.toggle_preview_pane(window, cx);
                    return;
                }
                self.preview_entry(
                    file.descriptor(),
                    Origin::List(pane, tab.id),
                    None,
                    window,
                    cx,
                );
            }
            return;
        }
        let selection = tab.visible_selection();
        if !alternate
            && selection.len() == 2
            && let Some(list) = tab.preview_listing()
        {
            let selected = {
                let mut rows = selection.paths().filter_map(|p| list.row_for(p));
                (rows.next(), rows.next())
            };
            if let (Some(a), Some(b)) = selected
                && let (Some(left), Some(right)) = (list.entry(a.min(b)), list.entry(a.max(b)))
                && compare::eligible(left, right)
            {
                self.compare_selected(
                    [left.clone(), right.clone()],
                    Origin::List(pane, tab.id),
                    window,
                    cx,
                );
                return;
            }
        }
        if close_pane(!selection.is_empty()) {
            self.toggle_preview_pane(window, cx);
            return;
        }
        let Some(list) = tab.preview_listing() else {
            return;
        };
        let Some(path) = selection
            .cursor()
            .filter(|p| selection.contains(p))
            .or_else(|| selection.paths().next())
        else {
            return;
        };
        let Some(entry) = list.row_for(path).and_then(|row| list.entry(row)).cloned() else {
            return;
        };
        // 展开仅使用当前选中项, 不以旧光标或窗格保留的内容作为选择
        if pane_mode {
            self.toggle_preview_pane(window, cx);
            return;
        }
        self.preview_entry(entry, Origin::List(pane, tab.id), None, window, cx);
    }

    pub(crate) fn preview_entry(
        &mut self,
        entry: Entry,
        origin: Origin,
        pop: Option<Bookmark>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conflict = self.zip_conflicts(&entry, cx);
        if self.protect_zip(conflict, window, cx, {
            let (file, from, pos) = (entry.clone(), origin.clone(), pop.clone());
            move |ws, w, cx| ws.preview_entry(file, from, pos, w, cx)
        }) {
            return;
        }
        // 在主窗口重新选择后按空格应直接预览新项目. 只有原项目才切换为关闭
        if let Some(handle) = self.preview_handle.take()
            && handle
                .update(cx, |root, win, cx| {
                    win.remove_window();
                    pop.is_none()
                        && root.view().clone().downcast::<Preview>().is_ok_and(|view| {
                            let preview = view.read(cx);
                            preview.entry.path == entry.path && preview.origin.same_source(&origin)
                        })
                })
                .unwrap_or(false)
        {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            // 正在跟随同一列表时保持系统预览, 新会话仍使用用户选择的引擎
            let engine = if pop.is_none() && self.quick_look.continues(&origin) {
                xfm_core::MacPreviewEngine::System
            } else {
                self.desktop.preview.mac_engine
            };
            if self.quick_look.toggle_off(&entry, &origin) && pop.is_none() {
                return;
            }
            if self.try_quick_look(
                &entry,
                engine,
                &origin,
                pop.as_ref(),
                window.window_handle(),
                cx,
            ) {
                return;
            }
        }
        let popping = pop.is_some();
        self.open_xfm_preview(entry, origin, pop, popping, window, cx);
    }

    fn zip_conflicts(&self, entry: &Entry, cx: &mut Context<Self>) -> bool {
        self.pane_preview_item(cx)
            .is_some_and(|v| v.entry.path == entry.path)
    }

    pub(crate) fn edit_zip(
        &mut self,
        pane: PaneId,
        paths: &[std::path::PathBuf],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(pane).tab();
        if let [path] = paths
            && path.is_absolute()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            && let Some(list) = &tab.listing
            && let Some(entry) = list.row_for(path).and_then(|row| list.entry(row)).cloned()
        {
            let origin = Origin::List(pane, tab.id);
            let conflict = self.zip_conflicts(&entry, cx);
            if self.protect_zip(conflict, w, cx, {
                let path = path.clone();
                move |ws, w, cx| ws.edit_zip(pane, &[path], w, cx)
            }) {
                return;
            }
            self.close_preview(cx);
            self.open_xfm_preview(entry, origin, None, false, w, cx);
        } else {
            self.shell_menu_feedback(xfm_core::tr("请选择一个 ZIP 文件"), cx)
        }
    }
    fn open_xfm_preview(
        &mut self,
        entry: Entry,
        origin: Origin,
        position: Option<Bookmark>,
        popping: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = window.window_handle();
        let owner = cx.weak_entity();
        let resume = position
            .or_else(|| {
                self.pane_preview_item(cx)
                    .filter(|view| {
                        same_file(&view.entry, &entry) && view.origin.same_source(&origin)
                    })
                    .map(Preview::bookmark)
            })
            .unwrap_or_default();
        #[cfg(windows)]
        let resume = {
            let mut pos = resume;
            if let Origin::List(pane, _) = origin
                && let Some(device) = self
                    .pane(pane)
                    .tab()
                    .device()
                    .and_then(|p| p.preview_object())
            {
                use xfm_filesystem::virtual_file::VirtualFile;
                if device.descriptor().path == entry.path {
                    pos.device = Some(device)
                }
            }
            pos
        };
        let layout = Layout::for_file(&entry, &origin);
        #[cfg(windows)]
        let layout = layout.for_device(resume.device.is_some());
        let prefs = self.desktop.preview;
        let saved = layout.saved(self).filter(|s| layout.valid(*s));
        // 只有没有可恢复尺寸时才按内容适配, 包括图片解码完成后的第二次调整
        let auto = layout == Layout::Standard && prefs.auto_size && saved.is_none();
        let initial = layout.opening(saved, auto.then_some(&entry), window, cx);
        let platform = self.browser.platform.clone();
        // GPUI 同步绘制第一帧, 需要在外层 Workspace 的更新结束后新建窗口
        cx.defer(move |cx| {
            let Some(main) = owner.upgrade() else { return };
            if main.read(cx).privacy.active() {
                return;
            }
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(preview_title(&entry).into()),
                    ..Default::default()
                }),
                window_bounds: Some(initial),
                window_min_size: Some(layout.minimum()),
                ..Default::default()
            };
            let settings_owner = main.clone();
            let child = cx.open_window(options, move |win, cx| {
                #[cfg(windows)]
                crate::file_drag::setup_window(win, platform.as_ref());
                let view = cx.new(|cx| {
                    let resize = cx.observe_window_bounds(win, |this: &mut Preview, win, cx| {
                        this.resized(win, cx);
                        this.upgrade_if_needed(win, cx);
                    });
                    let numbers = line_numbers(settings_owner.read(cx));
                    let settings =
                        cx.observe_in(&settings_owner, win, |this: &mut Preview, main, win, cx| {
                            #[cfg(windows)]
                            if this.device_presence(main.read(cx), win) {
                                cx.notify();
                            }
                            let value = line_numbers(main.read(cx));
                            let prefs = main.read(cx).desktop.preview;
                            if value != this.numbers || prefs != this.prefs {
                                if this.prefs.network != prefs.network {
                                    this.stop_prefetch();
                                }
                                let previous = std::mem::replace(&mut this.prefs, prefs);
                                if previous.auto_media_info != prefs.auto_media_info {
                                    this.media_info.auto_changed();
                                }
                                if previous.auto_exif != prefs.auto_exif {
                                    this.details.auto_changed();
                                }
                                #[cfg(windows)]
                                this.device_preferences(previous, win, cx);

                                this.album_preferences(previous, win, cx);
                                this.numbers = value;
                                cx.notify();
                            }
                        });

                    if let Some(lease) = xfm_filesystem::remote::object::cache::pin(&entry.path) {
                        cx.on_release(move |_, _| drop(lease)).detach();
                    }
                    let mut preview =
                        Preview::new(owner, parent, origin, entry, platform, numbers, cx);
                    preview.layout = layout;
                    preview.prefs = prefs;
                    preview.icon_size = resume.icon;
                    preview.details.open = resume.photo_info;
                    preview.media_info.open = resume.media_info;
                    #[cfg(windows)]
                    {
                        preview.device.source = resume.device.clone();
                    }
                    preview.resume = resume;
                    preview._window_observers = Some((settings, resize));
                    preview
                });
                view.update(cx, |this, cx| {
                    this.focus.focus(win);
                    this.watch_size(win, auto);
                    if this.media_info.open && this.layout == Layout::Audio {
                        this.expand_audio(win, cx);
                    }
                    this.load(false, win, cx);
                });
                let weak = view.downgrade();
                win.on_window_should_close(cx, move |w, cx| {
                    !weak.update(cx, |v, cx| v.guard_zip(w, cx)).unwrap_or(false)
                });
                // gpui-component 的输入法焦点和菜单需要由窗口根视图管理.
                cx.new(|cx| gpui_component::Root::new(view, win, cx))
            });
            if child.is_ok() && popping {
                let _ = parent.update(cx, |_, win, cx| {
                    main.update(cx, |this, cx| this.finish_pop_preview(win, cx));
                });
            }
            main.update(cx, |this, cx| match child {
                Ok(handle) => this.preview_handle = Some(handle),
                Err(e) => this.shell_menu_feedback(
                    &xfm_core::i18n::render("无法打开预览: {e}", &[format!("{}", e)]),
                    cx,
                ),
            });
        });
    }
}

pub(crate) struct Preview {
    // 窗格接收主窗口拖放时 Workspace 正在更新, 不可通过 owner 重入读取平台实例
    platform: Arc<dyn xfm_platform::Platform>,
    owner: WeakEntity<Workspace>,
    parent: AnyWindowHandle,
    origin: Origin,
    entry: Entry,
    #[cfg(windows)]
    device: device::State,
    network: network::State,
    layout: Layout,
    focus: FocusHandle,
    pdf: Option<Pdf>,
    media: Option<media::Media>,

    summary: Option<xfm_filesystem::preview::Summary>,

    folders: summary::Tree,
    opened_folder: Option<Box<summary::Parent>>,

    wall: Option<waterfall::Wall>,

    photo_task: Option<Task<()>>,

    details: photo_info::Details,
    media_info: media_info::State,
    zip_editor: Option<zip::Editor>,

    zip_hidden: bool,
    #[cfg(windows)]
    zip_drop: Option<std::rc::Rc<std::cell::Cell<Option<u64>>>>,
    archive: Option<xfm_preview::archive::Archive>,
    reader: Option<document::Reader>,
    table: Option<table::Table>,
    #[cfg(target_os = "macos")]
    embedded: Option<std::rc::Rc<dyn xfm_platform::MacPreviewView>>,
    #[cfg(target_os = "macos")]
    native_failed: bool,
    provider: Option<Provider<Arc<RenderImage>>>,
    idle_cleanup: Option<Task<()>>,
    task: Option<Task<()>>,
    image: Option<Arc<RenderImage>>,
    // 内嵌缩略图仅供显示, 不能参与复制, 交接或替代高清帧
    draft: Option<Arc<RenderImage>>,
    source: Option<(u32, u32)>,
    reason: &'static str,
    inspector: Option<inspect::Inspector>,
    text_offer: Option<xfm_platform::FileStamp>,
    zoom: Option<f32>,
    offset: Point<Pixels>,
    grab: Option<(Point<Pixels>, Point<Pixels>)>,
    prefs: xfm_core::PreviewSettings,
    sizing: sizing::Sizing,
    icon_sizes: Vec<u32>,
    icon_size: u32,
    gallery: gallery::Gallery,
    wheel: picture::Wheel,
    leaving: Option<picture::Leaving>,
    notice: Option<(&'static str, Task<()>)>,
    dock_confirm: bool,
    resume: Bookmark,
    edge: u32,
    serial: u64,
    numbers: LineNumbers,
    _window_observers: Option<(Subscription, Subscription)>,
    pane: Option<pane::Embedded>,
    comparing: bool,
    compare_gesture: std::cell::Cell<bool>,
}

impl Preview {
    fn locate_hit(&mut self, cx: &mut Context<Self>) {
        if let Origin::List(pane, tab) = self.origin
            && let Ok(Some(query)) = self.owner.read_with(cx, |o, _| {
                let t = o.pane(pane).tab();
                if t.id != tab {
                    return None;
                }
                t.visible()?.hit(&self.entry.path).map(|h| h.0.clone())
            })
            && !query.is_empty()
            && let Some(reader) = self.reader.as_mut()
        {
            reader.find_query(query, false, false, cx)
        }
    }

    fn new(
        owner: WeakEntity<Workspace>,
        parent: AnyWindowHandle,
        origin: Origin,
        entry: Entry,
        platform: Arc<dyn xfm_platform::Platform>,
        numbers: LineNumbers,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            if let Some(reader) = &mut this.reader {
                for frame in reader.take_frames() {
                    cx.drop_image(frame, None);
                }
            }
        })
        .detach();
        Preview {
            platform: platform.clone(),
            numbers,
            _window_observers: None,
            pane: None,
            comparing: false,
            compare_gesture: Default::default(),
            owner,
            parent,
            origin,
            entry,
            layout: Layout::Standard,
            network: Default::default(),
            focus: cx.focus_handle(),
            pdf: None,
            media: None,

            summary: None,

            folders: Default::default(),
            opened_folder: None,

            wall: None,

            photo_task: None,

            details: Default::default(),
            media_info: Default::default(),
            zip_editor: None,

            zip_hidden: false,
            #[cfg(windows)]
            zip_drop: None,
            archive: None,
            reader: None,
            table: None,
            #[cfg(target_os = "macos")]
            embedded: None,
            #[cfg(target_os = "macos")]
            native_failed: false,
            #[cfg(windows)]
            device: device::State::new(platform.clone()),
            provider: Provider::start(platform, render).ok(),
            idle_cleanup: None,
            task: None,
            image: None,
            draft: None,
            source: None,
            reason: xfm_core::tr("正在加载"),
            inspector: None,
            text_offer: None,
            zoom: None,
            offset: Point::default(),
            grab: None,
            prefs: Default::default(),
            sizing: Default::default(),
            icon_sizes: Vec::new(),
            icon_size: 0,
            gallery: Default::default(),
            wheel: Default::default(),
            leaving: None,
            notice: None,
            dock_confirm: false,
            resume: Default::default(),
            edge: 0,
            serial: 0,
        }
    }
    #[cfg(feature = "perf-probe")]
    pub(crate) fn probe_content(&self) -> &'static str {
        #[cfg(target_os = "macos")]
        if self.embedded.is_some() {
            return "quick-look";
        }
        if self.source == Some((4000, 6000)) && self.image.is_some() {
            return "photo-24mp";
        }
        if self.reader.is_some() {
            "text"
        } else {
            self.reason
        }
    }

    fn change_file(
        &mut self,
        file: Entry,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.guard_zip(window, cx) {
            return;
        }
        self.clear_wall(window);
        self.opened_folder = None;
        self.origin = origin;
        #[cfg(target_os = "macos")]
        if matches!(self.origin, Origin::List(..))
            && self
                .owner
                .update(cx, |owner, cx| {
                    owner.try_quick_look(
                        &file,
                        owner.desktop.preview.mac_engine,
                        &self.origin,
                        None,
                        self.parent,
                        cx,
                    )
                })
                .unwrap_or(false)
        {
            window.remove_window();
            return;
        }
        let leaving = if xfm_preview::is_image(&file) {
            self.take_picture(window, cx)
        } else {
            None
        };
        self.network.manual = false;
        self.entry = file;
        self.resume = Default::default();
        self.icon_size = 0;
        let next = Layout::for_file(&self.entry, &self.origin);
        #[cfg(windows)]
        let next = next.for_device(self.device.source.is_some());
        let changed = self.layout != next;
        // 连续切歌时保留展开详情前的尺寸, 收起后仍能回到紧凑布局.
        if changed || next != Layout::Audio {
            self.sizing = Default::default();
        }
        self.layout = next;
        self.load(false, window, cx);
        self.leaving = leaving;
        if changed
            && !window.is_maximized()
            && !window.is_fullscreen()
            && let Ok(saved) = self.owner.read_with(cx, |owner, _| next.saved(owner))
        {
            let mut target = next.opening(saved, None, window, cx).get_bounds().size;
            if next == Layout::Audio && self.media_info.open {
                target = self.expanded_audio_size(target);
            }
            if matches!(next, Layout::Folder | Layout::Standard) {
                self.sizing.automatic = Some(target);
            }
            self.resize_after_event(target, window, cx);
        }
    }
    fn clear(&mut self, window: &mut Window) {
        if let Some(draft) = self.draft.take() {
            let _ = window.drop_image(draft);
        }
        if let Some(doc) = self.pdf.take() {
            doc.release(window);
        }
        self.release_media(window);
        if let Some(old) = self.image.take() {
            let _ = window.drop_image(old);
        }
    }
    fn device_file(&self) -> bool {
        #[cfg(windows)]
        {
            self.device.source.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    #[cfg(not(windows))]
    fn partial_device(&self) -> bool {
        false
    }
    fn album_single(&self) -> bool {
        self.wall.as_ref().is_some_and(|w| w.single.is_some())
    }
    fn album_loaded(&self) -> bool {
        self.wall.is_some()
    }
    fn toggle_info(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.media_info_available() {
            self.toggle_media_info(win, cx);
            return true;
        }
        self.toggle_photo_info(win, cx)
    }
    fn displayed_entry(&self) -> &Entry {
        if let Some(wall) = &self.wall
            && let Some(i) = wall.single
        {
            return &wall.album.images[i];
        }
        &self.entry
    }
    fn reset(&mut self, window: &mut Window) {
        {
            self.clear_wall(window);
            self.summary = None;
            if self.opened_folder.is_none() {
                self.folders = Default::default();
            }
        }
        self.reset_content(window);
    }
    fn reset_content(&mut self, window: &mut Window) {
        #[cfg(windows)]
        self.device.cancel();
        self.stop_prefetch();
        self.network.remote = false;

        {
            self.photo_task = None;
            self.details.reset();
            self.media_info.reset();
        }
        self.network.offer = false;
        self.inspector = None;
        self.text_offer = None;
        self.network.held = false;
        self.task = None;
        self.serial = self.serial.wrapping_add(1);
        #[cfg(target_os = "macos")]
        {
            self.embedded = None;
            self.native_failed = false;
        }
        if let Some(pane) = &mut self.pane {
            pane.placeholder = None;
        }
        self.forget_picture(window);
        self.icon_sizes.clear();
        self.notice = None;
        self.clear(window);
        self.source = None;
        if let Some(reader) = &mut self.reader {
            for frame in reader.take_frames() {
                let _ = window.drop_image(frame);
            }
        }
        self.reader = None;
        self.table = None;
        self.zip_editor = None;
        self.archive = None;
        self.reason = xfm_core::tr("正在加载");
        self.zoom = None;
        self.offset = Point::default();
        self.grab = None;
    }
    fn hex_button(p: theme::Palette, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("preview-hex")
            .cursor_pointer()
            .rounded(theme::RADIUS)
            .px(px(5.))
            .py(px(3.))
            .text_size(px(12.))
            .text_color(p.muted)
            .hover(move |d| d.bg(p.hover).text_color(p.accent))
            .child("HEX")
            .tooltip(|w, cx| {
                gpui_component::tooltip::Tooltip::new(xfm_core::tr("十六进制预览 (Alt+H)"))
                    .build(w, cx)
            })
            .on_click(cx.listener(|v, _, w, cx| v.inspector_start(None, w, cx)))
    }
    fn dock_button(p: theme::Palette, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("preview-dock")
            .flex_none()
            .cursor_pointer()
            .rounded(theme::RADIUS)
            .hover(move |d| d.bg(p.hover))
            .p(px(5.))
            .tooltip(|win, cx| {
                gpui_component::tooltip::Tooltip::new(xfm_core::tr("停靠到预览窗格")).build(win, cx)
            })
            .child(icon("sidebar-right").size(px(16.)))
            .on_click(cx.listener(|this, _, win, cx| this.dock(win, cx)))
    }
    // 每次换文件替换一次性任务, 不在动画播放或绘制每一帧时重新计时
    fn schedule_trim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.idle_cleanup = Some(cx.spawn_in(window, async move |weak, cx| {
            // 保留原有翻图预读窗口, 共享缩略图按实际访问时间独立回收
            for (seconds, deep) in [(15, false), (45, true)] {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(seconds))
                    .await;
                if weak
                    .update_in(cx, |this, win, cx| {
                        let low = this.platform.is_memory_low();
                        if let Some(provider) = &this.provider {
                            provider.trim_idle(deep || low);
                        }
                        if let Some(reader) = &mut this.reader {
                            reader.trim_pictures(win);
                        }
                        if let Some(wall) = &mut this.wall
                            && (wall.single.is_some() || low)
                        {
                            wall.trim_idle(win, low);
                        }
                        if low {
                            let _ = this
                                .owner
                                .read_with(cx, |ws, _| ws.thumbnails.release_pressure());
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn load(&mut self, high: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.schedule_trim(window, cx);
        let trial = self.font_trial(cx);
        if !high {
            if self.album_single() {
                self.reset_content(window);
            } else {
                self.reset(window);
            }
            if self.pane.is_none() {
                window.set_window_title(&preview_title(self.displayed_entry()));
            }
        } else {
            self.task = None;
            self.serial = self.serial.wrapping_add(1);
        }
        #[cfg(windows)]
        if self.device.source.is_some() && self.begin_device(high, window, cx) {
            return;
        }
        if !high && self.inspectable() && xfm_preview::font::supports(&self.displayed_entry().path)
        {
            if self.pane.is_none() && !self.album_loaded() {
                self.prepare_gallery(window, cx);
            }
            let trial = self
                .resume
                .font_trial
                .take()
                .or(trial)
                .unwrap_or_else(|| (String::new(), if self.pane.is_some() { 3 } else { 5 }));
            self.inspector_start(Some(trial), window, cx);
            return;
        }
        self.load_provider(high, window, cx);
    }
    fn load_provider(&mut self, high: bool, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let quick_look::MacRequest {
            native_view,
            check_access: checked_window,
        } = self.mac_preview_request();
        #[cfg(not(target_os = "macos"))]
        let (native_view, checked_window) = (false, false);
        if !high && !native_view && self.pane.is_none() {
            self.prepare_gallery(window, cx);
        }
        if !high && !native_view && self.receive_picture(window, cx) {
            return;
        }
        let Some(provider) = &self.provider else {
            self.reason = xfm_core::tr("无法启动预览任务");
            return;
        };
        let area = self.stage_bounds(window).size;
        self.edge = if high {
            detail_edge(
                self.source,
                self.scale(window) * window.scale_factor(),
                self.zoom.is_some(),
            )
        } else {
            picture_edge(area, window.scale_factor())
        };
        let show_hidden = if let Some(pane) = &self.pane {
            pane.show_hidden
        } else {
            self.entry.kind == xfm_core::Kind::Directory
                && self
                    .owner
                    .read_with(cx, |owner, _| {
                        let pane = match self.origin {
                            Origin::List(pane, _) => pane,
                            Origin::Station(_) => owner.file_target(),
                        };
                        owner.pane(pane).tab().sort.show_hidden
                    })
                    .unwrap_or(false)
        };
        let station = match &self.origin {
            _ if self.opened_folder.is_some() => None,
            Origin::Station(source) => Some(source.clone()),
            Origin::List(..) => None,
        };
        #[cfg(windows)]
        let active_rx = if let Some(copy) = &self.device.active {
            let local = copy.entry.clone();
            Some(if self.pane.is_some() {
                provider.request_pane_with(
                    local,
                    self.edge,
                    xfm_preview::PaneOptions {
                        icon_size: self.icon_size,
                        ..Default::default()
                    },
                )
            } else if self.icon_size != 0 {
                provider.request_icon(local, self.edge, false, self.icon_size)
            } else {
                provider.request(local, self.edge, None, false)
            })
        } else {
            None
        };
        #[cfg(not(windows))]
        let active_rx = None;
        // 只扣掉当前选择已经等待的时间, 网络目录和文件共用原延迟预算
        let waited = std::mem::take(&mut self.resume.waited);
        let folder_rx = if active_rx.is_some() {
            active_rx
        } else if let Some(wall) = &self.wall
            && let Some(i) = wall.single
        {
            provider.request_photo(
                wall.album.clone(),
                i,
                self.edge,
                self.icon_size,
                self.pane.is_some(),
            )
        } else if self.entry.kind == xfm_core::Kind::Directory && !native_view {
            let mut network = self.prefs.network;
            if self.pane.is_some() && station.is_none() {
                network.delay_ms = network.delay_ms.saturating_sub(waited);
            }
            Some(provider.request_folder(
                self.entry.clone(),
                xfm_preview::PaneOptions {
                    station: station.clone().or_else(|| self.manual_folder_identity()),
                    show_hidden,
                    network,
                    manual: self.folder_manual(),
                    restore_album: self.resume.wall.is_some(),
                    ..Default::default()
                },
                self.prefs.network_folders,
            ))
        } else {
            None
        };
        let rx = if let Some(rx) = folder_rx {
            rx
        } else if self.pane.is_some()
            || self.opened_folder.is_some()
            || checked_window
            || matches!(self.layout, Layout::Video | Layout::Audio)
        {
            let mut network = self.prefs.network;
            if station.is_none() {
                network.delay_ms = network.delay_ms.saturating_sub(waited);
            }
            provider.request_pane_with(
                self.entry.clone(),
                self.edge,
                xfm_preview::PaneOptions {
                    restore_album: false,
                    viewport: (!high
                        && self.pane.is_some()
                        && self.resume.zoom.is_none()
                        && area.width > px(0.)
                        && area.height > px(0.))
                    .then(|| {
                        let dpi = window.scale_factor();
                        (
                            (f32::from(area.width) * dpi).ceil() as u32,
                            (f32::from(area.height) * dpi).ceil() as u32,
                        )
                    }),
                    station,
                    icon_size: self.icon_size,
                    show_hidden,
                    network,
                    manual: self.network.manual || high,
                    prepare_media: true,
                    #[cfg(target_os = "macos")]
                    native_view,
                },
            )
        } else if self.icon_size != 0 {
            if let Some(source) = station {
                provider.request_station_icon(self.entry.clone(), self.edge, source, self.icon_size)
            } else {
                provider.request_icon(self.entry.clone(), self.edge, false, self.icon_size)
            }
        } else if cfg!(windows)
            && !high
            && station.is_none()
            && self
                .entry
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    ["jpg", "jpeg", "jpe", "png", "bmp"]
                        .iter()
                        .any(|ext| e.eq_ignore_ascii_case(ext))
                })
        {
            provider.request_fitted_image(self.entry.clone(), self.edge, self.image_fit(window, cx))
        } else {
            provider.request(self.entry.clone(), self.edge, station, show_hidden)
        };
        self.receive_content(rx, high, show_hidden, window, cx);
    }

    fn receive_content(
        &mut self,
        rx: async_channel::Receiver<Output<Arc<RenderImage>>>,
        high: bool,
        show_hidden: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let serial = self.serial;
        let deadline = cx.background_executor().timer(loading::FIRST_CONTENT_LIMIT);
        self.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let mut responses = loading::Responses::new(rx, deadline);
            while let Some(output) = responses.next().await {
                let Ok(Some(delay)) = weak.update_in(cx, |this, win, cx| {
                    if this.serial != serial {
                        return None;
                    }
                    let delay = match output {
                        Output::ImageDraft {
                            image,
                            source,
                            edge,
                        } => {
                            this.edge = edge;
                            if let Some(image) = image {
                                this.clear(win);
                                this.forget_picture(win);
                                this.source = Some(source);
                                this.draft = Some(image);
                                this.restore_picture();
                                this.fit_first_picture(win, cx);
                                cx.notify();
                            }
                            // 没有终帧仍须响应超时, 取消和文件变更
                            return Some(std::time::Duration::ZERO);
                        }
                        Output::Album(album, tree) => {
                            let deferred = tree.is_none() && !album.remote;
                            if !deferred {
                                this.summary =
                                    tree.map(|value| this.folders.reset(value, show_hidden));
                            }
                            this.network.remote = album.remote;
                            let manual = this.folder_manual();
                            let store = this
                                .owner
                                .read_with(cx, |owner, _| owner.thumbnails.clone())
                                .ok()?;
                            let prefer_tree = this.resume.wall.is_none() && this.folders.mixed();
                            let mut wall = waterfall::Wall::new(
                                album,
                                store,
                                this.prefs.thumbnails,
                                this.resume.wall.take(),
                                this.pane.is_some(),
                                manual,
                            );
                            wall.deferred = deferred;
                            if deferred || (prefer_tree && !wall.album.remote) {
                                wall.tree = true;
                            }
                            if wall.single.is_some() {
                                let view = cx.weak_entity();
                                win.on_next_frame(move |win, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if this.serial == serial && this.album_single() {
                                            this.load(false, win, cx);
                                        }
                                    });
                                });
                            }
                            this.wall = Some(wall);
                            this.reason = "";
                            std::time::Duration::ZERO
                        }

                        Output::Summary(value) => {
                            this.summary = Some(this.folders.reset(value, show_hidden));
                            this.reason = "";
                            std::time::Duration::ZERO
                        }
                        #[cfg(target_os = "macos")]
                        Output::NativePreview => {
                            this.media_info.allowed = true;
                            this.embedded =
                                crate::context_menu::macos::appkit_view(win).and_then(|view| {
                                    let platform = this
                                        .owner
                                        .read_with(cx, |owner, _| owner.browser.platform.clone())
                                        .ok()?;
                                    // 仅在当前预览窗口仍存活且请求序号匹配时, 从主线程借用视图
                                    unsafe {
                                        platform.mac_embed_preview(
                                            view,
                                            &this.entry.path,
                                            f64::from(FOOTER_HEIGHT),
                                        )
                                    }
                                    .ok()
                                    .map(std::rc::Rc::from)
                                });
                            if this.embedded.is_none() && this.has_builtin_fallback() {
                                this.native_failed = true;
                                this.serial = this.serial.wrapping_add(1);
                                this.load_provider(false, win, cx);
                                return None;
                            }
                            this.reason = if this.embedded.is_some() {
                                ""
                            } else {
                                xfm_core::tr("无法打开系统预览")
                            };
                            std::time::Duration::ZERO
                        }
                        Output::Pdf(pages, tx) => {
                            this.pdf = Some(Pdf::new(pages, tx, this.resume.pdf));
                            std::time::Duration::ZERO
                        }
                        Output::Page(request, frame) => {
                            if let Some(doc) = &mut this.pdf
                                && doc.receive(request, frame, win)
                            {
                                this.reason = "";
                            }
                            std::time::Duration::ZERO
                        }
                        Output::MediaFailed => {
                            // Open 在首帧前到达, 失败后退出播放器视图才能显示原因
                            this.release_media(win);
                            this.media_info.allowed = true;
                            this.reason =
                                xfm_core::tr("系统无法播放此文件, 请检查文件或媒体解码器");
                            std::time::Duration::ZERO
                        }
                        Output::Media(event) => {
                            this.media_info.allowed = true;
                            this.receive_media(event, win, cx);
                            std::time::Duration::ZERO
                        }
                        Output::Archive(mut archive) => {
                            if let Some(opened) = this.resume.opened.take() {
                                archive.restore_opened(&opened);
                            }
                            this.archive = Some(*archive);
                            this.prepare_zip(win, cx);
                            this.reason = "";
                            std::time::Duration::ZERO
                        }
                        Output::Workbook(book) => {
                            this.open_workbook(book, cx);
                            this.reason = "";
                            std::time::Duration::ZERO
                        }
                        Output::Delimited(doc, sheet) => {
                            this.delimited(sheet, doc.label());
                            let mut reader = document::Reader::new(doc);
                            reader.restore(this.resume.text);
                            this.reader = Some(reader);
                            this.locate_hit(cx);
                            this.reason = "";
                            std::time::Duration::ZERO
                        }
                        Output::Text(mut slice, port) => {
                            if let Some(sheet) = slice.table.take() {
                                this.delimited(sheet, slice.codec.name());
                            }
                            this.reader =
                                Some(document::Reader::open(slice, port, this.resume.text, cx));
                            this.locate_hit(cx);
                            this.reason = "";
                            std::time::Duration::ZERO
                        }
                        Output::TextUpdate(rev, mut update) => {
                            if let xfm_preview::document::stream::Update::Show(slice, _) =
                                &mut update
                                && this.reader.as_ref().is_some_and(|r| r.accepts(rev))
                                && let Some(sheet) = slice.table.take()
                            {
                                this.delimited(sheet, slice.codec.name());
                            }
                            if this.grid_mode()
                                && this.reader.as_ref().is_some_and(|r| r.accepts(rev))
                                && let xfm_preview::document::stream::Update::Note(reason) = &update
                            {
                                if let Some(table) = &mut this.table {
                                    table.show_raw();
                                }
                                this.flash(xfm_core::tr(reason), cx);
                            }
                            let idle =
                                matches!(update, xfm_preview::document::stream::Update::Unchanged);
                            if let Some(reader) = &mut this.reader
                                && reader.receive(rev, update, cx)
                                && !this.grid_mode()
                            {
                                this.focus.focus(win);
                            }
                            if idle {
                                return Some(std::time::Duration::ZERO);
                            }
                            std::time::Duration::ZERO
                        }
                        Output::Document(doc, cover) => {
                            let mut reader = document::Reader::new(doc);
                            reader.restore(this.resume.text);
                            reader.prepare_pictures(this.platform.clone(), cover, cx);
                            this.reader = Some(reader);
                            this.locate_hit(cx);
                            this.reason = "";
                            std::time::Duration::ZERO
                        }
                        Output::Icon {
                            image,
                            source,
                            sizes,
                        } => {
                            this.clear(win);
                            this.image = Some(image);
                            this.source = Some(source);
                            this.icon_sizes = sizes;
                            this.reason = "";
                            this.edge = 4096;
                            this.restore_picture();
                            this.fit_first_picture(win, cx);
                            this.prefetch_neighbors(win, cx);
                            this.pane_neighbors(win, cx);
                            std::time::Duration::ZERO
                        }
                        Output::NetworkSource => {
                            this.network.remote = true;
                            return Some(std::time::Duration::ZERO);
                        }
                        Output::Network(reason) => {
                            this.network.remote = true;
                            this.network.offer = true;
                            this.reason = reason;
                            std::time::Duration::ZERO
                        }
                        Output::Binary(stamp) => {
                            this.reason = xfm_core::tr("文件信息");
                            let view = cx.weak_entity();
                            win.on_next_frame(move |w, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if v.serial == serial {
                                        v.begin_inspector(None, Some(stamp), w, cx);
                                    }
                                });
                            });
                            std::time::Duration::ZERO
                        }
                        Output::TextOffer(stamp) => {
                            this.text_offer = Some(stamp);
                            this.reason = xfm_core::tr("文件信息");
                            std::time::Duration::ZERO
                        }
                        Output::Info(icon, reason) => {
                            if !high {
                                this.clear(win);
                                this.image = icon;
                                this.source = None;
                            }
                            this.reason = xfm_core::tr(reason);
                            std::time::Duration::ZERO
                        }
                        Output::Frame {
                            image,
                            source,
                            delay,
                        } => {
                            let first = this.source.is_none() || this.draft.is_some();
                            this.clear(win);
                            this.source = Some(source);
                            this.image = Some(image);
                            this.reason = "";
                            if first {
                                this.restore_picture();
                                this.fit_first_picture(win, cx);
                                this.prefetch_neighbors(win, cx);
                                this.pane_neighbors(win, cx);
                            }
                            if !high && first && (this.pane.is_some() || this.zoom.is_some()) {
                                let view = cx.weak_entity();
                                win.on_next_frame(move |win, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if serial == this.serial {
                                            this.upgrade_if_needed(win, cx);
                                        }
                                    });
                                });
                            }
                            delay
                        }
                    };
                    // PDF 页数只是元数据, 要等当前请求的页面实际显示. 此后翻页,
                    // 暂停播放或动画帧间隔再长, 都不应该被首次加载计时打断
                    if this.pdf.as_ref().is_none_or(Pdf::displayed) {
                        if let Some(pane) = &mut this.pane {
                            pane.placeholder = None;
                        }
                        this.forget_picture(win);
                        responses.displayed();
                    }
                    cx.notify();
                    Some(delay)
                }) else {
                    break;
                };
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
            }
        }));
        cx.notify();
    }
    fn scale(&self, window: &Window) -> f32 {
        let Some(source) = self.source else { return 1. };
        self.zoom.unwrap_or_else(|| {
            photo_info::layout::fit(
                self.picture_bounds(window).size,
                source,
                window.scale_factor(),
            )
        })
    }
    fn zoom_to(&mut self, scale: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.is_none() {
            return;
        }
        self.network.held = false;
        self.zoom = scale.map(|s| s.clamp(0.005, 32.));
        self.compare_gesture.set(self.comparing);
        self.offset = Point::default();
        self.upgrade_if_needed(window, cx);
        cx.notify();
    }
    fn upgrade_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((w, h)) = self.source else { return };
        if !self.network.held
            && (!self.network.remote || self.zoom.is_some())
            && self.edge < 4096
            && self.image.as_ref().is_some_and(|im| {
                let actual = im.size(0);
                actual.width.0 < w as i32 || actual.height.0 < h as i32
            })
            && self.scale(window) * w.max(h) as f32 * window.scale_factor()
                > self.edge as f32 * 1.05
        {
            self.load(true, window, cx);
        }
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "h"
            && event.keystroke.modifiers.alt
            && self.inspectable()
            && !event.is_held
        {
            self.inspector_start(None, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.zip_key(event, window, cx) {
            return;
        }
        // 切项时播放器会先释放, 即使新项目无法解码, 第一次 Esc 也只还原窗口
        if event.keystroke.key == "escape" && window.is_fullscreen() {
            if !event.is_held {
                window.toggle_fullscreen();
            }
            cx.stop_propagation();
            return;
        }
        if self.dock_confirm {
            if event.keystroke.key == "escape" {
                self.dock_confirm = false;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }

        if event.keystroke.key == "i"
            && event.keystroke.modifiers == Default::default()
            && self.toggle_info(window, cx)
        {
            cx.stop_propagation();
            return;
        }

        if self.wall_key(event, window, cx) {
            return;
        }
        let mods = event.keystroke.modifiers;
        let primary = mods.control || (cfg!(target_os = "macos") && mods.platform);
        let key = event.keystroke.key.as_str();
        if self.table_key(event, window, cx)
            || self.text_key(event, window, cx)
            || self.pdf_key(event, cx)
            || self.folder_key(event, window, cx)
        {
            return;
        }

        if self.copy_key(event, window, cx) {
            return;
        }
        if let Some(archive) = &self.archive
            && key == "c"
            && primary
        {
            archive.copy(cx);
            cx.stop_propagation();
            return;
        }
        if !self.grid_mode()
            && let Some(r) = &mut self.reader
        {
            let action = match key {
                "a" if primary => "全选",
                "c" if primary => "复制",
                "pageup" if mods == Default::default() => "上页",
                "pagedown" if mods == Default::default() => "下页",
                _ => "",
            };
            if !action.is_empty() {
                r.action(action, cx);
                cx.stop_propagation();
                return;
            }
        }
        if event.keystroke.modifiers != Default::default() {
            return;
        }
        match event.keystroke.key.as_str() {
            "space" | "escape" => {
                if !event.is_held {
                    window.remove_window();
                }
            }
            "left" | "right" => self.browse(if key == "right" { 1 } else { -1 }, true, window, cx),
            "up" | "down" => self.browse(if key == "down" { 1 } else { -1 }, false, window, cx),
            "0" => self.zoom_to(None, window, cx),
            "1" => self.zoom_to(Some(1. / window.scale_factor()), window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn preview_title(entry: &Entry) -> String {
    xfm_core::i18n::render(
        "{} - XFM 快速预览",
        &[entry.name().to_string_lossy().into_owned()],
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LineNumbers {
    document: bool,
    code: bool,
    hex: bool,
}

fn line_numbers(owner: &Workspace) -> LineNumbers {
    let opts = &owner.desktop.view;
    LineNumbers {
        document: opts.document_line_numbers,
        code: opts.code_line_numbers,
        hex: opts.hex_line_numbers,
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        #[cfg(windows)]
        if let Some(drop) = &self.zip_drop {
            drop.set((self.zip_ready() && !self.zip_hidden).then_some(self.serial));
        }
        if self.zip_hidden {
            return div().size_full().bg(p.canvas).into_any_element();
        }
        if self.inspector.is_some() {
            return self.inspector_view(p, window, cx).into_any_element();
        }
        let mut stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        let embedded = self.pane.is_some();
        if let Some(pane) = &self.pane {
            stage = stage.child(pane.measure(cx));
        }
        let mut info = self
            .displayed_entry()
            .size
            .map(format_size)
            .unwrap_or_default();
        let mut labels = vec!["上一项", "下一项"];

        let summary = if self.wall.as_ref().is_some_and(waterfall::Wall::grid) {
            let grid = div().relative().size_full().overflow_hidden();
            Some((self.wall_stage(grid, p, window, cx), String::new()))
        } else if self.album_single() {
            None
        } else {
            self.summary
                .as_ref()
                .map(|value| summary::view(value, self, p, cx))
        };
        #[cfg(windows)]
        let device_offer = self.device.source.is_some() && self.network.offer;
        #[cfg(not(windows))]
        let device_offer = false;
        if device_offer {
            stage = stage
                .flex_col()
                .gap(theme::GAP)
                .child(self.reason)
                .child(self.network_controls(cx));
        } else if let Some((view, status)) = summary {
            stage = stage.child(view);
            info = status;
        } else if let Some(player) = &self.media {
            stage = stage.child(player.view(
                &self.entry.name().to_string_lossy(),
                &self.entry.extension().unwrap_or_default().to_string_lossy(),
                &info,
                self.media_info.shows_report(self.prefs.auto_media_info),
                p,
            ));
        } else if matches!(self.layout, Layout::Audio | Layout::Video) {
            let video = self.layout == Layout::Video;
            let show_reason =
                !self.reason.is_empty() && (!video || self.reason != xfm_core::tr("正在加载"));
            let ext = self
                .entry
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase();
            let kind = if video {
                xfm_core::tr("视频")
            } else {
                xfm_core::tr("音频")
            };
            let detail = format!("{ext} {kind}    {info}");
            info = self
                .entry
                .modified
                .and_then(modified_text)
                .map(|s| xfm_core::i18n::render("修改时间  {s}", std::slice::from_ref(&s)))
                .unwrap_or_default();
            let symbol = if video {
                "preview-video"
            } else {
                "preview-music"
            };
            stage = stage
                .px(px(18.))
                .gap(px(16.))
                .child(
                    div()
                        .flex_none()
                        .size(px(60.))
                        .bg(p.selected)
                        .rounded(theme::RADIUS)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.accent)
                        .child(icon(symbol).size(px(32.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .w_full()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_size(px(15.))
                                .line_height(px(20.))
                                .whitespace_normal()
                                .line_clamp(if video && !show_reason { 3 } else { 2 })
                                .text_ellipsis()
                                .overflow_hidden()
                                .child(
                                    self.displayed_entry().name().to_string_lossy().into_owned(),
                                ),
                        )
                        .child(div().text_color(p.muted).child(detail))
                        .when(show_reason, |d| {
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(self.reason),
                            )
                        })
                        .when(self.network.offer, |d| {
                            d.child(self.network_controls(cx).justify_start())
                        }),
                );
        } else if let Some(archive) = &self.archive {
            info = archive.info();
            labels.push("复制目录");
            let compact = self.stage_bounds(window).size.width < px(550.);
            stage = stage.child(archive.view(p, compact, self, cx));
        } else if self.grid_mode() {
            let h = f32::from(self.stage_bounds(window).size.height);
            let bar = self
                .table
                .as_ref()
                .and_then(|t| t.office_scale())
                .map(|z| self.office_bar(p, z, true, cx));
            if let Some(table) = &mut self.table {
                if let Some(bar) = bar {
                    stage = stage.flex_col().child(bar).child(
                        div()
                            .min_h_0()
                            .flex_1()
                            .w_full()
                            .child(table.view(p, h - 29., cx)),
                    );
                } else {
                    stage = stage.child(table.view(p, h, cx));
                }
            }
        } else if let Some(r) = &self.reader {
            if self.table.is_some() {
                labels.push("表格");
            }
            #[cfg(windows)]
            if self.partial_device() {
                labels.push("加载全文");
            }
            labels.extend(r.actions());
            info = r.info();
            #[cfg(windows)]
            if self.partial_device() {
                info = xfm_core::tr("仅显示开头 1 MiB").into();
            }
            let body = r.view(p, self.pane.is_some(), self.numbers, cx);
            if let Some(z) = r.office_scale() {
                stage = stage
                    .flex_col()
                    .child(self.office_bar(p, z, false, cx))
                    .child(div().min_h_0().flex_1().w_full().child(body));
            } else {
                stage = stage.child(body);
            }
        } else if self.pdf.is_some() {
            stage = self.pdf_stage(stage, p, window, cx);
        } else if self.source.is_some() || self.leaving.is_some() {
            labels.extend(["适应窗口", "1:1"]);
            stage = self.photo_stage(stage, p, window, cx);
            if let Some((w, h)) = self.source {
                let scale = self.scale(window) * window.scale_factor() * 100.;
                let pos = self
                    .photo_position()
                    .map_or(String::new(), |(i, n)| format!("{i}/{n}    "));
                info = if window.viewport_size().width < px(560.) && !embedded {
                    format!("{pos}{w} × {h}   {scale:.0}%")
                } else {
                    format!("{pos}{w} × {h}    {info}    {scale:.0}%")
                };
                if let Some(ext) = self.displayed_entry().extension().and_then(|v| v.to_str())
                    && xfm_preview::embedded::supports(ext)
                {
                    info = format!("{}    {info}", xfm_core::tr("内嵌预览"));
                }
            }
        } else if let Some(pane) = &self.pane {
            if pane.placeholder.is_none() {
                stage = stage.flex_col().gap(theme::GAP).child(
                    div()
                        .px(theme::INSET)
                        .w_full()
                        .text_center()
                        .text_color(p.muted)
                        .whitespace_normal()
                        .child(self.reason),
                );
                if self.network.offer {
                    stage = stage.child(self.network_controls(cx));
                }
                if let Some(time) = self.displayed_entry().modified.and_then(modified_text) {
                    info = format!("{info}    {time}");
                }
            }
        } else {
            stage = stage
                .flex_col()
                .gap(px(10.))
                .text_color(p.muted)
                .child(if let Some(img_data) = &self.image {
                    img(img_data.clone()).size(px(64.)).into_any_element()
                } else {
                    crate::icons::file::entry(self.displayed_entry(), p)
                        .size(px(48.))
                        .into_any_element()
                })
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .truncate()
                        .text_color(p.text)
                        .child(self.displayed_entry().name().to_string_lossy().into_owned()),
                )
                .child(self.reason)
                .when(self.network.offer, |d| d.child(self.network_controls(cx)))
                .child(
                    self.displayed_entry()
                        .modified
                        .and_then(modified_text)
                        .unwrap_or_default(),
                );
        }
        if let Some(stamp) = self.text_offer {
            use gpui_component::{Sizable, button::Button};
            let serial = self.serial;
            stage = stage.child(
                Button::new("preview-as-text")
                    .small()
                    .label(xfm_core::tr("以文本方式预览"))
                    .on_click(cx.listener(move |this, _, win, cx| {
                        if this.serial != serial || this.text_offer != Some(stamp) {
                            return;
                        }
                        let Some(provider) = &this.provider else {
                            return;
                        };
                        let rx = provider.request_local_text(this.displayed_entry().clone(), stamp);
                        this.reset_content(win);
                        this.receive_content(rx, false, false, win, cx);
                    })),
            );
        }
        if (!embedded || self.album_single())
            && self.source.is_none()
            && self.leaving.is_none()
            && xfm_preview::is_image(self.displayed_entry())
        {
            stage = stage.on_scroll_wheel(cx.listener(Self::picture_wheel));
        }
        #[cfg(target_os = "macos")]
        if let Some(native) = self.embedded.clone() {
            // 在 GPUI 布局完成后将 Quick Look 子视图限制在画面区域内.
            let hidden = self.dock_confirm || window.has_active_dialog(cx);
            stage = stage.child(
                gpui::canvas(
                    move |area, w, cx| {
                        let n = |x: Pixels| f64::from(f32::from(x) * w.content_zoom(cx));
                        native.place(
                            n(area.origin.x),
                            n(area.origin.y),
                            n(area.size.width),
                            n(area.size.height),
                            hidden,
                        );
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            );
        }
        #[cfg(target_os = "macos")]
        if self.zip_ready() {
            stage = stage.on_drop(cx.listener(|v, files: &gpui::ExternalPaths, w, cx| {
                if !files.paths().is_empty()
                    && !w.has_active_dialog(cx)
                    && v.owner
                        .read_with(cx, |o, _| !o.privacy.active())
                        .unwrap_or(false)
                {
                    v.import_zip(files.paths().to_vec(), w, cx);
                }
            }));
        }
        let media_info = self.media_info_available();
        if media_info {
            if embedded {
                stage = stage.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, win, _| {
                        this.focus.focus(win);
                    }),
                );
            }
            stage = self.media_info_stage(stage, p, window, cx);
        }
        if let Some((text, _)) = &self.notice {
            info = (*text).to_string();
        }
        let photos = xfm_preview::is_image(&self.entry);
        if photos {
            labels[0] = "上一张";
            labels[1] = "下一张";
        }

        let album_bar = self.wall_bar(p, window, &info, cx);

        if self.album_single() {
            labels.clear();
        }
        let bar = div()
            .flex()
            .items_center()
            .h(if embedded {
                theme::ROW
            } else {
                px(FOOTER_HEIGHT)
            })
            .flex_shrink_0()
            .px(if embedded { theme::GAP } else { theme::INSET })
            .gap(if embedded { px(1.) } else { theme::GAP })
            .when(embedded, |d| d.text_size(px(12.)).overflow_hidden())
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.border)
            .child(if let Some(controls) = album_bar {
                controls.into_any_element()
            } else if let Some(table) = &self.table
                && !table.raw()
                && self.notice.is_none()
            {
                let width = f32::from(self.stage_bounds(window).size.width)
                    - if embedded { 12. } else { 126. };
                table.bar(p, width, cx).into_any_element()
            } else if let Some(player) = &self.media {
                player.controls(p, embedded, window, cx).into_any_element()
            } else if let Some(pdf) = &self.pdf
                && self.notice.is_none()
            {
                pdf.bar(p, embedded, cx).into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.muted)
                    .child(info)
                    .into_any_element()
            })
            .when(
                self.inspectable()
                    && self.media.is_none()
                    && self.table.is_none()
                    && self.pdf.is_none(),
                |d| d.child(Self::hex_button(p, cx)),
            )
            .children(
                labels
                    .into_iter()
                    .enumerate()
                    .skip(if embedded || self.inside_folder() {
                        2
                    } else {
                        0
                    })
                    .map(|(i, label)| {
                        div()
                            .id(("preview-action", i))
                            .px(px(5.))
                            .flex_none()
                            .py(if embedded { px(2.) } else { px(4.) })
                            .rounded(theme::RADIUS)
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.hover))
                            .when(i >= 2, |d| d.child(xfm_core::tr(label)))
                            .when(i < 2, |d| {
                                d.child(icon(if i == 0 { "back" } else { "forward" }).size(px(15.)))
                                    .tooltip(move |win, cx| {
                                        gpui_component::tooltip::Tooltip::new(xfm_core::tr(label))
                                            .build(win, cx)
                                    })
                            })
                            .on_click(cx.listener(move |this, _, win, cx| {
                                if !embedded {
                                    this.focus.focus(win);
                                }
                                match i {
                                    0 | 1 => {
                                        this.browse(if i == 1 { 1 } else { -1 }, photos, win, cx)
                                    }
                                    #[cfg(windows)]
                                    _ if label == "加载全文" => {
                                        this.network.manual = true;
                                        this.load(false, win, cx);
                                    }
                                    _ if label == "表格" => this.toggle_raw(win, cx),
                                    _ if label == "复制目录" => {
                                        if let Some(a) = &this.archive {
                                            a.copy(cx);
                                        }
                                    }
                                    _ if this.reader.is_some() => {
                                        if let Some(r) = &mut this.reader {
                                            r.action(label, cx);
                                        }
                                    }
                                    _ if label == "适应窗口" => this.zoom_to(None, win, cx),
                                    _ => this.zoom_to(Some(1. / win.scale_factor()), win, cx),
                                }
                            }))
                    }),
            );

        let bar = bar.children(self.photo_button(p, cx));
        let bar = bar.when(media_info, |b| b.child(self.media_info_button(p, cx)));
        let bar = bar.when(!embedded, |d| d.child(Self::dock_button(p, cx)));
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.text)
            .text_size(theme::BODY_TEXT)
            .font_family(theme::FONT)
            .when(self.live_text() || self.grid_mode(), |d| {
                d.on_action(
                    cx.listener(|this, _: &crate::commands::FocusFilter, w, cx| {
                        if this.grid_mode() {
                            this.table_prompt(false, w, cx);
                        } else {
                            this.text_prompt(false, w, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
            })
            .when(
                embedded
                    && (self.inside_folder()
                        || self.table.is_some()
                        || self.reader.is_some()
                        || self.pdf.is_some()
                        || self.archive.is_some()
                        || self.album_loaded()
                        || media_info
                        || photos),
                |d| {
                    d.track_focus(&self.focus)
                        .on_mouse_down(MouseButton::Left, |_, win, _| win.prevent_default())
                        .on_key_down(cx.listener(Self::pane_key))
                },
            )
            .when(!embedded, |d| {
                d.track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key))
            })
            .children(self.folder_bar(p, cx))
            .child(stage)
            .when(self.icon_sizes.len() > 1, |d| {
                d.child(self.icon_strip(p, cx))
            })
            .child(bar)
            .when(self.dock_confirm, |d| d.child(self.dock_message(p, cx)))
            .children(self.zip_prompt(p, cx))
            .into_any_element()
    }
}
