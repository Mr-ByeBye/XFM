use std::path::PathBuf;

mod backup;
mod dashboard;
mod file_icons;
mod header_menu;
#[cfg(windows)]
mod integration;
#[cfg(target_os = "macos")]
#[path = "settings/mac_integration.rs"]
mod integration;
mod keys;
mod lighting;
mod menu;
#[cfg(windows)]
mod menu_health;
#[cfg(windows)]
pub(crate) use menu_health::MenuHealth;
mod navigation;
mod opening;
mod pages;
#[cfg(windows)]
mod profile;
mod restore;
use navigation::Group;
use restore::Confirm;
mod preview;
mod toolbar;
pub(crate) mod update;
mod view_keys;
mod visibility;

use gpui::{
    AnyWindowHandle, Context, Div, Entity, FontWeight, IntoElement, PathPromptOptions, Render,
    SharedString, Subscription, TitlebarOptions, WeakEntity, Window, WindowOptions, div,
    prelude::*, px, size,
};
use gpui_component::{
    Disableable, Root, Sizable,
    button::{Button, ButtonVariants},
    input::InputState,
    link::Link,
    menu::{DropdownMenu, PopupMenuItem},
    radio::{Radio, RadioGroup},
    switch::Switch,
};
use xfm_core::{RenamePolicy, Session, ToolbarSettings};

use crate::{
    icons::icon,
    theme::{self, Appearance, AppearanceExt, Palette},
    window::{PaneId, Workspace},
};

#[derive(Clone, Copy, PartialEq)]
enum Category {
    Appearance,
    Toolbar,
    Panels,
    Headers,
    Dashboard,
    Visibility,
    Search,
    Preview,
    Operations,
    Menu,
    Integration,
    Keys,
    Backup,
    About,
}

impl Category {
    const ALL: &'static [Self] = &[
        Self::Appearance,
        Self::Toolbar,
        Self::Panels,
        Self::Headers,
        Self::Dashboard,
        Self::Visibility,
        Self::Search,
        Self::Preview,
        Self::Operations,
        Self::Menu,
        Self::Integration,
        Self::Keys,
        Self::Backup,
        Self::About,
    ];

    fn nav_width(window: &Window) -> gpui::Pixels {
        // 预留图标和内边距, 按选中时的字重测量, 切换分类时保持导航宽度稳定
        let mut style = window.text_style();
        style.font_family = theme::FONT.into();
        style.font_weight = FontWeight::SEMIBOLD;
        let padding = theme::INSET * 4. + theme::GAP + px(18.);
        Self::ALL
            .iter()
            .fold(theme::SETTINGS_NAV, |width, category| {
                let label = category.label();
                let line = window.text_system().shape_line(
                    label.into(),
                    theme::BODY_TEXT,
                    &[style.to_run(label.len())],
                    None,
                );
                width.max(line.width.ceil() + padding)
            })
            .min(px(244.))
    }

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => xfm_core::tr("外观与主题"),
            Self::Toolbar => xfm_core::tr("工具栏与底栏"),
            Self::Dashboard => xfm_core::tr("首页"),
            Self::Panels => xfm_core::tr("标签页与面板"),
            Self::Visibility => xfm_core::tr("侧边栏"),
            Self::Search => xfm_core::tr("搜索"),
            Self::Preview => xfm_core::tr("快速预览"),
            Self::Operations => xfm_core::tr("文件操作"),
            Self::Headers => xfm_core::tr("列头与视图"),
            Self::Menu => xfm_core::tr("右键菜单"),
            Self::Integration => xfm_core::tr("系统集成"),
            Self::Keys => xfm_core::tr("快捷键"),
            Self::Backup => xfm_core::tr("备份与还原"),
            Self::About => xfm_core::tr("关于 XFM"),
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Appearance => "theme",
            Self::Toolbar => "settings",
            Self::Panels => "dual",
            Self::Dashboard => "dashboard",
            Self::Visibility => "sidebar",
            Self::Search => "search",
            Self::Preview => "preview-pane",
            Self::Operations => "copy",
            Self::Headers => "view-details",
            Self::Menu => "list",
            Self::Integration => "settings",
            Self::Keys => "keyboard",
            Self::Backup => "history",
            Self::About => "info",
        }
    }
}

