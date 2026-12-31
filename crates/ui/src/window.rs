pub(crate) mod bin;

pub(crate) mod batch;
pub(crate) mod cloud;
pub(crate) mod collection;
mod compare;
#[cfg(windows)]
pub(crate) mod computer;
mod counts;
pub(crate) mod dashboard;
pub(crate) mod daylight;
mod external;
mod glow;
mod menu_state;
pub(crate) mod network;
mod places;
mod preview_pane;
pub(crate) mod privacy;
#[cfg(feature = "perf-probe")]
mod probe;
mod quick;
pub(crate) mod split;
mod terminal;
pub(crate) mod toolbar;
mod tools;
mod workspaces;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    App, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable, IntoElement, Menu,
    MenuItem, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection,
    Pixels, ScrollHandle, Stateful, Subscription, Window, div, prelude::*, px,
};
#[cfg(not(target_os = "macos"))]
use gpui_component::menu::AppMenuBar;
use gpui_component::{
    Disableable, Root, Selectable, Side, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::{Scrollbar, ScrollbarShow},
};
use xfm_core::{
    FavoriteList, Intent, Navigation, PaneState, RenamePolicy, Session, SortKey, ToolbarSettings,
};
use xfm_platform::Platform;

use crate::{
    address_bar,
    browser::Browser,
    commands::{self, *},
    file_list,
    icons::icon,
    operations::{self, FileCommand, Operations},
    session::{SessionWriter, WindowSession},
    sidebar,
    tab::DirectoryTab,
    theme::{self, Appearance, AppearanceExt, Palette},
};

// 菜单与工作区是兄弟节点. 仅菜单打开期间复用 GPUI 的工作区布局和绘制结果.
// 文件变化仍可触发 Workspace 重绘, 缩放,主题变化和窗口 refresh 也会使缓存失效.
#[cfg(windows)]
struct WindowLayers(Entity<Workspace>);

#[cfg(windows)]
impl Render for WindowLayers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = cx.entity_id();
        let menu = self
            .0
            .update(cx, |ws, cx| ws.menu_overlay(window, layer, cx));
        let mut view = gpui::AnyView::from(self.0.clone());
        if menu.is_some() {
            view = view.cached(gpui::StyleRefinement::default().size_full());
        }
        div().relative().size_full().child(view).children(menu)
    }
}

fn main_view(root: &Root, cx: &App) -> Option<Entity<Workspace>> {
    #[cfg(windows)]
    {
        Some(
            root.view()
                .clone()
                .downcast::<WindowLayers>()
                .ok()?
                .read(cx)
                .0
                .clone(),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = cx;
        root.view().clone().downcast::<Workspace>().ok()
    }
}

// 设置窗口同样以 Root 为根视图, 退出和从 Dock 恢复都需要定位文件管理窗口
pub(crate) fn main_window(cx: &App) -> Option<gpui::WindowHandle<Root>> {
    #[cfg(target_os = "macos")]
    if let Some(handle) = cx.active_window().and_then(|w| w.downcast::<Root>())
        && handle
            .read(cx)
            .is_ok_and(|root| main_view(root, cx).is_some())
    {
        return Some(handle);
    }
    cx.windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Root>())
        .find(|handle| {
            handle
                .read(cx)
                .is_ok_and(|root| main_view(root, cx).is_some())
        })
}

fn bring_to_front(window: &mut Window, cx: &mut App) {
    cx.activate(true);
    window.activate_window();
}

pub fn reopen(cx: &mut App) {
    if let Some(handle) = main_window(cx) {
        let _ = handle.update(cx, |_root, window, cx| {
            // 设置窗口等辅助窗口也会让 AppKit 报告有可见窗口, 只检查主窗口
            #[cfg(target_os = "macos")]
            if let Ok(view) = _root.view().clone().downcast::<Workspace>() {
                let ws = view.read(cx);
                if ws.mac_window_action(window, xfm_platform::MacWindowAction::IsVisible)
                    && window.is_window_active()
                {
                    return;
                }
                ws.mac_window_action(window, xfm_platform::MacWindowAction::RestoreFromDock);
            }
            #[cfg(all(target_os = "macos", feature = "perf-probe"))]
            if std::env::var_os("XFM_DOCK_PROBE").is_some() {
                eprintln!("XFM_DOCK callback");
            }
            bring_to_front(window, cx);
        });
    }
}

#[cfg(target_os = "macos")]
pub use external::register_open_urls;

pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    commands::bind(cx, false);
    cx.on_action(|_: &QuitXfm, cx: &mut App| {
        // 按键分派期间当前窗口可能仍被 GPUI 借用, 等事件结束再定位主窗口
        cx.defer(|cx| {
            let Some(handle) = main_window(cx) else {
                if cx.windows().is_empty() {
                    cx.quit();
                }
                return;
            };
            let _ = handle.update(cx, |root, window, cx| {
                if let Some(view) = main_view(root, cx)
                    && view.update(cx, |this, cx| this.should_close(window, cx))
                {
                    window.remove_window();
                }
            });
        });
    });
    #[cfg(not(target_os = "macos"))]
    set_application_menus(cx, true, true);
}

pub(crate) fn set_application_menus(cx: &App, station: bool, tags: bool) {
    let mut menus = vec![
        Menu {
            name: "XFM".into(),
            items: vec![
                MenuItem::action(xfm_core::tr("设置..."), OpenSettings),
                MenuItem::action(xfm_core::tr("关于 XFM"), OpenAbout),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("退出 XFM"), QuitXfm),
            ],
        },
        Menu {
            name: xfm_core::tr("文件").into(),
            items: vec![
                MenuItem::action(xfm_core::tr("新建标签页"), NewDirectoryTab),
                MenuItem::action(xfm_core::tr("关闭标签页"), CloseDirectoryTab),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("全选文件列表"), SelectAll),
                MenuItem::action(xfm_core::tr("撤销文件操作"), UndoFile),
                MenuItem::action(xfm_core::tr("重做文件操作"), RedoFile),
                MenuItem::action(xfm_core::tr("文件操作历史"), FileHistory),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("新建文件夹"), CreateFolder),
                MenuItem::action(xfm_core::tr("新建空文件"), CreateFile),
                MenuItem::action(xfm_core::tr("打开"), OpenSelection),
                MenuItem::action(xfm_core::tr("重命名"), RenameItem),
                MenuItem::action(xfm_core::tr("管理文件标签"), ManageFileTags),
                MenuItem::action(xfm_core::tr("剪切"), CutItems),
                MenuItem::action(xfm_core::tr(operations::COPY_FILES_LABEL), CopyItems),
                MenuItem::action(xfm_core::tr("粘贴到当前目录"), PasteItems),
                #[cfg(target_os = "macos")]
                MenuItem::action(xfm_core::tr("移动剪贴板中的文件到这里"), PasteMoveItems),
                MenuItem::action(xfm_core::tr("加入文件驿站"), AddToCollection),
                MenuItem::action(xfm_core::tr("删除..."), DeleteSelected),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("属性"), FileDetails),
            ],
        },
        Menu {
            name: xfm_core::tr("操作").into(),
            items: vec![
                MenuItem::action(xfm_core::tr("批量重命名..."), BatchRename),
                MenuItem::action(xfm_core::tr("解散文件夹..."), DissolveFolders),
                MenuItem::action(xfm_core::tr("空间分析"), AnalyzeSpace),
                MenuItem::action(xfm_core::tr("查找重复文件"), FindDuplicates),
                MenuItem::action(xfm_core::tr("文件校验值"), FileChecksum),
                MenuItem::separator(),
                MenuItem::submenu(Menu {
                    name: xfm_core::tr("双栏比较").into(),
                    items: vec![
                        MenuItem::action(xfm_core::tr("快速比较 / 取消比较"), ToggleCompare),
                        MenuItem::action(xfm_core::tr("递归比较双栏"), CompareDeep),
                        MenuItem::action(xfm_core::tr("递归比较内容 (SHA-256)"), CompareHash),
                        MenuItem::action(xfm_core::tr("选中两栏差异项"), SelectDiff),
                        MenuItem::action(xfm_core::tr("取消比较并清除标记"), ClearDiff),
                    ],
                }),
                MenuItem::action(xfm_core::tr("复制到另一面板"), CopyOtherPane),
                MenuItem::action(xfm_core::tr("移动到另一面板"), MoveOtherPane),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("终端"), OpenConsole),
                MenuItem::action(xfm_core::tr("命令面板"), CommandPalette),
                MenuItem::action(xfm_core::tr("查找标签页"), FindTab),
                MenuItem::action(xfm_core::tr("高级搜索"), AdvancedSearch),
                MenuItem::action(xfm_core::tr("功能指引"), FeatureGuide),
            ],
        },
        Menu {
            name: xfm_core::tr("视图").into(),
            items: vec![
                menu_state::displays(),
                menu_state::sorts(false),
                menu_state::sorts(true),
                MenuItem::action(xfm_core::tr("分栏浏览"), ColumnBrowser),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("切换单栏 / 双栏"), ToggleDual),
                MenuItem::submenu(Menu {
                    name: xfm_core::tr("标签页布局").into(),
                    items: vec![
                        MenuItem::action(xfm_core::tr("横排连线"), HorizontalTabs),
                        MenuItem::action(xfm_core::tr("竖向树形"), VerticalTabs),
                        MenuItem::action(xfm_core::tr("双层分组"), LevelTabs),
                    ],
                }),
                MenuItem::action(xfm_core::tr("新建工作区"), NewWorkspace),
                MenuItem::action(xfm_core::tr("工作区..."), ManageWorkspaces),
                MenuItem::action(xfm_core::tr("显示 / 隐藏侧边栏"), ToggleSidebar),
                MenuItem::action(xfm_core::tr("显示 / 隐藏预览窗格"), TogglePreviewPane),
                MenuItem::action(xfm_core::tr("显示 / 隐藏工具面板"), ToggleTools),
                MenuItem::action(xfm_core::tr("文件驿站"), ToggleCollection),
                MenuItem::action(xfm_core::tr("显示 / 隐藏隐藏项"), ToggleHidden),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("浅色"), LightAppearance),
                MenuItem::action(xfm_core::tr("深色"), DarkAppearance),
                MenuItem::action(xfm_core::tr("跟随系统"), SystemAppearance),
            ],
        },
        Menu {
            name: xfm_core::tr("导航").into(),
            items: vec![
                MenuItem::action(xfm_core::tr("后退"), NavigateBack),
                MenuItem::action(xfm_core::tr("前进"), NavigateForward),
                MenuItem::action(xfm_core::tr("返回上级"), NavigateUp),
                MenuItem::action(xfm_core::tr("刷新当前目录"), RefreshDirectory),
                MenuItem::action(xfm_core::tr("聚焦地址栏"), FocusAddress),
                MenuItem::action(xfm_core::tr("搜索当前目录及子目录"), FocusSearch),
                MenuItem::action(xfm_core::tr("聚焦搜索栏"), FocusFilter),
                MenuItem::separator(),
                MenuItem::action(xfm_core::tr("下一标签页"), NextDirectoryTab),
                MenuItem::action(xfm_core::tr("上一标签页"), PreviousDirectoryTab),
                MenuItem::action(xfm_core::tr("切换活动面板"), SwitchPane),
                MenuItem::action(xfm_core::tr("切换同步浏览"), LinkBrowse),
                MenuItem::separator(),
                #[cfg(windows)]
                MenuItem::action(xfm_core::tr("此电脑"), BrowseComputer),
                MenuItem::action(
                    xfm_core::tr(if cfg!(windows) {
                        "浏览回收站"
                    } else {
                        "浏览废纸篓"
                    }),
                    BrowseTrash,
                ),
            ],
        },
    ];
    if !tags {
        for menu in &mut menus {
            menu.items.retain(|item| !matches!(item, MenuItem::Action { action, .. } if action.as_any().is::<ManageFileTags>()));
        }
    }
    if !station {
        for menu in &mut menus {
            menu.items.retain(|item| !matches!(item, MenuItem::Action { action, .. }
                if action.as_any().is::<ToggleCollection>() || action.as_any().is::<AddToCollection>()));
        }
    }
    cx.set_menus(menus);
}

