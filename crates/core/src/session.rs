use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Sort;

// 星号表示所有文件. 按稳定的命令标识保存, 名称只用于在设置中恢复
pub type MenuHides = std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;

/// 仅供一次窗口交接使用, 不写入用户会话
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransferPath(#[serde(with = "native_path")] pub PathBuf);
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct TabTransfer {
    pub tab: TabState,
    pub view: DirectoryView,
    pub history: Vec<TransferPath>,
    pub cursor: usize,
    pub selection: Vec<TransferPath>,
    pub focus: Option<TransferPath>,
    pub scroll: [f32; 2],
    pub columns: Option<(TransferPath, Vec<f32>, Option<bool>)>,
    #[serde(default)]
    pub column_origin: Option<(TransferPath, usize)>,
    #[serde(default)]
    pub expanded: Vec<TransferPath>,
}
impl TabTransfer {
    pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
    pub fn encode(&self) -> std::io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > Self::MAX_BYTES {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8], path: &Path) -> Option<Self> {
        if bytes.len() as u64 > Self::MAX_BYTES {
            return None;
        }
        let data: Self = serde_json::from_slice(bytes).ok()?;
        if data.tab.path != path
            || !path.is_absolute()
            || data.view.path != path
            || data.history.get(data.cursor)?.0 != path
            || data
                .history
                .iter()
                .any(|p| !p.0.is_absolute() && !crate::is_virtual_location(&p.0))
            || !data.scroll.iter().all(|x| x.is_finite())
            || data
                .column_origin
                .as_ref()
                .is_some_and(|(p, _)| !p.0.is_absolute())
            || data.expanded.len() > 64
            || data.expanded.iter().any(|p| {
                !p.0.starts_with(path)
                    || p.0 == path
                    || p.0
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
            })
            || data.columns.as_ref().is_some_and(|(p, w, _)| {
                !p.0.is_absolute() || !path.starts_with(&p.0) || w.iter().any(|n| !n.is_finite())
            })
        {
            return None;
        }
        Some(data)
    }
}