enum Change {
    RecentExclusions(xfm_core::NativeIconExtensions),
    DashboardEnabled(bool),
    Dashboard(dashboard::Edit),
    UiScale(u16),
    HideShortcutExtension(bool),
    Backup(xfm_core::BackupSettings),
    External(xfm_core::ExternalFolders),
    ZoomWheel(bool),
    ViewKeys(xfm_core::ViewKeys),
    TabClose(xfm_core::TabClose),
    TabOutlines(xfm_core::TabOutlines),
    TabLayout(xfm_core::TabLayout),
    OpenEntry(opening::Entry, xfm_core::OpenLocation),
    Adjacent(bool),
    #[cfg(windows)]
    DriveLabel(xfm_core::DriveLabel),
    TabSide(usize, xfm_core::TabSide),
    TabPlusAtEnd(bool),
    TreeDefault(PaneId, bool),
    View(visibility::OptionKey, bool),
    TrayIcon(bool),
    #[cfg(windows)]
    LoginTray(bool),
    ProtectFolders(bool),
    DeleteMode(xfm_core::DeleteMode),
    SkipPrompt(xfm_core::DeleteMode, bool),
    DeleteWithEnter(bool),
    ZipSaveMode(xfm_core::ZipSaveMode),
    VerifyCopy(bool),
    TransferNotifications(bool),
    PasteContent(u8),
    ConfirmMove(bool),
    #[cfg(windows)]
    ConfirmExternalSameVolume(bool),
    DirectFolder(bool),
    ClickRename(bool),
    CapacityTotal(Option<bool>),
    SeparateExtension(bool),
    Language(String),
    CloseToTray(bool),
    Appearance(Appearance),
    ThemeSchedule(xfm_core::ThemeSchedule),
    PaneGlow(bool),
    PaneHighlight(xfm_core::PaneHighlight),
    Sidebar(bool),
    SidebarRight(bool),
    SidebarMode(&'static str, xfm_core::SidebarMode),
    SidebarWidth(u16),
    CollectionInTools(bool),
    Capacity(bool),
    Shortcuts(crate::commands::shortcuts::Overrides, xfm_core::ViewKeys),
    Layout(usize),
    FileScrollbar(bool),
    Rename(RenamePolicy),
    Home(Option<PathBuf>),
    TitlePath(bool),
    HideMenu(bool),
    TitlePathLeft(bool),
    TitleFolderIcon(bool),
    FileIcons(bool),
    NativeIconExtensions(xfm_core::NativeIconExtensions),
    TaskbarFolderName(bool),
    TaskbarIcon(usize),
    Footer(xfm_core::FooterSettings),
    TagsEnabled(bool),
    TagDisplay(xfm_core::TagDisplay),
    ToolbarLayout(ToolbarSettings),
    QuickPreview(bool),
    Preview(xfm_core::PreviewSettings),
    ToolbarLeftLabels(bool),
    ToolbarRightLabels(bool),
    ToolbarIconSize(u16),
    WindowsNativeMenu(bool),
    #[cfg(windows)]
    DiagnoseMenu,
    #[cfg(windows)]
    MenuBlock(String, Option<String>),
    ShellMenuTheme(bool),
    ShellTerminals(bool),
    MenuIconStyle(Option<bool>),
    HideMenuIcons,
    HiddenNativeMenuItems(Vec<String>),
    MenuRestore(Box<menu::Layout>),
    EditGroup(menu::groups::EditGroup),
    MenuOrder(Vec<String>),
    MenuTree(Vec<String>, std::collections::BTreeMap<String, String>),
    #[cfg(windows)]
    MenuPlacement(Vec<String>, Vec<String>),
    MenuHides(xfm_core::MenuHides),
    MenuGroup(String, String),
    MacNativeMenu(bool),
    MacTerminal(bool),
    MacTitlePath(bool),
    MacFolderIcon(bool),
    SeparateResults(bool),
    Position(bool, xfm_core::ToolPosition),
    RestorePage(Category),
    Restore,
}

pub struct Settings {
    owner: WeakEntity<Workspace>,
    owner_window: AnyWindowHandle,
    category: Category,
    last_title: Option<(&'static str, &'static str)>,
    header_form: Option<Entity<crate::folder_views::Form>>,
    header_target: Option<(PaneId, usize)>,
    sidebar_expanded: std::collections::HashSet<&'static str>,
    #[cfg(windows)]
    migration: profile::State,
    nav: navigation::Navigation,
    confirm: Option<Confirm>,
    choosing_home: bool,
    location_error: Option<opening::Entry>,
    home_error: bool,
    thumbnail_notice: Option<&'static str>,
    language_guide: bool,
    language_open_failed: bool,
    hidden_menu_input: Entity<InputState>,
    menu_group_input: Entity<InputState>,
    catalog: menu::Catalog,
    integration: integration::Editor,
    toolbar_selection: Option<&'static str>,
    toolbar_visible_scroll: gpui::ScrollHandle,
    native_keys: bool,
    keys: keys::KeyEditor,
    backup: backup::Editor,
    lighting: lighting::Editor,
    file_icons: file_icons::Editor,
    recent_exclusions: file_icons::Editor,
    _owner_changes: Subscription,
    _bounds: Subscription,
}

impl Workspace {
    pub fn open_settings(&mut self, owner_window: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(None, None, owner_window, cx);
    }

