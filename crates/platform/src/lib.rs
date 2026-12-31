use std::{
    fs::Metadata,
    io,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod menu_templates;
#[cfg(windows)]
pub use menu_templates::{archive_template, show_shell_command};
mod file_ops;
pub use file_ops::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Applications,
    Volume,
}

#[derive(PartialEq, Eq)]
pub struct Place {
    pub drive_kind: Option<DriveKind>,
    pub volume_name: Option<String>,
    pub kind: PlaceKind,
    pub path: PathBuf,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct CloudRoot {
    pub path: PathBuf,
    pub provider: String,
    pub registration: String,
}

/// 设备 ID 仅用于与本次系统枚举核对, 不作为路径或会话数据
#[cfg(windows)]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PortableDevice {
    pub id: String,
    pub name: String,
}

/// 便携设备的逻辑对象. id 只能交回同一设备接口, name 仅供显示, 两者均非文件系统路径.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableEntry {
    pub id: String,
    pub name: String,
    /// 无法可靠定位的设备项目只作展示, 不允许导航或另存.
    pub available: bool,
    pub folder: bool,
    pub bytes: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
    pub capacity: Option<u64>,
    pub free: Option<u64>,
}

#[derive(Clone, Copy)]
pub struct VolumeSpace {
    pub available: u64,
    pub total: u64,
}