pub const SESSION_VERSION: u32 = 1;
pub const DEFAULT_COLUMNS: [f32; 4] = [0.51, 0.09, 0.14, 0.26];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Session {
    pub version: u32,
    pub window: Option<WindowState>,
    pub preview_window: Option<WindowState>,
    pub popup_windows: std::collections::BTreeMap<String, WindowState>,
    pub dialog_offsets: std::collections::BTreeMap<String, [i32; 2]>,
    pub media_windows: [Option<WindowState>; 2],
    pub dual: bool,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    #[cfg_attr(windows, serde(rename = "windows_preferences"))]
    #[serde(default)]
    pub desktop: DesktopPreferences,
    pub split: f32,
    pub stacked: bool,
    pub stacked_split: f32,
    pub file_scrollbar: bool,
    pub panes: [PaneState; 2],
    pub tab_groups: Vec<TabGroup>,
    // 高频会话快照共用未变更的工作区, 只在手动保存或切换时复制
    pub workspaces: std::sync::Arc<Workspaces>,
    pub file_marks: Vec<FileMark>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_files: std::sync::Arc<Vec<FileUse>>,
    pub active: usize,
    pub theme: ThemeChoice,
    pub rename_policy: RenamePolicy,
    pub rename_presets: Vec<crate::rename::Preset>,
    pub favorites: FavoriteList,
    #[serde(with = "native_path::optional")]
    pub home_directory: Option<PathBuf>,
    pub windows_title_path: bool,
    #[serde(default)]
    pub windows_hide_menu: bool,
    #[serde(default)]
    pub windows_title_path_left: bool,
    pub windows_title_folder_icon: bool,
    pub windows_file_icons: bool,
    pub windows_taskbar_folder_name: bool,
    pub windows_taskbar_folder_icon: bool,
    // 旧会话沿用原有的两种文件夹模式, 新配置默认显示程序图标
    #[serde(default)]
    pub windows_taskbar_app_icon: bool,
    pub toolbar: ToolbarSettings,
    pub local_search_hint_seen: bool,
    #[cfg(windows)]
    pub search_storage_hint_seen: bool,
    pub hidden_common_places: Vec<String>,
    pub windows_shell_menu_follows_theme: bool,
    pub windows_shell_terminals: bool,
    pub hidden_native_menu_items: Vec<String>,
    pub menu_order: Vec<String>,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub menu_origins: std::collections::BTreeMap<String, u64>,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu_secondary: Vec<String>,
    #[serde(default, skip_serializing_if = "MenuHides::is_empty")]
    pub menu_hides: MenuHides,
    pub menu_groups: std::collections::BTreeMap<String, String>,
    #[cfg(windows)]
    pub menu_blocked: std::collections::BTreeMap<String, String>,
    #[cfg(windows)]
    pub menu_checked: bool,
    pub windows_native_menu: bool,
    pub macos: MacSettings,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            window: None,
            preview_window: None,
            popup_windows: Default::default(),
            dialog_offsets: Default::default(),
            media_windows: [None; 2],
            dual: true,
            sidebar_visible: true,
            sidebar_width: 198.,
            // 新会话默认用常用格式. 反序列化旧版会话时使用字段自身的保守默认值,
            // 即使整个 desktop 字段缺失也不会因为升级自动访问网络文件.
            desktop: DesktopPreferences {
                skip_delete_prompt: [cfg!(windows), false, false],
                preview: PreviewSettings {
                    network: NetworkOptions {
                        mode: if cfg!(windows) {
                            NetworkMode::Common
                        } else {
                            NetworkMode::Off
                        },
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
            split: 0.5,
            stacked: false,
            stacked_split: 0.5,
            file_scrollbar: true,
            panes: Default::default(),
            tab_groups: Vec::new(),
            workspaces: Default::default(),
            file_marks: Vec::new(),
            recent_files: Default::default(),
            active: 0,
            theme: ThemeChoice::System,
            rename_policy: RenamePolicy::Reject,
            rename_presets: vec![],
            favorites: FavoriteList::default(),
            home_directory: None,
            windows_title_path: true,
            windows_hide_menu: false,
            windows_title_path_left: false,
            windows_title_folder_icon: false,
            windows_file_icons: false,
            windows_taskbar_folder_name: true,
            windows_taskbar_folder_icon: false,
            windows_taskbar_app_icon: true,
            toolbar: ToolbarSettings::default(),
            local_search_hint_seen: false,
            #[cfg(windows)]
            search_storage_hint_seen: false,
            hidden_common_places: Vec::new(),
            windows_shell_menu_follows_theme: true,
            windows_shell_terminals: false,
            hidden_native_menu_items: Vec::new(),
            menu_order: Vec::new(),
            #[cfg(windows)]
            menu_secondary: Vec::new(),
            menu_hides: MenuHides::new(),
            #[cfg(windows)]
            menu_origins: Default::default(),
            menu_groups: Default::default(),
            #[cfg(windows)]
            menu_blocked: Default::default(),
            #[cfg(windows)]
            menu_checked: false,
            windows_native_menu: false,
            macos: MacSettings::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum TerminalClose {
    #[default]
    Ask,
    Hide,
    EndCurrent,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum TerminalCursor {
    #[default]
    Block,
    Bar,
    Underline,
}

/// 表头菜单的可选列与各目录实际显示的列各自独立, 空列表表示只保留分组和还原命令
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(from = "Vec<crate::SortKey>")]
pub struct HeaderMenu(Vec<crate::SortKey>);

impl HeaderMenu {
    pub const ALL: [crate::SortKey; 13] = {
        use crate::SortKey::*;
        [
            Name, Size, Kind, Modified, Extension, Created, Accessed, Attributes, Parent,
            Dimensions, Duration, LinkTarget, Tags,
        ]
    };

    pub fn shown(&self) -> &[crate::SortKey] {
        &self.0
    }

    pub fn toggle(&mut self, key: crate::SortKey) {
        if let Some(index) = self.0.iter().position(|&item| item == key) {
            self.0.remove(index);
        } else {
            self.0.push(key);
        }
    }

    pub fn shift(&mut self, key: crate::SortKey, down: bool) {
        if let Some(index) = self.0.iter().position(|&item| item == key)
            && let Some(next) = index.checked_add_signed(if down { 1 } else { -1 })
            && next < self.0.len()
        {
            self.0.swap(index, next);
        }
    }
}

impl Default for HeaderMenu {
    fn default() -> Self {
        Self(Self::ALL.to_vec())
    }
}

impl From<Vec<crate::SortKey>> for HeaderMenu {
    fn from(keys: Vec<crate::SortKey>) -> Self {
        let mut menu = Self(Vec::new());
        for key in keys {
            if !menu.0.contains(&key) {
                menu.0.push(key);
            }
        }
        menu
    }
}

#[test]
fn header_menu_keeps_existing_defaults_and_explicit_hidden_choices() {
    use crate::SortKey::*;
    let old: DesktopPreferences = serde_json::from_str("{}").unwrap();
    assert_eq!(old.header_menu.shown(), &HeaderMenu::ALL);
    let mut menu: HeaderMenu = serde_json::from_str(r#"["duration","name","duration"]"#).unwrap();
    assert_eq!(menu.shown(), &[Duration, Name]);
    menu.shift(Duration, false);
    menu.shift(Name, true);
    menu.shift(Name, false);
    assert_eq!(menu.shown(), &[Name, Duration]);
    menu.toggle(Duration);
    menu.toggle(Name);
    let empty: HeaderMenu = serde_json::from_str(&serde_json::to_string(&menu).unwrap()).unwrap();
    assert!(empty.shown().is_empty());
    menu.toggle(Size);
    assert_eq!(menu.shown(), &[Size]);
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum SshIdentity {
    #[default]
    System,
    Password,
    PrivateKey(String),
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct SshOptions {
    pub identity: SshIdentity,
    pub host_key: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum FtpSecurity {
    #[default]
    ExplicitTls,
    ImplicitTls,
    Plain,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct FtpOptions {
    #[serde(default)]
    pub writable: bool,
    pub security: FtpSecurity,
    pub active: bool,
}

/// 仅保存非敏感定位信息, 登录凭据不写入便携配置
#[derive(Clone, Default, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct BucketProfile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ftp: Option<FtpOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshOptions>,
    pub file_service: bool,
    pub anonymous: bool,
    pub id: String,
    pub label: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub virtual_host: bool,
    pub r2: bool,
    pub remembered: bool,
    pub read_only: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CloudBookmark {
    pub path: PathBuf,
    pub alias: String,
    pub identity: String,
    pub registration: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct NetworkLayout {
    pub storage_first: bool,
    pub clouds: CloudSection,
    pub clouds_collapsed: bool,
    pub storage_collapsed: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum CloudSection {
    #[default]
    Auto,
    Show,
    Hide,
}

#[cfg(test)]
#[test]
fn network_layout_migrates_old_sessions_and_remembers_hidden_groups() {
    let mut desktop: DesktopPreferences =
        serde_json::from_str(r#"{"network_add_collapsed":true}"#).unwrap();
    assert_eq!(desktop.network_layout, NetworkLayout::default());
    desktop.network_layout = NetworkLayout {
        storage_first: true,
        clouds: CloudSection::Hide,
        clouds_collapsed: true,
        storage_collapsed: true,
    };
    let saved = serde_json::to_vec(&desktop).unwrap();
    let restored: DesktopPreferences = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.network_layout, desktop.network_layout);
    assert!(restored.network_add_collapsed);
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct DesktopPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_executable: Option<PathBuf>,
    pub git_enabled: bool,
    pub quick_tools: QuickTools,
    pub quick_preview: bool,
    pub preview: PreviewSettings,
    pub view_zoom_wheel: bool,
    pub view_keys: ViewKeys,
    pub header_menu: HeaderMenu,
    pub network_locations: Vec<PathBuf>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cloud_bookmarks: Vec<CloudBookmark>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bucket_profiles: Vec<BucketProfile>,

    pub object_cache_mib: u32,

    pub object_cache_days: u32,

    pub network_add_collapsed: bool,

    pub network_layout: NetworkLayout,
    pub dashboard: DashboardPreferences,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_clouds: Vec<String>,
    pub separate_extension: bool,
    pub direct_folder: bool,
    pub click_rename: bool,
    pub language: String,
    pub batch_folders: bool,
    pub batch_files: bool,
    pub terminal_lines: usize,
    #[cfg_attr(windows, serde(rename = "terminal_cmd"))]
    #[cfg_attr(target_os = "macos", serde(rename = "terminal_bash"))]
    pub alternate_shell: bool,
    pub terminal_close: TerminalClose,
    pub terminal_cursor: TerminalCursor,
    pub terminal_blink: bool,
    pub terminal_direct: bool,
    #[cfg_attr(windows, serde(rename = "windows"))]
    pub view: ViewOptions,
    pub delete_mode: DeleteMode,
    pub delete_with_enter: bool,
    pub allow_nonempty_without_prompt: bool,
    pub ignored_update: String,
    pub skip_delete_prompt: [bool; 3],
    pub zip_save_mode: ZipSaveMode,
    pub verify_copy: bool,
    pub transfer_notifications: bool,
    /// 0 关闭, 1 自动, 2 询问
    pub paste_content: u8,
    pub confirm_move: bool,
    #[cfg(windows)]
    pub confirm_external_same_volume: bool,
    pub tray_icon: bool,
    pub close_to_tray: bool,
    pub sidebar_right: bool,
    pub show_capacity: bool,
    pub shortcuts: std::collections::BTreeMap<String, String>,
    pub backup: BackupSettings,
    pub search: SearchSettings,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ZipSaveMode {
    #[default]
    Quick,
    Full,
}

#[test]
fn zip_save_mode_defaults_to_quick_and_preserves_full() {
    let mut prefs: DesktopPreferences = serde_json::from_str("{}").unwrap();
    assert_eq!(prefs.zip_save_mode, ZipSaveMode::Quick);
    prefs.zip_save_mode = ZipSaveMode::Full;
    let saved = serde_json::to_value(&prefs).unwrap();
    assert_eq!(saved["zip_save_mode"], "full");
    let restored: DesktopPreferences = serde_json::from_value(saved).unwrap();
    assert_eq!(restored.zip_save_mode, ZipSaveMode::Full);
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKeys {
    #[default]
    Shift,
    Alt,
    Off,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    #[default]
    Off,
    Common,
    All,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct NetworkOptions {
    pub mode: NetworkMode,
    pub limit_mib: u32,
    pub delay_ms: u32,
    pub prefetch: bool,
}

impl Default for NetworkOptions {
    fn default() -> Self {
        Self {
            mode: NetworkMode::Off,
            limit_mib: 32,
            delay_ms: 300,
            prefetch: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct ThumbnailSettings {
    pub memory_mib: u32,
    pub pane_mib: u32,
    pub window_mib: u32,
    pub disk: bool,
    pub disk_mib: u32,
    pub network: bool,
}
impl Default for ThumbnailSettings {
    fn default() -> Self {
        Self {
            memory_mib: 32,
            pane_mib: 64,
            window_mib: 192,
            disk: false,
            disk_mib: 256,
            network: false,
        }
    }
}
impl ThumbnailSettings {
    pub fn bounded(mut self) -> Self {
        self.memory_mib = self.memory_mib.min(256);
        self.pane_mib = self.pane_mib.clamp(16, 256);
        self.window_mib = self.window_mib.clamp(32, 512);
        self.disk_mib = self.disk_mib.clamp(64, 4096);
        self
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct DevicePreview {
    pub export_compat: bool,
    pub mode: NetworkMode,
    pub folders: bool,
    pub thumbnails: bool,
    pub limit_mib: u32,
    pub cache_mib: u32,
    pub delay_ms: u32,
    pub clear_disconnect: bool,
    pub clear_close: bool,
}
impl Default for DevicePreview {
    fn default() -> Self {
        Self {
            export_compat: false,
            mode: NetworkMode::Common,
            folders: true,
            thumbnails: true,
            limit_mib: 128,
            cache_mib: 512,
            delay_ms: 200,
            clear_disconnect: true,
            clear_close: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MacPreviewEngine {
    System,
    Xfm,
    #[default]
    #[serde(other)]
    Smart,
}

impl MacPreviewEngine {
    fn is_smart(&self) -> bool {
        *self == Self::Smart
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct PreviewSettings {
    #[serde(skip_serializing_if = "MacPreviewEngine::is_smart")]
    pub mac_engine: MacPreviewEngine,
    pub device: DevicePreview,
    pub thumbnails: ThumbnailSettings,
    pub prefer_pane: bool,
    pub wheel_zoom: bool,
    pub auto_size: bool,
    pub checkerboard: bool,
    pub auto_exif: bool,
    pub auto_media_info: bool,
    pub network: NetworkOptions,
    /// 浏览整个目录会列举和读取多个文件, 不能沿用单个网络文件的自动预览授权.
    pub network_folders: bool,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            mac_engine: MacPreviewEngine::Smart,
            device: DevicePreview::default(),
            thumbnails: ThumbnailSettings::default(),
            prefer_pane: false,
            wheel_zoom: false,
            auto_size: true,
            checkerboard: true,
            auto_exif: false,
            auto_media_info: false,
            network: NetworkOptions::default(),
            network_folders: false,
        }
    }
}

#[test]
fn mac_engine_survives_sessions_without_changing_pane_or_network_preferences() {
    for raw in [r#"{}"#, r#"{"mac_engine":"future"}"#] {
        let prefs: PreviewSettings = serde_json::from_str(raw).unwrap();
        assert_eq!(prefs.mac_engine, MacPreviewEngine::Smart);
        assert!(
            !serde_json::to_string(&prefs)
                .unwrap()
                .contains("mac_engine")
        );
    }
    for mac_engine in [MacPreviewEngine::Xfm, MacPreviewEngine::System] {
        let prefs = PreviewSettings {
            mac_engine,
            prefer_pane: true,
            auto_media_info: true,
            ..Default::default()
        };
        let saved = serde_json::to_vec(&prefs).unwrap();
        assert_eq!(
            serde_json::from_slice::<PreviewSettings>(&saved).unwrap(),
            prefs
        );
    }
}

#[test]
fn thumbnail_limits_and_storage_are_independent_of_network_loading() {
    let mut prefs: PreviewSettings =
        serde_json::from_str(r#"{"network_folders":true,"thumbnails":{"memory_mib":0,"pane_mib":1,"window_mib":5000,"disk_mib":50000}}"#).unwrap();
    let cfg = prefs.thumbnails.bounded();
    assert_eq!(
        (cfg.memory_mib, cfg.pane_mib, cfg.window_mib, cfg.disk_mib),
        (0, 16, 512, 4096)
    );
    assert!(!cfg.network && !cfg.disk);
    prefs.network_folders = false;
    prefs.thumbnails = ThumbnailSettings {
        network: true,
        disk: true,
        ..cfg
    };
    let restored: PreviewSettings =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert_eq!(restored, prefs);
    assert!(!restored.network_folders);
}

#[test]
fn preview_settings_upgrade_without_reenabling_disabled_shortcuts() {
    let legacy: DesktopPreferences = serde_json::from_str(
        r#"{"quick_preview":false,"shortcuts":{"QuickPreview":"shift-space"}}"#,
    )
    .unwrap();
    assert!(!legacy.quick_preview);
    assert_eq!(legacy.shortcuts["QuickPreview"], "shift-space");
    assert!(!legacy.preview.prefer_pane);
    assert_eq!(legacy.preview.thumbnails, ThumbnailSettings::default());
    assert!(!legacy.preview.wheel_zoom);
    assert!(legacy.preview.auto_size);
    assert!(legacy.preview.checkerboard);
    assert!(!legacy.preview.auto_exif);
    assert!(!legacy.preview.auto_media_info);

    let mut prefs: DesktopPreferences =
        serde_json::from_str(r#"{"preview":{"prefer_pane":true}}"#).unwrap();
    assert!(prefs.quick_preview);
    assert!(prefs.preview.prefer_pane);
    assert!(prefs.preview.auto_size);
    assert!(prefs.preview.checkerboard);
    prefs.preview.wheel_zoom = true;
    prefs.preview.auto_size = false;
    assert!(!prefs.preview.auto_exif);
    prefs.preview.auto_exif = true;
    prefs.preview.auto_media_info = true;
    prefs.preview.checkerboard = false;
    let restored: DesktopPreferences =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert_eq!(prefs, restored);
}

#[test]
fn network_folder_previews_require_separate_consent() {
    assert!(!Session::default().desktop.preview.network_folders);
    let mut prefs: PreviewSettings =
        serde_json::from_str(r#"{"network":{"mode":"all","prefetch":true}}"#).unwrap();
    assert!(!prefs.network_folders);
    prefs.network.mode = NetworkMode::Off;
    prefs.network_folders = true;
    let saved = serde_json::to_vec(&prefs).unwrap();
    let restored: PreviewSettings = serde_json::from_slice(&saved).unwrap();
    assert!(restored.network_folders);
    assert_eq!(restored.network.mode, NetworkMode::Off);
    assert!(restored.network.prefetch);
}

#[test]
fn network_preview_consent_is_independent_of_search_and_view_bindings() {
    let blank: Session = serde_json::from_str(r#"{"version":1}"#).unwrap();
    assert_eq!(blank.desktop.preview.network.mode, NetworkMode::Off);
    #[cfg(windows)]
    assert_eq!(
        Session::default().desktop.preview.network.mode,
        NetworkMode::Common
    );
    let mut prefs: DesktopPreferences =
        serde_json::from_str(r#"{"preview":{"auto_size":false},"search":{"preload_local":true}}"#)
            .unwrap();
    assert_eq!(prefs.preview.network, NetworkOptions::default());
    assert!(prefs.view_zoom_wheel);
    assert_eq!(prefs.view_keys, ViewKeys::Shift);
    prefs.preview.network = NetworkOptions {
        mode: NetworkMode::All,
        limit_mib: 16,
        delay_ms: 500,
        prefetch: true,
    };
    prefs.view_keys = ViewKeys::Alt;
    prefs.view_zoom_wheel = false;
    let roundtrip: DesktopPreferences =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert_eq!(roundtrip, prefs);
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct SearchSettings {
    pub preload_local: bool,
    // 只保存明确排除的盘符, 新接入的本地盘默认参加搜索
    #[serde(deserialize_with = "search_drive_letters")]
    pub excluded_drives: std::collections::BTreeSet<char>,
    // 只允许用户明确勾选的盘符与共享身份组合. 盘符改映射后不沿用授权
    pub remote_drives: std::collections::BTreeMap<char, String>,
    #[serde(with = "native_path::optional")]
    pub index_parent: Option<PathBuf>,
}

#[test]
fn index_preload_is_opt_in_and_round_trips_with_search_scope() {
    let mut settings: SearchSettings =
        serde_json::from_str(r#"{"excluded_drives":["d"]}"#).unwrap();
    assert!(!settings.preload_local);
    assert!(settings.excluded_drives.contains(&'D'));
    settings.preload_local = true;
    let saved = serde_json::to_vec(&settings).unwrap();
    assert_eq!(
        serde_json::from_slice::<SearchSettings>(&saved).unwrap(),
        settings
    );
}

fn search_drive_letters<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<std::collections::BTreeSet<char>, D::Error> {
    Ok(Vec::<String>::deserialize(deserializer)?
        .into_iter()
        .filter_map(|s| {
            let [c] = s.as_bytes() else { return None };
            c.is_ascii_alphabetic()
                .then(|| char::from(c.to_ascii_uppercase()))
        })
        .collect())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct BackupSettings {
    pub scope: u16,
    pub sharing: bool,
    pub on_exit: bool,
    pub skip_unchanged: bool,
    pub keep: u16,
    pub series: String,
    pub enabled: bool,
    #[serde(with = "native_path::optional")]
    pub directory: Option<PathBuf>,
    pub daily: bool,
    pub interval_minutes: u32,
    pub minute_of_day: u16,
    pub scheduled_from: i64,
    pub last_success: Option<i64>,
}

pub mod backup_groups {
    pub const SETTINGS: u16 = 1 << 0;
    pub const TOOLBAR: u16 = 1 << 1;
    pub const LAYOUT: u16 = 1 << 2;
    pub const FOLDERS: u16 = 1 << 3;
    pub const HOME: u16 = 1 << 4;
    pub const WORKSPACES: u16 = 1 << 5;
    pub const TABS: u16 = 1 << 6;
    pub const TAGS: u16 = 1 << 7;
    pub const RENAME: u16 = 1 << 8;
    pub const NETWORK: u16 = 1 << 9;
    pub const HISTORY: u16 = 1 << 10;
    pub const ALL: u16 = (HISTORY << 1) - 1;
    pub const SHARE: u16 = SETTINGS | TOOLBAR;
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            scope: backup_groups::ALL,
            sharing: false,
            on_exit: false,
            skip_unchanged: true,
            keep: 30,
            series: String::new(),
            enabled: false,
            directory: None,
            daily: false,
            interval_minutes: 60,
            minute_of_day: 18 * 60,
            scheduled_from: 0,
            last_success: None,
        }
    }
}

impl BackupSettings {
    pub fn valid_target(&self) -> bool {
        self.directory.as_deref().is_some_and(Path::is_absolute)
    }

    // 用当地日历日比较, 休眠或退出后只补一次, 夏令时回拨不会在同一天重复执行
    pub fn due(&self, now: chrono::DateTime<chrono::Local>) -> bool {
        use chrono::{Local, TimeZone, Timelike};
        if !self.enabled || !self.valid_target() {
            return false;
        }
        let since = self
            .scheduled_from
            .max(self.last_success.unwrap_or_default());
        if !self.daily {
            return (1..=10080).contains(&self.interval_minutes)
                && now.timestamp().saturating_sub(since) >= i64::from(self.interval_minutes) * 60;
        }
        if self.minute_of_day >= 1440 {
            return false;
        }
        let Some(start) = Local.timestamp_opt(since, 0).single() else {
            return false;
        };
        let minute = |t: chrono::DateTime<Local>| (t.hour() * 60 + t.minute()) as u16;
        let days = now
            .date_naive()
            .signed_duration_since(start.date_naive())
            .num_days();
        days + i64::from(minute(now) >= self.minute_of_day)
            - i64::from(minute(start) >= self.minute_of_day)
            > 0
    }
}

#[cfg(test)]
#[test]
fn backup_schedule_resumes_once_and_respects_local_midnight() {
    use chrono::{Local, TimeZone};
    let t = |d, h, m| Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap();
    let mut plan = BackupSettings {
        enabled: true,
        interval_minutes: 30,
        scheduled_from: t(15, 23, 45).timestamp(),
        directory: Some(std::env::temp_dir()),
        ..Default::default()
    };
    assert!(!plan.due(t(16, 0, 14)));
    assert!(plan.due(t(16, 0, 15)));
    plan.daily = true;
    plan.minute_of_day = 0;
    assert!(!plan.due(t(15, 23, 59)));
    assert!(plan.due(t(16, 0, 0)));
    assert!(plan.due(t(18, 8, 0)));
    plan.last_success = Some(t(18, 8, 0).timestamp());
    assert!(!plan.due(t(18, 23, 59)));
    assert!(plan.due(t(19, 0, 0)));
    plan.enabled = false;
    assert!(!plan.due(t(19, 0, 0)));
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum DeleteMode {
    #[default]
    Recycle,
    Permanent,
    Fast,
}
impl DeleteMode {
    pub const ALL: [Self; 3] = [Self::Recycle, Self::Permanent, Self::Fast];
    pub fn label(self) -> &'static str {
        match self {
            Self::Recycle if cfg!(target_os = "macos") => crate::tr("移到废纸篓"),
            Self::Recycle => crate::tr("移入回收站"),
            Self::Permanent => crate::tr("永久删除"),
            Self::Fast => crate::tr("快速删除"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DetailColumn {
    pub key: crate::SortKey,
    /// 未指定宽度时按可用空间分配
    pub width: Option<u16>,
}

#[derive(Clone, Copy, Default, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabSide {
    #[default]
    Auto,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct PaneGlow {
    #[serde(default)]
    pub defaults_version: u8,
    pub enabled: bool,
    pub style: PaneHighlight,
    pub dark: u8,
    pub light: u8,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneHighlight {
    #[default]
    United,
    Glow,
}

impl Default for PaneGlow {
    fn default() -> Self {
        Self {
            enabled: true,
            style: PaneHighlight::United,
            defaults_version: 1,
            dark: 40,
            light: 40,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeCycle {
    #[default]
    Manual,
    Clock,
    Solar,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct ThemeSchedule {
    pub mode: ThemeCycle,
    /// 本地时间, 从午夜开始的分钟数
    pub light: u16,
    pub dark: u16,
    /// 纬度和经度, 以 0.1 度为单位, 北纬和东经为正
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<[i16; 2]>,
    /// 空值跟随系统, 否则为固定 UTC 偏移分钟数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utc_minutes: Option<i16>,
}

impl Default for ThemeSchedule {
    fn default() -> Self {
        Self {
            mode: ThemeCycle::Manual,
            light: 420,
            dark: 1140,
            location: None,
            utc_minutes: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct ViewOptions {
    pub vertical_tabs: bool,
    pub level_tabs: bool,
    pub single_tab_group: bool,
    pub single_tree_group: bool,
    pub tab_opening: TabOpening,
    pub ghost_crumbs: bool,
    #[cfg(windows)]
    pub drive_label: DriveLabel,
    /// 按面板记忆, Auto 跟随单栏/双栏布局
    pub tab_sides: [TabSide; 2],
    pub tab_widths: [u16; 2],
    /// 左栏,右栏,搜索结果独立保存, 空列表沿用旧版列权重
    pub detail_columns: [Vec<DetailColumn>; 3],
    pub directory_views: Vec<DirectoryView>,
    pub folders: FolderViews,
    pub pane_glow: PaneGlow,
    pub theme_schedule: ThemeSchedule,
    pub color_icons: bool,
    /// None 跟随外观, Some 只覆盖 XFM 绘制的右键菜单
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu_color_icons: Option<bool>,
    /// 保留已有配置中的颜色偏好, 隐藏菜单图标不改变全局外观
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_menu_icons: bool,
    pub ui_scale: u16,
    pub hide_lnk_extension: bool,
    pub computer_exclusive: bool,
    pub check_updates: bool,
    pub auto_install: bool,
    pub remember_files: bool,
    pub restore_windows: bool,
    pub window_generation: u64,
    pub native_icon_extensions: NativeIconExtensions,
    pub hide_column_button: bool,
    pub tab_display: bool,
    pub hide_tree_button: bool,
    pub double_click_close: bool,
    pub tab_close: TabClose,
    pub tab_outlines: TabOutlines,
    pub tab_plus_at_end: bool,
    pub hidden_count: bool,
    pub full_row_selection: bool,
    pub double_click_up: bool,
    pub photo_folders: bool,
    pub photo_others: bool,
    pub folder_sizes: bool,
    #[cfg(windows)]
    pub allow_multiple: bool,
    pub external: ExternalFolders,
    pub address_new_tab: bool,
    pub address_completion: bool,
    pub address_navigation: bool,
    pub sidebar_layout: SidebarLayout,
    pub compact_drives: bool,
    pub drive_one_line: bool,
    pub capacity_used: bool,
    pub capacity_percent: bool,
    pub capacity_inside: bool,
    pub capacity_total: Option<bool>,
    pub collection_in_tools: bool,
    pub compact_station: bool,
    pub station_thumbnails: bool,
    pub station_thumb_size: u16,
    /// 仅用于侧边栏展开状态, None 表示跟随导航分组自动分配
    pub station_height: Option<u16>,
    pub hide_collection: bool,
    pub ask_collection_format: bool,
    pub document_line_numbers: bool,
    pub code_line_numbers: bool,
    pub hex_line_numbers: bool,
    pub hide_lines: bool,
    pub hide_stripes: bool,
    pub network_sidebar_group: bool,
    pub hidden_sidebar: std::collections::BTreeSet<String>,
    pub collapsed_sidebar: std::collections::BTreeSet<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct FileUse {
    #[serde(with = "native_path")]
    pub path: PathBuf,
    pub opens: u32,
    #[serde(default)]
    pub last_opened: Option<std::time::SystemTime>,
    #[serde(default)]
    pub size: Option<u64>,
}
impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            detail_columns: Default::default(),
            directory_views: Vec::new(),
            folders: Default::default(),
            pane_glow: PaneGlow::default(),
            theme_schedule: ThemeSchedule::default(),
            color_icons: true,
            menu_color_icons: None,
            hide_menu_icons: false,
            ui_scale: 100,
            hide_lnk_extension: false,
            computer_exclusive: false,
            check_updates: true,
            auto_install: false,
            remember_files: false,
            restore_windows: false,
            window_generation: 0,
            native_icon_extensions: NativeIconExtensions::default(),
            hide_column_button: false,
            tab_display: false,
            hide_tree_button: false,
            double_click_close: true,
            vertical_tabs: false,
            level_tabs: false,
            single_tab_group: true,
            single_tree_group: false,
            tab_opening: TabOpening::default(),
            ghost_crumbs: true,
            #[cfg(windows)]
            drive_label: DriveLabel::default(),
            tab_sides: [TabSide::Auto; 2],
            tab_widths: [160; 2],
            tab_close: TabClose::Hover,
            tab_outlines: TabOutlines::default(),
            tab_plus_at_end: false,
            hidden_count: false,
            full_row_selection: false,
            double_click_up: false,
            photo_folders: false,
            photo_others: false,
            folder_sizes: false,
            #[cfg(windows)]
            allow_multiple: false,
            external: Default::default(),
            address_new_tab: false,
            address_completion: true,
            address_navigation: false,
            sidebar_layout: Default::default(),
            compact_drives: true,
            drive_one_line: false,
            capacity_used: false,
            capacity_percent: false,
            capacity_inside: false,
            capacity_total: None,
            collection_in_tools: false,
            compact_station: false,
            station_thumbnails: false,
            station_thumb_size: Self::DEFAULT_STATION_THUMB_SIZE,
            station_height: None,
            hide_collection: false,
            ask_collection_format: false,
            document_line_numbers: true,
            code_line_numbers: true,
            hex_line_numbers: true,
            hide_lines: true,
            hide_stripes: true,
            network_sidebar_group: false,
            hidden_sidebar: Default::default(),
            collapsed_sidebar: Default::default(),
        }
    }
}

/// 文件列表选用 XFM 图标时, 保留指定扩展名的系统图标.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "Vec<String>")]
pub struct NativeIconExtensions(Vec<String>);

impl Default for NativeIconExtensions {
    fn default() -> Self {
        let extension = if cfg!(target_os = "macos") {
            "app"
        } else {
            "exe"
        };
        Self(vec![extension.into()])
    }
}

impl From<Vec<String>> for NativeIconExtensions {
    fn from(items: Vec<String>) -> Self {
        Self::parse(&items.join(",")).unwrap_or_else(|| Self(Vec::new()))
    }
}

impl NativeIconExtensions {
    pub fn parse(text: &str) -> Option<Self> {
        let mut items = Vec::new();
        for word in text.split(|c: char| c.is_whitespace() || ",;，；、".contains(c)) {
            if word.is_empty() {
                continue;
            }
            let ext = word
                .strip_prefix("*.")
                .or_else(|| word.strip_prefix('.'))
                .unwrap_or(word);
            if ext.is_empty()
                || ext
                    .chars()
                    .any(|c| c.is_control() || ".*/\\:\"<>?|".contains(c))
            {
                return None;
            }
            let ext = ext.to_lowercase();
            if !items.contains(&ext) {
                if ext.len() > 64 || items.len() >= 64 {
                    return None;
                }
                items.push(ext);
            }
        }
        Some(Self(items))
    }

    pub fn text(&self) -> String {
        self.0.join(", ")
    }

    pub fn contains(&self, extension: &std::ffi::OsStr) -> bool {
        let Some(ext) = extension.to_str() else {
            return false;
        };
        if ext.is_ascii() {
            self.0.iter().any(|item| ext.eq_ignore_ascii_case(item))
        } else {
            self.0.contains(&ext.to_lowercase())
        }
    }
}

#[test]
fn native_icon_extensions_default_normalize_and_allow_empty() {
    let old: ViewOptions = serde_json::from_str("{}").unwrap();
    assert_eq!(
        old.native_icon_extensions.text(),
        if cfg!(target_os = "macos") {
            "app"
        } else {
            "exe"
        }
    );
    let icons = NativeIconExtensions::parse(" .EXE; *.Ico,lnk；EXE，DLL、字典  ").unwrap();
    assert_eq!(icons.text(), "exe, ico, lnk, dll, 字典");
    assert!(icons.contains("Exe".as_ref()));
    assert!(!icons.contains("exe.bak".as_ref()));
    for text in ["*.a.b", "file.exe", ".*", "C:\\a", "dir/exe"] {
        assert!(NativeIconExtensions::parse(text).is_none());
    }
    let too_many = (0..65).map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    assert!(NativeIconExtensions::parse(&too_many).is_none());
    for saved in [icons, NativeIconExtensions::parse(" ,;  ").unwrap()] {
        let view = ViewOptions {
            native_icon_extensions: saved,
            ..old.clone()
        };
        let encoded = serde_json::to_vec(&view).unwrap();
        assert_eq!(
            serde_json::from_slice::<ViewOptions>(&encoded).unwrap(),
            view
        );
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct DirectoryView {
    #[serde(with = "native_path")]
    pub path: PathBuf,
    pub mode: u8,
    #[serde(default)]
    pub photo_group: u8,
    #[serde(default)]
    pub icon_size: u16,
    pub key: crate::SortKey,
    pub descending: bool,
    #[serde(default)]
    pub extra: crate::SortOptions,
    pub columns: Vec<DetailColumn>,
}

#[test]
fn retired_group_button_option_does_not_reset_toolbar_preferences() {
    let legacy = r#"{
        "group_button":"current",
        "order":["up","tab-groups","back"],
        "right_labels":true,
        "hidden":["copy"]
    }"#;
    let t: ToolbarSettings = serde_json::from_str(legacy).unwrap();
    assert!(t.right_labels && !t.left_labels && t.hidden.contains("copy"));
    assert_eq!(t.order, ["up", "tab-groups", "back"]);
    assert!(
        serde_json::to_value(t)
            .unwrap()
            .get("group_button")
            .is_none()
    );
}

#[test]
fn tab_button_order_is_independent_and_survives_round_trip() {
    use TabButton::*;
    let mut t: ToolbarSettings =
        serde_json::from_str(r#"{"order":["columns","tree"],"show_tree":true}"#).unwrap();
    assert_eq!(t.tab_buttons(), [Display, Columns, Tree]);
    t.move_tab_button(Tree, Display);
    assert_eq!(t.tab_buttons(), [Tree, Display, Columns]);
    t.move_tab_button(Display, Columns);
    assert_eq!(t.tab_buttons(), [Tree, Columns, Display]);
    let saved: ToolbarSettings = serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
    assert_eq!(saved, t);
    assert_eq!(saved.order, ["columns", "tree"]);
    assert!(saved.show_tree && !saved.show_columns);
    t.move_tab_button(Tree, Display);
    assert_eq!(t.tab_buttons(), [Columns, Display, Tree]);
    t.tab_button_order = vec!["tree".into(), "other".into(), "tree".into()];
    assert_eq!(t.tab_buttons(), [Tree, Display, Columns]);
    t.tab_button_order.clear();
    assert_eq!(t.tab_buttons(), TabButton::DEFAULT);
}

#[test]
fn tab_and_toolbar_buttons_persist_independently() {
    let defaults: ViewOptions = serde_json::from_str("{}").unwrap();
    assert!(!defaults.hide_tree_button && !defaults.hide_column_button);
    for mask in 0..16 {
        let view = ViewOptions {
            hide_tree_button: mask & 1 == 0,
            hide_column_button: mask & 2 == 0,
            ..defaults.clone()
        };
        let bar = ToolbarSettings {
            show_tree: mask & 4 != 0,
            show_columns: mask & 8 != 0,
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&(view, bar)).unwrap();
        let (saved, bar): (ViewOptions, ToolbarSettings) = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(!saved.hide_tree_button, mask & 1 != 0);
        assert_eq!(!saved.hide_column_button, mask & 2 != 0);
        assert_eq!(bar.show_tree, mask & 4 != 0);
        assert_eq!(bar.show_columns, mask & 8 != 0);
    }
}

#[test]
fn tab_strip_defaults_upgrade_existing_sessions_and_preserve_explicit_choices() {
    let mut opts: ViewOptions = serde_json::from_str(r#"{"tab_close":"never"}"#).unwrap();
    assert_eq!(opts.tab_close, TabClose::Never);
    assert_eq!(opts.tab_outlines, TabOutlines::Selected);
    assert!(!opts.tab_plus_at_end);
    assert!(!opts.vertical_tabs);
    assert_eq!(opts.tab_sides, [TabSide::Auto; 2]);
    assert_eq!(opts.tab_widths, [160; 2]);
    opts.vertical_tabs = true;
    opts.tab_sides = [TabSide::Right, TabSide::Left];
    opts.tab_widths = [120, 245];
    for outlines in [TabOutlines::All, TabOutlines::Selected, TabOutlines::Off] {
        opts.tab_outlines = outlines;
        for follow in [false, true] {
            opts.tab_plus_at_end = follow;
            let saved = serde_json::to_vec(&opts).unwrap();
            assert_eq!(serde_json::from_slice::<ViewOptions>(&saved).unwrap(), opts);
        }
    }
}

#[test]
fn older_layouts_inherit_flat_lists_and_hide_optional_address_controls() {
    let opts: ViewOptions = serde_json::from_str("{}").unwrap();
    assert!(!opts.address_navigation);
    let pane: PaneState = serde_json::from_str("{}").unwrap();
    assert!(!pane.tree_default);
    let tab = TabState {
        path: "project".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&tab).unwrap();
    assert!(!json.contains("tree_override"));
    assert_eq!(
        serde_json::from_str::<TabState>(&json)
            .unwrap()
            .tree_override,
        None
    );
}

#[test]
fn active_pane_style_defaults_and_stored_glow_preferences() -> serde_json::Result<()> {
    let mut view: ViewOptions = serde_json::from_str(
        r#"{"pane_glow":{"enabled":false,"defaults_version":1,"light":7,"dark":91}}"#,
    )?;
    assert!(!view.pane_glow.enabled);
    assert_eq!(view.pane_glow.style, PaneHighlight::United);
    assert_eq!((view.pane_glow.light, view.pane_glow.dark), (7, 91));
    view.pane_glow.enabled = true;
    view.pane_glow.style = PaneHighlight::Glow;
    let saved = serde_json::to_string(&view)?;
    let restored: ViewOptions = serde_json::from_str(&saved)?;
    assert_eq!(restored.pane_glow, view.pane_glow);
    Ok(())
}

#[test]
fn pane_glow_and_theme_schedule_preserve_older_sessions() -> serde_json::Result<()> {
    let mut view: ViewOptions = serde_json::from_str("{}")?;
    assert!(view.pane_glow.enabled);
    assert_eq!(view.pane_glow.style, PaneHighlight::United);
    assert_eq!((view.pane_glow.dark, view.pane_glow.light), (40, 40));
    assert_eq!(view.theme_schedule.mode, ThemeCycle::Manual);
    view.pane_glow.enabled = false;
    view.pane_glow.dark = 0;
    view.theme_schedule.mode = ThemeCycle::Solar;
    view.theme_schedule.location = Some([-335, 1512]);
    let restored: ViewOptions = serde_json::from_str(&serde_json::to_string(&view)?)?;
    assert_eq!(restored, view);
    Ok(())
}

#[test]
fn menu_visibility_is_backward_compatible_and_independent_of_icon_colors() -> serde_json::Result<()>
{
    let mut options: ViewOptions = serde_json::from_str(r#"{"menu_color_icons":false}"#)?;
    assert!(!options.hide_menu_icons);
    assert_eq!(options.menu_color_icons, Some(false));
    options.hide_menu_icons = true;
    let restored: ViewOptions = serde_json::from_str(&serde_json::to_string(&options)?)?;
    assert_eq!(restored, options);
    assert!(!serde_json::to_string(&ViewOptions::default())?.contains("hide_menu_icons"));
    Ok(())
}

#[test]
fn typed_address_only_opens_changed_paths_in_a_new_tab_when_enabled() {
    let mut options = ViewOptions::default();
    let current = std::path::Path::new("here");
    let next = current.join("next");
    assert!(!options.new_address_tab(current, &next));
    options.address_new_tab = true;
    assert!(options.new_address_tab(current, &next));
    assert!(!options.new_address_tab(current, &current.join(".")));
}

impl ViewOptions {
    pub const DEFAULT_STATION_THUMB_SIZE: u16 = 136;
    pub const SCALES: [u16; 7] = [80, 90, 100, 110, 120, 135, 150];

    pub fn menu_uses_color(&self) -> bool {
        self.menu_color_icons.unwrap_or(self.color_icons)
    }

    pub fn zoom_percent(&self) -> u16 {
        if Self::SCALES.contains(&self.ui_scale) {
            self.ui_scale
        } else {
            100
        }
    }

    pub fn new_address_tab(&self, current: &Path, target: &Path) -> bool {
        self.address_new_tab && current != target
    }

    pub fn directory_view(&self, path: &Path) -> Option<&DirectoryView> {
        self.directory_views
            .iter()
            .rev()
            .find(|v| v.path == path)
            .or_else(|| self.folders.rule(path).map(|r| &r.view))
    }

    pub fn save_directory_view(&mut self, view: DirectoryView) {
        // 只记录主动调整过的目录, 限制会话大小, 不在浏览时写入路径历史
        if (!view.path.is_absolute() && !crate::is_virtual_location(&view.path))
            || view.path.as_os_str().len() > 2048
        {
            return;
        }
        self.directory_views.retain(|v| v.path != view.path);
        if let Some(r) = self
            .folders
            .rules
            .iter_mut()
            .find(|r| r.scope == ViewScope::Here && r.view.path == view.path)
        {
            r.view = view;
            return;
        }
        self.directory_views.push(view);
        let excess = self.directory_views.len().saturating_sub(128);
        self.directory_views.drain(..excess);
    }

    // 图标依附磁盘标题. 隐藏磁盘分组时临时改用独立分组, 不覆盖用户偏好
    pub fn network_group_visible(&self) -> bool {
        !self.hidden_sidebar.contains("network")
            && (self.network_sidebar_group || self.hidden_sidebar.contains("volumes"))
    }

    // 驿站内容只在当前窗口有效, 冷启动清空内容时仍要恢复布局
    pub fn station_visible(&self) -> bool {
        !self.hidden_sidebar.contains("station")
    }

    // 底栏只控制侧栏分组, 不关闭驿站功能或清除手调高度
    pub fn set_station_visible(&mut self, visible: bool) {
        if visible {
            self.hidden_sidebar.remove("station");
            self.set_station_expanded(true);
        } else {
            self.hidden_sidebar.insert("station".into());
        }
    }

    pub fn station_expanded(&self) -> bool {
        !self.collapsed_sidebar.contains("station")
    }

    pub fn set_station_expanded(&mut self, expanded: bool) {
        if expanded {
            self.collapsed_sidebar.remove("station");
        } else {
            self.collapsed_sidebar.insert("station".into());
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct ExternalFolders {
    #[cfg(windows)]
    pub computer_tab: bool,
    #[cfg(windows)]
    pub computer_target: OpenLocation,
    #[cfg(windows)]
    pub win_e_target: OpenLocation,
    pub new_tab: bool,
    pub reuse_tab: bool,
    pub active_pane: bool,
    #[cfg(windows)]
    pub new_window: bool,
    #[cfg(windows)]
    pub start_hidden: bool,
    #[cfg(windows)]
    pub summon: String,
    #[cfg(windows)]
    pub exclusions: Vec<ExcludedDirectory>,
}

#[cfg(windows)]
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ExcludedDirectory(#[serde(with = "native_path")] pub PathBuf);

impl Default for ExternalFolders {
    fn default() -> Self {
        Self {
            #[cfg(windows)]
            computer_tab: false,
            #[cfg(windows)]
            computer_target: OpenLocation::Inherit,
            #[cfg(windows)]
            win_e_target: OpenLocation::Inherit,
            new_tab: true,
            reuse_tab: true,
            active_pane: true,
            #[cfg(windows)]
            new_window: false,
            #[cfg(windows)]
            start_hidden: false,
            #[cfg(windows)]
            summon: String::new(),
            #[cfg(windows)]
            exclusions: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum TagDisplay {
    #[default]
    Dots,
    Icons,
    Badges,
    Column,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum FooterStyle {
    Hidden,
    #[default]
    Icon,
    Labeled,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct FooterSettings {
    pub commands: FooterStyle,
    pub tags: FooterStyle,
    pub collection: FooterStyle,
    pub guide: FooterStyle,
    pub sidebar: FooterStyle,
}
impl Default for FooterSettings {
    fn default() -> Self {
        Self {
            commands: FooterStyle::Labeled,
            tags: FooterStyle::Labeled,
            collection: FooterStyle::Icon,
            guide: FooterStyle::Icon,
            sidebar: FooterStyle::Icon,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct QuickTools {
    pub footer: FooterSettings,
    pub disable_tags: bool,
    pub tag_menu_initialized: bool,
    pub previous_tag_display: TagDisplay,
    pub tags: Vec<(String, u8)>,
    pub tag_display: TagDisplay,
    pub hide_tags: bool,
    pub fold_tags: bool,
    pub recent: Vec<String>,
    pub searches: Vec<(String, SearchCriteria)>,
}
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct SearchCriteria {
    pub name: String,
    pub extensions: String,
    pub content: String,
    pub low: String,
    pub high: String,
    pub from: String,
    pub to: String,
    pub scope: usize,
    pub kind: usize,
    pub comparison: usize,
    pub units: usize,
    pub period: usize,
    pub any: usize,
    pub tags: Vec<String>,
    pub sensitive: bool,
    pub exact: bool,
    pub regex: bool,
    pub hidden: bool,
}
impl QuickTools {
    pub fn display(&self) -> TagDisplay {
        if self.disable_tags {
            TagDisplay::Hidden
        } else {
            self.tag_display
        }
    }
    pub fn set_display(&mut self, style: TagDisplay) {
        if self.tag_display != TagDisplay::Column {
            self.previous_tag_display = self.tag_display;
        }
        self.tag_display = style;
    }
    pub fn without_column(&self) -> TagDisplay {
        match self.previous_tag_display {
            TagDisplay::Column => TagDisplay::Dots,
            style => style,
        }
    }
}

#[cfg(test)]
#[test]
fn git_is_opt_in_even_with_a_saved_executable() {
    let mut desktop: DesktopPreferences =
        serde_json::from_str(r#"{"git_executable":"git.exe"}"#).unwrap();
    assert!(!desktop.git_enabled());
    assert!(!DesktopPreferences::default().git_enabled());
    for enabled in [true, false] {
        desktop.git_enabled = enabled;
        let saved = serde_json::to_vec(&desktop).unwrap();
        let restored: DesktopPreferences = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored.git_enabled(), enabled);
        assert_eq!(restored.git_executable, desktop.git_executable);
    }
}

impl DesktopPreferences {
    pub fn git_enabled(&self) -> bool {
        self.git_enabled
    }

    pub fn upgrade_tag_settings(&mut self) {
        let tools = &mut self.quick_tools;
        if std::mem::take(&mut tools.hide_tags) {
            self.view.hidden_sidebar.insert("tags".into());
        }
        if !tools.tag_menu_initialized {
            tools.tag_menu_initialized = true;
            let keys = self.header_menu.shown();
            if !keys.is_empty() && !keys.contains(&crate::SortKey::Tags) {
                self.header_menu.toggle(crate::SortKey::Tags);
            }
        }
    }
}

#[test]
fn tag_icons_survive_session_reload_and_column_toggle() -> serde_json::Result<()> {
    let mut tools: QuickTools = serde_json::from_str("{}")?;
    assert_eq!(tools.display(), TagDisplay::Dots);
    tools.tags.push(("Work".into(), 5));
    tools.set_display(TagDisplay::Icons);
    let mut restored: QuickTools = serde_json::from_str(&serde_json::to_string(&tools)?)?;
    assert_eq!(restored, tools);
    restored.set_display(TagDisplay::Column);
    restored.set_display(restored.without_column());
    restored.disable_tags = true;
    assert_eq!(restored.display(), TagDisplay::Hidden);
    restored.disable_tags = false;
    assert_eq!(restored.display(), TagDisplay::Icons);
    assert_eq!(restored.tags, tools.tags);
    Ok(())
}

#[test]
fn previous_pins_do_not_duplicate_existing_commands_or_drop_tags() {
    let mut prefs: DesktopPreferences = serde_json::from_str(r#"{"header_menu":["name","size"],"quick_tools":{"positions":["Bottom","Bottom","Top","Top","Top"],"tags":[["A",2]],"hide_tags":true,"tag_display":"Badges"}}"#).unwrap();
    prefs.upgrade_tag_settings();
    assert!(prefs.view.hidden_sidebar.contains("tags"));
    assert_eq!(prefs.quick_tools.footer, FooterSettings::default());
    let prior: FooterSettings =
        serde_json::from_str(r#"{"commands":"Hidden","tags":"Icon","collection":"Labeled"}"#)
            .unwrap();
    assert_eq!(prior.guide, FooterStyle::Icon);
    assert_eq!(prior.commands, FooterStyle::Hidden);
    assert_eq!(prior.tags, FooterStyle::Icon);
    assert_eq!(prior.collection, FooterStyle::Labeled);
    assert!(prefs.header_menu.shown().contains(&crate::SortKey::Tags));
    prefs.header_menu.toggle(crate::SortKey::Tags);
    prefs.upgrade_tag_settings();
    assert!(!prefs.header_menu.shown().contains(&crate::SortKey::Tags));
    let q = &mut prefs.quick_tools;
    q.set_display(TagDisplay::Column);
    q.disable_tags = true;
    assert_eq!(q.display(), TagDisplay::Hidden);
    q.disable_tags = false;
    assert_eq!(q.display(), TagDisplay::Column);
    q.set_display(q.without_column());
    assert_eq!(q.display(), TagDisplay::Badges);
    assert_eq!(q.tags, [("A".into(), 2)]);
}

impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            git_executable: None,
            git_enabled: false,
            view: ViewOptions::default(),
            quick_tools: QuickTools::default(),
            quick_preview: true,
            preview: PreviewSettings::default(),
            view_zoom_wheel: true,
            view_keys: ViewKeys::default(),
            header_menu: HeaderMenu::default(),
            network_locations: Vec::new(),

            cloud_bookmarks: Vec::new(),

            bucket_profiles: Vec::new(),

            object_cache_mib: 1024,

            object_cache_days: 7,

            network_add_collapsed: false,

            network_layout: NetworkLayout::default(),
            dashboard: Default::default(),

            hidden_clouds: Vec::new(),
            separate_extension: true,
            direct_folder: false,
            click_rename: false,
            language: String::new(),
            batch_folders: false,
            batch_files: false,
            terminal_lines: 2000,
            alternate_shell: false,
            terminal_close: Default::default(),
            terminal_cursor: Default::default(),
            terminal_blink: true,
            terminal_direct: true,
            delete_mode: DeleteMode::Recycle,
            delete_with_enter: false,
            allow_nonempty_without_prompt: false,
            ignored_update: String::new(),
            skip_delete_prompt: [false; 3],
            zip_save_mode: ZipSaveMode::default(),
            verify_copy: false,
            transfer_notifications: true,
            paste_content: 1,
            confirm_move: false,
            #[cfg(windows)]
            confirm_external_same_volume: true,
            tray_icon: true,
            close_to_tray: true,
            sidebar_right: false,
            show_capacity: true,
            shortcuts: Default::default(),
            backup: Default::default(),
            search: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct MacSettings {
    pub native_menu: bool,
    pub show_terminal: bool,
    pub title_path: bool,
    pub title_folder_icon: bool,
    pub file_icons: bool,
}

impl Default for MacSettings {
    fn default() -> Self {
        Self {
            native_menu: true,
            show_terminal: false,
            title_path: true,
            title_folder_icon: false,
            file_icons: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolPosition {
    #[default]
    Auto,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct ToolPositions {
    pub results: ToolPosition,
    pub terminal: ToolPosition,
    pub collection: ToolPosition,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct PreviewPaneSettings {
    // 预览目标只在当前窗口有效, 旧配置中的显示状态也不恢复
    #[serde(skip)]
    pub visible: bool,
    pub position: ToolPosition,
    pub width: u16,
    pub height: u16,
}

impl Default for PreviewPaneSettings {
    fn default() -> Self {
        Self {
            visible: false,
            position: ToolPosition::Auto,
            width: 360,
            height: 240,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Results,
    Collection,
    Terminal,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct ToolbarSettings {
    pub pinned_tools: std::collections::BTreeSet<String>,
    pub remote_mode_column: bool,
    pub show_columns: bool,
    pub show_tree: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tab_button_order: Vec<String>,
    pub order: Vec<String>,
    pub hidden: std::collections::BTreeSet<String>,
    pub left_labels: bool,
    pub right_labels: bool,
    pub large_icons: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_toolbar_icon_size"
    )]
    pub icon_size: Option<u16>,
    pub search_width: u16,
    pub separate_results: bool,
    pub results_visible: bool,
    pub results_right: Option<bool>,
    pub tool_positions: Option<ToolPositions>,
    pub tool_tab_order: Vec<ToolKind>,
    pub preview_pane: PreviewPaneSettings,
    pub tools_left_width: u16,
    pub results_width: u16,
    pub results_height: u16,
}

// 单个尺寸值超出范围或格式异常时沿用旧偏好, 避免整个会话回退到备份
fn deserialize_toolbar_icon_size<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u16>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Size {
        Pixels(u16),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Size::deserialize(deserializer)? {
        Size::Pixels(size) => Some(size),
        Size::Other(serde::de::IgnoredAny) => None,
    })
}

impl Default for ToolbarSettings {
    fn default() -> Self {
        Self {
            pinned_tools: Default::default(),
            remote_mode_column: false,
            show_columns: false,
            show_tree: false,
            tab_button_order: Vec::new(),
            order: Vec::new(),
            hidden: Default::default(),
            left_labels: false,
            right_labels: false,
            large_icons: true,
            icon_size: None,
            search_width: 320,
            separate_results: false,
            results_visible: false,
            results_right: None,
            tool_positions: None,
            tool_tab_order: Vec::new(),
            preview_pane: PreviewPaneSettings::default(),
            tools_left_width: 380,
            results_width: 380,
            results_height: 260,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabButton {
    Display,
    Columns,
    Tree,
}

impl TabButton {
    // 旧版标签栏从左到右的实际顺序, 隐藏按钮也保留位置
    pub const DEFAULT: [Self; 3] = [Self::Display, Self::Columns, Self::Tree];

    pub fn id(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Columns => "columns",
            Self::Tree => "tree",
        }
    }
}

impl ToolbarSettings {
    pub fn tab_buttons(&self) -> [TabButton; 3] {
        let mut buttons = TabButton::DEFAULT;
        // 仅采用第一次出现的有效标识, 缺项按默认顺序补齐
        buttons.sort_by_key(|button| {
            self.tab_button_order
                .iter()
                .position(|id| id == button.id())
                .unwrap_or(usize::MAX)
        });
        buttons
    }

    pub fn move_tab_button(&mut self, source: TabButton, target: TabButton) {
        let mut buttons = self.tab_buttons();
        let (Some(from), Some(to)) = (
            buttons.iter().position(|b| *b == source),
            buttons.iter().position(|b| *b == target),
        ) else {
            return;
        };
        if from < to {
            buttons[from..=to].rotate_left(1);
        } else if from > to {
            buttons[to..=from].rotate_right(1);
        } else {
            return;
        }
        self.tab_button_order = buttons.into_iter().map(|b| b.id().to_owned()).collect();
    }

    pub fn opt_in(id: &str) -> bool {
        matches!(id, "sidebar" | "command-palette" | "file-tags")
    }
    pub fn set_button(&mut self, id: &str, show: bool) {
        self.hidden.remove(id);
        match id {
            "columns" => self.show_columns = show,
            "tree" => self.show_tree = show,
            id if Self::opt_in(id) => {
                if show {
                    self.pinned_tools.insert(id.into());
                } else {
                    self.pinned_tools.remove(id);
                }
            }
            _ if !show => {
                self.hidden.insert(id.into());
            }
            _ => {}
        }
    }

    pub const ICON_SIZES: [u16; 5] = [16, 20, 24, 28, 32];

    pub fn icon_size(&self) -> u16 {
        self.icon_size
            .filter(|size| Self::ICON_SIZES.contains(size))
            .unwrap_or(if self.large_icons { 20 } else { 16 })
    }

    pub fn set_icon_size(&mut self, size: u16) {
        if Self::ICON_SIZES.contains(&size) {
            // 保留旧版能读懂的近似尺寸, 回退版本时不丢失大小偏好
            self.large_icons = size > 16;
            self.icon_size = Some(size);
        }
    }

    pub fn positions(&self) -> ToolPositions {
        // 旧会话共用一个位置, 首次调整时把它作为三个工具各自的初始值
        let old = match self.results_right {
            None => ToolPosition::Auto,
            Some(true) => ToolPosition::Right,
            Some(false) => ToolPosition::Bottom,
        };
        self.tool_positions.unwrap_or(ToolPositions {
            results: old,
            terminal: old,
            collection: old,
        })
    }
}

#[test]
fn preview_pane_layout_is_independent_of_legacy_tool_positions() {
    let mut toolbar: ToolbarSettings =
        serde_json::from_str(r#"{"results_right":true,"separate_results":true}"#).unwrap();
    assert_eq!(toolbar.positions().results, ToolPosition::Right);
    assert!(!toolbar.preview_pane.visible);
    assert_eq!(toolbar.preview_pane.position, ToolPosition::Auto);
    assert_eq!(toolbar.preview_pane.width, 360);
    assert_eq!(toolbar.preview_pane.height, 240);

    toolbar.preview_pane = PreviewPaneSettings {
        visible: true,
        position: ToolPosition::Bottom,
        width: 420,
        height: 280,
    };
    let saved = serde_json::to_string(&toolbar).unwrap();
    let restored: ToolbarSettings = serde_json::from_str(&saved).unwrap();
    toolbar.preview_pane.visible = false;
    assert_eq!(restored, toolbar);
    let legacy: PreviewPaneSettings =
        serde_json::from_str(r#"{"visible":true,"width":420}"#).unwrap();
    assert!(!legacy.visible);
    assert_eq!(legacy.width, 420);
}

#[test]
fn toolbar_icon_sizes_respect_legacy_and_unknown_values() {
    use serde::de::value::{Error, I64Deserializer};

    for (raw, expected) in [(-1, None), (28, Some(28)), (65536, None)] {
        assert_eq!(
            deserialize_toolbar_icon_size(I64Deserializer::<Error>::new(raw)).unwrap(),
            expected,
        );
    }
    let mut toolbar = ToolbarSettings::default();
    assert_eq!(toolbar.icon_size(), 20);
    toolbar.large_icons = false;
    assert_eq!(toolbar.icon_size(), 16);
    for size in [16, 20, 24, 28, 32] {
        toolbar.set_icon_size(size);
        assert_eq!(toolbar.icon_size(), size);
        assert_eq!(toolbar.large_icons, size > 16);
    }
    toolbar.set_icon_size(17);
    assert_eq!(toolbar.icon_size(), 32);
    toolbar.icon_size = Some(u16::MAX);
    assert_eq!(toolbar.icon_size(), 20);
    toolbar.large_icons = false;
    assert_eq!(toolbar.icon_size(), 16);
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RenamePolicy {
    #[default]
    Reject,
    RemoveUnsupported,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

/// 仅横排使用, last 是本次保存的面板内标签索引
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct LineGroup {
    pub last: usize,
    pub pinned: bool,
    pub folded: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct PaneState {
    pub tree_default: bool,
    pub collapsed_groups: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub line_groups: std::collections::BTreeMap<String, LineGroup>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub tree_pins: std::collections::BTreeSet<String>,
    // 会话只存最近成员的位置, 组名由同一份标签快照还原, 未分组页也无需空键
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_last: Vec<usize>,
    pub tabs: Vec<TabState>,
    pub current: usize,
    pub columns: [f32; 4],
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Workspaces {
    pub saved: Vec<NamedWorkspace>,
    pub previous: Option<WorkspaceLayout>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct NamedWorkspace {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shortcut: String,
    pub layout: WorkspaceLayout,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WorkspaceLayout {
    pub panes: [PaneState; 2],
    pub active: usize,
    pub dual: bool,
    pub stacked: bool,
    pub split: f32,
    pub stacked_split: f32,
}

impl Workspaces {
    pub fn validate_name(&self, name: &str, editing: Option<usize>) -> Result<(), &'static str> {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err(crate::tr("请输入工作区名称"));
        }
        if name.chars().count() > 48 {
            return Err(crate::tr("名称最多 48 个字符"));
        }
        let key = name.trim().to_lowercase();
        if self
            .saved
            .iter()
            .enumerate()
            .any(|(i, s)| Some(i) != editing && s.name.to_lowercase() == key)
        {
            return Err(crate::tr("已有同名工作区"));
        }
        Ok(())
    }
    pub fn switch(
        &mut self,
        index: Option<usize>,
        current: WorkspaceLayout,
    ) -> Option<WorkspaceLayout> {
        let target = match index {
            Some(i) => self.saved.get(i)?.layout.clone(),
            None => self.previous.take()?,
        };
        self.previous = Some(current);
        Some(target)
    }
}

impl Default for PaneState {
    fn default() -> Self {
        Self {
            tree_default: false,
            tabs: Vec::new(),
            current: 0,
            columns: DEFAULT_COLUMNS,
            collapsed_groups: Default::default(),
            line_groups: Default::default(),
            tree_pins: Default::default(),
            group_last: Default::default(),
        }
    }
}

impl PaneState {
    pub fn prepare(mut self, home: &Path) -> Self {
        if self.tabs.is_empty() {
            self.tabs.push(TabState {
                path: home.to_owned(),
                ..TabState::default()
            });
        }
        for tab in &mut self.tabs {
            if tab
                .locked_path
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
            {
                tab.locked_path = None;
            }
            if !tab.path.is_absolute() && !crate::is_virtual_location(&tab.path) {
                tab.path = home.to_owned();
            }
        }
        self.current = self.current.min(self.tabs.len() - 1);
        let sum: f32 = self.columns.iter().sum();
        self.columns = if self
            .columns
            .iter()
            .all(|value| value.is_finite() && *value >= 0.)
            && sum > 0.
        {
            self.columns.map(|value| value / sum)
        } else {
            DEFAULT_COLUMNS
        };
        self
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabClose {
    Always,
    #[default]
    Hover,
    Never,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabOutlines {
    All,
    #[default]
    Selected,
    Off,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabColor {
    #[default]
    Default,
    Red,
    Orange,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct FileMark {
    #[serde(with = "native_path")]
    pub path: PathBuf,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub color: TabColor,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupPosition {
    Start,
    #[default]
    Free,
    End,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct TabGroup {
    #[serde(default)]
    pub position: GroupPosition,
    #[serde(default)]
    pub color: TabColor,
    pub name: String,
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub current: usize,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct TabState {
    /// 共享编号加来源标记, 与面板内临时 ID 和显示顺序无关
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_pair: Option<(u64, bool)>,
    /// None 跟随所属面板,显式选择跟随标签页跨栏移动.展开路径只驻留在当前会话.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_override: Option<bool>,
    /// 只在所属组内有效, 同一目录打开多次也能区分对应的快照
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_member: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(with = "native_path")]
    pub path: PathBuf,
    #[serde(default)]
    pub sort: Sort,
    #[serde(default)]
    pub locked: bool,
    #[serde(
        default,
        with = "native_path::optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub locked_path: Option<PathBuf>,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub color: TabColor,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Favorite {
    #[serde(with = "native_path")]
    pub path: PathBuf,
    pub name: String,
    #[serde(default)]
    pub file: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub struct FavoriteList(Vec<Favorite>);

impl FavoriteList {
    pub fn items(&self) -> &[Favorite] {
        &self.0
    }

    pub fn add(&mut self, path: PathBuf, name: String) -> bool {
        self.add_target(path, name, false)
    }

    pub fn add_target(&mut self, path: PathBuf, name: String, file: bool) -> bool {
        if self.0.iter().any(|item| item.path == path) {
            return false;
        }
        self.0.push(Favorite { path, name, file });
        true
    }

    pub fn extend_targets(
        &mut self,
        targets: impl IntoIterator<Item = (PathBuf, String, bool)>,
    ) -> bool {
        let mut known: std::collections::HashSet<_> =
            self.0.iter().map(|item| item.path.clone()).collect();
        let start = self.0.len();
        for (path, name, file) in targets {
            if known.insert(path.clone()) {
                self.0.push(Favorite { path, name, file });
            }
        }
        self.0.len() != start
    }

    pub fn rename(&mut self, path: &Path, name: String) -> bool {
        let Some(item) = self.0.iter_mut().find(|item| item.path == path) else {
            return false;
        };
        let name = name.trim();
        if name.is_empty() || item.name == name {
            return false;
        }
        item.name = name.into();
        true
    }

    pub fn move_to(&mut self, path: &Path, target: &Path) -> bool {
        let index = |p: &Path| self.0.iter().position(|f| f.path == p);
        let (Some(a), Some(b)) = (index(path), index(target)) else {
            return false;
        };
        if a == b {
            return false;
        }
        let item = self.0.remove(a);
        self.0.insert(b, item);
        true
    }

    pub fn shift(&mut self, path: &Path, direction: isize) -> bool {
        let Some(current) = self.0.iter().position(|item| item.path == path) else {
            return false;
        };
        let Some(next) = current
            .checked_add_signed(direction)
            .filter(|&index| index < self.0.len())
        else {
            return false;
        };
        self.0.swap(current, next);
        true
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let old = self.0.len();
        self.0.retain(|item| item.path != path);
        self.0.len() != old
    }
}

mod opening;
pub use opening::*;
mod folders;
pub use folders::*;
mod sidebar;
pub use sidebar::*;
mod dashboard;
pub use dashboard::*;
mod native_path {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize, Serialize)]
    #[serde(untagged)]
    enum NativePath {
        Text(String),
        #[cfg(unix)]
        Unix {
            unix: Vec<u8>,
        },
        #[cfg(windows)]
        Windows {
            windows: Vec<u16>,
        },
    }

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(text) = path.to_str() {
            return serializer.serialize_str(text);
        }
        #[cfg(unix)]
        let raw = {
            use std::os::unix::ffi::OsStrExt;
            NativePath::Unix {
                unix: path.as_os_str().as_bytes().to_vec(),
            }
        };
        #[cfg(windows)]
        let raw = {
            use std::os::windows::ffi::OsStrExt;
            NativePath::Windows {
                windows: path.as_os_str().encode_wide().collect(),
            }
        };
        raw.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        Ok(match NativePath::deserialize(deserializer)? {
            NativePath::Text(text) => text.into(),
            #[cfg(unix)]
            NativePath::Unix { unix } => {
                use std::os::unix::ffi::OsStringExt;
                std::ffi::OsString::from_vec(unix).into()
            }
            #[cfg(windows)]
            NativePath::Windows { windows } => {
                use std::os::windows::ffi::OsStringExt;
                std::ffi::OsString::from_wide(&windows).into()
            }
        })
    }

    pub mod optional {
        use super::*;

        #[derive(Serialize)]
        struct Borrowed<'a>(#[serde(serialize_with = "super::serialize")] &'a Path);

        #[derive(Deserialize)]
        struct Owned(#[serde(deserialize_with = "super::deserialize")] PathBuf);

        pub fn serialize<S: Serializer>(
            path: &Option<PathBuf>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            path.as_deref().map(Borrowed).serialize(serializer)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<PathBuf>, D::Error> {
            Ok(Option::<Owned>::deserialize(deserializer)?.map(|path| path.0))
        }
    }
}

#[test]
fn legacy_layout_and_update_defaults() {
    let view: ViewOptions = serde_json::from_str("{}").unwrap();
    let home: DashboardPreferences = serde_json::from_str("{}").unwrap();
    assert!(view.check_updates);
    assert!(!view.auto_install && !view.computer_exclusive && !home.exclusive);
    let custom: ViewOptions =
        serde_json::from_str(r#"{"auto_install":true,"computer_exclusive":true}"#).unwrap();
    assert!(custom.auto_install && custom.computer_exclusive);
    assert_eq!(
        serde_json::from_slice::<ViewOptions>(&serde_json::to_vec(&custom).unwrap()).unwrap(),
        custom
    );
}

#[test]
fn click_rename_defaults_off_and_survives_restart() {
    let mut prefs: DesktopPreferences = serde_json::from_str("{}").unwrap();
    assert!(!prefs.click_rename);
    prefs.click_rename = true;
    let json = serde_json::to_string(&prefs).unwrap();
    assert!(
        serde_json::from_str::<DesktopPreferences>(&json)
            .unwrap()
            .click_rename
    );
}

#[test]
fn delete_with_enter_is_opt_in_and_survives_restart() {
    let mut prefs: DesktopPreferences = serde_json::from_str("{}").unwrap();
    assert!(!prefs.delete_with_enter);
    prefs.delete_with_enter = true;
    let saved = serde_json::to_vec(&prefs).unwrap();
    assert!(
        serde_json::from_slice::<DesktopPreferences>(&saved)
            .unwrap()
            .delete_with_enter
    );
}

#[test]
fn drop_favorites_preserves_names_order_and_file_kind() {
    let mut list = FavoriteList::default();
    list.add("saved".into(), "custom".into());
    let batch = || {
        [
            ("saved".into(), "folder".into(), false),
            ("doc.txt".into(), "doc".into(), true),
            ("sub".into(), "sub".into(), false),
            ("doc.txt".into(), "copy".into(), true),
        ]
    };
    assert!(list.extend_targets(batch()));
    assert!(!list.extend_targets(batch()));
    assert_eq!(
        list.items()
            .iter()
            .map(|v| (v.name.as_str(), v.file))
            .collect::<Vec<_>>(),
        [("custom", false), ("doc", true), ("sub", false)]
    );
}