pub fn new_root(
    platform: Arc<dyn Platform>,
    home: PathBuf,
    initial: Option<PathBuf>,
    measure: bool,
    mut session: WindowSession,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Root> {
    // 仅迁移上一版完整的默认组合, 保留单独调过的亮度和关闭状态
    let glow = &mut session.load.session.desktop.view.pane_glow;
    if glow.defaults_version == 0 {
        if (glow.dark, glow.light) == (68, 55) {
            glow.dark = 40;
            glow.light = 40;
        }
        glow.defaults_version = 1;
    }
    let (effective, delay) = daylight::resolve(
        session.load.session.desktop.view.theme_schedule,
        session.load.session.theme,
    );
    #[cfg(target_os = "macos")]
    platform.mac_appearance(match effective {
        Appearance::System => None,
        Appearance::Light => Some(false),
        Appearance::Dark => Some(true),
    });
    session.load.session.desktop.upgrade_tag_settings();
    crate::folder_views::upgrade_preset_tags(&mut session.load.session.desktop.view.folders);
    effective.apply(window, cx);
    crate::icons::set_color_icons(session.load.session.desktop.view.color_icons, cx);
    commands::shortcuts::install(
        cx,
        &session.load.session.desktop,
        &session.load.session.workspaces,
    );
    #[cfg(windows)]
    let restore_tabs = !measure
        && session
            .load
            .session
            .panes
            .iter()
            .any(|p| !p.tabs.is_empty());
    #[cfg(windows)]
    let computer = session.computer;
    let navigation = session.navigation.clone();
    let view = cx.new(|cx| Workspace::new(platform, &home, measure, session, window, cx));
    view.update(cx, |this, cx| {
        #[cfg(target_os = "macos")]
        this.install_mac_pin(window, cx);
        this.effective_theme = effective;
        this.arm_theme(delay, window, cx);
        #[cfg(feature = "perf-probe")]
        if measure
            && let Some(root) = std::env::var_os("XFM_LIFECYCLE_PROBE").map(PathBuf::from)
            && initial.as_ref() == Some(&root.join("source"))
            && root.is_absolute()
            && root
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("xfm-probe-"))
        {
            probe::start(root, window, cx);
        }
        this.sync_tray(window, cx);
        if !measure && this.session_writer.is_some() && this.desktop.view.check_updates {
            this.check_update(true, cx);
        }
        #[cfg(windows)]
        this.receive_files(window, cx);
        #[cfg(windows)]
        {
            if !measure {
                this.listen_external(window, cx);
            }
            if this.privacy.enabled() {
                if let Some(target) = navigation {
                    this.privacy.queue(target);
                } else if computer {
                    this.privacy.queue(xfm_platform::ExternalTarget::Computer);
                }
                this.privacy.defer_start(initial, restore_tabs);
                this.show_password(privacy::Mode::Unlock, window, cx);
            } else if let Some(target) = navigation {
                this.start_browser(None, window, cx);
                this.open_target(target, window, cx);
            } else if computer {
                this.start_browser(None, window, cx);
                this.open_target(xfm_platform::ExternalTarget::Computer, window, cx);
            } else if restore_tabs && let Some(path) = initial {
                this.start_browser(None, window, cx);
                this.open_external(path, window, cx);
            } else {
                this.start_browser(initial, window, cx);
            }
        }
        #[cfg(not(windows))]
        if this.privacy.enabled() {
            if let Some(target) = navigation {
                this.privacy.queue(target);
            }
            this.privacy.defer_start(initial, false);
            this.show_password(privacy::Mode::Unlock, window, cx);
        } else if let Some(target) = navigation {
            this.start_browser(None, window, cx);
            this.open_target(target, window, cx);
        } else {
            this.start_browser(initial, window, cx);
        }
    });
    let workspace = view.read(cx);
    let focus = workspace.pane(workspace.active).list_focus.clone();
    let persisted_view = view.downgrade();
    window.on_window_should_close(cx, move |window, cx| {
        persisted_view
            .upgrade()
            .is_none_or(|view| view.update(cx, |this, cx| this.request_close(window, cx)))
    });
    let masked = workspace.privacy.active();
    #[cfg(windows)]
    if !masked {
        workspace
            .browser
            .platform
            .menu_window_active(window.is_window_active());
    }
    #[cfg(windows)]
    let view = cx.new(|_| WindowLayers(view));
    let root = cx.new(|cx| Root::new(view, window, cx));
    if !masked {
        focus.focus(window);
    }
    root
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaneId {
    Left,
    Right,
    Results,
}

impl PaneId {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right | Self::Results => Self::Left,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Results => 2,
        }
    }

    pub fn label(self, stacked: bool) -> &'static str {
        match (self, stacked) {
            (Self::Results, _) => xfm_core::tr("搜索结果"),
            (Self::Left, false) => xfm_core::tr("左面板"),
            (Self::Right, false) => xfm_core::tr("右面板"),
            (Self::Left, true) => xfm_core::tr("上面板"),
            (Self::Right, true) => xfm_core::tr("下面板"),
        }
    }
}

pub struct Pane {
    pub(crate) tree_default: bool,
    pub(crate) closed_batch: Option<std::rc::Rc<batch::Closed>>,
    pub(crate) line: crate::tab_strip::line::State,
    pub(crate) collapsed_groups: std::collections::BTreeSet<String>,
    pub tabs: Vec<DirectoryTab>,
    pub current: usize,
    pub address: Entity<gpui_component::input::InputState>,
    pub filter: Entity<gpui_component::input::InputState>,
    pub editing_address: bool,
    pub(crate) completion: Option<address_bar::Completion>,
    pub reveal_search: bool,
    pub list_focus: FocusHandle,
    pub column_weights: [f32; 4],
    pub column_scroll: gpui::ScrollHandle,
    pub(crate) next_id: usize,
    pub(crate) restricted_search: bool,
    pub(crate) remote_search: bool,
}

impl Pane {
    // 组内显示顺序跟随同组成员的相对位置. 临时页不写入已保存组的快照, 0 区别于旧配置的无编号成员
    fn insert_new(&mut self, mut tab: DirectoryTab, adjacent: bool) {
        let at = if adjacent {
            if !self.tab().group.is_empty() {
                tab.group.clone_from(&self.tab().group);
                tab.group_member = Some(0);
                self.collapsed_groups.remove(&tab.group);
            }
            self.current + 1
        } else {
            self.tabs.len()
        };
        self.tabs.insert(at, tab);
        self.current = at;
    }

    // 显式关闭或移走最后一页时, 不把原本的折叠标记当作保留入口
    pub(crate) fn forget_empty_group(&mut self, name: &str) {
        if !name.is_empty() {
            self.line.invalidate();
            if !self.tabs.iter().any(|t| t.group == name) {
                self.collapsed_groups.remove(name);
                self.line.rename(name, "");
            }
        }
    }

    fn new(
        home: &Path,
        fallback: &Path,
        state: PaneState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let mut state = state.prepare(home);
        let address = address_bar::new_input(&state.tabs[state.current].path, window, cx);
        let next_id = state.tabs.len();
        Self {
            line: crate::tab_strip::line::State::from_pane(&mut state, 0),
            tree_default: state.tree_default,
            tabs: state
                .tabs
                .into_iter()
                .enumerate()
                .map(|(id, saved)| DirectoryTab::restored(id, saved, fallback))
                .collect(),
            current: state.current,
            closed_batch: None,
            collapsed_groups: state.collapsed_groups,
            address,
            filter: cx.new(|cx| {
                gpui_component::input::InputState::new(window, cx)
                    .placeholder(xfm_core::tr("搜索当前及子目录"))
            }),
            editing_address: false,
            completion: None,
            reveal_search: false,
            list_focus: cx.focus_handle(),
            column_weights: state.columns,
            column_scroll: Default::default(),
            next_id,
            restricted_search: false,
            remote_search: false,
        }
    }

    pub fn tab(&self) -> &DirectoryTab {
        &self.tabs[self.current]
    }

    pub fn tab_mut(&mut self) -> &mut DirectoryTab {
        &mut self.tabs[self.current]
    }

    pub fn sync_address(&mut self, window: &mut Window, cx: &mut App) {
        self.editing_address = false;
        self.completion = None;
        let path = self.tab().address();
        self.address
            .update(cx, |state, cx| state.set_value(path, window, cx));
    }

    pub(crate) fn sync_filter_hint(&self, window: &mut Window, cx: &mut App) {
        let placeholder = if self.tab().analysis.is_some() {
            xfm_core::tr("筛选分析结果").into()
        } else if xfm_core::is_bin(self.tab().path()) {
            xfm_core::tr("筛选回收站名称或原位置").into()
        } else if self.tab().virtual_location() {
            xfm_core::tr("搜索全部本地磁盘").into()
        } else {
            match self.tab().search.scope {
                crate::search::Scope::Tree => {
                    xfm_core::i18n::render("搜索 {} 及子目录", &[self.tab().title().to_string()])
                }
                crate::search::Scope::List => xfm_core::tr("搜索当前目录").into(),
                crate::search::Scope::Local if self.remote_search => {
                    xfm_core::tr("搜索本地和网络磁盘").into()
                }
                crate::search::Scope::Local if self.restricted_search => {
                    xfm_core::tr("搜索指定本地磁盘").into()
                }
                crate::search::Scope::Local => xfm_core::tr("搜索全部本地磁盘").into(),
            }
        };
        self.filter.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
    }

    pub(crate) fn sync_filter(&mut self, window: &mut Window, cx: &mut App) {
        self.sync_filter_hint(window, cx);
        let query = self
            .tab()
            .analysis
            .as_ref()
            .map_or_else(|| self.tab().search.query.clone(), |v| v.query.clone());
        let query = self.tab().bin.as_ref().map_or(query, |v| v.query.clone());
        self.filter.update(cx, |input, cx| {
            if input.value().as_ref() != query {
                input.set_value(query, window, cx);
            }
        });
    }
}

#[derive(Clone, Copy)]
pub enum ResizeDrag {
    BrowserColumn {
        pane: PaneId,
        index: usize,
        width: f32,
    },
    Tabs {
        pane: PaneId,
        width: f32,
        right: bool,
        max: f32,
    },
    Preview {
        side: xfm_core::ToolPosition,
        min: f32,
        extent: f32,
        max: f32,
    },
    Tools {
        side: xfm_core::ToolPosition,
        min: f32,
        extent: f32,
        max: f32,
    },
    Search {
        width: u16,
        left_edge: bool,
    },
    Sidebar {
        width: f32,
    },
    Station,
    Panes {
        width: f32,
        total: f32,
    },
    Stacked {
        split: f32,
    },
    Column {
        pane: PaneId,
        key: SortKey,
        width: f32,
    },
}

pub struct Workspace {
    pub(crate) popup_windows: std::collections::BTreeMap<String, xfm_core::WindowState>,
    pub(crate) dialog_offsets: crate::operations::dialog_drag::Offsets,
    pub(crate) privacy: privacy::Privacy,
    #[cfg(windows)]
    sidebar_empty: bin::SidebarEmpty,
    pub panes: [Pane; 3],
    pub(crate) consoles: terminal::Deck,
    pub(crate) tools: tools::ToolPanel,
    pub(crate) collection: collection::Collection,
    pub active: PaneId,
    pub palette: Palette,
    pub browser: Browser,
    focus: FocusHandle,
    pub(crate) appearance: Appearance,
    effective_theme: Appearance,
    theme_timer: Option<gpui::Task<()>>,
    pub(crate) rename_policy: RenamePolicy,
    pub(crate) rename_presets: Vec<xfm_core::rename::Preset>,
    pub(crate) tab_groups: Vec<xfm_core::TabGroup>,
    pub(crate) workspaces: Arc<xfm_core::Workspaces>,
    pub(crate) marks: crate::marks::Marks,
    pub(crate) system_home: PathBuf,
    pub(crate) home_directory: Option<PathBuf>,
    pub(crate) windows_title_path: bool,
    pub(crate) windows_hide_menu: bool,
    pub(crate) windows_title_path_left: bool,
    pub(crate) windows_title_folder_icon: bool,
    pub(crate) windows_file_icons: bool,
    pub(crate) windows_taskbar_folder_name: bool,
    pub(crate) windows_taskbar_folder_icon: bool,
    pub(crate) windows_taskbar_app_icon: bool,
    pub(crate) toolbar_settings: ToolbarSettings,
    pub(crate) local_search_hint_seen: bool,
    #[cfg(windows)]
    pub(crate) search_storage_hint_seen: bool,
    editing_toolbar: bool,
    toolbar_scroll: [ScrollHandle; 2],
    pub(crate) hidden_common_places: Vec<String>,
    pub(crate) windows_shell_menu_follows_theme: bool,
    pub(crate) windows_shell_terminals: bool,
    pub(crate) hidden_native_menu_items: Vec<String>,
    pub(crate) menu_order: Vec<String>,
    #[cfg(windows)]
    pub(crate) menu_origins: std::collections::BTreeMap<String, u64>,
    #[cfg(windows)]
    pub(crate) menu_secondary: Vec<String>,
    pub(crate) menu_hides: xfm_core::MenuHides,
    pub(crate) menu_groups: std::collections::BTreeMap<String, String>,
    #[cfg(windows)]
    pub(crate) menu_health: crate::settings::MenuHealth,
    pub(crate) windows_native_menu: bool,
    pub(crate) macos_settings: xfm_core::MacSettings,
    #[cfg(target_os = "macos")]
    mac_status: Option<Box<dyn xfm_platform::MacStatusItem>>,
    #[cfg(target_os = "macos")]
    mac_pinned: bool,
    #[cfg(target_os = "macos")]
    pub(crate) mac_app_labels: Vec<String>,
    #[cfg(target_os = "macos")]
    pub(crate) mac_file_services: std::collections::BTreeMap<String, PathBuf>,
    #[cfg(target_os = "macos")]
    pub(crate) mac_app_paths: std::collections::BTreeMap<String, PathBuf>,
    #[cfg(target_os = "macos")]
    mac_caption: Option<(PathBuf, String, bool)>,
    #[cfg(target_os = "macos")]
    pub(crate) shell_menu_open: bool,
    #[cfg(windows)]
    pub(crate) menus: crate::context_menu::WindowsMenus,
    pub(crate) menu_programs: xfm_filesystem::menu_programs::Loaded,
    pub(crate) tab_targets: [crate::tab_strip::Targets; 2],
    pub(crate) folder_picker: Option<Entity<address_bar::Picker>>,
    pub(crate) tab_finder: Option<Entity<crate::tab_strip::Finder>>,
    pub(crate) group_peek: Option<Box<crate::tab_strip::line::Peek>>,
    pub(crate) tab_drag: Option<crate::tab_strip::TabDrag>,
    #[cfg(windows)]
    pub(crate) caption: crate::title_bar::CaptionState,
    pub(crate) folder_sizes: [crate::folder_sizes::Slot; 2],
    pub(crate) size_watches: crate::folder_sizes::Watches,
    pub(crate) header_menu_dismiss: Option<gpui::Subscription>,
    pub(crate) metadata: crate::file_list::metadata::Cache,
    pub(crate) shell_icons: crate::icons::ShellIcons,

