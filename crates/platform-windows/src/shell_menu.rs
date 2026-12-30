use std::{
    cell::RefCell,
    mem::size_of,
    num::NonZeroIsize,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::Com::{CoTaskMemFree, IBindCtx, IDataObject},
        UI::{
            Shell::{
                CMF_ASYNCVERBSTATE, CMF_CANRENAME, CMF_NORMAL, CMIC_MASK_PTINVOKE,
                CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, Common::ITEMIDLIST, DefSubclassProc,
                GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, IShellView,
                RemoveWindowSubclass, SEE_MASK_NOASYNC, SEE_MASK_UNICODE, SHBindToParent,
                SHGetDesktopFolder, SHParseDisplayName, SVGIO_BACKGROUND, SetWindowSubclass,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemID, GetMenuState,
                GetSubMenu, HMENU, InsertMenuW, MF_BYPOSITION, MF_SEPARATOR, MF_STRING, RemoveMenu,
                SW_SHOWNORMAL, TPM_NOANIMATION, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
                WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_UNINITMENUPOPUP,
            },
        },
    },
    core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR, Result},
};
use xfm_platform::{ShellMenuAction, ShellMenuOptions, TerminalKind};

mod background;
mod catalog;
pub(crate) mod filter;
pub(crate) mod host;
pub(crate) mod pinned;
pub(crate) mod probe;
mod rows;
mod theme;
pub(super) use catalog::{labels, recent_labels};
use theme::MenuTheme;

const FIRST_SHELL: u32 = 1;
const LAST_SHELL: u32 = 0x6fff;
const COPY_PATH: u32 = 0x7000;
const COPY_NAME: u32 = 0x7001;
const FAVORITE: u32 = 0x7002;
const CMD: u32 = 0x7003;
const POWERSHELL: u32 = 0x7004;
const CREATE_FOLDERS: u32 = 0x7005;
const BATCH_RENAME: u32 = 0x7006;
const CREATE_FILE: u32 = 0x7007;
const TOGGLE_PIN: u32 = 0x7008;
const FILE_COLOR: u32 = 0x7009;
const COLLECT: u32 = 0x700a;
const REVEAL: u32 = 0x700b;
const SUBCLASS_ID: usize = 1;

struct Pidl(*mut ITEMIDLIST);

impl Pidl {
    fn parse(path: &Path) -> Result<Self> {
        // 普通 Windows 路径允许混用分隔符, Shell 解析名称时要求反斜杠
        let verbatim = matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if p.kind().is_verbatim());
        let wide = path
            .as_os_str()
            .encode_wide()
            .map(|ch| {
                if !verbatim && ch == u16::from(b'/') {
                    u16::from(b'\\')
                } else {
                    ch
                }
            })
            .chain(Some(0))
            .collect::<Vec<_>>();
        let mut pidl = ptr::null_mut();
        // Shell 返回的任务分配器内存由 Pidl 释放,UTF-16 路径只在调用期间借用.
        unsafe {
            SHParseDisplayName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>, &mut pidl, 0, None)?;
        }
        Ok(Self(pidl))
    }
}

// CIDA 使用桌面作为公共父目录, 后面都是完整 PIDL. 不把跨目录同名项拼接到第一个父目录下
pub(super) fn drag_id_list(paths: &[PathBuf]) -> Option<Vec<u8>> {
    use windows::Win32::UI::Shell::ILGetSize;
    let header = (paths.len() + 2) * size_of::<u32>();
    let mut bytes = vec![0; header + 2];
    bytes[..4].copy_from_slice(&(paths.len() as u32).to_le_bytes());
    bytes[4..8].copy_from_slice(&(header as u32).to_le_bytes());
    for (i, path) in paths.iter().enumerate() {
        if crate::preview::summary_access(path) != xfm_platform::PreviewAccess::Local {
            return None;
        }
        let id = Pidl::parse(path).ok()?;
        if id.0.is_null() {
            return None;
        }
        // 仅在 PIDL 所属的后台 STA 读取 Shell 给出的长度, 在释放前复制到独立数据块
        unsafe {
            let len = ILGetSize(Some(id.0)) as usize;
            if len < 2 || bytes.len().checked_add(len)? > 1024 * 1024 {
                return None;
            }
            let offset = bytes.len() as u32;
            let start = (i + 2) * 4;
            bytes[start..start + 4].copy_from_slice(&offset.to_le_bytes());
            bytes.extend_from_slice(std::slice::from_raw_parts(id.0.cast::<u8>(), len));
        }
    }
    Some(bytes)
}

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe {
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

struct MenuMessages<'a> {
    context: &'a IContextMenu,
    root: HMENU,
    end: u32,
    hidden: &'a [String],
    removed_submenus: RefCell<Vec<Menu>>,
    v3: Option<IContextMenu3>,
    v2: Option<IContextMenu2>,
    theme: Option<&'a MenuTheme>,
}