/// 仅用于搜索调度和配置建议. 不支持查询的设备保持未知, 不按盘符推断介质
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchStorage {
    pub rotational: Option<bool>,
    /// 同一物理设备的分区共用编号. 仅供本次调度使用, 不可作为持久标识
    pub physical_disk: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DriveKind {
    Fixed,
    Removable,
    Optical,
    Other,
    Network,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskProgress {
    #[default]
    Clear,
    Busy,
    Normal(u8),
    Paused(u8),
    Failed,
}

#[cfg(windows)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum UnlockHint {
    Locked,
    CheckAccess,
    #[default]
    None,
}
#[cfg(windows)]
pub struct DriveInfo {
    pub unlock: UnlockHint,
    pub usb: Option<String>,
    pub kind: DriveKind,
    pub label: String,
    pub file_system: String,
    pub space: Option<VolumeSpace>,
}

// 将回退策略纳入缓存键, 切换图标来源后不能沿用旧的系统占位图
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewImage {
    SystemIcon,
    ThumbnailOnly,
    ThumbnailOrSystemIcon,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FileIconKind {
    #[cfg(windows)]
    Program(PathBuf),
    #[cfg(windows)]
    MenuExtension(PinnedHandler),
    /// 原生级联按显示名缓存图标. Registered 的序号只在一次弹窗内有效
    #[cfg(windows)]
    MenuBranch(String),
    Preview {
        path: PathBuf,
        modified: Option<std::time::SystemTime>,
        bytes: Option<u64>,
        pixels: u32,
        image: PreviewImage,
    },
    Folder,
    File(Option<std::ffi::OsString>),
    #[cfg(target_os = "macos")]
    Path(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewAccess {
    Local,
    Network,
    Placeholder,
    Link,
    Unavailable,
}
impl PreviewAccess {
    pub fn readable(self) -> bool {
        matches!(self, Self::Local | Self::Network)
    }
}

pub const LARGE_IMAGE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
pub enum LargeImageFormat {
    Jpeg,
    Png,
    Bmp,
}

pub struct PreviewBitmap {
    pub source: (u32, u32),
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub enum FileDialog {
    OpenWith,
    Properties,
}

/// 像素准备放在后台, 回到窗口线程核对选中项后才发布到系统剪贴板.
#[cfg(windows)]
pub trait PreparedBitmap: Send {
    fn publish(self: Box<Self>, owner: std::num::NonZeroIsize) -> io::Result<()>;
}

#[derive(Clone, Copy)]
pub enum MediaControl {
    Toggle,
    Pause,
    Seek(f64),
    Volume(f64),
}

pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub bitrate: u32,
    pub cover: Option<PreviewBitmap>,
}
#[derive(Clone, Copy, PartialEq)]
pub struct PlaybackState {
    pub playing: bool,
    pub ready: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: f64,
    pub seekable: bool,
}
pub trait PdfPreview {
    fn count(&self) -> u32;
    /// source 是原始页面的逻辑尺寸 (96 DPI), 与本次渲染分辨率无关.
    fn page(&self, index: u32, edge: u32) -> Option<PreviewBitmap>;
}

pub const PDF_MAX_EDGE: u32 = 2048;

/// 预览目标为物理像素. 共享失败后本次会话使用小尺寸位图
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoTarget {
    pub width: u32,
    pub height: u32,
    pub shared: bool,
}

pub enum VideoFrame {
    Bitmap(PreviewBitmap),
    #[cfg(windows)]
    Texture {
        handle: std::sync::Arc<std::os::windows::io::OwnedHandle>,
        size: (u32, u32),
        source: (u32, u32),
        id: u64,
    },
}

pub trait Playback {
    fn video_frame(&mut self, _target: VideoTarget) -> std::io::Result<Option<VideoFrame>> {
        self.frame().map(|image| image.map(VideoFrame::Bitmap))
    }
    fn frame(&mut self) -> std::io::Result<Option<PreviewBitmap>> {
        Ok(None)
    }
    fn control(&mut self, control: MediaControl) -> std::io::Result<()>;
    fn state(&mut self) -> std::io::Result<PlaybackState>;
}

pub struct FileIcon {
    pub size: u32,
    pub bgra: Vec<u8>,
}

#[cfg(target_os = "macos")]
pub enum MacWindowAction {
    InstallPin(Box<dyn Fn()>),
    CheckCaption { dark: bool, pinned: bool },
    IsVisible,
    RestoreFromDock,
    Pin(bool),
    Hide,
}
#[cfg(target_os = "macos")]
pub enum MacStatusAction {
    Restore,
    Quit,
}
#[cfg(target_os = "macos")]
pub trait MacPreviewView {
    /// GPUI 布局坐标以内容区左上角为原点, 单位为逻辑点.
    fn place(&self, x: f64, y: f64, width: f64, height: f64, hidden: bool);
}

#[cfg(target_os = "macos")]
pub trait MacStatusItem {
    fn visible(&self) -> bool;
}

#[cfg(target_os = "macos")]
pub type MacMenuProvider = std::rc::Rc<dyn Fn(usize) -> Option<PathBuf>>;

#[cfg(target_os = "macos")]
pub type MacSubmenuLoader = std::rc::Rc<dyn Fn() -> Vec<(usize, String)>>;

#[cfg(target_os = "macos")]
pub enum MacMenuItem {
    Separator,
    Command {
        system: bool,
        id: usize,
        title: String,
        enabled: bool,
    },
    Submenu {
        system: bool,
        title: String,
        items: Vec<(usize, String)>,
    },
    // 只在本次 AppKit 菜单追踪期间按需构造, 不持有窗口或 GPUI 实体
    ApplicationSubmenu {
        title: String,
        load: MacSubmenuLoader,
    },
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarIcon {
    Application,
    SystemFolder,
    XfmFolder,
    XfmDisk,
}

#[cfg(windows)]
pub struct MaximizedDrag {
    pub horizontal_fraction: f32,
    pub caption_y: f32,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub enum ShellMenuAction {
    Unconfirmed,
    Copy,
    Reveal,
    Background(BackgroundAction),
    Cut,
    Dismissed,
    Invoked,
    Properties,
    CopyPaths,
    CopyNames,
    Collect,
    CreateFolders,
    CreateFile,
    BatchRename,
    TogglePin,
    FileColor,
    OpenDirectory,
    Rename,
    Delete { permanent: bool },
    Favorite,
    OpenTerminal(TerminalKind),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub enum BackgroundAction {
    Name,
    Size,
    Kind,
    Modified,
    Ascending,
    Descending,
    Hidden,
    Scrollbar,
    Sidebar,
}

#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShellLabel {
    pub name: String,
    pub submenu: bool,
}

#[cfg(windows)]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ShellRow {
    /// 仅来自隔离宿主核对过的扩展. 没有来源的行仍由完整菜单处理
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<u64>,
    pub id: u32,
    pub label: String,
    pub verb: String,
    pub submenu: bool,
    pub enabled: bool,
    pub checked: bool,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PinnedHandler {
    // 仅为本次弹窗区分不同的固定子菜单, 不是注册表值或命令编号
    Registered(u16),
    Bandizip,
    SevenZip,
    WinRar,
    SendTo,
}

// 只允许单个可显示的注册项名称. 不接受路径, CLSID, 控制字符或省略号命令
#[cfg(windows)]
pub fn registered_menu_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.trim() == name
        && name.chars().any(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " .-_+()".contains(c))
        && !name.ends_with('.')
        && !(name.len() == 36 && name.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
}

#[cfg(windows)]
impl PinnedHandler {
    /// 只识别具名的候选来源, 命令仍需以本次实际菜单唯一匹配
    /// 通用压缩模板没有记录来源, 文件名和目标格式都不能标识处理器
    pub fn for_label(label: &str) -> Option<Self> {
        let key = menu_label_key(label);
        // 引号中的品牌可能只是目标文件名. 无法区分时保留普通菜单路径
        if key.contains([
            '"', '\\', '/', '\u{201c}', '\u{201d}', '\u{300c}', '\u{300d}',
        ]) {
            return None;
        }
        let named = |name: &str| {
            key.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '.' | '_'))
                .any(|word| word == name)
        };
        if matches!(key.as_str(), "send to" | "发送到" | "傳送到" | "送る") {
            return Some(Self::SendTo);
        }
        match (named("bandizip"), named("7-zip"), named("winrar")) {
            (true, false, false) => Some(Self::Bandizip),
            (false, true, false) => Some(Self::SevenZip),
            (false, false, true) => Some(Self::WinRar),
            _ => None,
        }
    }
}

#[cfg(windows)]
pub const SHELL_READING: u32 = u32::MAX - 1;

#[cfg(windows)]
pub struct ShellBridge {
    /// 0 表示在完整菜单里核对已加载的提供者, 非零是需在本次选区重验的本机提示
    pub origin: Option<u64>,
    /// 请求已固定程序的原生级联, 不能用经典扩展的平铺命令代替
    pub cascade: Option<String>,
    pub priority: Option<PinnedHandler>,
    pub rows: Box<dyn Fn(u32, Vec<ShellRow>) -> bool + Send>,
    pub choice: std::sync::mpsc::Receiver<u32>,
}

#[cfg(windows)]
pub struct ShellInteraction {
    pub extended: bool,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    // None 仅用于用户显式请求的系统弹窗.
    pub bridge: Option<ShellBridge>,
}

#[cfg(windows)]
pub struct ClipboardFiles {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
    pub sequence: u32,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuFinding {
    Normal,
    Cold,
    Slow,
    TimedOut,
    Failed,
    Uncertain,
}

#[cfg(windows)]
pub struct MenuExtension {
    pub id: String,
    pub name: String,
    pub commands: Vec<String>,
    pub finding: MenuFinding,
    pub impact_ms: Option<u32>,
}

#[cfg(windows)]
#[derive(Default)]
pub struct MenuReport {
    pub extensions: Vec<MenuExtension>,
    pub first_ms: Option<u32>,
    pub warm_ms: Option<u32>,
    pub incomplete: bool,
}

pub trait Console {
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()>;
    fn exit_code(&self) -> io::Result<Option<u32>>;
}

pub struct ConsoleSession {
    pub control: Box<dyn Console>,
    pub input: Box<dyn io::Write + Send>,
    pub output: Box<dyn io::Read + Send>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub enum TerminalKind {
    #[cfg(windows)]
    Cmd,
    #[cfg(windows)]
    PowerShell,
    #[cfg(target_os = "macos")]
    Zsh,
    #[cfg(target_os = "macos")]
    Bash,
}

#[cfg(windows)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
#[derive(Default)]
pub struct ShellMenuOptions {
    pub can_reveal: bool,
    pub all_pinned: bool,
    pub checked: Vec<BackgroundAction>,
    pub open_directory_in_pane: bool,
    pub can_favorite: bool,
    pub show_terminals: bool,
    pub dark_theme: Option<bool>,
    #[cfg_attr(windows, serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub blocked: Vec<String>,
    pub hidden_labels: Vec<String>,
}

#[cfg(windows)]
pub fn shell_caption(label: &str) -> String {
    let mut text = label
        .split('\t')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    // 去掉 Shell 的 (&X) 助记符, 保留合法名称中的括号,双 & 和省略号.
    if let Some(i) = text.rfind("(&")
        && let Some(tail) = text.get(i + 2..)
        && tail
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && tail.as_bytes().get(1) == Some(&b')')
    {
        text.replace_range(i..i + 4, "");
    }
    text.replace("&&", "\0")
        .replace('&', "")
        .replace('\0', "&")
        .trim()
        .to_owned()
}

pub fn menu_label_key(label: &str) -> String {
    let label = label.split('\t').next().unwrap_or(label).trim();
    let display = label.replace('&', "");
    #[cfg(windows)]
    if let Some(template) = archive_template(&display) {
        return template.to_owned();
    }
    let display = display.trim_end_matches(['…', '.']);
    let without_mnemonic = display.rsplit_once('(').and_then(|(title, tail)| {
        let key = tail.strip_suffix(')')?;
        (key.chars().count() == 1 && key.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            .then_some(title)
    });
    without_mnemonic.unwrap_or(display).trim().to_lowercase()
}

#[cfg(windows)]
pub type ReceiveDrop = Box<dyn Fn(i32, i32, DropEvent) -> bool>;
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropKind {
    Paths,
    Device,
    Virtual,
}
#[cfg(windows)]
pub const PORTABLE_MAX_DEPTH: usize = 96;
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropFailure {
    Invalid,
    Depth,
    Limit,
    Timeout,
    Storage,
}
#[cfg(windows)]
pub enum DropEvent {
    Leave(DropKind),
    Rejected(DropKind, DropFailure),
    Hover(DropKind),
    Drop(DropFiles),
}
#[cfg(windows)]
impl DropEvent {
    pub fn kind(&self) -> DropKind {
        match self {
            Self::Leave(kind) | Self::Hover(kind) | Self::Rejected(kind, _) => *kind,
            Self::Drop(DropFiles::Paths(_)) => DropKind::Paths,
            Self::Drop(DropFiles::Device(_)) => DropKind::Device,
            Self::Drop(DropFiles::Virtual(_)) => DropKind::Virtual,
        }
    }
}
#[cfg(windows)]
pub enum PasteData {
    Files(ClipboardFiles),
    Device(ShellRequest),
    Virtual(std::sync::Arc<dyn ExportFiles>),
    /// 仅接收本地路径的目标不请求虚拟文件内容.
    VirtualAvailable,
    Text(String),
    Image(Vec<u8>, &'static str),
    Empty,
}
#[cfg(windows)]
pub enum DropFiles {
    Paths(Vec<PathBuf>),
    Device(ShellRequest),
    Virtual(std::sync::Arc<dyn ExportFiles>),
}
#[cfg(windows)]
pub type ShellRequest = Box<dyn FnOnce() -> io::Result<ShellSelection> + Send>;
#[cfg(windows)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ShellSelection {
    pub device: String,
    pub parents: Vec<ShellName>,
    pub items: Vec<ShellName>,
}
#[cfg(windows)]
#[derive(PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShellName {
    pub names: Vec<String>,
    pub folder: bool,
    pub bytes: Option<u64>,
}
#[derive(Clone)]
pub struct ExportItem {
    pub relative: String,
    pub entry: PortableEntry,
}
#[cfg(windows)]
pub struct StagedFiles {
    pub paths: Vec<PathBuf>,
    pub lease: Box<dyn Send + Sync>,
}
#[cfg(windows)]
impl std::fmt::Debug for StagedFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StagedFiles")
    }
}
#[cfg(target_os = "macos")]
pub type MacReceived = std::sync::Arc<dyn Fn(io::Result<PathBuf>) + Send + Sync>;
#[cfg(target_os = "macos")]
pub type MacIncoming = Box<dyn FnOnce(&Path, MacReceived) -> io::Result<usize>>;
#[cfg(target_os = "macos")]
pub type PromiseWriter = dyn Fn(&Path) -> io::Result<()> + Send + Sync;

#[cfg(target_os = "macos")]
pub struct MacPromise {
    pub name: String,
    pub folder: bool,
    /// 接收方请求后在 AppKit 的后台队列执行, 目标由接收方指定.
    pub write: Box<PromiseWriter>,
}

pub trait ExportFiles: Send + Sync {
    fn device_items(&self) -> Option<(&str, &str, &str, &[PortableEntry])> {
        None
    }
    fn compatibility(&self) -> bool {
        false
    }
    #[cfg(windows)]
    fn stage(&self, _items: &[ExportItem]) -> io::Result<StagedFiles> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn manifest(&self) -> io::Result<Vec<ExportItem>>;
    fn stream(
        &self,
        item: &PortableEntry,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        out: &mut (dyn io::Write + Send),
    ) -> io::Result<()>;
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FolderMode {
    #[default]
    Off,
    Menu,
    Default,
    Except,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Integration {
    pub win_e: bool,
    /// 旧版用 --this-pc 注册的 Win+E, 用户确认后原位升级
    pub win_e_legacy: bool,
    pub folders: FolderMode,
    pub computer: bool,
    pub login: bool,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SummonKey {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: u8,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExternalTarget {
    Folder(PathBuf),
    #[cfg(windows)]
    Computer,
    #[cfg(windows)]
    WinE,
    Navigate(PathBuf),
    Tab(PathBuf),
    Home,
    #[cfg(windows)]
    Drives,
    Trash,
    Reveal(PathBuf),
}

#[cfg(windows)]
impl ExternalTarget {
    pub fn explicit_path(&self) -> bool {
        matches!(self, Self::Navigate(_) | Self::Tab(_) | Self::Reveal(_))
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderHandler {
    pub app: PathBuf,
    pub installed: bool,
}

#[cfg(target_os = "macos")]
impl FolderHandler {
    pub fn xfm(&self) -> bool {
        self.app == Path::new("/Applications/XFM.app")
    }
    pub fn finder(&self) -> bool {
        self.app == Path::new("/System/Library/CoreServices/Finder.app")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinItem {
    pub folder: bool,
    pub item: std::path::PathBuf,
    pub original: std::path::PathBuf,
    pub bytes: u64,
    pub deleted: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudStatus {
    OnlineOnly,
    Synced,
    Pinned,
    NotSynced,
    Partial,
}

#[cfg(windows)]
pub struct MenuInput {
    pub path: PathBuf,
    pub directory: bool,
    pub modified: Option<std::time::SystemTime>,
    pub created: Option<std::time::SystemTime>,
    pub size: Option<u64>,
}

#[cfg(windows)]
pub struct MenuRecommendation {
    pub recommended: bool,
    pub name: String,
    // Shell 可能只给出关联名称, 无法安全绑定为独立程序
    pub path: Option<PathBuf>,
}

pub trait Platform: Send + Sync {
    /// 系统内存不足时暂停可选预读并释放空闲资源, 无压力信号的平台沿用正常策略
    fn is_memory_low(&self) -> bool {
        false
    }

    #[cfg(windows)]
    fn recommended_menu_programs(&self, _extension: &str) -> io::Result<Vec<MenuRecommendation>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn registered_menu_extensions(&self) -> Vec<PinnedHandler> {
        Vec::new()
    }
    #[cfg(windows)]
    fn installed_menu_programs(&self, _open_with: bool) -> Vec<PathBuf> {
        Vec::new()
    }
    #[cfg(windows)]
    fn bind_menu_program(&self, _path: &Path) -> io::Result<(PathBuf, String)> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn launch_menu_program(
        &self,
        _program: &Path,
        _digest: &str,
        _args: &[std::ffi::OsString],
        _items: &[MenuInput],
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn computer_action(
        &self,
        _owner: std::num::NonZeroIsize,
        _action: ComputerAction,
    ) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn bucket_key(&self, _id: &str) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn set_bucket_key(&self, _id: &str, _data: Option<&[u8]>) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn cloud_status(&self, _path: &Path) -> Option<CloudStatus> {
        None
    }
    fn server_shares(&self, _host: &str) -> std::io::Result<Vec<std::path::PathBuf>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn bin_items(&self) -> std::io::Result<Vec<BinItem>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn restore_bin(
        &self,
        _items: &[BinItem],
        _stop: &std::sync::atomic::AtomicBool,
    ) -> (usize, std::io::Result<()>) {
        (0, Err(std::io::ErrorKind::Unsupported.into()))
    }
    fn erase_bin(&self, _items: &[BinItem]) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn system_bin(&self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn pdf_text(&self, _path: &Path, _cancel: &std::sync::atomic::AtomicBool) -> Option<String> {
        None
    }
    #[cfg(target_os = "macos")]
    fn folder_handler(&self, _change: Option<(FolderHandler, bool)>) -> io::Result<FolderHandler> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(target_os = "macos")]
    fn external_target(&self, _url: &str) -> io::Result<ExternalTarget> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn integration(&self, _change: Option<(Integration, Integration)>) -> io::Result<Integration> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn create_shortcuts(
        &self,
        _paths: &[std::path::PathBuf],
        _parent: &Path,
    ) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn tab_window_ready(&self, _handle: std::num::NonZeroIsize) {}
    #[cfg(target_os = "macos")]
    fn mac_tab_ready(&self) {}
    #[cfg(target_os = "macos")]
    fn mac_transfer_notice(&self, _warning: bool) {}
    fn detach_tab(&self, _path: &Path, _state: Vec<u8>) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn usb_token(&self, _root: &Path) -> Option<String> {
        None
    }
    fn open_with_program(
        &self,
        _program: &Path,
        _stamp: FileStamp,
        _paths: &[PathBuf],
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn unlock_drive(&self, _root: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn eject_usb(&self, _root: &Path, _token: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn taskbar_progress(&self, _hwnd: std::num::NonZeroIsize, _value: TaskProgress) {}
    #[cfg(windows)]
    fn drive_info(&self, root: &Path) -> DriveInfo {
        DriveInfo {
            unlock: UnlockHint::None,
            usb: None,
            kind: DriveKind::Other,
            label: String::new(),
            file_system: String::new(),
            space: self.volume_space(root),
        }
    }
    #[cfg(windows)]
    fn map_network_drive(
        &self,
        _owner: std::num::NonZeroIsize,
        _share: &str,
        _drive: Option<char>,
        _persist: bool,
    ) -> io::Result<bool> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn drive_roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    #[cfg(windows)]
    fn receive_folders(
        &self,
        _handle: std::num::NonZeroIsize,
        _receive: Box<dyn Fn(ExternalTarget) -> bool>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn summon_key(
        &self,
        _handle: std::num::NonZeroIsize,
        _key: Option<SummonKey>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn places(&self) -> Vec<Place>;

    fn cloud_roots(&self) -> io::Result<Vec<CloudRoot>> {
        Ok(Vec::new())
    }

    fn cloud_identity(&self, _path: &Path) -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn explore_directory(&self, _path: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn device_epoch(&self) -> usize {
        0
    }
    #[cfg(windows)]
    fn portable_devices(&self) -> io::Result<Vec<PortableDevice>> {
        Ok(Vec::new())
    }
    /// None 指设备根. 每次只列出直属对象, 不递归或自动下载.
    #[cfg(windows)]
    fn portable_children(
        &self,
        _device: &str,
        _parent: Option<&str>,
        _cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> io::Result<Vec<PortableEntry>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn open_portable_device(&self, _id: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn ui_language(&self) -> String {
        String::new()
    }

    /// 只查询系统的挂载表, 不访问盘内文件或刷新网络盘统计
    fn mount_points(&self) -> Option<Vec<PathBuf>> {
        None
    }
    /// 缓存命中也必须具有当前目录的列举权限
    fn can_list_directory(&self, path: &Path) -> bool {
        std::fs::read_dir(path).is_ok()
    }
    /// 普通目录名称缓存命中时按需核对末段拼写.只有实际名称不同才返回替换值.
    fn corrected_search_name(&self, _path: &Path) -> io::Result<Option<std::ffi::OsString>> {
        Ok(None)
    }
    fn search_volume(&self, _root: &Path) -> Option<String> {
        None
    }
    /// 递归搜索不得隐式跨越的挂载点, 独立搜索根仍可显式选取
    fn search_boundaries(&self) -> io::Result<std::collections::HashSet<PathBuf>> {
        Ok(Default::default())
    }
    /// 映射盘对应的共享路径. 仅供后台线程核对映射, 不作为文件操作路径
    fn mapped_share(&self, _root: &Path) -> Option<String> {
        None
    }
    /// 设备属性查询可能等待磁盘响应, 只能在后台调用
    fn search_storage(&self, _path: &Path) -> SearchStorage {
        SearchStorage::default()
    }
    #[cfg(windows)]
    fn volume_status(&self, root: &Path) -> (Option<VolumeSpace>, UnlockHint) {
        (self.volume_space(root), UnlockHint::None)
    }
    fn volume_space(&self, _root: &Path) -> Option<VolumeSpace> {
        None
    }
    fn open(&self, path: &Path) -> io::Result<()>;
    fn is_hidden(&self, path: &Path, metadata: Option<&Metadata>) -> bool;

    /// 普通条目的类型和隐藏状态均可直接使用 Windows 目录记录.
    #[cfg(windows)]
    fn use_windows_directory_info(&self, _path: &Path) -> bool {
        false
    }

    fn config_directory(&self) -> Option<PathBuf> {
        None
    }

    fn file_ops(&self) -> Option<&dyn FileOps> {
        None
    }

    fn is_application(&self, _path: &Path) -> bool {
        false
    }

    #[cfg(windows)]
    /// 客户区物理像素, 已包括应用缩放和系统 DPI.
    fn resize_preview(&self, _handle: std::num::NonZeroIsize, _size: (f32, f32)) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 快速摘要不读取远程文件的元数据或内容
    fn preview_summary_access(&self, _path: &Path) -> PreviewAccess {
        PreviewAccess::Unavailable
    }
    /// 只读平台属性, 返回可本地化的字段名和原始值.
    fn column_properties(&self, _path: &Path, _keys: &[&str]) -> Vec<(String, String)> {
        Vec::new()
    }
    fn property_fields(&self, _path: &Path) -> Vec<(&'static str, String)> {
        vec![]
    }
    fn default_program(&self, _path: &Path) -> Option<String> {
        None
    }
    fn shortcut_target(&self, _path: &Path) -> Option<String> {
        None
    }
    #[cfg(windows)]
    fn registered_git_executable(&self) -> Option<PathBuf> {
        None
    }
    fn preview_access(&self, _path: &Path) -> PreviewAccess {
        PreviewAccess::Unavailable
    }
    fn preview_attributes_allowed(&self, _attrs: u32) -> bool {
        false
    }
    fn decode_preview(&self, _bytes: &[u8], _edge: u32) -> Option<PreviewBitmap> {
        None
    }

    fn decode_large_preview(
        &self,
        _file: &std::fs::File,
        _format: LargeImageFormat,
        _edge: u32,
    ) -> Option<PreviewBitmap> {
        None
    }
    fn open_pdf(&self, _path: &Path) -> Option<Box<dyn PdfPreview>> {
        None
    }
    #[cfg(windows)]
    fn open_device_media(
        &self,
        _id: &str,
        _item: &PortableEntry,
        _mime: &str,
    ) -> std::io::Result<(Track, Box<dyn Playback>)> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn open_media(&self, _path: &Path, _mime: &str) -> std::io::Result<(Track, Box<dyn Playback>)> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn file_icon(&self, _kind: &FileIconKind) -> Option<FileIcon> {
        None
    }

    #[cfg(target_os = "macos")]
    /// # Safety
    /// view 是本次调用期间有效的主线程 AppKit 视图, 返回值须在主线程释放
    unsafe fn mac_embed_preview(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _path: &Path,
        _footer: f64,
    ) -> io::Result<Box<dyn MacPreviewView>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(target_os = "macos")]
    fn mac_quick_look(
        &self,
        _path: &Path,
        _cancelled: &dyn Fn() -> bool,
        _started: &dyn Fn(),
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(target_os = "macos")]
    fn mac_status_item(
        &self,
        _notify: Box<dyn Fn(MacStatusAction)>,
    ) -> Option<Box<dyn MacStatusItem>> {
        None
    }

    #[cfg(target_os = "macos")]
    fn mac_appearance(&self, _dark: Option<bool>) {}

    #[cfg(target_os = "macos")]
    /// # Safety
    /// view 由主线程上仍存活的 AppKit 窗口借出, 仅在本次调用中使用
    unsafe fn mac_window_action(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _action: MacWindowAction,
    ) -> bool {
        false
    }

    #[cfg(target_os = "macos")]
    /// # Safety
    /// `view` 必须是当前主线程上仍存活的 AppKit NSView.
    unsafe fn mac_context_menu(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _point: (f64, f64),
        _items: &[MacMenuItem],
        _color_icons: Option<bool>,
        _provider: MacMenuProvider,
    ) -> io::Result<Option<usize>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    /// # Safety
    /// `view` 必须是当前主线程上仍存活的 AppKit NSView.
    unsafe fn mac_window_directory(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _directory: Option<&Path>,
    ) {
    }

    #[cfg(target_os = "macos")]
    fn mac_clipboard_sequence(&self) -> Option<u32> {
        None
    }
    #[cfg(target_os = "macos")]
    fn mac_copy_files(&self, _paths: &[PathBuf]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_incoming(&self) -> io::Result<MacIncoming> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(target_os = "macos")]
    fn mac_paste_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    #[cfg(target_os = "macos")]
    fn mac_file_services(&self) -> Vec<(String, PathBuf)> {
        Vec::new()
    }

    #[cfg(target_os = "macos")]
    fn mac_perform_service(&self, _id: &str, _paths: &[PathBuf]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_create_alias(&self, _path: &Path) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    /// # Safety
    /// 主线程同步借用当前窗口的 NSView, 仅向用户选定的服务提供本次选区
    unsafe fn mac_services(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _paths: &[PathBuf],
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_shortcuts(&self) -> io::Result<Vec<(String, String)>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_run_shortcut(&self, _id: &str, _paths: &[PathBuf]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_open_with_apps(&self, _path: &Path) -> Vec<(String, PathBuf)> {
        Vec::new()
    }

    #[cfg(target_os = "macos")]
    fn mac_open_with(&self, _path: &Path, _application: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_info(&self, _path: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(target_os = "macos")]
    fn mac_volume_info(&self, _path: &Path) -> (String, String) {
        Default::default()
    }
    #[cfg(target_os = "macos")]
    fn mac_finder_tags(&self, _path: &Path) -> Option<(Vec<String>, Option<u32>)> {
        None
    }

    #[cfg(target_os = "macos")]
    /// 外部拖放提交时读取 Command 和 Option, 不使用窗口缓存
    fn mac_drop_modifiers(&self) -> Option<(bool, bool)> {
        None
    }

    #[cfg(target_os = "macos")]
    fn mac_announce(&self, _message: &str, _urgent: bool) {}

    #[cfg(target_os = "macos")]
    /// # Safety
    /// 在主线程调用, view 必须是当前窗口的有效 NSView
    unsafe fn mac_share(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _paths: &[PathBuf],
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_reveal(&self, _paths: &[PathBuf]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn mac_open_terminal(&self, _directory: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    /// # Safety
    /// 当前线程必须是主线程,view 必须是正在接收拖动事件的 NSView.
    unsafe fn mac_drag_files(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _files: &[PathBuf],
        _directories: &[bool],
        _leader: usize,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    /// # Safety
    /// 只在主线程本次左键拖动事件期间传入活跃 NSView.
    unsafe fn mac_drag_promises(
        &self,
        _view: std::ptr::NonNull<std::ffi::c_void>,
        _items: Vec<MacPromise>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn disable_native_file_drop(&self, _handle: std::num::NonZeroIsize) -> io::Result<()> {
        Ok(())
    }

    fn double_click_interval(&self) -> std::time::Duration {
        std::time::Duration::from_millis(500)
    }

    #[cfg(windows)]
    fn drag_over_other_window(&self, _source: std::num::NonZeroIsize, _x: i32, _y: i32) -> bool {
        false
    }

    #[cfg(windows)]
    fn pick_paths(
        &self,
        _owner: std::num::NonZeroIsize,
        _start: Option<&std::path::Path>,
        _folders: bool,
    ) -> io::Result<Vec<PathBuf>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn receive_files(
        &self,
        _handle: std::num::NonZeroIsize,
        _receive: ReceiveDrop,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn show_tray(&self, _handle: std::num::NonZeroIsize, _show: bool) -> bool {
        false
    }
    #[cfg(windows)]
    fn notify_transfer(&self, _handle: std::num::NonZeroIsize, _text: &str, _warning: bool) {}
    #[cfg(windows)]
    fn hide_to_tray(&self, _handle: std::num::NonZeroIsize) -> bool {
        false
    }
    #[cfg(windows)]
    fn pin_window(&self, _handle: std::num::NonZeroIsize, _pin: bool) -> bool {
        false
    }

    #[cfg(windows)]
    fn present_settings(
        &self,
        _owner: std::num::NonZeroIsize,
        _settings: std::num::NonZeroIsize,
    ) -> bool {
        false
    }

    #[cfg(windows)]
    /// 必须由源窗口所在的 OLE STA 调用, 进入消息循环前释放视图借用.
    fn windows_drag_files(
        &self,
        _hwnd: std::num::NonZeroIsize,
        _files: &[PathBuf],
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn restore_window(&self, _handle: std::num::NonZeroIsize) {}

    #[cfg(windows)]
    fn drag_window(&self, _handle: std::num::NonZeroIsize, _restore: Option<MaximizedDrag>) {}

    /// 仅在后台调用. Shell 加载成功后, UI 线程可直接使用缓存的图标
    #[cfg(windows)]
    fn prepare_taskbar_folder_icon(&self) -> bool {
        false
    }

    #[cfg(windows)]
    fn set_taskbar_icon(&self, _handle: std::num::NonZeroIsize, _icon: TaskbarIcon) {}

    #[cfg(windows)]
    fn reset_menu_host(&self) {}

    /// 文件管理主窗口的前台状态, 不跟随设置或预览等工具窗口
    #[cfg(windows)]
    fn menu_window_active(&self, _active: bool) {}

    #[cfg(windows)]
    fn menu_incidents(&self) -> (u32, u32) {
        (0, 0)
    }

    #[cfg(windows)]
    fn diagnose_menu(
        &self,
        _blocked: Vec<String>,
        _cancel: &std::sync::atomic::AtomicBool,
        _progress: &dyn Fn(usize, usize),
    ) -> io::Result<MenuReport> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn shell_labels(
        &self,
        _samples: Vec<PathBuf>,
        _blocked: Vec<String>,
        _background: bool,
        _drive: bool,
    ) -> io::Result<Vec<ShellLabel>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn recent_shell_labels(&self) -> Vec<String> {
        Vec::new()
    }

    #[cfg(windows)]
    fn shell_menu(
        &self,
        _handle: std::num::NonZeroIsize,
        _position: (i32, i32),
        _directory: &Path,
        _items: &[PathBuf],
        _options: ShellMenuOptions,
        _interaction: ShellInteraction,
    ) -> io::Result<ShellMenuAction> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn set_clipboard_files(
        &self,
        _hwnd: std::num::NonZeroIsize,
        _paths: &[PathBuf],
        _cut: bool,
        _expected_sequence: Option<u32>,
    ) -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn file_dialog(
        &self,
        _owner: std::num::NonZeroIsize,
        _path: &Path,
        _dialog: FileDialog,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn export_files(
        &self,
        _source: std::sync::Arc<dyn ExportFiles>,
        _drag: Option<std::num::NonZeroIsize>,
    ) -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn virtual_clipboard(&self) -> Option<std::sync::Arc<dyn ExportFiles>> {
        None
    }
    #[cfg(windows)]
    fn mark_device_copy(&self, _owner: std::num::NonZeroIsize) -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn clipboard_sequence(&self) -> Option<u32> {
        None
    }
    #[cfg(windows)]
    fn set_clipboard_text(
        &self,
        _owner: std::num::NonZeroIsize,
        _text: &str,
        _sequence: Option<u32>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn set_clipboard_path(&self, _owner: std::num::NonZeroIsize, _path: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn prepare_clipboard_bitmap(
        &self,
        _width: u32,
        _height: u32,
        _bgra: &[u8],
    ) -> io::Result<Box<dyn PreparedBitmap>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn recycle_slow(&self) -> bool {
        false
    }
    #[cfg(windows)]
    fn read_paste(
        &self,
        _content: bool,
        _device: bool,
        _sequence: u32,
        _cancel: &std::sync::atomic::AtomicBool,
    ) -> io::Result<(u32, PasteData)> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(windows)]
    fn clear_clipboard_cut(&self, _hwnd: std::num::NonZeroIsize, _sequence: u32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn console(
        &self,
        _directory: &Path,
        _kind: TerminalKind,
        _cols: u16,
        _rows: u16,
    ) -> io::Result<ConsoleSession> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(windows)]
    fn open_terminal(&self, _directory: &Path, _kind: TerminalKind) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerAction {
    MapDrive,
    DisconnectDrive,
    Manage,
    Rename,
}