    pub(crate) photo_engines: [crate::photos::Engine; 2],
    pub(crate) thumbnails: Arc<xfm_preview::thumbnails::Store>,
    pub(crate) preview_window: Option<xfm_core::WindowState>,
    pub(crate) media_windows: [Option<xfm_core::WindowState>; 2],
    #[cfg(target_os = "macos")]
    pub(crate) quick_look: crate::preview::quick_look::QuickLook,
    preview_pane: preview_pane::PaneState,
    pub(crate) tool_windows: Vec<gpui::WindowHandle<Root>>,
    pub(crate) preview_handle: Option<gpui::WindowHandle<Root>>,
    pub(crate) update: crate::settings::update::State,
    pub(crate) selection_details: bool,
    pub(crate) updater: crate::settings::update::Updater,
    pub(crate) update_dismissed: bool,
    pub(crate) settings: Option<gpui::WindowHandle<Root>>,
    pub(crate) sidebar_visible: bool,
    pub(crate) sidebar_width: f32,
    pub(crate) desktop: xfm_core::DesktopPreferences,
    pub(crate) dual: bool,
    pub(crate) split: f32,
    pub stacked: bool,
    pub stacked_split: f32,
    pub file_scrollbar: bool,
    stack_bounds: crate::file_drag::ListBounds,
    pub(crate) sidebar_bounds: crate::file_drag::ListBounds,
    drag: Option<split::Motion>,
    pub(crate) pending_rename: Option<gpui::Task<()>>,
    pub(crate) last_blank: Option<(PaneId, usize, PathBuf)>,
    pub marquee: Option<crate::list_input::Marquee>,
    pub(crate) name_prefix: Option<crate::list_input::NamePrefix>,
    #[cfg(windows)]
    pub(crate) device_clip: Option<computer::device::DeviceClip>,
    pub file_drag: Option<crate::file_drag::FileDrag>,
    pub(crate) preview_press: Option<crate::file_drag::PreviewPress>,
    #[cfg(windows)]
    pub(crate) incoming: crate::file_drag::DropState,
    pub footer_bounds: [crate::file_drag::ListBounds; 3],
    pub(crate) favorite_bounds: crate::file_drag::ListBounds,
    pub list_bounds: [crate::file_drag::ListBounds; 3],
    pub(crate) name_bounds: [crate::file_list::NameBounds; 3],
    pub watches: [crate::watch::WatchSlot; 2],
    counts: [std::cell::RefCell<counts::Cache>; 3],
    pub operations: Operations,
    comparison: compare::State,
    pub favorites: FavoriteList,
    pub session_writer: Option<SessionWriter>,
    pub(crate) secondary_writer: Option<SessionWriter>,
    pub(crate) zip_profile: Option<PathBuf>,
    #[cfg(windows)]
    pub(crate) profile: xfm_filesystem::profile::Profile,
    pub session_save_failed: bool,
    pub(crate) backup: crate::session::BackupState,
    session_warning: Option<&'static str>,
    #[cfg(not(target_os = "macos"))]
    menu: Entity<AppMenuBar>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(crate) fn refresh_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        set_application_menus(
            cx,
            !self.desktop.view.hide_collection,
            !self.desktop.quick_tools.disable_tags,
        );
        #[cfg(not(target_os = "macos"))]
        {
            // AppMenuBar 在创建时缓存菜单文本
            self.menu = Self::build_menu(window, cx);
        }
        for pane in &mut self.panes {
            pane.sync_filter_hint(window, cx);
            if pane.tab().virtual_location() && !pane.editing_address {
                pane.sync_address(window, cx);
            }
        }
        cx.refresh_windows();
    }

    fn new(
        platform: Arc<dyn Platform>,
        home: &Path,
        measure: bool,
        session: WindowSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(windows)]
        crate::file_drag::setup_window(window, platform.as_ref());
        let mut session = session;
        let Session {
            popup_windows,
            dialog_offsets,
            panes,
            active,
            theme,
            rename_policy,
            rename_presets,
            tab_groups,
            workspaces,
            file_marks,
            recent_files,
            sidebar_visible,
            sidebar_width,
            preview_window,
            media_windows,
            desktop,
            dual,
            split,
            stacked,
            stacked_split,
            file_scrollbar,
            favorites,
            home_directory,
            windows_title_path,
            windows_hide_menu,
            windows_title_path_left,
            windows_title_folder_icon,
            windows_file_icons,
            windows_taskbar_folder_name,
            windows_taskbar_folder_icon,
            windows_taskbar_app_icon,
            toolbar,
            local_search_hint_seen,
            #[cfg(windows)]
            search_storage_hint_seen,
            hidden_common_places,
            windows_shell_menu_follows_theme,
            windows_shell_terminals,
            hidden_native_menu_items,
            menu_order,
            #[cfg(windows)]
            menu_origins,
            #[cfg(windows)]
            menu_secondary,
            menu_hides,
            menu_groups,
            #[cfg(windows)]
            menu_blocked,
            #[cfg(windows)]
            menu_checked,
            windows_native_menu,
            macos,
            ..
        } = session.load.session;
        #[cfg(windows)]
        let (menu_order, menu_groups, hidden_native_menu_items, menu_secondary, menu_hides) = {
            let (mut order, mut groups, mut hidden) =
                (menu_order, menu_groups, hidden_native_menu_items);
            crate::context_menu::windows::layout::migrate_archive_items(
                &mut order,
                &mut groups,
                &mut hidden,
            );
            crate::context_menu::layout::fold_windows(&mut order);
            let (mut secondary, mut hides) = (menu_secondary, menu_hides);
            crate::context_menu::layout::migrate_leaves(
                &mut order,
                &mut groups,
                &mut secondary,
                &mut hides,
            );
            (order, groups, hidden, secondary, hides)
        };
        let mut marks = crate::marks::Marks::from_saved(file_marks);
        marks.restore_recent(recent_files, &desktop.view);
        let home_directory = home_directory.filter(|path| path.is_absolute());
        let startup = home_directory.as_deref().unwrap_or(home);
        let [left, right] = panes.map(|mut pane| {
            if !desktop.dashboard.enabled {
                for tab in &mut pane.tabs {
                    if xfm_core::is_dashboard(&tab.path) {
                        tab.path = startup.to_owned()
                    }
                }
            }
            Pane::new(startup, home, pane, window, cx)
        });
        let mut panes = [
            left,
            right,
            Pane::new(startup, home, PaneState::default(), window, cx),
        ];
        {
            let tab = panes[0].tab_mut();
            if let Some(transfer) = session.transfer {
                tab.tree.expanded = transfer.expanded.iter().map(|p| p.0.clone()).collect();
                tab.incoming = Some(transfer);
            }
        }
        for pane in &mut panes {
            pane.sync_line(&desktop.view);
            #[cfg(windows)]
            {
                pane.remote_search = session.store.as_ref().is_some_and(|store| store.writable())
                    && !desktop.search.remote_drives.is_empty();
                pane.restricted_search = !desktop.search.excluded_drives.is_empty();
            }
            pane.sync_filter(window, cx);
        }
        #[cfg(windows)]
        cx.on_release(|this, _| this.release_menu_host()).detach();
        let index_path = session
            .store
            .as_ref()
            .and_then(|store| store.search_index_path());

        let thumbnails = xfm_preview::thumbnails::Store::new(
            platform.clone(),
            session
                .store
                .as_ref()
                .filter(|store| store.writable())
                .map(|store| store.instance_profile().0.to_owned()),
            desktop.preview.thumbnails,
        );
        let executor = cx.background_executor().clone();
        cx.background_executor()
            .spawn(thumbnails.idle_cleanup(move |wait| executor.timer(wait)))
            .detach();
        let zip_profile = session
            .store
            .as_ref()
            .map(|s| s.instance_profile().0.to_owned());
        let menu_programs = session.store.as_mut().map_or(Ok(None), |s| {
            std::mem::replace(&mut s.menu_programs, Ok(None))
        });
        let secondary_writer = session
            .secondary
            .map(|slot| SessionWriter::secondary(slot, window, cx));
        let session_writer = session
            .store
            .filter(|store| store.writable())
            .map(|store| SessionWriter::start(store, window, cx));
        #[cfg(target_os = "macos")]
        if menu_order.iter().any(|id| id.starts_with("svc:")) {
            let api = platform.clone();
            cx.spawn(async move |weak, cx| {
                let services = cx
                    .background_spawn(async move { api.mac_file_services() })
                    .await;
                let _ = weak.update(cx, |ws, _| {
                    if ws.mac_file_services.is_empty() {
                        ws.mac_file_services = services.into_iter().collect();
                    }
                });
            })
            .detach();
        }
        let mut subscriptions = vec![
            cx.observe_window_activation(window, move |this, window, cx| {
                if !window.is_window_active() {
                    this.drag = None;
                    if this.group_peek.take().is_some() {
                        cx.notify();
                    }
                }
                #[cfg(windows)]
                this.browser
                    .platform
                    .menu_window_active(window.is_window_active() && !this.privacy.active());
                #[cfg(windows)]
                if !window.is_window_active() {
                    this.cancel_sidebar_empty(window, cx);
                    // 切到其他窗口后可能收不到原来的左键抬起, 不让上次框选污染下一次拖动.
                    this.cancel_file_drag(cx);
                    if this.marquee.take().is_some() {
                        cx.notify();
                    }
                }
                if !measure && window.is_window_active() {
                    if this.theme_timer.is_some() {
                        this.sync_theme(window, cx);
                    }
                    this.refresh_space(cx);
                    #[cfg(windows)]
                    {
                        this.check_portable_devices(true, cx);
                    }
                }
            }),
            address_bar::subscribe(PaneId::Left, &panes[0].address, window, cx),
            address_bar::subscribe(PaneId::Right, &panes[1].address, window, cx),
            address_bar::subscribe_filter(PaneId::Left, &panes[0].filter, window, cx),
            address_bar::subscribe_filter(PaneId::Right, &panes[1].filter, window, cx),
            address_bar::subscribe_filter(PaneId::Results, &panes[2].filter, window, cx),
            cx.observe_window_bounds(window, |this, window, _| this.remember(window)),
            cx.observe_window_appearance(window, |this, window, cx| {
                if this.effective_theme == Appearance::System {
                    this.sync_theme(window, cx);
                }
            }),
        ];
        subscriptions.extend(panes.iter().map(|pane| {
            cx.on_blur(&pane.list_focus, window, |this, _, _| {
                this.name_prefix = None
            })
        }));
        Self {
            panes,
            consoles: Default::default(),
            collection: collection::Collection::new(cx.focus_handle()),
            // 会话不保存查询或终端进程, 启动时不恢复空的工具标签
            tools: {
                let mut panel = tools::ToolPanel::default();
                panel.restore_order(&toolbar.tool_tab_order);
                panel
            },
            browser: Browser::new(
                platform,
                measure,
                index_path,
                #[cfg(windows)]
                &desktop.search,
                session.initial_read,
            ),
            active: if active == 1 {
                PaneId::Right
            } else {
                PaneId::Left
            },
            palette: Palette::new(gpui_component::Theme::global(cx).is_dark()),
            focus: cx.focus_handle(),
            appearance: theme,
            effective_theme: theme,
            theme_timer: None,
            rename_policy,
            rename_presets,
            tab_groups,
            workspaces,
            marks,
            system_home: home.to_path_buf(),
            home_directory,
            windows_title_path,
            windows_hide_menu,
            windows_title_path_left,
            windows_title_folder_icon,
            windows_file_icons,
            windows_taskbar_folder_name,
            windows_taskbar_folder_icon,
            windows_taskbar_app_icon,
            toolbar_settings: toolbar,
            local_search_hint_seen,
            #[cfg(windows)]
            search_storage_hint_seen,
            editing_toolbar: false,
            toolbar_scroll: Default::default(),
            hidden_common_places,
            windows_shell_menu_follows_theme,
            windows_shell_terminals,
            hidden_native_menu_items,
            menu_order,
            #[cfg(windows)]
            menu_origins: menu_origins
                .into_iter()
                .filter(|(k, v)| *v != 0 && crate::context_menu::layout::leaf_parts(k).is_some())
                .take(crate::context_menu::layout::LIMIT)
                .collect(),
            #[cfg(windows)]
            menu_secondary,
            menu_hides,
            menu_groups,
            #[cfg(windows)]
            menu_health: crate::settings::MenuHealth::new(menu_blocked, menu_checked),
            windows_native_menu,
            macos_settings: macos,
            #[cfg(target_os = "macos")]
            mac_status: None,
            #[cfg(target_os = "macos")]
            mac_pinned: false,
            #[cfg(target_os = "macos")]
            mac_app_labels: Vec::new(),
            #[cfg(target_os = "macos")]
            mac_file_services: Default::default(),
            #[cfg(target_os = "macos")]
            mac_app_paths: Default::default(),
            #[cfg(target_os = "macos")]
            mac_caption: None,
            #[cfg(target_os = "macos")]
            shell_menu_open: false,
            #[cfg(windows)]
            menus: Default::default(),
            menu_programs,
            tab_targets: Default::default(),
            group_peek: None,
            tab_drag: None,
            folder_picker: None,
            tab_finder: None,
            #[cfg(windows)]
            caption: Default::default(),
            folder_sizes: crate::folder_sizes::Slot::pair(),
            size_watches: Default::default(),
            header_menu_dismiss: None,
            metadata: Default::default(),
            shell_icons: Default::default(),

            photo_engines: Default::default(),
            thumbnails,
            update: Default::default(),
            selection_details: false,
            updater: Default::default(),
            update_dismissed: false,
            settings: None,
            popup_windows,
            dialog_offsets: crate::operations::dialog_drag::install(dialog_offsets, window, cx),
            privacy: privacy::Privacy::new(session.access),
            #[cfg(windows)]
            sidebar_empty: Default::default(),
            preview_window,
            media_windows,
            #[cfg(target_os = "macos")]
            quick_look: Default::default(),
            preview_pane: Default::default(),
            tool_windows: Vec::new(),
            preview_handle: None,
            sidebar_visible,
            sidebar_width: sidebar_width.clamp(theme::MIN_SIDEBAR, 520.),
            desktop,
            dual,
            split: split.clamp(0.1, 0.9),
            stacked,
            stacked_split: stacked_split.clamp(0.1, 0.9),
            file_scrollbar,
            stack_bounds: Default::default(),
            sidebar_bounds: Default::default(),
            drag: None,
            pending_rename: None,
            last_blank: None,
            marquee: None,
            name_prefix: None,
            #[cfg(windows)]
            device_clip: None,
            file_drag: None,
            preview_press: None,
            #[cfg(windows)]
            incoming: Default::default(),
            footer_bounds: Default::default(),
            favorite_bounds: Default::default(),
            list_bounds: Default::default(),
            name_bounds: Default::default(),
            watches: Default::default(),
            counts: Default::default(),
            operations: Operations::default(),
            comparison: Default::default(),
            favorites,
            session_writer,
            secondary_writer,
            zip_profile,
            #[cfg(windows)]
            profile: session.profile,
            session_warning: session.load.warning,
            session_save_failed: false,
            backup: Default::default(),
            #[cfg(not(target_os = "macos"))]
            menu: Self::build_menu(window, cx),
            _subscriptions: subscriptions,
        }
    }

    // 普通失焦只通知平台. 隐藏, 锁定或关闭主窗口时同时撤销待选命令并回收空闲宿主
    #[cfg(windows)]
    pub(crate) fn release_menu_host(&mut self) {
        self.menus.reset();
        self.browser.platform.menu_window_active(false);
        self.browser.platform.reset_menu_host();
    }

    pub fn pane(&self, id: PaneId) -> &Pane {
        &self.panes[id.index()]
    }

    pub fn home(&self) -> &Path {
        self.home_directory.as_deref().unwrap_or(&self.system_home)
    }

    pub fn activate_pane(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        if self.tools.activate_list(id) {
            self.cancel_inline_rename(cx);
            cx.notify();
        }
        if id == PaneId::Results {
            return;
        }
        if self.tools.maximized {
            self.tools.maximized = false;
            cx.notify();
        }
        if self.active != id {
            self.cancel_inline_rename(cx);
            self.active = id;
            self.remember(window);
            cx.notify();
        }
    }

    pub(crate) fn set_appearance(
        &mut self,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.view.theme_schedule.mode = xfm_core::ThemeCycle::Manual;
        self.appearance = appearance;
        self.sync_theme(window, cx);
        self.remember(window);
        cx.notify();
    }

    pub fn navigate(
        &mut self,
        id: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operations.rename_recognizes_click() {
            let destination = path.clone();
            if self.leave_rename_before(window, cx, move |this, w, cx| {
                this.navigate(id, destination, w, cx)
            }) {
                return;
            }
        }
        let id = if id == PaneId::Results {
            self.active
        } else {
            id
        };
        self.tools.maximized = false;
        self.activate_pane(id, window, cx);
        self.pane(id).list_focus.focus(window);
        self.request_directory(id, Intent::Open(path), window, cx);
    }

    fn open_address(
        &mut self,
        id: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .desktop
            .view
            .new_address_tab(self.pane(id).tab().path(), &path)
        {
            self.new_tab_at(id, path, window, cx);
        } else {
            self.navigate(id, path, window, cx);
        }
    }

    pub fn submit_address(
        &mut self,
        id: PaneId,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = network::server(value) {
            self.browse_shares(id, host, window, cx);
            return;
        }
        let current = self.pane(id).tab().path();
        if xfm_core::is_virtual_location(current) {
            if value == crate::tab::path_title(current) {
                self.request_directory(id, Intent::Refresh, window, cx);
                return;
            }
            let text = value.trim().trim_matches('"');
            match xfm_filesystem::resolve_typed(Path::new(""), text) {
                Ok(path) if path.is_absolute() => self.open_address(id, path, window, cx),
                _ => {
                    self.panes[id.index()].tab_mut().show_error(
                        id,
                        xfm_core::tr("请在此电脑中输入完整目录路径").into(),
                        cx,
                    );
                }
            }
            return;
        }
        // 用户未编辑有损显示的地址时,继续使用该目录的原生路径.
        if value == current.to_string_lossy() {
            self.refresh_directory(id, window, cx);
            return;
        }
        match xfm_filesystem::resolve_typed(current, value) {
            Ok(path) => self.open_address(id, path, window, cx),
            Err(error) => {
                self.panes[id.index()]
                    .tab_mut()
                    .show_error(id, error.to_string(), cx);
            }
        }
    }

    pub fn show_filter(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        // 仅在独立搜索框里再次触发时收起. 从文件栏调用仍应聚焦已有搜索.
        if id == PaneId::Results
            && self.tools.visible
            && self.tools.results()
            && self
                .pane(id)
                .filter
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            self.close_filter(id, window, cx);
            return;
        }
        let (scope, regex) = self.pane(id).tab().search.filter_mode(id);
        self.search_mode(id, scope, regex, window, cx);
    }
    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.step_in(self.active, forward, window, cx);
    }

    pub(crate) fn step_in(
        &mut self,
        pane: PaneId,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.leave_rename_before(window, cx, move |this, w, cx| {
            this.step_in(pane, forward, w, cx)
        }) {
            return;
        }

        if self.network_step(pane, forward, window, cx) {
            return;
        }
        #[cfg(windows)]
        if let Some(page) = &self.pane(pane).tab().portable
            && (page.visible() || forward)
        {
            let depth = page.depth();
            self.portable_jump(
                pane,
                if forward {
                    depth + 1
                } else {
                    depth.saturating_sub(1)
                },
                window,
                cx,
            );
            return;
        }
        let navigation = &self.pane(pane).tab().navigation;
        let intent = if forward && navigation.can_forward() {
            Intent::Forward
        } else if !forward && navigation.can_back() {
            Intent::Back
        } else {
            return;
        };
        if self.active != pane {
            self.pane(pane).list_focus.focus(window);
        }
        self.activate_pane(pane, window, cx);
        self.request_directory(pane, intent, window, cx);
    }

    fn mouse_history(
        target: Option<PaneId>,
        element: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        [NavigationDirection::Back, NavigationDirection::Forward]
            .into_iter()
            .fold(element, |element, direction| {
                element.on_mouse_down(
                    MouseButton::Navigate(direction),
                    cx.listener(move |this, _, window, cx| {
                        // 只处理按下.面板内事件由此消费,工作区仅处理面板外的事件.
                        cx.stop_propagation();
                        this.step_in(
                            target.unwrap_or(this.active),
                            direction == NavigationDirection::Forward,
                            window,
                            cx,
                        );
                    }),
                )
            })
    }

    pub(crate) fn up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.network_up(self.active, cx) {
            return;
        }
        let tab = self.pane(self.active).tab();
        if tab.analysis.is_some() {
            if let Some(parent) = tab.path().parent() {
                self.run_usage(self.active, Intent::Open(parent.to_owned()), window, cx)
            }
            return;
        }
        if tab.virtual_location() {
            #[cfg(windows)]
            if let Some(page) = tab.device() {
                self.portable_jump(self.active, page.depth() - 1, window, cx);
            }
            return;
        }
        if crate::tab::volume_root(tab.path()) && tab.navigation.back_to_computer() {
            self.step(false, window, cx);
            return;
        }
        if let Some(parent) = self
            .pane(self.active)
            .tab()
            .path()
            .parent()
            .map(Path::to_path_buf)
        {
            self.navigate(self.active, parent, window, cx);
        }
    }

    pub fn sort_by(
        &mut self,
        pane: PaneId,
        key: SortKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_pane(pane, window, cx);
        self.pane(pane).list_focus.focus(window);
        let sort = &mut self.panes[pane.index()].tab_mut().sort;
        sort.extra.manual = false;
        sort.select_key(
            key,
            window.modifiers().shift && key != SortKey::Tags && sort.key != SortKey::Tags,
        );
        self.store_directory_view(pane, None);
        self.remember(window);
        self.sort_changed(pane, window, cx);
    }

    fn toggle_hidden(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.file_target();
        self.panes[target.index()].completion = None;
        let sort = &mut self.panes[target.index()].tab_mut().sort;
        sort.show_hidden = !sort.show_hidden;
        self.remember(window);
        self.change_view(target, window, cx);
    }

    pub fn new_tab(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab_from(id, false, window, cx)
    }

    pub(crate) fn new_tab_from(
        &mut self,
        id: PaneId,
        double_click: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self
            .desktop
            .view
            .tab_opening
            .target(
                double_click,
                self.pane(id).tab().path(),
                self.home_directory.as_deref(),
                &self.system_home,
                self.desktop.dashboard.enabled,
            )
            .to_owned();
        self.new_tab_at(id, path, window, cx);
    }

    pub(crate) fn focus_directory_tab(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_inline_rename(cx);
        self.tools.focused = false;
        self.tools.maximized = false;
        self.active = id;
        self.name_prefix = None;
        // 点另一栏已选中的标签也要转移焦点, 拖动文件悬停切页则保留来源焦点
        if self.file_drag.is_none() {
            self.pane(id).list_focus.focus(window);
        }
    }

    pub fn new_tab_at(
        &mut self,
        id: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operations.rename_recognizes_click() {
            let destination = path.clone();
            if self.leave_rename_before(window, cx, move |this, w, cx| {
                this.new_tab_at(id, destination, w, cx)
            }) {
                return;
            }
        }
        self.focus_directory_tab(id, window, cx);
        let pane = &mut self.panes[id.index()];
        let from_pair = pane.tab().split_pair;
        let same = path == pane.tab().path();
        // 新标签先保留来源目录,目标失败时窗口仍可继续浏览.
        let mut tab = DirectoryTab::new(pane.next_id, pane.tab().path().to_path_buf());
        tab.display = pane.tab().base_display();
        tab.sort = pane.tab().sort;
        tab.listing = pane.tab().new_tab_listing();
        tab.apply_tree_default(pane.tree_default);
        let needs_read = tab.listing.is_none();
        pane.next_id += 1;
        self.leave_locked_path(id);
        let pane = &mut self.panes[id.index()];
        pane.insert_new(tab, self.desktop.view.tab_opening.adjacent);
        pane.sync_address(window, cx);
        pane.sync_filter(window, cx);
        self.follow_tab_pair(id, from_pair, window, cx);
        if !same {
            self.request_directory(id, Intent::Open(path), window, cx);
        } else if needs_read {
            self.request_directory(id, Intent::Refresh, window, cx);
        }
        self.sync_watch(id, window, cx);
        self.remember(window);
        cx.notify();
    }

    pub(crate) fn leave_locked_path(&mut self, id: PaneId) {
        let pane = self.pane(id);
        let Some(mut next) = pane.tab().reset_on_leave(pane.next_id) else {
            return;
        };
        next.apply_tree_default(pane.tree_default);
        self.cancel_tab(id, pane.tab().id);
        let pane = &mut self.panes[id.index()];
        pane.next_id += 1;
        pane.tabs[pane.current] = next;
    }

    pub fn switch_tab(
        &mut self,
        id: PaneId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_group_member(id, index, false, window, cx)
    }

    pub(crate) fn switch_group_member(
        &mut self,
        id: PaneId,
        index: usize,
        keep_folded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.pane(id).tabs.get(index).map(|tab| tab.id)
            && self.leave_rename_before(window, cx, move |this, w, cx| {
                if let Some(index) = this.pane(id).tabs.iter().position(|tab| tab.id == target) {
                    this.switch_group_member(id, index, keep_folded, w, cx);
                }
            })
        {
            return;
        }
        self.focus_directory_tab(id, window, cx);
        let pane = self.pane(id);
        let from_pair = pane.tab().split_pair;
        let changed = index < pane.tabs.len() && index != pane.current;
        if changed {
            pane.tab().network.cancel_reads_on_hide();
            self.leave_locked_path(id);
        }
        let pane = &mut self.panes[id.index()];
        if changed {
            pane.current = index;
            pane.sync_address(window, cx);
            pane.sync_filter(window, cx);
        }
        if self.desktop.view.tab_layout() == xfm_core::TabLayout::Line && index < pane.tabs.len() {
            pane.line.select(
                &pane.tabs[index],
                self.desktop.view.single_tab_group,
                keep_folded,
            );
        } else if index < pane.tabs.len() {
            pane.select_group_tab(&self.desktop.view, keep_folded);
        }
        if changed {
            self.follow_tab_pair(id, from_pair, window, cx);
        }
        let pane = self.pane(id);
        if changed && pane.tab().navigation.pending().is_none() && !pane.tab().search.busy() {
            self.refresh_activated_tab(id, window, cx);
        }
        self.sync_watch(id, window, cx);
        self.remember(window);
        cx.notify();
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = crate::tab_strip::groups::cycle(self, forward);
        self.switch_tab(self.active, next, window, cx);
    }

    pub fn close_tab(
        &mut self,
        id: PaneId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane(id).tabs.len() == 1
            || self.pane(id).tabs.get(index).is_none_or(|tab| tab.locked)
        {
            return;
        }
        let target = self.pane(id).tabs[index].id;
        if self.leave_rename_before(window, cx, move |this, w, cx| {
            if let Some(index) = this.pane(id).tabs.iter().position(|tab| tab.id == target) {
                this.close_tab(id, index, w, cx);
            }
        }) {
            return;
        }
        self.focus_directory_tab(id, window, cx);
        let closing_current = self.pane(id).current == index;
        let pair = self.pane(id).tabs[index].split_pair;
        self.unlink_pair(id, index);
        self.cancel_tab(id, self.pane(id).tabs[index].id);
        let pane = &mut self.panes[id.index()];
        let removed = pane.tabs.remove(index);
        let group = removed.group;
        drop(removed.search);
        pane.forget_empty_group(&group);
        if index < pane.current {
            pane.current -= 1;
        } else if index == pane.current {
            pane.current = pane.current.min(pane.tabs.len() - 1);
            pane.sync_address(window, cx);
            pane.sync_filter(window, cx);
        }
        if !pane.tab().search.started()
            && (pane.tab().listing.is_none() || pane.tab().search.active())
            && pane.tab().navigation.pending().is_none()
        {
            self.refresh_activated_tab(id, window, cx);
        }
        self.sync_watch(id, window, cx);
        if closing_current {
            self.follow_tab_pair(id, pair, window, cx);
        }
        self.remember(window);
        cx.notify();
    }

    pub fn select_row(
        &mut self,
        id: PaneId,
        path: &Path,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marquee.as_ref().is_some_and(|drag| drag.moved) {
            return;
        }
        self.activate_pane(id, window, cx);
        self.pane(id).list_focus.focus(window);
        let tab = self.panes[id.index()].tab_mut();
        if tab.preview.is_some() {
            tab.select_initial(path, crate::list_input::selection_mode(event.modifiers()));
            cx.notify();
            return;
        }
        let Some(listing) = &tab.listing else { return };
        let Some(index) = listing.row_for(path) else {
            return;
        };
        if (event.click_count() == 2
            || (tab.columns_active()
                && event.modifiers() == Default::default()
                && listing
                    .entry(index)
                    .is_some_and(|e| e.kind == xfm_core::Kind::Directory)))
            && let Some(entry) = listing.entry(index).cloned()
        {
            self.open_item(id, entry, window, cx);
            return;
        }
        let mode = crate::list_input::selection_mode(event.modifiers());
        tab.selection.select(listing.paths(), index, mode);
        #[cfg(target_os = "macos")]
        {
            self.announce_selection(id);
            if event.modifiers() == Default::default() {
                self.follow_quick_look(window, cx);
            }
        }
        cx.notify();
    }

    fn max_sidebar(&self, viewport_width: f32) -> f32 {
        let panes = if self.dual && !self.stacked { 2. } else { 1. };
        (viewport_width - panes * theme::MIN_PANE).clamp(theme::MIN_SIDEBAR, 300.)
    }

    fn toggle_sidebar_button(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        self.restore_collection_placement(w, cx);
        self.refresh_space(cx);
        self.remember(w);
        cx.notify();
    }
    pub fn resize_handle(
        &self,
        drag: ResizeDrag,
        id: impl Into<ElementId>,
        color: gpui::Hsla,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let between_panes = matches!(
            drag,
            ResizeDrag::Panes { .. }
                | ResizeDrag::Stacked { .. }
                | ResizeDrag::Sidebar { .. }
                | ResizeDrag::Tabs { .. }
                | ResizeDrag::Station
                | ResizeDrag::BrowserColumn { .. }
                | ResizeDrag::Preview { .. }
                | ResizeDrag::Tools { .. }
        );
        let vertical = drag.vertical();
        // 文件拖动经过分隔线时只绘制原来的线, 不创建会拦截鼠标的命中区域
        let interactive = self.file_drag.is_none() && !cx.has_active_drag();
        let handle = div()
            .id(id)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .map(|handle| {
                if vertical {
                    handle
                        .h(theme::DIVIDER)
                        .w_full()
                        .when(interactive, |d| d.cursor_row_resize())
                } else {
                    handle
                        .w(theme::DIVIDER)
                        .h_full()
                        .when(interactive, |d| d.cursor_col_resize())
                }
            });
        let handle = if between_panes {
            split::overlay(handle, vertical, color, interactive, cx)
        } else {
            handle.child(if vertical {
                div().h(px(1.)).w_full().bg(color)
            } else {
                div().w(px(1.)).h_full().bg(color)
            })
        };
        if !interactive {
            return handle;
        }
        let tip = match drag {
            ResizeDrag::Station => Some(xfm_core::tr("上下拖动调整文件驿站高度, 双击恢复自动高度")),
            ResizeDrag::Column { .. } if self.header_menu_dismiss.is_none() => {
                Some(xfm_core::tr("拖动调整列宽, 双击适应可见内容"))
            }
            _ => None,
        };
        handle
            .when_some(tip, |d, text| {
                d.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(text).build(w, cx))
            })
            .when(!between_panes, |handle| {
                handle.hover(|style| style.bg(color.opacity(1.)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if matches!(drag, ResizeDrag::Sidebar { .. }) && event.click_count == 2 {
                        this.drag = None;
                        this.toggle_sidebar_button(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if let ResizeDrag::Column { pane, key, .. } = drag
                        && event.click_count == 2
                    {
                        this.drag = None;
                        this.fit_column(pane, key, window);
                        this.remember(window);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    if matches!(drag, ResizeDrag::Station) && event.click_count == 2 {
                        this.drag = None;
                        this.desktop.view.set_station_expanded(true);
                        this.desktop.view.station_height = None;
                        this.remember(window);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    this.drag = Some(split::Motion::new(drag, event.position));
                    cx.stop_propagation();
                }),
            )
    }

    fn resize_to(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, delta)) = self.drag.as_mut().and_then(|drag| drag.advance(position))
        else {
            return;
        };
        match target {
            ResizeDrag::Tools {
                side,
                extent,
                min,
                max,
            } => {
                use xfm_core::ToolPosition::*;
                let resized = |delta: f32| (extent + delta).clamp(min, max).round() as u16;
                match side {
                    Left => self.toolbar_settings.tools_left_width = resized(delta),
                    Right => self.toolbar_settings.results_width = resized(-delta),
                    Bottom => self.toolbar_settings.results_height = resized(-delta),
                    Auto => return,
                }
            }
            ResizeDrag::Preview {
                side,
                extent,
                min,
                max,
            } => {
                use xfm_core::ToolPosition::*;
                let prefs = &mut self.toolbar_settings.preview_pane;
                let resized = |delta: f32| (extent + delta).clamp(min, max).round() as u16;
                match side {
                    Left => prefs.width = resized(delta),
                    Right => prefs.width = resized(-delta),
                    Bottom => prefs.height = resized(-delta),
                    Auto => return,
                }
            }
            ResizeDrag::Tabs {
                pane,
                width,
                right,
                max,
            } => {
                self.desktop.view.tab_widths[pane.index()] = (width
                    + if right { -delta } else { delta })
                .clamp(100., max)
                .round() as u16;
            }
            ResizeDrag::Search { width, left_edge } => {
                self.toolbar_settings.search_width = (width as f32
                    + if left_edge { -delta } else { delta })
                .round()
                .clamp(theme::SEARCH_MIN as f32, theme::SEARCH_MAX as f32)
                    as u16;
            }
            ResizeDrag::Sidebar { width } => {
                let max = self.max_sidebar(f32::from(window.viewport_size().width));
                self.sidebar_width = (width + if self.sidebar_right() { -delta } else { delta })
                    .clamp(theme::MIN_SIDEBAR, max);
            }
            ResizeDrag::Station => {
                if !self.collection_in_sidebar() {
                    return;
                }
                if let Some(bounds) = self.sidebar_bounds.get() {
                    if delta == 0.
                        && (!self.desktop.view.station_expanded()
                            || self.desktop.view.station_height.is_none())
                    {
                        return;
                    }
                    let height = sidebar::resized_station_height(
                        bounds.size.height,
                        bounds.bottom() - position.y,
                    );
                    self.desktop.view.set_station_expanded(true);
                    self.desktop.view.station_height = Some(height);
                }
            }
            ResizeDrag::Panes { width, total } => {
                self.split = split::ratio(width + delta, total, theme::MIN_PANE);
            }
            ResizeDrag::Stacked { split } => {
                if let Some(bounds) = self.stack_bounds.get() {
                    let total = f32::from(bounds.size.height);
                    let extent = total * split + delta;
                    self.stacked_split = split::ratio(extent, total, 112.).clamp(0.1, 0.9);
                }
            }
            ResizeDrag::BrowserColumn { pane, index, width } => {
                if let Some(c) = &mut self.panes[pane.index()].tab_mut().columns {
                    c.resize(index, width + delta)
                }
            }
            ResizeDrag::Column { pane, key, width } => {
                self.set_column_width(pane, key, width + delta);
            }
        }
        cx.notify();
    }

    pub(crate) fn toolbar_tool(
        &self,
        id: &'static str,
        symbol: &'static str,
        tooltip: impl Into<Option<&'static str>>,
        label: Option<&'static str>,
        show_label: bool,
    ) -> Button {
        let label = label.filter(|_| show_label);
        let size = self.toolbar_settings.icon_size();
        let (width, height) = toolbar::button_size(size);
        // Button::icon 会按按钮规格重设线条图标尺寸, 两种样式都用显式大小的子元素
        Button::new(id)
            .ghost()
            .small()
            .compact()
            .flex_shrink_0()
            .h(px(height))
            .when(label.is_none(), |button| button.w(px(width)).px_0())
            .child(
                icon(symbol)
                    .monochrome(!self.desktop.view.color_icons)
                    .size(px(f32::from(size))),
            )
            .when_some(label, |button, label| button.child(label))
            .when_some(tooltip.into(), |button, text| button.tooltip(text))
    }

    pub(crate) fn set_tab_layout(
        &mut self,
        layout: xfm_core::TabLayout,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desktop.view.set_tab_layout(layout);
        if layout == xfm_core::TabLayout::Levels {
            w.push_notification(
                gpui_component::notification::Notification::info(xfm_core::tr(
                    "仅有标签组的分栏显示两层, 其他分栏显示一层",
                ))
                .id1::<xfm_core::TabLayout>(0),
                cx,
            );
        }
        self.remember(w);
        cx.notify();
    }

    fn tab_widths(&self, id: PaneId, width: f32) -> (f32, f32, f32) {
        let view = &self.desktop.view;
        split::tab_widths(width, view.tab_widths[id.index()], view.vertical_tabs)
    }

    pub(crate) fn tabs_on_right(&self, id: PaneId) -> bool {
        let view = &self.desktop.view;
        view.vertical_tabs
            && match view.tab_sides.get(id.index()) {
                Some(xfm_core::TabSide::Auto) => {
                    self.dual_visible() && !self.stacked && id == PaneId::Right
                }
                Some(xfm_core::TabSide::Right) => true,
                _ => false,
            }
    }

    fn panel(
        &self,
        id: PaneId,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let panel = self.panel_layout(id, width, window, cx);
        if let Some(peek) = &self.group_peek {
            peek.drop_panel(id, panel, &self.tab_targets[id.index()])
        } else {
            panel
        }
    }

    fn panel_layout(
        &self,
        id: PaneId,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (extent, max, inner) = self.tab_widths(id, width);
        let tabs = crate::tab_strip::render(id, self, cx);
        let body = self.panel_body(id, inner, window, cx);
        let wrap = div()
            .id(("panel-layout", id.index()))
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex()
            .flex_none();
        let wrap = Self::mouse_history(Some(id), wrap, cx);
        if !self.desktop.view.vertical_tabs {
            return self.with_pane_glow(
                wrap.flex_col().child(tabs).child(body.flex_1().min_h_0()),
                id,
            );
        }
        let right = self.tabs_on_right(id);
        let rail = div()
            .w(px(extent))
            .flex_none()
            .h_full()
            .min_h_0()
            .child(tabs);
        let handle = self.resize_handle(
            ResizeDrag::Tabs {
                pane: id,
                width: extent,
                right,
                max,
            },
            ("resize-tabs", id.index()),
            self.palette.border,
            cx,
        );
        let (wrap, side) = if right {
            (wrap.child(body).child(rail), xfm_core::ToolPosition::Right)
        } else {
            (wrap.child(rail).child(body), xfm_core::ToolPosition::Left)
        };
        self.with_pane_glow(wrap.relative().child(split::dock(handle, side, extent)), id)
    }

    fn panel_body(
        &self,
        id: PaneId,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let pane = self.pane(id);
        let tab = pane.tab();
        let joined = self.united_pane(id);
        let panel = div()
            .id(("pane", id.index()))
            .w(px(width))
            .flex_none()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .border_t_2()
            // 保留顶部间距, 切换标签布局时地址栏上方也保持同色
            .border_color(if tab.analysis.is_some() {
                p.chrome
            } else {
                joined.map_or(p.canvas, |colors| colors.joint)
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    // 点击另一栏的标签时要等 on_click 提交改名, 不能在按下时先取消草稿
                    if !this.operations.rename_recognizes_click() {
                        this.activate_pane(id, window, cx);
                    }
                }),
            );
        if let Some(page) = &tab.analysis {
            return panel.child(self.usage_view(id, page, width, cx));
        }
        let panel = panel.child(address_bar::render(id, self, width, window, cx));
        if xfm_core::is_station(tab.path()) {
            return panel.child(self.station_tab_view(id, width, cx));
        }
        if xfm_core::is_dashboard(tab.path()) {
            return panel.child(self.dashboard(id, width, cx));
        }
        if xfm_core::is_network(tab.path()) {
            let content = self.network_view(id, width, cx);
            let bounds = self.list_bounds[id.index()].clone();

            let content = div()
                .id(("network-content", id.index()))
                .relative()
                .when(self.accepts_upload(id), |d| {
                    d.child(
                        gpui::canvas(move |b, _, _| bounds.set(Some(b)), |_, (), _, _| {})
                            .absolute()
                            .size_full(),
                    )
                })
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .key_context("XfmFileList")
                .track_focus(&pane.list_focus)
                .child(content);
            return panel.child(content);
        }
        if xfm_core::is_bin(tab.path()) {
            return panel.child(self.bin_list(id, width, cx));
        }
        #[cfg(windows)]
        if tab.computer() {
            if let Some(page) = tab.device() {
                return panel.child(self.portable_list(id, page, width, cx));
            }
            return panel.child(self.drive_list(id, width, cx));
        }
        let content = if tab.columns_active() {
            self.column_view(id, width, cx)
        } else {
            file_list::render(id, self, width, cx)
        };
        if let Some(filter) = self.instant_bar(id, cx) {
            return panel.child(content).child(filter);
        }
        let task = operations::task_status(self, Some(id), false, cx);
        let notice = self.footer_notice(Some(id), cx);
        let busy = task.is_some() || notice.is_some();
        let loading = tab.footer_loading();
        let stats = !loading
            && tab.visible().is_some()
            && !tab.search.active()
            && tab.search.error.is_none()
            && !tab.virtual_location();
        let highlight = stats && self.highlight_footer(id);
        // 跨栏拖放的落点提示优先, 不改变底栏的布局或可点击区域
        let (footer_bg, footer_line) = if highlight {
            (gpui::Background::from(p.selected), p.accent)
        } else if let Some(colors) = joined {
            (colors.footer(p), p.border.blend(colors.stroke.opacity(0.6)))
        } else {
            (gpui::Background::from(p.header), p.border)
        };
        let footer = self.footer_bounds[id.index()].clone();
        let zone = div().relative();
        #[cfg(target_os = "macos")]
        let zone = zone.when(
            stats && tab.navigation.pending().is_none() && id != PaneId::Results,
            |zone| {
                let target = tab.id;
                let directory = tab.path().to_owned();
                zone.drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.bg(p.selected))
                    .on_drop(cx.listener(move |ws, files: &gpui::ExternalPaths, w, cx| {
                        // Finder 投放沿用列表的复制规则, 避免目录变化后误投到新位置
                        if ws.over_footer(id, w.mouse_position())
                            && ws.pane(id).tab().path() == directory
                        {
                            ws.drop_finder_files(id, target, None, files.paths(), w, cx);
                        }
                    }))
            },
        );
        panel.child(content).child(
            zone
                .when(stats && tab.navigation.pending().is_none(),|d|d
                    .drag_over::<collection::StationDrag>(move|style,_,_,_|style.bg(p.selected))
                    .on_drop(cx.listener(move|ws,drag:&collection::StationDrag,w,cx|ws.drop_station(drag,id,w,cx)))
                    .child(gpui::canvas(move |b,_,_|footer.set(Some(b)),|_,(),_,_|{}).absolute().top_0().left_0().size_full()))
                .flex()
                .items_center()
                .px(theme::INSET)
                .h(theme::FOOTER)
                .flex_shrink_0()
                .font(theme::numeric_font())
                .bg(footer_bg)
                .border_t_1()
                .border_color(footer_line)
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .gap(theme::INSET)
                .when(!busy && id!=PaneId::Results,|d|d.children(crate::tab_strip::line::footer(self,id,width,cx)))
                .when(stats && (!busy || width>=500.),|d|d.child(self.count_bar(id,if busy {285.} else {width},cx)))
                .when(!busy,|d|d.child(self.panel_selection(id)))
                .children(task).children(notice)
                .when_some(self.metadata.progress(id),|d,text|d.child(div().id(("column-progress",id.index())).text_color(p.accent).child(text).on_click(cx.listener(move|ws,_,_,cx|{ws.metadata.cancel(id);cx.notify()}))))
                .when_some(
                    tab.display.zoom_percent().filter(|_| !tab.columns_active()),
                    |d, percent| d.child(self.zoom_button(id,percent,cx)),
                )
                .when(!busy,|d|d.child(match tab.search.error.as_ref() {
                    Some(text) => div()
                        .id(("pane-search-error", id.index()))
                        .min_w_0()
                        .truncate()
                        .text_color(p.error)
                        .child(text.clone()),
                    None if loading => div()
                        .id(("pane-loading", id.index()))
                        .min_w_0()
                        .truncate()
                        .child(if let Some(preview) = &tab.preview {
                            xfm_core::i18n::render(
                                "正在读取, 已显示 {} 项",
                                &[format!("{}", preview.list.order.len())],
                            )
                        } else {
                            xfm_core::tr("正在读取目录").into()
                        }),
                    None => {
                        let count = tab.visible().map_or(0, |listing| listing.order.len());
                        let hidden = match tab.hidden_count() {
                            n if self.desktop.view.hidden_count && n > 0 => {
                                xfm_core::i18n::render(" | 隐藏项 {n} 项", &[format!("{}", n)])
                            }
                            _ => String::new(),
                        };
                        let skipped = tab.visible().map_or(0, |listing| listing.skipped());
                        let warning = if skipped > 0 {
                            xfm_core::i18n::render(
                                " | 跳过 {skipped} 项",
                                &[format!("{}", skipped)],
                            )
                        } else {
                            String::new()
                        };
                        let watch_warning = if tab.watch_error {
                            xfm_core::tr(" | 自动刷新不可用")
                        } else {
                            ""
                        };
                        let recovery = if tab.restored_fallback {
                            xfm_core::tr(" | 已切回主目录")
                        } else {
                            ""
                        };
                        let summary: gpui::SharedString = if stats {format!("{hidden}{warning}{watch_warning}{recovery}")}else{xfm_core::i18n::render(
                            "{}{count} 项 | 已选 {} 项{}{hidden}{warning}{watch_warning}{recovery}",
                            &[
                                (if tab.search.busy() {
                                    xfm_core::tr("正在搜索, 已匹配 ")
                                } else if tab.search.recursive()
                                    && count == xfm_filesystem::search::LIMIT
                                {
                                    xfm_core::tr("达到结果上限, 显示 ")
                                } else if tab.search.active() {
                                    xfm_core::tr("匹配 ")
                                } else {
                                    ""
                                })
                                .to_string(),
                                format!("{}", count),
                                format!("{}", self.selection_count_for_bar(id, cx)),
                                tab.search.drive_status().to_string(),
                                hidden.to_string(),
                                warning.to_string(),
                                watch_warning.to_string(),
                                recovery.to_string(),
                            ],
                        )}
                        .into();
                        div()
                            .when(summary.is_empty(),|d|d.hidden())
                            .id(("pane-count", id.index()))
                            .min_w_0()
                            .truncate()
                            .child(summary.clone())
                            .tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(summary.clone()).build(w, cx)
                            })
                    }
                }))
                .when(stats && !busy, |d| d.children(self.git_footer(id, width)))
                .children(self.instant_button(id, cx)),
        )
    }
}