struct MenuSubclass(HWND);

impl Drop for MenuSubclass {
    fn drop(&mut self) {
        unsafe {
            let _ = RemoveWindowSubclass(self.0, Some(menu_message), SUBCLASS_ID);
        }
    }
}

unsafe extern "system" fn menu_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    reference: usize,
) -> LRESULT {
    // 原生菜单同步运行.注册子类期间,指针指向同一线程栈上存活的 MenuMessages.
    unsafe {
        let menu = &*(reference as *const MenuMessages<'_>);
        if let Some(theme) = menu.theme
            && theme.paint_pending_arrows(message)
        {
            return LRESULT(0);
        }
        if matches!(
            message,
            WM_INITMENUPOPUP | WM_UNINITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
        ) {
            let popup = HMENU(wparam.0 as *mut _);
            if let Some(theme) = menu.theme {
                if let Some(result) = theme.handle_draw(message, lparam) {
                    return result;
                }
                if matches!(message, WM_INITMENUPOPUP | WM_UNINITMENUPOPUP) {
                    theme.restore(popup);
                }
            }
            if message == WM_UNINITMENUPOPUP {
                return DefSubclassProc(hwnd, message, wparam, lparam);
            }
            let mut result = LRESULT(0);
            let handled = if let Some(menu) = &menu.v3 {
                menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result))
                    .is_ok()
            } else {
                message != WM_MENUCHAR
                    && menu
                        .v2
                        .as_ref()
                        .is_some_and(|menu| menu.HandleMenuMsg(message, wparam, lparam).is_ok())
            };
            if message == WM_INITMENUPOPUP {
                if popup != menu.root {
                    // 只有根菜单需要定位 XFM 命令组. 子菜单不逐项调用扩展查询动词.
                    prepare_items(popup, menu.hidden, &menu.removed_submenus, |_| None);
                    if !menu.hidden.is_empty() {
                        trim_separators(popup);
                    }
                }
                if let Some(theme) = menu.theme {
                    theme.apply(popup);
                }
            }
            if handled {
                return result;
            }
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

fn verb(context: &IContextMenu, command: u32) -> Option<String> {
    let mut text = [0u16; 128];
    // GCS_VERBW 要求写入 UTF-16,尽管接口沿用了 PSTR 参数类型.
    unsafe {
        context
            .GetCommandString(
                (command - FIRST_SHELL) as usize,
                GCS_VERBW,
                None,
                PSTR(text.as_mut_ptr().cast()),
                text.len() as u32,
            )
            .ok()?;
    }
    let length = text.iter().position(|&unit| unit == 0)?;
    Some(String::from_utf16_lossy(&text[..length]).to_ascii_lowercase())
}

// SHObjectProperties 需要 Windows 的本地化页名, 与 XFM 当前界面语言无关
fn customize_page(language: u16) -> &'static str {
    match language {
        0x0404 | 0x0c04 | 0x1404 => "自訂",
        _ => match language & 0x03ff {
            0x04 => "自定义",
            0x11 => "カスタマイズ",
            _ => "Customize",
        },
    }
}

fn context_for(
    hwnd: HWND,
    directory: &Path,
    paths: &[PathBuf],
) -> Result<(IContextMenu, Option<IShellView>)> {
    // 菜单在 Shell 的 STA 窗口线程上创建.绝对 PIDL 保留到 GetUIObjectOf 返回.
    unsafe {
        if paths.is_empty() {
            let pidl = Pidl::parse(directory)?;
            let desktop = SHGetDesktopFolder()?;
            let folder: IShellFolder = desktop.BindToObject(pidl.0, None::<&IBindCtx>)?;
            // 目录本身的菜单不含视图命令.保留 Shell 视图直到命令执行完毕.
            let view: IShellView = folder.CreateViewObject(hwnd)?;
            let context = view.GetItemObject(SVGIO_BACKGROUND)?;
            return Ok((context, Some(view)));
        }
        if !same_parent(paths) {
            // 桌面是 Shell 命名空间的根, 跨目录选区必须给它完整的 PIDL
            // IShellItemArray 的 SFUIObject 绑定在这种情况下会返回 E_FAIL
            let ids = paths
                .iter()
                .map(|path| Pidl::parse(path))
                .collect::<Result<Vec<_>>>()?;
            let absolute = ids.iter().map(|id| id.0.cast_const()).collect::<Vec<_>>();
            let menu = SHGetDesktopFolder()?.GetUIObjectOf(hwnd, &absolute, None)?;
            return Ok((menu, None));
        }
        Ok((items_ui_object(hwnd, paths)?, None))
    }
}

pub(super) fn items_ui_object<T: Interface>(hwnd: HWND, paths: &[PathBuf]) -> Result<T> {
    // 相对 PIDL 只能交给它自己的父目录,不能把跨层选区解析到首项的目录下.
    if !same_parent(paths) {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    unsafe {
        let ids = paths
            .iter()
            .map(|path| Pidl::parse(path))
            .collect::<Result<Vec<_>>>()?;
        let mut relative = Vec::with_capacity(ids.len());
        let mut folder = None;
        for id in &ids {
            let mut child = ptr::null_mut();
            let parent: IShellFolder = SHBindToParent(id.0, Some(&mut child))?;
            folder.get_or_insert(parent);
            relative.push(child.cast_const());
        }
        let folder = folder.ok_or_else(windows::core::Error::from_win32)?;
        folder.GetUIObjectOf(hwnd, &relative, None)
    }
}

fn same_parent(paths: &[PathBuf]) -> bool {
    paths.first().is_some_and(|first| {
        let parent = first.parent();
        paths.iter().skip(1).all(|path| path.parent() == parent)
    })
}

struct Query {
    origin: Option<u64>,
    trace: bool,
    custom: bool,
    extended: bool,
    priority: Option<xfm_platform::PinnedHandler>,
    cascade: Option<String>,
}

// 仅由独立菜单进程的 OLE STA 调用. 扩展加载,子菜单和析构均不进入主进程.
fn show(
    owner: &host::Owner,
    directory: &Path,
    paths: &[PathBuf],
    options: ShellMenuOptions,
    labels: &[String],
    Query {
        origin,
        trace,
        custom,
        extended,
        priority,
        cascade,
    }: Query,
) -> Result<ShellMenuAction> {
    let hwnd = owner.window;
    let point = owner.point;
    // owner 与菜单子类在当前 STA 存活到跟踪和调用结束.
    unsafe {
        let directed = origin.is_some_and(|id| id != 0);
        let origin =
            origin.filter(|_| custom && !extended && !paths.is_empty() && priority.is_none());
        let verified = origin
            .filter(|id| *id != 0)
            .and_then(|id| pinned::origin::context(paths, &options.blocked, id));
        let learn = origin.is_some() && verified.is_none();
        let source = origin.filter(|_| verified.is_some());
        if directed && source.is_none() {
            host::stage(trace, host::Stage::Fallback)?;
        }
        let (context, _view) = if let Some(context) = verified {
            (context, None)
        } else if let Some(source) = priority {
            if let Some(label) = cascade.as_deref()
                && let Some(package) = pinned::package_for(paths, label, source, &options.blocked)
            {
                return pinned::cascade::show(paths, &options, trace, package, label);
            }
            let Some(context) =
                pinned::context(hwnd, paths, source, &options.blocked, cascade.as_deref())
            else {
                return Ok(ShellMenuAction::Dismissed);
            };
            (context, None)
        } else {
            context_for(hwnd, directory, paths)?
        };
        let theme = options
            .dark_theme
            .and_then(|dark| MenuTheme::new(hwnd, dark));
        let menu = Menu(CreatePopupMenu()?);
        let drive = matches!(paths, [path] if path.is_absolute() && path.parent().is_none());
        let flags = if paths.len() == 1 && !drive {
            CMF_CANRENAME
        } else {
            CMF_NORMAL
        };
        host::stage(trace, host::Stage::Query)?;
        let query = context.QueryContextMenu(
            menu.0,
            0,
            FIRST_SHELL,
            LAST_SHELL,
            flags
                // 融合菜单在 WM_INITMENUPOPUP 返回后只读取一次. 让 Shell 同步填好
                // 当前展开的子菜单, 避免首次打开 "发送到" 时只收到首个目标
                | if custom {
                    windows::Win32::UI::Shell::CMF_SYNCCASCADEMENU
                } else {
                    CMF_ASYNCVERBSTATE
                }
                | if extended {
                    windows::Win32::UI::Shell::CMF_EXTENDEDVERBS
                } else {
                    CMF_NORMAL
                },
        );
        query.ok()?;
        host::stage(trace, host::Stage::Reading)?;
        let end = (FIRST_SHELL + (query.0 as u32 & 0xffff)).min(LAST_SHELL + 1);
        let removed_submenus = RefCell::new(Vec::new());
        if paths.is_empty() {
            background::adapt(menu.0, &context, &options.checked, &removed_submenus)?;
        }
        let after_copy = prepare_items(
            menu.0,
            &options.hidden_labels,
            &removed_submenus,
            |command| {
                if custom {
                    return None;
                }
                (FIRST_SHELL..end)
                    .contains(&command)
                    .then(|| verb(&context, command))
                    .flatten()
            },
        );
        let index = after_copy.unwrap_or_else(|| GetMenuItemCount(Some(menu.0)).max(0) as u32);
        if !custom && !drive {
            insert_xfm_items(menu.0, index, &options, paths.is_empty(), labels)?;
        }
        if paths.is_empty() || !options.hidden_labels.is_empty() {
            trim_separators(menu.0);
        }
        if let Some(theme) = &theme {
            theme.apply(menu.0);
        }
        let messages = MenuMessages {
            context: &context,
            root: menu.0,
            end,
            hidden: &options.hidden_labels,
            removed_submenus,
            v3: context.cast().ok(),
            v2: context.cast().ok(),
            theme: theme.as_ref(),
        };
        if !SetWindowSubclass(
            hwnd,
            Some(menu_message),
            SUBCLASS_ID,
            (&messages as *const MenuMessages<'_>) as usize,
        )
        .as_bool()
        {
            return Err(windows::core::Error::from_win32());
        }
        let subclass = MenuSubclass(hwnd);
        let mut track_flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        if theme.is_some() {
            track_flags |= TPM_NOANIMATION;
        }
        let command = if custom {
            host::stage(trace, host::Stage::Commands)?;
            rows::choose(
                hwnd,
                &messages,
                paths.is_empty(),
                cascade.as_deref(),
                learn.then_some((paths, options.blocked.as_slice())),
                source,
            )?
        } else {
            if !owner.begin()? {
                return Ok(ShellMenuAction::Dismissed);
            }
            let selected =
                TrackPopupMenuEx(menu.0, track_flags.0, point.x, point.y, hwnd, None).0 as u32;
            owner.restore();
            selected
        };
        drop(subclass);
        if let Some(theme) = &theme {
            theme.restore(menu.0);
        }
        if paths.is_empty()
            && let Some(action) = background::action(command)
        {
            return Ok(ShellMenuAction::Background(action));
        }
        match command {
            REVEAL => return Ok(ShellMenuAction::Reveal),
            COPY_PATH => return Ok(ShellMenuAction::CopyPaths),
            COPY_NAME => return Ok(ShellMenuAction::CopyNames),
            COLLECT => return Ok(ShellMenuAction::Collect),
            FAVORITE => return Ok(ShellMenuAction::Favorite),
            TOGGLE_PIN => return Ok(ShellMenuAction::TogglePin),
            FILE_COLOR => return Ok(ShellMenuAction::FileColor),
            BATCH_RENAME => return Ok(ShellMenuAction::BatchRename),
            CREATE_FILE => return Ok(ShellMenuAction::CreateFile),
            CREATE_FOLDERS => return Ok(ShellMenuAction::CreateFolders),
            CMD => return Ok(ShellMenuAction::OpenTerminal(TerminalKind::Cmd)),
            POWERSHELL => return Ok(ShellMenuAction::OpenTerminal(TerminalKind::PowerShell)),
            id if (FIRST_SHELL..end).contains(&id) => {}
            _ => return Ok(ShellMenuAction::Dismissed),
        }
        let selected_verb = verb(&context, command);
        match selected_verb.as_deref() {
            // 交给 XFM 独占创建并记录撤销, 不推断目录监听中出现的新项目
            Some("newfolder") if paths.is_empty() => return Ok(ShellMenuAction::CreateFolders),
            Some("refresh") if paths.is_empty() => return Ok(ShellMenuAction::Invoked),
            Some("open") if options.open_directory_in_pane => {
                return Ok(ShellMenuAction::OpenDirectory);
            }
            // 本窗口的剪切应复用 Ctrl+X 的剪贴板序号和路径校验.
            Some("copy") if !drive && !paths.is_empty() => return Ok(ShellMenuAction::Copy),
            Some("cut") if !paths.is_empty() => return Ok(ShellMenuAction::Cut),
            Some("rename") if paths.len() == 1 => return Ok(ShellMenuAction::Rename),
            Some(verb @ ("delete" | "permanentdelete")) => {
                return Ok(ShellMenuAction::Delete {
                    permanent: verb == "permanentdelete",
                });
            }
            _ => {}
        }
        let offset = (command - FIRST_SHELL) as usize;
        let cwd = directory
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let invocation = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: SEE_MASK_UNICODE | SEE_MASK_NOASYNC | CMIC_MASK_PTINVOKE,
            hwnd,
            lpVerb: PCSTR(offset as *const u8),
            lpVerbW: PCWSTR(offset as *const u16),
            lpDirectoryW: if paths.is_empty() || same_parent(paths) {
                PCWSTR(cwd.as_ptr())
            } else {
                PCWSTR::null()
            },
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: point,
            ..Default::default()
        };
        host::before_invoke()?;
        // 背景视图命令依赖 Explorer 的活动视图. 在本次独立 STA 宿主中直接打开目录属性页,
        // 保持目录缓冲区到调用返回, 并沿用现有属性窗口的等待和前台激活流程
        if paths.is_empty() && selected_verb.as_deref() == Some("viewcustomwizard") {
            use windows::Win32::{
                Globalization::GetUserDefaultUILanguage,
                UI::Shell::{SHOP_FILEPATH, SHObjectProperties},
            };
            let page = HSTRING::from(customize_page(GetUserDefaultUILanguage()));
            SHObjectProperties(Some(hwnd), SHOP_FILEPATH, PCWSTR(cwd.as_ptr()), &page).ok()?;
            return Ok(ShellMenuAction::Properties);
        }
        let invoke = || {
            context.InvokeCommand(
                (&invocation as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>(),
            )
        };
        if opens_property_sheet(selected_verb.as_deref()) {
            invoke()?;
            Ok(ShellMenuAction::Properties)
        } else {
            host::invoke_with_refs(invoke)?;
            Ok(ShellMenuAction::Invoked)
        }
    }
}

// "还原以前的版本" 也会异步创建属性窗口. 让 STA 宿主继续处理消息直到窗口关闭
fn opens_property_sheet(verb: Option<&str>) -> bool {
    matches!(verb, Some("properties" | "previousversions"))
}

fn prepare_items(
    menu: HMENU,
    hidden: &[String],
    removed: &RefCell<Vec<Menu>>,
    lookup: impl Fn(u32) -> Option<String>,
) -> Option<u32> {
    // 只查询实际存在的命令.扩展可保留很大的编号区间,子菜单打开时再检查.
    let mut after_copy = None;
    let mut position = 0;
    let mut count = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
    while position < count {
        let command = unsafe { GetMenuItemID(menu, position as i32) };
        let label = theme::menu_label(menu, position);
        let key = xfm_platform::menu_label_key(&label);
        if !key.is_empty() && !(COPY_PATH..=COLLECT).contains(&command) {
            catalog::remember(&label);
        }
        let is_copy_path = after_copy.is_none()
            && (matches!(key.as_str(), "复制文件地址" | "复制为路径" | "copy as path")
                || (command != 0
                    && command != u32::MAX
                    && lookup(command).as_deref() == Some("copyaspath")));
        if !key.is_empty() && hidden.contains(&key) {
            let submenu = unsafe { GetSubMenu(menu, position as i32) };
            // RemoveMenu 保留分离的子菜单供扩展处理.结束菜单追踪后再释放句柄.
            if unsafe { RemoveMenu(menu, position, MF_BYPOSITION) }.is_ok() {
                if !submenu.is_invalid() {
                    removed.borrow_mut().push(Menu(submenu));
                }
                if is_copy_path {
                    after_copy = Some(position);
                }
                count -= 1;
                continue;
            }
        }
        position += 1;
        if is_copy_path {
            after_copy = Some(position);
        }
    }
    after_copy
}

// GetMenuState 把子菜单的条目数放在高字节. 例如 8 个条目会与 MF_SEPARATOR 重叠
fn is_separator(flags: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::MF_POPUP;
    flags & (MF_POPUP.0 | MF_SEPARATOR.0) == MF_SEPARATOR.0
}

fn trim_separators(menu: HMENU) {
    let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0);
    let mut previous = true;
    for position in (0..count as u32).rev() {
        let flags = unsafe { GetMenuState(menu, position, MF_BYPOSITION) };
        let separator = is_separator(flags);
        if separator && (previous || position == 0) {
            let _ = unsafe { RemoveMenu(menu, position, MF_BYPOSITION) };
        } else {
            previous = separator;
        }
    }
}

enum Scope {
    Blank,
    Selection,
    Pin,
    Unpin,
    Terminal,
}

// 设置页与实际插入共用清单, 无需先打开每种对象或切换置顶状态
const XFM_ITEMS: &[(u32, &str, Scope)] = &[
    (COPY_PATH, "XFM - 复制完整路径", Scope::Selection),
    (COPY_PATH, "XFM - 复制当前目录路径", Scope::Blank),
    (COPY_NAME, "XFM - 复制名称", Scope::Selection),
    (REVEAL, "打开所在文件夹并选中", Scope::Selection),
    (COLLECT, "XFM - 加入文件驿站", Scope::Selection),
    (FAVORITE, "XFM - 添加到收藏夹", Scope::Selection),
    (FAVORITE, "XFM - 收藏当前目录", Scope::Blank),
    (TOGGLE_PIN, "XFM - 置顶", Scope::Pin),
    (TOGGLE_PIN, "XFM - 取消置顶", Scope::Unpin),
    (FILE_COLOR, "XFM - 设置名称颜色...", Scope::Selection),
    (BATCH_RENAME, "XFM - 批量重命名...", Scope::Selection),
    (CREATE_FOLDERS, "XFM - 新建文件夹...", Scope::Blank),
    (CREATE_FILE, "XFM - 新建空文件...", Scope::Blank),
    (CMD, "在此处打开 CMD", Scope::Terminal),
    (POWERSHELL, "在此处打开 PowerShell", Scope::Terminal),
];

fn insert_xfm_items(
    menu: HMENU,
    index: u32,
    options: &ShellMenuOptions,
    blank: bool,
    labels: &[String],
) -> Result<()> {
    let mut position = index;
    for (i, &(id, label, ref scope)) in XFM_ITEMS.iter().enumerate() {
        let label = labels
            .get(i)
            .map(String::as_str)
            .unwrap_or_else(|| xfm_core::tr(label));
        let visible = match scope {
            Scope::Blank => blank,
            Scope::Selection => !blank,
            Scope::Pin => !blank && !options.all_pinned,
            Scope::Unpin => !blank && options.all_pinned,
            Scope::Terminal => options.show_terminals,
        };
        if !visible
            || (id == REVEAL && !options.can_reveal)
            || (id == FAVORITE && !options.can_favorite)
            || (!options.hidden_labels.is_empty()
                && options
                    .hidden_labels
                    .contains(&xfm_platform::menu_label_key(label)))
        {
            continue;
        }
        // Win32 在调用期间复制菜单文字. 跳过隐藏项时不改变其余命令的编号
        unsafe {
            InsertMenuW(
                menu,
                position,
                MF_BYPOSITION | MF_STRING,
                id as usize,
                &HSTRING::from(label),
            )?;
        }
        position += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Win32::UI::WindowsAndMessaging::AppendMenuW, core::w};

    #[test]
    fn property_commands_keep_the_menu_host_alive() {
        assert!(opens_property_sheet(Some("previousversions")));
        assert!(opens_property_sheet(Some("properties")));
        assert!(!opens_property_sheet(Some("link")));
        assert!(!opens_property_sheet(None));
    }

    #[test]
    fn folder_customization_uses_the_shell_language() {
        assert_eq!(customize_page(0x0804), "自定义");
        assert_eq!(customize_page(0x1004), "自定义");
        assert_eq!(customize_page(0x0404), "自訂");
        assert_eq!(customize_page(0x0411), "カスタマイズ");
        assert_eq!(customize_page(0x0409), "Customize");
    }

    #[test]
    fn shell_parses_mixed_directory_separators() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sample")).unwrap();
        let mut path = dir.path().as_os_str().to_owned();
        path.push("/sample");
        // 当前测试线程持有 STA, 先释放 PIDL 再退出
        unsafe { OleInitialize(None).unwrap() };
        let result = Pidl::parse(Path::new(&path)).map(drop);
        unsafe { OleUninitialize() };
        result.unwrap();
    }
    #[test]
    fn shell_binds_drive_as_an_item_instead_of_folder_background() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().ancestors().last().unwrap();
        assert!(root.is_absolute());
        // 只读绑定卷的 Shell 菜单, 不显示菜单或调用磁盘命令
        unsafe { OleInitialize(None).unwrap() };
        let result = context_for(HWND::default(), root, &[root.to_owned()]).map(drop);
        unsafe { OleUninitialize() };
        result.unwrap();
    }

    #[test]
    fn shell_accepts_search_results_from_different_parents() {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let paths = [root.join("a.txt"), sub.join("b.txt")];
        for p in &paths {
            std::fs::write(p, []).unwrap();
        }
        // 仅绑定临时文件的菜单对象, 不显示菜单,不执行任何命令
        unsafe { OleInitialize(None).unwrap() };
        let result = context_for(HWND::default(), root, &paths).map(drop);
        unsafe { OleUninitialize() };
        result.unwrap();
    }

    #[test]
    fn builtins_can_be_hidden_individually_and_restored_in_every_context() {
        let catalog = recent_labels();
        let mut options = ShellMenuOptions {
            can_reveal: true,
            all_pinned: false,
            checked: vec![],
            open_directory_in_pane: false,
            can_favorite: true,
            show_terminals: true,
            dark_theme: None,
            blocked: Vec::new(),
            hidden_labels: vec![],
        };
        let visible = |opts: &ShellMenuOptions, blank| {
            let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
            insert_xfm_items(menu.0, 0, opts, blank, &[]).unwrap();
            (0..unsafe { GetMenuItemCount(Some(menu.0)) })
                .map(|i| {
                    (
                        unsafe { GetMenuItemID(menu.0, i) },
                        theme::menu_label(menu.0, i as u32),
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut seen = std::collections::HashSet::new();
        for (blank, pinned) in [(false, false), (false, true), (true, false)] {
            options.all_pinned = pinned;
            let all = visible(&options, blank);
            for (_, label) in &all {
                assert!(catalog.contains(label));
                seen.insert(label.clone());
                options.hidden_labels = vec![xfm_platform::menu_label_key(
                    &label.trim_end_matches('.').to_uppercase(),
                )];
                let mut expected = all.clone();
                expected.retain(|(_, text)| text != label);
                assert_eq!(visible(&options, blank), expected);
            }
            options.hidden_labels = all
                .iter()
                .map(|(_, s)| xfm_platform::menu_label_key(s))
                .collect();
            assert!(visible(&options, blank).is_empty());
            options.hidden_labels.clear();
            assert_eq!(visible(&options, blank), all);
        }
        assert_eq!(seen.len(), XFM_ITEMS.len());
    }

    #[test]
    fn blank_menu_uses_current_directory_without_copy_name() {
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let options = ShellMenuOptions {
            can_reveal: false,
            all_pinned: false,
            checked: vec![],
            open_directory_in_pane: false,
            can_favorite: true,
            show_terminals: false,
            dark_theme: None,
            blocked: Vec::new(),
            hidden_labels: vec![],
        };
        insert_xfm_items(menu.0, 0, &options, true, &[]).unwrap();
        assert_eq!(theme::menu_label(menu.0, 0), "XFM - 复制当前目录路径");
        assert_eq!(theme::menu_label(menu.0, 1), "XFM - 收藏当前目录");
        assert_eq!(theme::menu_label(menu.0, 2), "XFM - 新建文件夹...");
        assert_eq!(theme::menu_label(menu.0, 3), "XFM - 新建空文件...");
        assert_eq!(unsafe { GetMenuItemCount(Some(menu.0)) }, 4);
    }

    #[test]
    fn outgoing_drag_window_cannot_receive_its_own_native_drop() -> Result<()> {
        use windows::Win32::{
            Foundation::DRAGDROP_E_NOTREGISTERED,
            System::Ole::{
                IDropTarget, OleInitialize, OleUninitialize, RegisterDragDrop, RevokeDragDrop,
            },
            UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
        };

        // 只在本测试的 STA 内注册隐藏窗口,使用临时目录的 Shell 接收器代替 GPUI.
        unsafe {
            OleInitialize(None)?;
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            let result = (|| -> Result<()> {
                let target: IDropTarget = items_ui_object(hwnd, &[std::env::temp_dir()])?;
                RegisterDragDrop(hwnd, &target)?;
                let handle = NonZeroIsize::new(hwnd.0 as isize).unwrap();
                crate::window::disable_native_file_drop(handle)?;
                crate::window::disable_native_file_drop(handle)?;
                assert_eq!(
                    RevokeDragDrop(hwnd).unwrap_err().code(),
                    DRAGDROP_E_NOTREGISTERED
                );
                Ok(())
            })();
            DestroyWindow(hwnd)?;
            OleUninitialize();
            result
        }
    }

    #[test]
    fn xfm_actions_form_one_group_after_the_shell_copy_path() {
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 1, w!("Copy as path")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 2, w!("Other shell command")).unwrap();
        }
        let options = ShellMenuOptions {
            can_reveal: false,
            all_pinned: false,
            checked: Vec::new(),
            open_directory_in_pane: false,
            can_favorite: true,
            show_terminals: true,
            dark_theme: None,
            blocked: Vec::new(),
            hidden_labels: Vec::new(),
        };
        insert_xfm_items(menu.0, 1, &options, false, &[]).unwrap();
        let ids = (0..11)
            .map(|index| unsafe { GetMenuItemID(menu.0, index) })
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                1,
                COPY_PATH,
                COPY_NAME,
                COLLECT,
                FAVORITE,
                TOGGLE_PIN,
                FILE_COLOR,
                BATCH_RENAME,
                CMD,
                POWERSHELL,
                2
            ]
        );
    }

    #[test]
    fn submenu_size_does_not_turn_a_cascade_into_a_separator() {
        use windows::Win32::UI::WindowsAndMessaging::MF_POPUP;
        let parent = Menu(unsafe { CreatePopupMenu() }.unwrap());
        // 添加成功后由父菜单连同子菜单一起释放
        unsafe {
            let child = CreatePopupMenu().unwrap();
            AppendMenuW(parent.0, MF_POPUP, child.0 as usize, w!("Example")).unwrap();
            for n in 1..=24 {
                AppendMenuW(child, MF_STRING, n, w!("Action")).unwrap();
                assert!(!is_separator(GetMenuState(parent.0, 0, MF_BYPOSITION)));
                trim_separators(parent.0);
                assert_eq!(GetSubMenu(parent.0, 0), child);
            }
        }
        assert!(is_separator(MF_SEPARATOR.0));
        assert!(!is_separator(u32::MAX));
    }

    #[test]
    fn filtering_after_copy_path_skips_verb_calls_and_preserves_identifiers() {
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 1, w!("Copy as path")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 1900, w!("Bandizip (&B)")).unwrap();
            AppendMenuW(menu.0, MF_SEPARATOR, 0, None).unwrap();
            AppendMenuW(menu.0, MF_STRING, 4700, w!("Other command")).unwrap();
        }
        let visited = RefCell::new(Vec::new());
        let after_copy = prepare_items(
            menu.0,
            &["bandizip".to_owned()],
            &RefCell::default(),
            |id| {
                if id > 0 {
                    visited.borrow_mut().push(id);
                }
                None
            },
        );
        assert_eq!(after_copy, Some(1));
        assert!(visited.into_inner().is_empty());
        assert_eq!(unsafe { GetMenuItemID(menu.0, 2) }, 4700);
    }
}
