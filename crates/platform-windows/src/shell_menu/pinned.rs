//! 固定项快速路径. 不解析任意用户输入为 CLSID, 不读取或执行注册表命令行.
//! 仅用本机已注册的已知传统处理器在隔离 STA 上查询本次选区.
use super::*;
use windows::Win32::{
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        Registry::HKEY,
    },
    UI::Shell::IShellExtInit,
};
use windows::core::GUID;
use windows_registry::{CLASSES_ROOT, CURRENT_USER, LOCAL_MACHINE};
use xfm_platform::PinnedHandler;

pub(super) fn context(
    hwnd: HWND,
    paths: &[PathBuf],
    source: PinnedHandler,
) -> Option<IContextMenu> {
    if !same_parent(paths) || paths.len() > 64 {
        return None;
    }
    let (id, handler) = match source {
        PinnedHandler::Bandizip => (0x5b69a6b4_393b_459c_8ebb_214237a9e7ac, "AABdzCtx"),
        PinnedHandler::SevenZip => (0x23170f69_40c1_278a_1000_000100020000, "7-Zip"),
        PinnedHandler::WinRar => (0xb41db860_8ee4_11d2_9906_e49fadc173ca, "WinRAR"),
        PinnedHandler::SendTo => (0x7ba4c740_9e81_11cf_99d3_00aa004ae837, "SendTo"),
    };
    let cls = GUID::from_u128(id);
    let name = format!("{{{cls:?}}}");
    // 遵守 Shell 禁用和审批策略. 无法确认注册来源时交给常规系统菜单.
    for root in [CURRENT_USER, LOCAL_MACHINE] {
        if root
            .open(r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked")
            .is_ok_and(|k| k.get_value(&name).is_ok())
            || root
                .open(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer")
                .is_ok_and(|k| k.get_u32("EnforceShellExtensionSecurity").unwrap_or(0) != 0)
        {
            return None;
        }
    }
    let class = if source == PinnedHandler::SendTo {
        "AllFilesystemObjects"
    } else {
        let dir = paths.first()?.metadata().ok()?.is_dir();
        for p in &paths[1..] {
            if p.metadata().ok()?.is_dir() != dir {
                return None;
            }
        }
        if dir { "Directory" } else { "*" }
    };
    let key = CLASSES_ROOT.open(class).ok()?;
    let registered = key
        .open(format!(r"shellex\ContextMenuHandlers\{handler}"))
        .ok()?
        .get_string("")
        .ok()?;
    if !registered.eq_ignore_ascii_case(&name) {
        return None;
    }
    if source == PinnedHandler::SendTo {
        return send_to(hwnd, paths, &key).ok();
    }
    let data: IDataObject = items_ui_object(hwnd, paths).ok()?;
    // 仅在已 OleInitialize 的专用宿主主线程调用. 数据对象和只读类键在
    // Initialize 返回前保持有效, 接口与 HMENU 均在同一个 STA 上释放.
    unsafe {
        let init: IShellExtInit = CoCreateInstance(&cls, None, CLSCTX_INPROC_SERVER).ok()?;
        init.Initialize(None, &data, Some(HKEY(key.as_raw())))
            .ok()?;
        init.cast().ok()
    }
}

// 发送到需要 Shell 提供站点才能在 WM_INITMENUPOPUP 时枚举目标.
// 用实际父目录和相对子项构造受限的默认菜单, 只传对应的关联类.
fn send_to(hwnd: HWND, paths: &[PathBuf], key: &windows_registry::Key) -> Result<IContextMenu> {
    use windows::Win32::UI::Shell::{DEFCONTEXTMENU, SHCreateDefaultContextMenu};
    let ids = paths
        .iter()
        .map(|p| Pidl::parse(p))
        .collect::<Result<Vec<_>>>()?;
    let parent = paths
        .first()
        .and_then(|p| p.parent())
        .ok_or(windows::Win32::Foundation::E_INVALIDARG)?;
    let folder_id = Pidl::parse(parent)?;
    let mut items = Vec::with_capacity(ids.len());
    // 所有 PIDL,借用类键和文件夹在同步 Shell 调用期间保持存活.
    unsafe {
        let mut folder = None;
        for id in &ids {
            let mut child = ptr::null_mut();
            let current: IShellFolder = SHBindToParent(id.0, Some(&mut child))?;
            folder.get_or_insert(current);
            items.push(child);
        }
        let class = HKEY(key.as_raw());
        let mut spec = DEFCONTEXTMENU {
            hwnd,
            pidlFolder: folder_id.0,
            psf: std::mem::ManuallyDrop::new(folder),
            cidl: items.len() as u32,
            apidl: items.as_mut_ptr(),
            cKeys: 1,
            aKeys: &class,
            ..Default::default()
        };
        let menu = SHCreateDefaultContextMenu(&spec);
        std::mem::ManuallyDrop::drop(&mut spec.psf);
        menu
    }
}