    pub(crate) fn open_backup_settings(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Backup), None, w, cx);
    }
    pub(crate) fn open_footer_settings(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Toolbar), Some(Group::Footer), w, cx);
    }
    pub(crate) fn open_usage_settings(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Dashboard), Some(Group::HomeHistory), w, cx);
    }
    pub(crate) fn open_home_settings(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Dashboard), None, w, cx);
    }
    pub(crate) fn open_about(&mut self, owner_window: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::About), None, owner_window, cx);
    }

    pub(crate) fn open_search_settings(&mut self, owner_window: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Search), None, owner_window, cx);
    }

    pub(crate) fn open_preview_settings(&mut self, owner_window: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Preview), None, owner_window, cx);
    }

    #[cfg(windows)]
    pub(crate) fn open_menu_apps(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Menu), Some(Group::MenuItems), w, cx);
    }
    #[cfg(windows)]
    pub(crate) fn open_menu_health(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_settings_at(Some(Category::Menu), Some(Group::MenuHealth), w, cx);
    }

    fn open_settings_at(
        &mut self,
        category: Option<Category>,
        group: Option<Group>,
        owner_window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_target(category, group, None, owner_window, cx)
    }
    pub(crate) fn folder_editor(
        &mut self,
        id: PaneId,
        page: usize,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_target(Some(Category::Headers), None, Some((id, page)), w, cx)
    }
    fn open_settings_target(
        &mut self,
        category: Option<Category>,
        group: Option<Group>,
        target: Option<(PaneId, usize)>,
        owner_window: &Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        #[cfg(windows)]
        let main_handle = crate::title_bar::native_handle(owner_window);
        let owner_window = owner_window.window_handle();
        // GPUI 会在 open_window 内绘制第一帧,主视图必须先结束本次更新.
        cx.defer(move |cx| {
            let Some(owner) = owner.upgrade() else { return };
            if owner.read(cx).privacy.active() {
                return;
            }
            #[cfg(windows)]
            let platform = owner.read(cx).browser.platform.clone();
            let present = |window: &mut Window| {
                #[cfg(windows)]
                if let (Some(main), Some(settings)) =
                    (main_handle, crate::title_bar::native_handle(window))
                {
                    if platform.present_settings(main, settings) {
                        return;
                    }
                    eprintln!("无法将设置窗口关联到 XFM 主窗口");
                }
                window.activate_window();
            };
            let existing = owner.read(cx).settings;
            if existing.is_some_and(|handle| {
                handle
                    .update(cx, |root, window, cx| {
                        if let Some(category) = category
                            && let Ok(view) = root.view().clone().downcast::<Settings>()
                        {
                            view.update(cx, |settings, cx| {
                                if let Some(target) = target {
                                    settings.header_target = Some(target);
                                    settings.header_form = None;
                                }
                                if let Some(g) = group {
                                    settings.locate(g, None, window, cx)
                                } else {
                                    settings.navigate(category, window, cx)
                                }
                            });
                        }
                        present(window);
                    })
                    .is_ok()
            }) {
                return;
            }
            let main_view = owner.clone();
            let bounds = crate::session::child_bounds(
                owner.read(cx),
                "settings",
                size(px(960.), px(680.)),
                cx,
            );
            match cx.open_window(
                WindowOptions {
                    titlebar: Some(TitlebarOptions {
                        title: Some(xfm_core::tr("XFM 设置").into()),
                        ..Default::default()
                    }),
                    window_bounds: Some(bounds),
                    window_min_size: Some(size(px(670.), px(400.))),
                    ..Default::default()
                },
                move |window, cx| {
                    #[cfg(windows)]
                    crate::file_drag::setup_window(
                        window,
                        main_view.read(cx).browser.platform.as_ref(),
                    );
                    let settings = cx.new(|cx| Settings {
                        owner: main_view.downgrade(),
                        owner_window,
                        category: Category::Appearance,
                        last_title: None,
                        header_form: None,
                        header_target: target,
                        sidebar_expanded: ["network"].into_iter().collect(),
                        #[cfg(windows)]
                        migration: Default::default(),
                        nav: navigation::Navigation::new(window, cx),
                        confirm: None,
                        choosing_home: false,
                        location_error: None,
                        home_error: false,
                        thumbnail_notice: None,
                        language_guide: false,
                        language_open_failed: false,
                        toolbar_selection: None,
                        toolbar_visible_scroll: Default::default(),
                        catalog: Default::default(),
                        integration: Default::default(),
                        native_keys: false,
                        keys: Default::default(),
                        recent_exclusions: file_icons::Editor::new(
                            main_view
                                .read(cx)
                                .desktop
                                .dashboard
                                .exclusions
                                .as_ref()
                                .map(|e| e.text())
                                .unwrap_or_default(),
                            true,
                            window,
                            cx,
                        ),
                        file_icons: file_icons::Editor::new(
                            main_view
                                .read(cx)
                                .desktop
                                .view
                                .native_icon_extensions
                                .text(),
                            false,
                            window,
                            cx,
                        ),
                        lighting: lighting::Editor::new(
                            main_view.read(cx).desktop.view.pane_glow,
                            main_view.read(cx).desktop.view.theme_schedule,
                            window,
                            cx,
                        ),
                        backup: backup::Editor::new(
                            main_view.read(cx).desktop.backup.clone(),
                            window,
                            cx,
                        ),
                        menu_group_input: {
                            let input = cx.new(|cx| {
                                InputState::new(window, cx).placeholder(xfm_core::tr("分组名称"))
                            });
                            cx.subscribe_in(&input, window, |this, _, event, w, cx| {
                                use gpui_component::input::InputEvent;
                                match event {
                                    InputEvent::Change => cx.notify(),
                                    InputEvent::PressEnter { .. } => this.submit_group(w, cx),
                                    _ => {}
                                }
                            })
                            .detach();
                            input
                        },
                        hidden_menu_input: {
                            let input = cx.new(|cx| {
                                InputState::new(window, cx).placeholder(xfm_core::tr("搜索菜单项"))
                            });
                            cx.subscribe(&input, |this, _, event, cx| {
                                if matches!(event, gpui_component::input::InputEvent::Change) {
                                    this.catalog.search_changed();
                                    cx.notify()
                                }
                            })
                            .detach();
                            input
                        },
                        _bounds: crate::session::track_child(
                            "settings",
                            main_view.downgrade(),
                            owner_window,
                            window,
                            cx,
                        ),
                        _owner_changes: cx.observe(&main_view, |_, _, cx| cx.notify()),
                    });
                    if let Some(category) = category {
                        settings.update(cx, |settings, cx| {
                            if let Some(g) = group {
                                settings.locate(g, None, window, cx)
                            } else {
                                settings.navigate(category, window, cx)
                            }
                        });
                    }
                    let weak = settings.downgrade();
                    window.on_window_should_close(cx, move |w, cx| {
                        weak.upgrade().is_none_or(|settings| {
                            settings.update(cx, |this, cx| this.allow_close(w, cx))
                        })
                    });
                    cx.new(|cx| Root::new(settings, window, cx))
                },
            ) {
                Ok(handle) => {
                    owner.update(cx, |workspace, _| workspace.settings = Some(handle));
                    #[cfg(windows)]
                    if let Err(error) = handle.update(cx, |_, window, _| present(window)) {
                        eprintln!("无法显示 XFM 设置: {error}");
                    }
                }
                Err(error) => eprintln!("无法打开 XFM 设置: {error}"),
            }
        });
    }

    // 关闭主窗口和从托盘退出也会移除设置窗. 此时 Workspace 正被可变借用,
    // 将生效中的备份计划传入, 避免设置回调再次读取主视图.
    pub(crate) fn protect_settings_drafts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.privacy.active() {
            return false;
        }
        let mut next = None;
        let blocked = self.settings.is_some_and(|handle| {
            handle
                .update(cx, |root, w, cx| {
                    let Ok(settings) = root.view().clone().downcast::<Settings>() else {
                        return false;
                    };
                    settings.update(cx, |view, cx| {
                        if self
                            .session_writer
                            .as_ref()
                            .is_some_and(|writer| !writer.restoring())
                        {
                            next = Some(view.backup.closing_plan(&self.desktop.backup, cx));
                        }
                        if !view.pending_drafts() {
                            return false;
                        }
                        view.ask(Confirm::Close, cx);
                        w.activate_window();
                        true
                    })
                })
                .unwrap_or(false)
        });
        if let Some(plan) = next
            && plan != self.desktop.backup
        {
            self.set_backup_plan(plan, window, cx);
            self.remember(window);
        }
        blocked
    }

    fn set_backup_plan(
        &mut self,
        mut plan: xfm_core::BackupSettings,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if plan.series.is_empty() {
            plan.series = xfm_filesystem::snapshots::series();
        }
        self.desktop.backup = plan;
        self.schedule_backups(w, cx);
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.settings.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

impl Settings {
    fn language_menu(&self, code: &str, p: Palette, cx: &Context<Self>) -> Div {
        let options = xfm_core::i18n::options();
        let current = options.iter().find(|(id, _)| id.eq_ignore_ascii_case(code));
        let auto = format!(
            "{} ({})",
            xfm_core::tr("跟随系统"),
            xfm_core::i18n::system_name()
        );
        let label = current.map_or_else(|| auto.clone(), |(_, name)| name.clone());
        let selected = current.map(|(id, _)| id.as_str()).unwrap_or_default();
        let owner = cx.weak_entity();
        let button = Button::new("language")
            .small()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                menu = menu.min_w(px(180.)).max_h(px(280.)).scrollable(true);
                for (id, name) in std::iter::once(("", auto.clone()))
                    .chain(options.iter().map(|(id, name)| (id.as_str(), name.clone())))
                {
                    let weak = owner.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(id == selected).on_click(
                        move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.apply(Change::Language(id.into()), window, cx)
                            });
                        },
                    ));
                    if id.is_empty() {
                        menu = menu.separator()
                    }
                }
                menu
            });
        use xfm_core::{i18n, tr};
        let row = setting_row(
            tr("界面语言"),
            tr("切换立即生效, 新增或修改语言包后请重启 XFM"),
            p,
            button,
        );
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(theme::GAP)
            .child(
                Button::new("open-lang")
                    .small()
                    .outline()
                    .label(tr("打开语言包目录"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(owner) = this.owner.upgrade() else {
                            return;
                        };
                        let platform = owner.read(cx).browser.platform.clone();
                        let task = cx.background_spawn(async move {
                            i18n::pack_directory().is_some_and(|path| {
                                path.symlink_metadata().is_ok_and(|m| m.is_dir())
                                    && platform.open(path).is_ok()
                            })
                        });
                        cx.spawn(async move |weak, cx| {
                            let failed = !task.await;
                            let _ = weak.update(cx, |this, cx| {
                                this.language_open_failed = failed;
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
            )
            .child(
                Button::new("lang-guide")
                    .small()
                    .outline()
                    .label(if self.language_guide {
                        tr("收起教程")
                    } else {
                        tr("制作语言包教程")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.language_guide = !this.language_guide;
                        cx.notify();
                    })),
            );
        let details = div().px(theme::INSET).pb(theme::GAP).flex().flex_col().gap(theme::GAP)
            .text_size(theme::SMALL_TEXT).whitespace_normal().child(actions)
            .when(self.language_open_failed,|d|d.child(div().text_color(p.error).child(tr("无法打开语言包目录"))))
            .when(self.language_guide,|d|d.child(
                div().border_l_2().border_color(p.accent).pl(theme::INSET).flex().flex_col().gap(theme::GAP)
                .child(Link::new("lang-template").href("https://raw.githubusercontent.com/Mr-ByeBye/XFM/main/locales/en-US.json").text_color(p.accent).underline().child(tr("下载英文模板")))
                .child(tr("1. 将 en-US.json 另存为新语言 ID, 如 fr-FR.json"))
                .child(tr("2. 保留左侧中文键, 只翻译右侧英文, 保持占位符和顺序不变"))
                .child(div().text_color(p.muted).child(r#""名称": "Name"  ->  "名称": "Nom""#))
                .child(tr("3. 以 UTF-8 无 BOM 保存到语言包目录, 重启 XFM 后选择新语言"))))
            .when(!i18n::pack_issues().is_empty(), |d|d.child(
                div().flex().flex_col().gap(px(3.)).text_color(p.error)
                .child(tr("语言包加载失败"))
                .children(i18n::pack_issues().iter().map(|issue|div().child(format!("{} - {}",issue.file,issue.reason()))))));
        div().child(row).child(details)
    }
    fn show_category(&mut self, category: Category, cx: &mut Context<Self>) {
        self.category = category;
        self.keys = Default::default();
        self.confirm = None;
        match category {
            Category::Backup => self.backup.error = None,
            Category::Menu => {
                if self.catalog.uses_catalog() {
                    self.load_catalog(cx)
                }
            }
            Category::Integration => {
                #[cfg(windows)]
                if self.integration.dirty() {
                    cx.notify();
                    return;
                }
                self.sync_integration(false, cx)
            }
            _ => {}
        }
        cx.notify();
    }

    fn password_row(&self, p: Palette, cx: &Context<Self>) -> Div {
        use crate::window::privacy::Mode;
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let privacy = &owner.read(cx).privacy;
        let enabled = privacy.enabled();
        let available = privacy.can_manage() && owner.read(cx).session_writer.is_some();
        let action = |id, label: &'static str, mode| {
            Button::new(id)
                .small()
                .label(label)
                .disabled(!available)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if !this.allow_close(w, cx) {
                        return;
                    }
                    let owner = this.owner.clone();
                    let opened = this
                        .owner_window
                        .update(cx, |_, main, cx| {
                            owner
                                .update(cx, |workspace, cx| {
                                    if workspace.privacy.active() {
                                        return false;
                                    }
                                    workspace.settings = None;
                                    workspace.show_password(mode, main, cx);
                                    main.activate_window();
                                    true
                                })
                                .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if opened {
                        w.remove_window();
                    }
                }))
        };
        let hint = if !available {
            xfm_core::tr("请在可保存设置的主窗口中设置密码")
        } else if enabled {
            xfm_core::tr("已开启, 点击主窗口左下角的锁立即锁定, 外部目录将在主窗口打开")
        } else {
            xfm_core::tr("默认关闭, 开启后启动时需验证密码, 仅使用一个主窗口")
        };
        setting_row(
            xfm_core::tr("启动密码"),
            hint,
            p,
            div().flex().gap(theme::GAP).map(|row| {
                if enabled {
                    row.child(action(
                        "change-password",
                        xfm_core::tr("修改密码"),
                        Mode::Change,
                    ))
                    .child(action(
                        "disable-password",
                        xfm_core::tr("关闭"),
                        Mode::Disable,
                    ))
                } else {
                    row.child(action(
                        "set-password",
                        xfm_core::tr("设置密码..."),
                        Mode::Enable,
                    ))
                }
            }),
        )
    }

    fn apply(&self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            &change,
            Change::Restore | Change::RestorePage(Category::Appearance)
        ) {
            self.lighting.restore(window, cx);
            self.file_icons.restore(window, cx);
            if matches!(&change, Change::Restore) {
                self.recent_exclusions.clear(window, cx);
            }
        }
        if matches!(
            &change,
            Change::Restore | Change::RestorePage(Category::Menu)
        ) {
            self.menu_group_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.hidden_menu_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        let language_changed = matches!(
            &change,
            Change::Language(_) | Change::Restore | Change::RestorePage(Category::Appearance)
        );
        let owner = self.owner.clone();
        let _ = self.owner_window.update(cx, |_, main, cx| {
            let _ = owner.update(cx, |workspace, cx| {
                let recent = workspace.desktop.view.remember_files;
                let sizes_enabled = workspace.desktop.view.folder_sizes;
                let station_hidden = workspace.desktop.view.hide_collection;
                let tags_disabled = workspace.desktop.quick_tools.disable_tags;
                let tag_style = workspace.desktop.quick_tools.display();
                let shortcuts_changed = matches!(
                    &change,
                    Change::Shortcuts(..)
                        | Change::ViewKeys(_)
                        | Change::QuickPreview(_)
                        | Change::Restore
                        | Change::RestorePage(
                            Category::Keys
                                | Category::Preview
                                | Category::Headers
                                | Category::Integration
                        )
                );
                let color_icons = workspace.desktop.view.color_icons;
                let zoom = workspace.desktop.view.zoom_percent();
                self.record_menu_change(&change, workspace);
                match change {
                    Change::MenuRestore(layout) => layout.restore(workspace),
                    Change::RecentExclusions(value) => {
                        workspace.desktop.dashboard.exclusions = Some(value);
                        workspace.desktop.dashboard.suffix = None;
                    }
                    Change::DashboardEnabled(enabled) => {
                        workspace.desktop.dashboard.enabled = enabled;
                        if !enabled {
                            let home = workspace.home().to_owned();
                            for id in [PaneId::Left, PaneId::Right] {
                                let pane = &mut workspace.panes[id.index()];
                                let active = xfm_core::is_dashboard(pane.tab().path())
                                    && pane.tab().navigation.pending().is_none();
                                for tab in &mut pane.tabs {
                                    tab.navigation.replace_dashboard(&home);
                                }
                                if active {
                                    pane.sync_address(main, cx);
                                    workspace.request_directory(
                                        id,
                                        xfm_core::Intent::Refresh,
                                        main,
                                        cx,
                                    );
                                }
                            }
                        }
                    }
                    Change::Dashboard(edit) => edit.apply(&mut workspace.desktop.dashboard),
                    Change::UiScale(percent) => workspace.desktop.view.ui_scale = percent,
                    Change::HideShortcutExtension(hide) => {
                        workspace.desktop.view.hide_lnk_extension = hide
                    }
                    Change::Backup(plan) => workspace.set_backup_plan(plan, main, cx),
                    Change::External(opts) => workspace.desktop.view.external = opts,
                    Change::ZoomWheel(enabled) => workspace.desktop.view_zoom_wheel = enabled,
                    Change::ViewKeys(mode) => {
                        crate::commands::views::switch_scheme(&mut workspace.desktop, mode);
                    }
                    Change::View(key, checked) => key.apply(workspace, checked, cx),
                    Change::TabClose(mode) => workspace.desktop.view.tab_close = mode,
                    Change::TabOutlines(mode) => workspace.desktop.view.tab_outlines = mode,
                    Change::TabLayout(mode) => workspace.desktop.view.set_tab_layout(mode),
                    Change::OpenEntry(source, target) => {
                        source.set(&mut workspace.desktop.view, target)
                    }
                    Change::Adjacent(value) => workspace.desktop.view.tab_opening.adjacent = value,
                    #[cfg(windows)]
                    Change::DriveLabel(value) => {
                        workspace.desktop.view.drive_label = value;
                        if value != xfm_core::DriveLabel::Letter {
                            workspace.refresh_drive_labels(cx)
                        }
                    }
                    Change::TabSide(i, side) => workspace.desktop.view.tab_sides[i] = side,
                    Change::TabPlusAtEnd(follow) => workspace.desktop.view.tab_plus_at_end = follow,
                    Change::TreeDefault(id, enabled) => {
                        workspace.set_tree_default(id, false, enabled, main, cx);
                    }
                    Change::SkipPrompt(mode, skip) => {
                        workspace.desktop.skip_delete_prompt[mode as usize] = skip
                    }
                    Change::DeleteWithEnter(value) => workspace.desktop.delete_with_enter = value,
                    Change::ProtectFolders(value) => {
                        workspace.desktop.allow_nonempty_without_prompt = !value
                    }
                    Change::DeleteMode(value) => workspace.desktop.delete_mode = value,
                    Change::ZipSaveMode(mode) => workspace.desktop.zip_save_mode = mode,
                    Change::VerifyCopy(value) => workspace.desktop.verify_copy = value,
                    Change::TransferNotifications(value) => {
                        workspace.desktop.transfer_notifications = value
                    }
                    Change::PasteContent(mode) => workspace.desktop.paste_content = mode,
                    Change::ConfirmMove(value) => workspace.desktop.confirm_move = value,
                    #[cfg(windows)]
                    Change::ConfirmExternalSameVolume(value) => {
                        workspace.desktop.confirm_external_same_volume = value
                    }
                    Change::Language(code) => workspace.desktop.language = code,
                    Change::ClickRename(value) => workspace.desktop.click_rename = value,
                    Change::DirectFolder(value) => workspace.desktop.direct_folder = value,
                    Change::CapacityTotal(value) => workspace.desktop.view.capacity_total = value,
                    Change::SeparateExtension(value) => {
                        workspace.desktop.separate_extension = value
                    }
                    #[cfg(windows)]
                    Change::LoginTray(value) => {
                        workspace.desktop.view.external.start_hidden = value;
                        if value {
                            workspace.desktop.tray_icon = true;
                            workspace.sync_tray(main, cx);
                        }
                    }
                    Change::TrayIcon(value) => {
                        #[cfg(windows)]
                        if !value {
                            workspace.desktop.view.external.start_hidden = false;
                        }
                        workspace.desktop.tray_icon = value;
                        workspace.sync_tray(main, cx);
                    }
                    Change::CloseToTray(value) => workspace.desktop.close_to_tray = value,
                    Change::Appearance(value) => workspace.set_appearance(value, main, cx),
                    Change::ThemeSchedule(value) => {
                        workspace.desktop.view.theme_schedule = value;
                        workspace.sync_theme(main, cx);
                    }
                    Change::PaneGlow(enabled) => workspace.desktop.view.pane_glow.enabled = enabled,
                    Change::PaneHighlight(style) => workspace.desktop.view.pane_glow.style = style,
                    Change::Sidebar(value) => {
                        workspace.sidebar_visible = value;
                        workspace.refresh_space(cx);
                    }
                    Change::SidebarMode(key, mode) => {
                        workspace.desktop.view.set_sidebar_mode(key, mode)
                    }
                    Change::SidebarWidth(width) => {
                        workspace.desktop.view.sidebar_layout.min_width = width
                    }
                    Change::SidebarRight(value) => workspace.desktop.sidebar_right = value,
                    Change::CollectionInTools(value) => workspace.place_collection(value, main, cx),
                    Change::Capacity(value) => {
                        workspace.desktop.show_capacity = value;
                        workspace.refresh_space(cx);
                    }
                    Change::Shortcuts(value, mode) => {
                        workspace.desktop.shortcuts = value;
                        workspace.desktop.view_keys = mode;
                    }
                    Change::Layout(index) => {
                        workspace.set_dual_layout(index != 0, main, cx);
                        if workspace.dual {
                            workspace.stacked = index == 2;
                        }
                    }
                    Change::FileScrollbar(value) => workspace.file_scrollbar = value,
                    Change::Rename(value) => workspace.rename_policy = value,
                    Change::Home(value) => workspace.home_directory = value,
                    Change::HideMenu(value) => workspace.windows_hide_menu = value,
                    Change::TitlePathLeft(value) => workspace.windows_title_path_left = value,
                    Change::TitlePath(value) => workspace.windows_title_path = value,
                    Change::TitleFolderIcon(value) => workspace.windows_title_folder_icon = value,
                    Change::FileIcons(value) => {
                        if cfg!(target_os = "macos") {
                            workspace.macos_settings.file_icons = value;
                        } else {
                            workspace.windows_file_icons = value;
                        }
                    }
                    Change::NativeIconExtensions(value) => {
                        workspace.desktop.view.native_icon_extensions = value;
                    }
                    Change::TaskbarFolderName(value) => {
                        workspace.windows_taskbar_folder_name = value
                    }
                    Change::TaskbarIcon(index) => {
                        workspace.windows_taskbar_app_icon = index == 0;
                        workspace.windows_taskbar_folder_icon = index == 2;
                    }
                    Change::Footer(value) => workspace.desktop.quick_tools.footer = value,
                    Change::TagsEnabled(value) => {
                        workspace.desktop.quick_tools.disable_tags = !value
                    }
                    Change::TagDisplay(value) => workspace.desktop.quick_tools.set_display(value),
                    Change::ToolbarLayout(value) => workspace.toolbar_settings = value,
                    Change::Preview(value) => workspace.desktop.preview = value,
                    Change::QuickPreview(value) => {
                        workspace.desktop.quick_preview = value;
                        if !value {
                            workspace.close_preview(cx);
                        }
                    }
                    Change::ToolbarLeftLabels(value) => {
                        workspace.toolbar_settings.left_labels = value
                    }
                    Change::ToolbarRightLabels(value) => {
                        workspace.toolbar_settings.right_labels = value
                    }
                    Change::ToolbarIconSize(size) => workspace.toolbar_settings.set_icon_size(size),
                    #[cfg(windows)]
                    Change::DiagnoseMenu => workspace.toggle_diagnosis(main, cx),
                    #[cfg(windows)]
                    Change::MenuBlock(id, name) => workspace.block_extension(id, name, main, cx),
                    Change::WindowsNativeMenu(value) => {
                        workspace.windows_native_menu = value;
                        #[cfg(windows)]
                        {
                            if value
                                && !workspace.menu_health.checked
                                && !workspace.menu_health.running()
                            {
                                workspace.toggle_diagnosis(main, cx)
                            }
                        }
                    }
                    Change::ShellMenuTheme(value) => {
                        workspace.windows_shell_menu_follows_theme = value
                    }
                    Change::ShellTerminals(value) => workspace.windows_shell_terminals = value,
                    Change::MenuHides(rules) => workspace.menu_hides = rules,
                    #[cfg(windows)]
                    Change::MenuPlacement(v, secondary) => {
                        workspace.menu_secondary = secondary;
                        workspace.menu_groups.retain(|id, _| v.contains(id));
                        workspace.menu_order = v;
                    }
                    Change::EditGroup(edit) => edit.apply(workspace),
                    Change::MenuTree(order, groups) => {
                        workspace.menu_order = order;
                        workspace.menu_groups = groups;
                    }
                    Change::MenuOrder(v) => {
                        #[cfg(windows)]
                        let v = {
                            let mut v = v;
                            crate::context_menu::layout::fold_windows(&mut v);
                            if v.is_empty() {
                                workspace.menu_secondary.clear()
                            }
                            workspace.menu_secondary.retain(|id| {
                                !v.contains(id) || id.starts_with("app:") || id == "win-open-with"
                            });
                            v
                        };
                        workspace.menu_groups.retain(|id, _| v.contains(id));
                        workspace.menu_order = v;
                    }
                    Change::MenuGroup(id, group) => {
                        #[cfg(target_os = "macos")]
                        let system = crate::context_menu::layout::service_title(&id).is_some()
                            || crate::context_menu::layout::movable(&id)
                                && matches!(group.as_str(), "@mac:more" | "@mac:main");
                        #[cfg(windows)]
                        let system = false;
                        if group.is_empty() {
                            workspace.menu_groups.remove(&id);
                        } else if (system || id.starts_with("ext:") || id.starts_with("leaf:"))
                            && workspace.menu_order.contains(&id)
                        {
                            workspace.menu_groups.insert(id, group);
                        }
                    }
                    Change::MenuIconStyle(value) => {
                        workspace.desktop.view.hide_menu_icons = false;
                        workspace.desktop.view.menu_color_icons = value;
                    }
                    Change::HideMenuIcons => workspace.desktop.view.hide_menu_icons = true,
                    Change::HiddenNativeMenuItems(value) => {
                        workspace.hidden_native_menu_items = value
                    }
                    Change::MacNativeMenu(value) => workspace.macos_settings.native_menu = value,
                    Change::MacTerminal(value) => workspace.macos_settings.show_terminal = value,
                    Change::MacTitlePath(value) => workspace.macos_settings.title_path = value,
                    Change::MacFolderIcon(value) => {
                        workspace.macos_settings.title_folder_icon = value
                    }
                    Change::SeparateResults(enabled) => workspace.set_separate(enabled, main, cx),
                    Change::Position(true, pos) => {
                        workspace.toolbar_settings.preview_pane.position = pos
                    }
                    Change::Position(false, pos) => {
                        let mut positions = workspace.toolbar_settings.positions();
                        positions.results = pos;
                        workspace.toolbar_settings.tool_positions = Some(positions);
                    }
                    Change::RestorePage(page) => restore::restore_page(workspace, page, main, cx),
                    Change::Restore => {
                        let defaults = Session::default();
                        workspace.set_tree_default(PaneId::Left, true, false, main, cx);
                        workspace.popup_windows.clear();
                        workspace.dialog_offsets.borrow_mut().clear();
                        workspace.sidebar_visible = defaults.sidebar_visible;
                        for pane in &mut workspace.panes {
                            pane.column_weights = xfm_core::DEFAULT_COLUMNS;
                            pane.column_scroll.set_offset(Default::default());
                        }
                        {
                            #[cfg(windows)]
                            let exclusions =
                                std::mem::take(&mut workspace.desktop.view.external.exclusions);
                            workspace.apply_search_settings(
                                defaults.desktop.search.clone(),
                                main,
                                cx,
                            );
                            let old = &mut workspace.desktop.quick_tools;
                            let tags = std::mem::take(&mut old.tags);
                            let searches = std::mem::take(&mut old.searches);
                            workspace.desktop = defaults.desktop;
                            workspace.desktop.quick_tools.tags = tags;
                            workspace.desktop.quick_tools.searches = searches;
                            workspace.schedule_backups(main, cx);
                            #[cfg(windows)]
                            {
                                workspace.desktop.view.external.exclusions = exclusions;
                            }
                            workspace.sync_tray(main, cx);
                            workspace.refresh_space(cx);
                        }
                        workspace.set_dual_layout(defaults.dual, main, cx);
                        workspace.stacked = defaults.stacked;
                        workspace.stacked_split = defaults.stacked_split;
                        workspace.file_scrollbar = defaults.file_scrollbar;
                        workspace.rename_policy = defaults.rename_policy;
                        workspace.home_directory = defaults.home_directory;
                        workspace.windows_title_path = defaults.windows_title_path;
                        workspace.windows_hide_menu = defaults.windows_hide_menu;
                        workspace.windows_title_path_left = defaults.windows_title_path_left;
                        workspace.windows_title_folder_icon = defaults.windows_title_folder_icon;
                        workspace.windows_file_icons = defaults.windows_file_icons;
                        workspace.windows_taskbar_folder_name =
                            defaults.windows_taskbar_folder_name;
                        workspace.windows_taskbar_folder_icon =
                            defaults.windows_taskbar_folder_icon;
                        workspace.windows_taskbar_app_icon = defaults.windows_taskbar_app_icon;
                        workspace.set_separate(false, main, cx);
                        workspace.toolbar_settings = defaults.toolbar;
                        workspace.tools.restore_order(&[]);
                        workspace.windows_shell_menu_follows_theme =
                            defaults.windows_shell_menu_follows_theme;
                        workspace.windows_shell_terminals = defaults.windows_shell_terminals;
                        workspace.macos_settings = defaults.macos;
                        workspace.hidden_native_menu_items = defaults.hidden_native_menu_items;
                        workspace.menu_order.clear();
                        #[cfg(windows)]
                        workspace.menu_secondary.clear();
                        workspace.menu_hides.clear();
                        workspace.menu_groups.clear();
                        #[cfg(windows)]
                        workspace.reset_menu_health();
                        workspace.windows_native_menu = defaults.windows_native_menu;
                        workspace.hidden_common_places = defaults.hidden_common_places;
                        workspace.set_appearance(defaults.theme, main, cx);
                    }
                }
                if language_changed {
                    let code = xfm_core::i18n::select(&workspace.desktop.language);
                    gpui_component::set_locale(code);
                    workspace.refresh_language(main, cx);
                    self.hidden_menu_input.update(cx, |input, cx| {
                        input.set_placeholder(xfm_core::tr("搜索菜单项"), window, cx);
                    });
                    self.menu_group_input.update(cx, |input, cx| {
                        input.set_placeholder(xfm_core::tr("分组名称"), window, cx)
                    });
                    self.nav.refresh_locale(window, cx);
                }
                let tags_changed = tags_disabled != workspace.desktop.quick_tools.disable_tags;
                if tags_changed || tag_style != workspace.desktop.quick_tools.display() {
                    workspace.refresh_tag_display(main, cx);
                }
                if workspace.desktop.view.hidden_sidebar.contains("tags") {
                    workspace.marks.hover = None;
                    workspace.marks.targets.borrow_mut().clear();
                }
                if tags_changed || station_hidden != workspace.desktop.view.hide_collection {
                    workspace.refresh_language(main, cx);
                }
                if shortcuts_changed
                    || tags_changed
                    || station_hidden != workspace.desktop.view.hide_collection
                {
                    crate::commands::shortcuts::install(
                        cx,
                        &workspace.desktop,
                        &workspace.workspaces,
                    );
                }
                #[cfg(windows)]
                workspace
                    .thumbnails
                    .configure(workspace.desktop.preview.thumbnails);
                workspace.restore_collection_placement(main, cx);
                if color_icons != workspace.desktop.view.color_icons {
                    crate::icons::set_color_icons(workspace.desktop.view.color_icons, cx);
                }
                if zoom != workspace.desktop.view.zoom_percent() {
                    Window::set_content_zoom(
                        workspace.desktop.view.zoom_percent() as f32 / 100.,
                        cx,
                    );
                }
                if recent != workspace.desktop.view.remember_files {
                    workspace
                        .marks
                        .restore_recent(workspace.marks.recent.clone(), &workspace.desktop.view);
                }
                if sizes_enabled && !workspace.desktop.view.folder_sizes {
                    workspace.reset_size_cache();
                }
                workspace.remember(main);
                cx.notify();
            });
        });
        window.refresh();
        cx.notify();
    }

    fn choose_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_destination(None, window, cx)
    }
    fn choose_destination(
        &mut self,
        entry: Option<opening::Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choosing_home = true;
        self.home_error = false;
        cx.notify();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                if entry.is_some() {
                    xfm_core::tr("选择目录...")
                } else {
                    xfm_core::tr("选择 XFM 主目录")
                }
                .into(),
            ),
        });
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |view, cx| {
            let selection = match prompt.await {
                Ok(Ok(Some(paths))) => {
                    executor
                        .spawn(async move {
                            let path = paths.into_iter().next().ok_or(())?;
                            if !path.is_absolute() || std::fs::read_dir(&path).is_err() {
                                return Err(());
                            }
                            Ok(Some(path))
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(()),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.choosing_home = false;
                match selection {
                    Ok(Some(path)) => this.apply(
                        match entry {
                            Some(entry) => {
                                Change::OpenEntry(entry, xfm_core::OpenLocation::Directory(path))
                            }
                            None => Change::Home(Some(path)),
                        },
                        window,
                        cx,
                    ),
                    Ok(None) => {}
                    Err(()) if entry.is_some() => this.location_error = entry,
                    Err(()) => this.home_error = true,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            window.remove_window();
            return div();
        };
        let p = Palette::new(gpui_component::Theme::global(cx).is_dark());
        let query = self.nav.query(cx);
        let searching = !query.is_empty();
        let page = if searching {
            xfm_core::tr("搜索设置")
        } else {
            self.category.label()
        };
        let title = (xfm_core::tr("XFM 设置"), page);
        if self.last_title != Some(title) {
            window.set_window_title(&format!("{} - {}", title.0, title.1));
            self.last_title = Some(title);
        }
        if !searching && self.category == Category::Headers && self.header_form.is_none() {
            let main = owner.read(cx);
            let (id, page) = self.header_target.unwrap_or((main.active, 0));
            {
                self.header_form = Some(crate::folder_views::Form::create(
                    &owner,
                    self.owner_window,
                    cx.weak_entity(),
                    id,
                    page,
                    window,
                    cx,
                ));
            }
        }
        if !searching && self.category == Category::Menu {
            self.nav.size_menu(window.viewport_size().height);
        }
        #[cfg(windows)]
        if !searching && self.category == Category::Menu && self.nav.open(Group::MenuItems) {
            self.prepare_menu_page(&owner, window, cx);
        } else {
            self.close_menu_sample();
        }
        let controls = if searching {
            self.results(&query, p, cx)
        } else {
            self.controls(owner.read(cx), p, window, cx)
        };
        // 列表取设置窗口的剩余高度, 小窗口由外层滚动保留可操作的最小高度
        let expand_menu =
            !searching && self.category == Category::Menu && self.nav.open(Group::MenuItems);
        let folder_page = !searching && self.category == Category::Headers;
        let content_id = if searching {
            usize::MAX
        } else if let Some(section) = self.nav.only {
            100 + section as usize
        } else {
            self.category as usize
        };
        div()
            .size_full()
            .flex()
            .bg(p.canvas)
            .text_color(p.text)
            .font_family(theme::FONT)
            .text_size(theme::BODY_TEXT)
            .capture_key_down(cx.listener(Self::find_key))
            .child(
                div()
                    .min_h_0()
                    .w(Category::nav_width(window))
                    .flex_shrink_0()
                    .bg(p.sidebar)
                    .border_r_1()
                    .border_color(p.border)
                    .p(theme::INSET)
                    .flex()
                    .flex_col()
                    .gap(theme::GAP)
                    .child(self.nav.search_box())
                    .child(
                        div()
                            .id("settings-nav")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(theme::GAP)
                            .children(Category::ALL.iter().copied().enumerate().map(
                                |(index, category)| {
                                    div()
                                        .id(("settings-category", index))
                                        .whitespace_nowrap()
                                        .flex_shrink_0()
                                        .px(theme::INSET)
                                        .h(theme::ADDRESS)
                                        .flex()
                                        .items_center()
                                        .gap(theme::GAP)
                                        .rounded(theme::RADIUS)
                                        .cursor_pointer()
                                        .when(!searching && category == self.category, |row| {
                                            row.bg(p.selected).font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .hover(|row| row.bg(p.hover))
                                        .child(icon(category.symbol()))
                                        .child(category.label())
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.navigate(category, w, cx);
                                        }))
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(("settings-content", content_id))
                            .track_scroll(&self.nav.scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .p(theme::SETTINGS_PADDING)
                            .gap(theme::INSET)
                            .when(!folder_page && !searching && self.nav.only.is_some(), |d| {
                                d.child(self.show_all_button(cx))
                            })
                            .child(
                                div()
                                    .when(folder_page, |d| d.flex_1().min_h_0())
                                    .when(!folder_page, |d| d.flex_shrink_0())
                                    .when(expand_menu, |d| d.flex().flex_col().flex_grow())
                                    .bg(p.chrome)
                                    .border_1()
                                    .border_color(p.border)
                                    .rounded(theme::RADIUS)
                                    .overflow_hidden()
                                    .child(controls),
                            ),
                    )
                    .when(!folder_page || self.confirm.is_some(), |d| {
                        d.child(self.footer(searching, p, cx))
                    }),
            )
            .children(Root::render_dialog_layer(window, cx))
    }
}

fn setting_group(title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::INSET)
        .p(theme::INSET)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

fn child_setting(
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    p: Palette,
    control: impl IntoElement,
) -> Div {
    div()
        .ml(px(19.))
        .border_l_1()
        .border_color(p.border)
        .child(setting_row(label, hint, p, control))
}

pub(crate) fn setting_row(
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    p: Palette,
    control: impl IntoElement,
) -> Div {
    setting_row_content(label, hint, p, div().flex_none().child(control))
}

// 单选组按内容宽度靠右, 窄窗口下允许整组换行, 组内再按选项换行
fn radio_row(
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    p: Palette,
    radios: RadioGroup,
) -> Div {
    setting_row_content(
        label,
        hint,
        p,
        div().flex_none().max_w_full().min_w_0().child(radios),
    )
}

// 一组控件允许在行内换行时, 直接使用该组作为布局子项, 让它拿到可用宽度
fn setting_row_content(
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    p: Palette,
    control: Div,
) -> Div {
    let label = label.into();
    let hint = hint.into();
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(theme::INSET)
        .px(theme::INSET)
        .py(px(8.))
        .child(
            div()
                .flex_1()
                .min_w(px(145.))
                .whitespace_normal()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(theme::INSET)
                .gap_y(px(3.))
                .when(!label.is_empty(), |row| {
                    row.child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                })
                .when(!hint.is_empty(), |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(hint),
                    )
                }),
        )
        .child(control)
}

pub(crate) fn divider(p: Palette) -> Div {
    div().h(px(1.)).flex_shrink_0().bg(p.border)
}