impl Workspace {
    fn zoom_button(
        &self,
        id: PaneId,
        percent: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let tab = self.pane(id).tab();
        let token = tab.id;
        let path = tab.path().to_owned();
        let allowed = !tab.search.active() && id != PaneId::Results;
        Button::new(("zoom-menu", id.index()))
            .ghost()
            .xsmall()
            .compact()
            .child(self.zoom_indicator(percent))
            .tooltip(xfm_core::tr("缩放设置"))
            .dropdown_menu_with_anchor(gpui::Corner::BottomRight, move |mut menu, _, _| {
                for (save, label) in [(false, "重置缩放"), (true, "永久保存缩放")] {
                    let view = view.clone();
                    let path = path.clone();
                    menu = menu.item(
                        PopupMenuItem::new(xfm_core::tr(label))
                            .disabled(save && !allowed)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ws, cx| {
                                    let t = ws.pane(id).tab();
                                    if t.id != token || t.path() != path {
                                        return;
                                    }
                                    if save {
                                        ws.save_zoom(id, w, cx)
                                    } else {
                                        ws.reset_zoom(id, w, cx)
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }
    fn zoom_indicator(&self, percent: u32) -> Div {
        div()
            .flex_none()
            .font(theme::numeric_font())
            .text_size(theme::SMALL_TEXT)
            .text_color(self.palette.accent)
            .child(format!("{percent}%"))
    }

    fn selected_details(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let tab = self.pane(self.active).tab();
        let entry = tab.listing.as_ref().and_then(|list| {
            tab.selection
                .cursor()
                .and_then(|path| list.row_for(path))
                .and_then(|n| list.entry(n))
        });
        let mut row = div()
            .flex()
            .items_center()
            .gap(theme::INSET)
            .px(theme::INSET)
            .py_1()
            .bg(p.header)
            .border_t_1()
            .border_color(p.border)
            .text_color(p.text);
        if let Some(file) = entry {
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(file.path.display().to_string()),
                )
                .when_some(file.size, |d, n| d.child(xfm_core::format_size(n)))
                .when_some(file.modified, |d, m| {
                    d.child(
                        chrono::DateTime::<chrono::Local>::from(m)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string(),
                    )
                });
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .text_color(p.muted)
                    .child(xfm_core::tr("选择文件以查看详细信息")),
            );
        }
        row.child(
            Button::new("close-details")
                .xsmall()
                .ghost()
                .child(crate::icons::icon("close").size(px(13.)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selection_details = false;
                    cx.notify()
                })),
        )
    }
    fn panel_selection(&self, id: PaneId) -> gpui::Stateful<Div> {
        let tab = self.pane(id).tab();
        if let Some(error) = self.panel_error(id) {
            return div()
                .id(("pane-error", id.index()))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(self.palette.error)
                .child(error.clone());
        }
        if let Some(text) = self.pane_message(id) {
            return div()
                .id(("pane-message", id.index()))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(self.palette.text)
                .child(text.clone())
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(text.clone()).build(w, cx)
                });
        }
        let details =
            if (!tab.footer_loading() || tab.preview.is_some()) && tab.search.error.is_none() {
                file_list::selection_summary(self, id).map(gpui::SharedString::from)
            } else {
                None
            };
        div()
            .id(("pane-selection", id.index()))
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(self.palette.text)
            .when_some(details, |d, text| {
                d.child(text.clone()).tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(text.clone())
                        .max_w(px(720.))
                        .build(w, cx)
                })
            })
    }
}
impl Workspace {
    pub(crate) fn dual_visible(&self) -> bool {
        if !self.dual {
            return false;
        }
        let tab = self.pane(self.active).tab();
        if tab.analysis.is_some() {
            return true;
        }
        #[cfg(windows)]
        if tab.device().is_some() {
            return true;
        }
        !exclusive_page(
            tab.path(),
            self.desktop.dashboard.enabled
                && tab
                    .dashboard_exclusive
                    .unwrap_or(self.desktop.dashboard.exclusive),
            self.desktop.view.computer_exclusive,
        )
    }
}
fn exclusive_page(path: &std::path::Path, home: bool, computer: bool) -> bool {
    (home && xfm_core::is_dashboard(path)) || (computer && xfm_core::is_computer(path))
}
#[test]
fn exclusive_layout_follows_only_the_selected_page() {
    use std::path::Path;
    let home = Path::new(xfm_core::DASHBOARD);
    assert!(exclusive_page(home, true, false));
    assert!(!exclusive_page(home, false, true));
    assert!(!exclusive_page(Path::new(xfm_core::NETWORK), true, true));
    assert!(!exclusive_page(Path::new("folder"), true, true));
    #[cfg(windows)]
    {
        let pc = Path::new(xfm_core::COMPUTER);
        assert!(exclusive_page(pc, false, true));
        assert!(!exclusive_page(pc, true, false));
    }
}
impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dual = self.dual_visible();
        self.sync_git(dual, cx);
        if !dual {
            self.list_bounds[self.active.other().index()].set(None);
            self.stack_bounds.set(None);
        }
        #[cfg(windows)]
        self.update_taskbar_progress(window, cx);
        if !self.privacy.active() {
            self.sync_columns(self.active, cx);
            if dual {
                self.sync_columns(self.active.other(), cx)
            }
        }
        if self.privacy.active() {
            #[cfg(windows)]
            self.menus.reset();
            for engine in &mut self.photo_engines {
                engine.release(window);
            }
            if !self.zip_pane_pending(cx) {
                self.preview_pane.release(window, cx);
            }
            #[cfg(windows)]
            self.sync_drop_state(window, false);
            return self.password_view(window, cx).into_any_element();
        }
        #[cfg(target_os = "macos")]
        self.sync_mac_caption(window, cx);
        self.load_home_icons(window, cx);
        let drag_action = self.drag_action_label(window);
        if self.privacy.active()
            || self
                .group_peek
                .as_ref()
                .is_some_and(|peek| !peek.valid(self))
            || self.tab_finder.is_some()
        {
            self.group_peek = None;
        }
        for pane in &mut self.panes[..2] {
            pane.sync_line(&self.desktop.view);
        }
        let compact_footer = window.viewport_size().width < px(1120.);
        let task_status = operations::task_status(self, None, compact_footer, cx);
        let footer_crowded =
            task_status.is_some() || drag_action.is_some() || self.backup.error.is_some();
        let footer_hint = drag_action
            .or(self
                .session_save_failed
                .then_some(xfm_core::tr("无法保存会话配置")))
            .or(self.session_warning)
            .or(self
                .backup
                .error
                .is_some()
                .then_some(xfm_core::tr("请检查备份与还原")));
        let backup_hint = footer_hint.is_some_and(|hint| {
            hint == xfm_core::tr("请检查备份与还原")
                || hint == xfm_core::tr("上次退出时备份失败, 请检查备份目录")
                || hint == xfm_core::tr("备份成功, 部分旧备份未能清理")
        });

        let p = self.palette;
        if self.toolbar_settings.separate_results
            && !self.pane(PaneId::Results).tab().search.active()
            && self.pane(PaneId::Results).tab().path() != self.pane(self.active).tab().path()
        {
            self.bind_result_root();
            self.panes[PaneId::Results.index()].sync_filter(window, cx);
        }
        self.resolve_docks();
        self.sync_search_watches(window, cx);
        self.sync_folder_sizes(window, cx);
        // 在工具栏和分栏布局之前收起, 后面的 release 同帧取消旧预览及待加载任务.
        self.dismiss_preview_on_tab_change(window, cx);
        let dialogs = Root::render_dialog_layer(window, cx);
        #[cfg(windows)]
        self.sync_drop_state(window, dialogs.is_none());
        #[cfg(windows)]
        if dialogs.is_none() && self.toolbar_settings.preview_pane.visible {
            self.incoming.zip.set(
                self.pane_preview_item(cx)
                    .and_then(|v| v.zip_target(window)),
            );
        }
        let width = f32::from(window.viewport_size().width);
        let sidebar = self.sidebar_width.min(self.max_sidebar(width));
        let content_width = if self.sidebar_visible {
            (width - sidebar).max(0.)
        } else {
            width
        };
        let (toolbar, toolbar_height) = self.toolbar(window, cx);
        let height = f32::from(window.viewport_size().height - toolbar_height) - 70.;
        let mut dock = self.tools.geometry(
            &self.toolbar_settings,
            dual,
            self.stacked,
            content_width,
            height,
        );
        let mut dock_width = content_width;
        let frame = if self.toolbar_settings.preview_pane.visible {
            self.sync_preview_pane(window, cx);
            let full = self.tools.visible && self.tools.maximized;
            let frame = preview_pane::Frame::fit(
                self.toolbar_settings.preview_pane,
                dock.center,
                height,
                dual && !self.stacked && !full,
                dual && self.stacked && !full,
                self.sidebar_visible && self.sidebar_right(),
                dock.slots.map(|slot| !full && slot.is_some()),
            );
            let (width, height) = frame.remaining(content_width, height);
            dock_width = width;
            dock = self
                .tools
                .geometry(&self.toolbar_settings, dual, self.stacked, width, height);
            Some(frame)
        } else {
            if !self.zip_pane_pending(cx) {
                self.preview_pane.release(window, cx);
            }
            None
        };
        let room = dock.center.clamp(0., content_width);
        let [left, right] = split::widths(room, dual && !self.stacked, self.split);
        self.sync_photos(
            [
                self.tab_widths(PaneId::Left, left).2,
                self.tab_widths(PaneId::Right, right).2,
            ],
            window,
            cx,
        );
        let mut main = div().relative().flex().flex_1().min_h_0().overflow_hidden();
        if self.sidebar_visible && !self.sidebar_right() {
            main = main.child(sidebar::render(self, sidebar, cx));
        }
        let mut files = div().flex().flex_1().min_w_0().min_h_0().overflow_hidden();
        if self.tools.visible && self.tools.maximized {
            self.list_bounds[0].set(None);
            self.list_bounds[1].set(None);
        } else if dual && self.stacked {
            let bounds = self.stack_bounds.clone();
            files = files.child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        gpui::canvas(move |area, _, _| bounds.set(Some(area)), |_, (), _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .child(
                        self.panel(PaneId::Left, left, window, cx)
                            .h(gpui::relative(self.stacked_split))
                            .flex_shrink(),
                    )
                    .child(
                        self.panel(PaneId::Right, right, window, cx)
                            .h(gpui::relative(1. - self.stacked_split))
                            .flex_shrink(),
                    )
                    .child(
                        self.resize_handle(
                            ResizeDrag::Stacked {
                                split: self.stacked_split,
                            },
                            "panel-divider",
                            p.border,
                            cx,
                        )
                        .map(|handle| split::anchor(handle, true))
                        .top(gpui::relative(self.stacked_split)),
                    ),
            );
        } else if dual {
            files = files
                .relative()
                .child(self.panel(PaneId::Left, left, window, cx))
                .child(self.panel(PaneId::Right, right, window, cx))
                .child(
                    self.resize_handle(
                        ResizeDrag::Panes {
                            width: left,
                            total: room,
                        },
                        "panel-divider",
                        p.border,
                        cx,
                    )
                    .map(|handle| split::anchor(handle, false))
                    .left(px(left)),
                );
        } else {
            files = files.child(self.panel(self.active, left, window, cx));
        }
        // 分栏先用上一帧的状态栏位置计算拖放高亮, 本帧预绘制时只登记仍可见的区域
        for footer in &self.footer_bounds {
            footer.set(None);
        }
        let docked = self.dock_tools(files, dock, dock_width, window, cx);
        main = main.child(if let Some(frame) = frame {
            self.wrap_preview(docked, frame, cx)
        } else {
            docked
        });
        if !self.sidebar_visible {
            self.favorite_bounds.set(None);
        }
        if self.sidebar_visible {
            let side = if self.sidebar_right() {
                main = main.child(sidebar::render(self, sidebar, cx));
                xfm_core::ToolPosition::Right
            } else {
                xfm_core::ToolPosition::Left
            };
            let handle = self.resize_handle(
                ResizeDrag::Sidebar { width: sidebar },
                "sidebar-divider",
                p.border,
                cx,
            );
            main = main.child(split::dock(handle, side, sidebar));
        }

        let root = div().when(self.pending_rename.is_some(), |root| {
            root.capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, _| {
                this.pending_rename = None;
            }))
            .capture_key_down(cx.listener(|this, _: &gpui::KeyDownEvent, _, _| {
                this.pending_rename = None;
            }))
        });
        #[cfg(windows)]
        let root = root
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, w, cx| {
                this.menu_pointer_down(
                    event.position,
                    event.button == gpui::MouseButton::Right,
                    w,
                    cx,
                )
            }))
            .capture_key_down(
                cx.listener(|this, event: &gpui::KeyDownEvent, w, cx| this.menu_key(event, w, cx)),
            );
        let root = root
            .id("xfm-workspace")
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, w, cx| {
                if let Some(peek) = this.group_peek.take() {
                    cx.notify();
                    if event.keystroke.key == "escape" && peek.visible() {
                        cx.stop_propagation();
                        return;
                    }
                }
                if event.keystroke.key == "escape"
                    && !w.has_active_dialog(cx)
                    && this.close_queue(cx)
                {
                    cx.stop_propagation();
                }
            }))
            .key_context(
                if self.marks.brush.is_some()
                    || self.file_drag.is_some()
                    || self.preview_press.is_some()
                    || (cfg!(windows) && self.marquee.is_some())
                {
                    "Xfm XfmDraggingFile"
                } else {
                    "Xfm"
                },
            )
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .font_family(theme::FONT)
            .text_size(theme::BODY_TEXT)
            .text_color(p.text)
            .child(split::capture(cx))
            .on_modifiers_changed(cx.listener(
                |this, _: &gpui::ModifiersChangedEvent, _window, cx| {
                    if this.file_drag.is_some() {
                        // 预按 Ctrl 起拖后原地释放修饰键, 也要立即更新落点的默认操作.
                        this.probe_drop(_window.mouse_position(), _window, cx);
                        cx.notify();
                    }
                },
            ))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                #[cfg(windows)]
                this.move_maximized_caption(event, window, cx);
                if event.pressed_button == Some(MouseButton::Left) {
                    this.move_tab_drag(event.position, cx);
                    this.move_file_drag(event.position, window, cx);
                    this.move_marquee(event.position, window, cx);
                } else if event.pressed_button == Some(MouseButton::Right)
                    && this.file_drag.as_ref().is_some_and(|d| d.right)
                {
                    this.move_file_drag(event.position, window, cx);
                } else {
                    this.cancel_tab_drag(cx);
                    if this.file_drag.is_some()
                        || this.preview_press.is_some()
                        || this.marks.brush.is_some()
                    {
                        this.cancel_file_drag(cx);
                    }
                    if this.marquee.take().is_some() {
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, e: &MouseUpEvent, w, cx| {
                    if this.file_drag.as_ref().is_some_and(|d| d.right) {
                        this.move_file_drag(e.position, w, cx);
                        this.finish_file_drag(e.position, w, cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    #[cfg(windows)]
                    {
                        this.caption.drag_origin = None;
                    }
                    this.move_tab_drag(event.position, cx);
                    this.finish_tab_drag(window, cx);
                    this.move_file_drag(event.position, window, cx);
                    this.finish_file_drag(event.position, window, cx);
                    this.finish_marquee(event, window, cx);
                }),
            );
        #[cfg(any(windows, target_os = "macos"))]
        let root = if self.file_drag.is_some() {
            let view = cx.weak_entity();
            root.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, (), window, _| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Bubble
                                && event.pressed_button == Some(MouseButton::Left)
                            {
                                let _ = view.update(cx, |this, cx| {
                                    this.hand_off_file_drag(event.position, window, cx)
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
        } else {
            root
        };
        let root = Self::mouse_history(None, root, cx)
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    #[cfg(windows)]
                    {
                        this.caption.drag_origin = None;
                    }
                    if this.drag.is_some() {
                        return;
                    }
                    if cfg!(windows) && this.tab_drag.is_some() {
                        this.move_tab_drag(event.position, cx);
                        this.finish_tab_drag(window, cx)
                    } else {
                        this.cancel_tab_drag(cx);
                    }
                    this.cancel_file_drag(cx);
                    this.finish_marquee(event, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &NewDirectoryTab, window, cx| {
                this.new_tab(this.active, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenAbout, w, cx| this.open_about(w, cx)))
            .on_action(cx.listener(|this, _: &FindTab, w, cx| this.find_tab(this.active, w, cx)))
            .on_action(cx.listener(|this, _: &AdvancedSearch, w, cx| this.advanced_search(w, cx)))
            .on_action(cx.listener(|this, _: &FeatureGuide, w, cx| this.feature_guide(w, cx)))
            .on_action(cx.listener(|this, _: &CommandPalette, w, cx| this.command_palette(w, cx)))
            .on_action(cx.listener(|this, _: &FileDetails, w, cx| {
                this.show_inspector(crate::inspector::Tool::FileDetails, None, w, cx)
            }))
            .on_action(cx.listener(|this, _: &FindDuplicates, w, cx| this.show_duplicates(w, cx)))
            .on_action(cx.listener(|this, _: &AnalyzeSpace, w, cx| {
                this.show_inspector(crate::inspector::Tool::AnalyzeSpace, None, w, cx)
            }))
            .on_action(cx.listener(|this, _: &FileChecksum, w, cx| {
                this.show_inspector(crate::inspector::Tool::FileChecksum, None, w, cx)
            }))
            .on_action(cx.listener(|this, a: &menu_state::Arrange, w, cx| this.arrange(a, w, cx)))
            .on_action(cx.listener(|_this, _: &BrowseComputer, _w, _cx| {
                #[cfg(windows)]
                _this.open_place(false, _w, _cx)
            }))
            .on_action(cx.listener(|this, _: &BrowseTrash, w, cx| {
                this.show_inspector(crate::inspector::Tool::BrowseTrash, None, w, cx)
            }))
            .on_action(cx.listener(|this, _: &ColumnBrowser, w, cx| {
                this.show_inspector(crate::inspector::Tool::ColumnBrowser, None, w, cx)
            }))
            .on_action(cx.listener(|this, _: &EditZip, w, cx| {
                this.show_inspector(crate::inspector::Tool::EditZip, None, w, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelFileDrag, _, cx| {
                this.cancel_file_drag(cx);
                #[cfg(windows)]
                if this.marquee.take().is_some() {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &CloseDirectoryTab, window, cx| {
                this.close_tab(this.active, this.pane(this.active).current, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.toggle_sidebar_button(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewWorkspace, window, cx| {
                this.new_workspace(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ManageWorkspaces, window, cx| {
                this.manage_workspaces(window, cx);
            }))
            .on_action(cx.listener(|v, _: &LinkBrowse, _, cx| v.link_browse(cx)))
            .on_action(cx.listener(|v, _: &ToggleCompare, _, cx| v.toggle_compare(cx)))
            .on_action(cx.listener(|v, _: &CompareQuick, _, cx| {
                v.compare_dirs(xfm_filesystem::compare::Mode::Quick, cx)
            }))
            .on_action(cx.listener(|v, _: &CompareDeep, _, cx| {
                v.compare_dirs(xfm_filesystem::compare::Mode::Recursive, cx)
            }))
            .on_action(cx.listener(|v, _: &CompareHash, _, cx| {
                v.compare_dirs(xfm_filesystem::compare::Mode::Hash, cx)
            }))
            .on_action(cx.listener(|v, _: &SelectDiff, _, cx| v.select_diffs(cx)))
            .on_action(cx.listener(|v, _: &ClearDiff, _, cx| v.clear_compare(cx)))
            .on_action(cx.listener(|v, _: &UndoFile, w, cx| v.replay_history(false, w, cx)))
            .on_action(cx.listener(|v, _: &RedoFile, w, cx| v.replay_history(true, w, cx)))
            .on_action(cx.listener(|v, _: &FileHistory, w, cx| v.show_history(w, cx)))
            .on_action(cx.listener(|this, _: &HorizontalTabs, window, cx| {
                this.set_tab_layout(xfm_core::TabLayout::Line, window, cx)
            }))
            .on_action(cx.listener(|this, _: &LevelTabs, window, cx| {
                this.set_tab_layout(xfm_core::TabLayout::Levels, window, cx)
            }))
            .on_action(cx.listener(|this, _: &VerticalTabs, window, cx| {
                this.set_tab_layout(xfm_core::TabLayout::Tree, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleDual, window, cx| {
                this.set_dual_layout(!this.dual, window, cx);
                this.comparison = Default::default();
                this.remember(window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &LightAppearance, window, cx| {
                this.set_appearance(Appearance::Light, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DarkAppearance, window, cx| {
                this.set_appearance(Appearance::Dark, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SystemAppearance, window, cx| {
                this.set_appearance(Appearance::System, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NavigateBack, window, cx| this.step(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NavigateForward, window, cx| this.step(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &DuplicateWindow, w, cx| this.duplicate_window(w, cx)))
            .on_action(cx.listener(|this, _: &FitColumns, w, cx| {
                let id = this.active;
                for col in this.columns(id) {
                    this.fit_column(id, col.key, w)
                }
                this.remember(w);
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &NavigateUp, window, cx| this.up(window, cx)))
            .on_action(cx.listener(|this, _: &RefreshDirectory, window, cx| {
                this.refresh_directory(this.file_target(), window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ToggleHidden, window, cx| this.toggle_hidden(window, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusAddress, window, cx| {
                this.edit_address(this.active, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenConsole, w, cx| this.open_console(w, cx)))
            .on_action(cx.listener(|this, _: &TogglePreviewPane, window, cx| {
                this.toggle_preview_pane(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleTools, window, cx| this.toggle_tools(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleCollection, w, cx| this.toggle_collection(w, cx)),
            )
            .on_action(cx.listener(|this, _: &AddToCollection, w, cx| {
                this.collect_selection(w, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_scope(crate::search::Scope::Tree, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                this.show_filter(this.search_target(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CloseFilter, window, cx| {
                if this.marks.brush.take().is_some() {
                    cx.notify();
                    return;
                }
                if this.pane(this.active).editing_address {
                    this.panes[this.active.index()].sync_address(window, cx);
                    this.pane(this.active).list_focus.focus(window);
                    cx.notify();
                } else {
                    this.close_filter(this.search_target(), window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SwitchPane, window, cx| {
                let target = this.active.other();
                let switch = move |this: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                    this.activate_pane(target, w, cx);
                    this.pane(this.active).list_focus.focus(w);
                    cx.notify();
                };
                if !this.leave_rename_before(window, cx, switch) {
                    switch(this, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextDirectoryTab, window, cx| {
                this.cycle_tab(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousDirectoryTab, window, cx| {
                this.cycle_tab(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CreateFolder, window, cx| {
                this.file_command(
                    this.file_target(),
                    FileCommand::Create(true),
                    None,
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &CreateFile, window, cx| {
                this.file_command(
                    this.file_target(),
                    FileCommand::Create(false),
                    None,
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &DissolveFolders, w, cx| this.dissolve_folders(w, cx)))
            .on_action(cx.listener(|this, _: &BatchRename, window, cx| {
                this.file_command(
                    this.file_target(),
                    FileCommand::BatchRename,
                    None,
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ManageFileTags, window, cx| {
                this.edit_selected_tags(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RenameItem, window, cx| {
                this.file_command(this.file_target(), FileCommand::Rename, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelInlineRename, window, cx| {
                this.dismiss_inline_rename(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyItems, window, cx| {
                this.file_command(this.file_target(), FileCommand::Copy, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PasteItems, window, cx| {
                if this.station_focused(window) {
                    this.paste_station(window, cx);
                } else {
                    this.file_command(this.file_target(), FileCommand::Paste, None, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &CopyOtherPane, window, cx| {
                this.file_command(this.file_target(), FileCommand::CopyOther, None, window, cx)
            }));
        #[cfg(target_os = "macos")]
        let root = root.on_action(cx.listener(|this, _: &PasteMoveItems, w, cx| {
            let id = this.file_target();
            if !this.station_focused(w) && this.can_paste_move(id) {
                let parent = this.pane(id).tab().path().to_owned();
                this.paste_mac_files(id, parent, true, w, cx);
            }
        }));
        let root = root
            .on_action(cx.listener(|this, _: &CutItems, w, cx| {
                this.file_command(this.file_target(), FileCommand::Cut, None, w, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveOtherPane, w, cx| {
                this.file_command(this.file_target(), FileCommand::MoveOther, None, w, cx)
            }));

        commands::list_actions(root, cx)
            .map(|root| {
                #[cfg(windows)]
                let root = root.child(crate::title_bar::render(
                    self,
                    self.menu.clone(),
                    window,
                    cx,
                ));
                #[cfg(not(any(target_os = "macos", windows)))]
                let root = root.child(
                    div()
                        .flex()
                        .items_center()
                        .h(theme::MENU)
                        .px(theme::GAP)
                        .flex_shrink_0()
                        .bg(p.chrome)
                        .border_b_1()
                        .border_color(p.border)
                        .child(self.menu.clone()),
                );
                root
            })
            .child(toolbar)
            // 通知放在工具栏下方, 不遮挡搜索输入框和底部状态栏
            .child(
                main.relative()
                    .children(Root::render_notification_layer(window, cx)),
            )
            .when(self.selection_details && !self.privacy.active(), |d| {
                d.child(self.selected_details(cx))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .h(theme::FOOTER)
                    .flex_shrink_0()
                    .px(theme::INSET)
                    .bg(p.chrome)
                    .border_t_1()
                    .border_color(p.border)
                    .text_color(p.muted)
                    .text_size(theme::SMALL_TEXT)
                    .when(
                        self.desktop.quick_tools.footer.sidebar != xfm_core::FooterStyle::Hidden,
                        |d| {
                            d.child(
                                Button::new("footer-sidebar")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .selected(self.sidebar_visible)
                                    .child(
                                        crate::icons::icon(if self.sidebar_right() {
                                            "sidebar-right"
                                        } else {
                                            "sidebar"
                                        })
                                        .size(px(16.)),
                                    )
                                    .when(
                                        self.desktop.quick_tools.footer.sidebar
                                            == xfm_core::FooterStyle::Labeled,
                                        |d| d.child(xfm_core::tr("侧边栏")),
                                    )
                                    .tooltip(xfm_core::tr("显示 / 隐藏侧边栏"))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.toggle_sidebar_button(w, cx)
                                    })),
                            )
                        },
                    )
                    .children(self.privacy_footer(cx))
                    .when(
                        !self.desktop.view.hide_collection
                            && self.desktop.quick_tools.footer.collection
                                != xfm_core::FooterStyle::Hidden,
                        |d| d.child(self.collection_button(cx)),
                    )
                    .child(task_status.unwrap_or_else(|| div().flex_1().min_w_0()))
                    .children(self.pending_transfer(cx))
                    .children(self.history_button(cx))
                    .children(self.recent_file_errors(cx))
                    .children(footer_hint.map(|hint| {
                        div()
                            .id("footer-hint")
                            .when(backup_hint, |d| {
                                d.cursor_pointer().on_click(
                                    cx.listener(|ws, _, w, cx| ws.open_backup_settings(w, cx)),
                                )
                            })
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap(theme::GAP)
                            .child(div().flex_none().size(px(6.)).rounded_full().bg(p.folder))
                            .child(div().min_w_0().truncate().child(hint))
                            .tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(hint).build(w, cx)
                            })
                    }))
                    .children(self.footer_notice(None, cx))
                    .when_some(self.marks.brush.clone(), |d, name| {
                        d.child(
                            Button::new("end-brush")
                                .small()
                                .label(format!("{}  {}  Esc", xfm_core::tr("连续标记"), name))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.marks.brush = None;
                                    cx.notify()
                                })),
                        )
                    })
                    .children(self.update_notice(compact_footer || footer_crowded, cx))
                    .child(self.footer_buttons(cx)),
            )
            .children(self.queue_panel(window, cx))
            .children(crate::tab_strip::line::popup(self, window, cx))
            .children(self.tab_drag_image(window))
            .children(self.file_drag_image(window, cx))
            .children(
                self.folder_picker
                    .clone()
                    .filter(|_| !self.privacy.active()),
            )
            .children(self.tab_finder.clone())
            .children(dialogs)
            .into_any_element()
    }
}

#[cfg(target_os = "macos")]
impl Workspace {
    fn install_mac_pin(&self, window: &Window, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::bounded(4);
        if self.mac_window_action(
            window,
            xfm_platform::MacWindowAction::InstallPin(Box::new(move || {
                let _ = tx.try_send(());
            })),
        ) {
            cx.spawn_in(window, async move |weak, cx| {
                while rx.recv().await.is_ok() {
                    if weak.update_in(cx, Self::toggle_mac_pin).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn toggle_mac_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pin = !self.mac_pinned;
        if self.mac_window_action(window, xfm_platform::MacWindowAction::Pin(pin)) {
            self.mac_pinned = pin;
            cx.notify();
        } else {
            self.shell_menu_feedback(xfm_core::tr("无法调整窗口层级"), cx);
        }
    }

    fn mac_window_action(&self, window: &Window, action: xfm_platform::MacWindowAction) -> bool {
        let Some(view) = crate::context_menu::macos::appkit_view(window) else {
            return false;
        };
        // 当前窗口仅在前台同步调用期间借出 NSView
        unsafe { self.browser.platform.mac_window_action(view, action) }
    }

    pub(crate) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.protect_tool_writes(cx) {
            return false;
        }
        if self.protect_zip(true, window, cx, |ws, w, cx| {
            if ws.request_close(w, cx) {
                w.remove_window();
            }
        }) {
            return false;
        }
        if self.desktop.close_to_tray
            && self.mac_status.as_ref().is_some_and(|item| item.visible())
            && self.mac_window_action(window, xfm_platform::MacWindowAction::Hide)
        {
            self.remember(window);
            self.close_tools(cx);
            self.close_preview(cx);
            self.close_settings(cx);
            return false;
        }
        self.should_close(window, cx)
    }

    pub(crate) fn sync_tray(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.desktop.tray_icon {
            self.mac_status = None;
            return;
        }
        if self.mac_status.is_some() {
            return;
        }
        let (tx, rx) = async_channel::bounded(4);
        self.mac_status = self
            .browser
            .platform
            .mac_status_item(Box::new(move |action| {
                let _ = tx.try_send(action);
            }));
        if self.mac_status.is_none() {
            self.shell_menu_feedback(xfm_core::tr("菜单栏图标不可用, 关闭窗口将退出 XFM"), cx);
            return;
        }
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(action) = rx.recv().await {
                if weak
                    .update_in(cx, |this, window, cx| match action {
                        xfm_platform::MacStatusAction::Restore => {
                            bring_to_front(window, cx);
                        }
                        xfm_platform::MacStatusAction::Quit => {
                            if this.should_close(window, cx) {
                                window.remove_window();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn sync_mac_caption(&mut self, window: &Window, cx: &mut Context<Self>) {
        let path = self.pane(self.active).tab().path();
        let settings = self.macos_settings;
        let title = if settings.title_path {
            self.caption_path()
        } else {
            self.browser
                .clouds
                .root(path)
                .map_or_else(|| crate::tab::path_title(path), |row| row.label.clone())
        };
        let folder_icon = settings.title_folder_icon && !xfm_core::is_network(path);
        if self
            .mac_caption
            .as_ref()
            .is_some_and(|(current, last, icon)| {
                current == path && last == &title && *icon == folder_icon
            })
        {
            return;
        }
        let path = path.to_owned();
        self.mac_caption = Some((path.clone(), title.clone(), folder_icon));
        let platform = self.browser.platform.clone();
        window.defer(cx, move |window, _| {
            if let Some(view) = crate::context_menu::macos::appkit_view(window) {
                // 视图从当前窗口借用,原生标题栏保留 macOS 的菜单栏与交通灯.
                unsafe {
                    platform.mac_window_directory(view, folder_icon.then_some(path.as_path()));
                }
            }
            window.set_window_title(&title);
        });
    }
}

pub fn tool(
    id: impl Into<ElementId>,
    symbol: &'static str,
    tooltip: Option<&'static str>,
) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .compact()
        .child(crate::icons::icon(symbol))
        .when_some(tooltip, |button, tooltip| button.tooltip(tooltip))
}

#[derive(IntoElement)]
struct ToolbarMenuTrigger(Button, &'static str);

impl Styled for ToolbarMenuTrigger {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        self.0.style()
    }
}

impl InteractiveElement for ToolbarMenuTrigger {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.0.interactivity()
    }
}

impl Selectable for ToolbarMenuTrigger {
    fn selected(self, selected: bool) -> Self {
        Self(self.0.selected(selected), self.1)
    }

    fn is_selected(&self) -> bool {
        self.0.is_selected()
    }
}

impl DropdownMenu for ToolbarMenuTrigger {}

impl gpui::RenderOnce for ToolbarMenuTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // DropdownMenu 以选中状态标记已打开的触发按钮.
        let menu_open = self.is_selected();
        self.0.when(!menu_open, |button| button.tooltip(self.1))
    }
}

fn separator(p: Palette) -> Div {
    div()
        .w(px(1.))
        .h(px(16.))
        .mx(px(4.))
        .bg(p.border.opacity(0.8))
}
