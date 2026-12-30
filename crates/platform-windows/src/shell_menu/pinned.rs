//! 定向查询只使用当前选区的已注册处理器, 不从输入解析 CLSID, 不读取或执行注册表命令行
pub(super) mod cascade;
mod discovery;
pub(super) mod origin;
mod package;
use super::*;
use windows::Win32::{
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        Registry::HKEY,
    },
    UI::Shell::IShellExtInit,
};
use windows::core::GUID;
use windows_registry::{CLASSES_ROOT, CURRENT_USER, Key, LOCAL_MACHINE};
use xfm_platform::PinnedHandler;

fn registration(source: PinnedHandler) -> Option<(u128, &'static str)> {
    match source {
        PinnedHandler::Bandizip => Some((0x5b69a6b4_393b_459c_8ebb_214237a9e7ac, "AABdzCtx")),
        PinnedHandler::SevenZip => Some((0x23170f69_40c1_278a_1000_000100020000, "7-Zip")),
        PinnedHandler::WinRar => Some((0xb41db860_64e4_11d2_9906_e49fadc173ca, "WinRAR")),
        // 发送到依赖系统菜单站点, 查询 AllFilesystemObjects 还会加载无关扩展
        PinnedHandler::SendTo | PinnedHandler::Registered(_) => None,
    }
}

pub(super) fn eligible(paths: &[PathBuf], source: PinnedHandler, blocked: &[String]) -> bool {
    let Some((cls, _)) = registration(source) else {
        return false;
    };
    paths.len() <= 64
        && same_parent(paths)
        && paths[0].parent().is_some()
        && !blocked.iter().any(|s| filter::id(s) == Some(cls))
}

// 策略不存在时可继续, 拒绝访问或值异常时放弃单独查询
fn missing<T>(result: windows_registry::Result<T>) -> bool {
    matches!(result, Err(e) if matches!(e.code().0 as u32, 0x80070002 | 0x80070003))
}

fn policy_allows(name: &str) -> bool {
    [CURRENT_USER, LOCAL_MACHINE].into_iter().all(|root| {
        let blocked = root
            .open(r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked")
            .and_then(|k| k.get_type(name));
        let enforced = root
            .open(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer")
            .and_then(|k| k.get_u32("EnforceShellExtensionSecurity"));
        missing(blocked) && (matches!(enforced, Ok(0)) || missing(enforced))
    })
}

fn class_key(class: &str, handler: &str, name: &str) -> Option<Key> {
    let key = CLASSES_ROOT.open(class).ok()?;
    let registered = key
        .open(format!(r"shellex\ContextMenuHandlers\{handler}"))
        .ok()?;
    if !missing(registered.get_type("LegacyDisable"))
        || !registered.get_string("").ok()?.eq_ignore_ascii_case(name)
    {
        return None;
    }
    Some(key)
}

// 仅在打开扩展选择器或按需获取图标时读取. 不加载注册的 DLL, 不扫描磁盘
fn registered_path(source: PinnedHandler) -> Option<PathBuf> {
    let (id, handler) = registration(source)?;
    let cls = GUID::from_u128(id);
    let name = format!("{{{cls:?}}}");
    if !policy_allows(&name) {
        return None;
    }
    class_key("*", handler, &name).or_else(|| class_key("Directory", handler, &name))?;
    local_dll(&name)
}

fn local_dll(name: &str) -> Option<PathBuf> {
    let dll = CLASSES_ROOT
        .open(format!(r"CLSID\{name}\InprocServer32"))
        .ok()?
        .get_string("")
        .ok()?;
    let dll = PathBuf::from(dll.trim().trim_matches('"'));
    if !dll.extension()?.eq_ignore_ascii_case("dll") {
        return None;
    }
    crate::menu_apps::discovery::local_file(&dll).then_some(dll)
}

pub(crate) fn registered() -> Vec<PinnedHandler> {
    use PinnedHandler::*;
    [Bandizip, SevenZip, WinRar]
        .into_iter()
        .filter(|s| registered_path(*s).is_some())
        .collect()
}

pub(crate) fn application(source: PinnedHandler) -> Option<PathBuf> {
    let exe = match source {
        PinnedHandler::Bandizip => "Bandizip.exe",
        PinnedHandler::SevenZip => "7zFM.exe",
        PinnedHandler::WinRar => "WinRAR.exe",
        PinnedHandler::SendTo | PinnedHandler::Registered(_) => return None,
    };
    let path = registered_path(source)?.with_file_name(exe);
    crate::menu_apps::discovery::candidate(&path).then_some(path)
}

pub(crate) fn branch_application(label: &str) -> Option<PathBuf> {
    discovery::icon(label).or_else(|| package::icon(label))
}

pub(super) fn package_for(
    paths: &[PathBuf],
    label: &str,
    source: PinnedHandler,
    blocked: &[String],
) -> Option<GUID> {
    if matches!(source, PinnedHandler::Registered(_)) {
        return package::resolve(label, &discovery::Selection::inspect(paths)?, blocked);
    }
    cascade::package(source, blocked)
}

pub(super) fn context(
    hwnd: HWND,
    paths: &[PathBuf],
    source: PinnedHandler,
    blocked: &[String],
    cascade: Option<&str>,
) -> Option<IContextMenu> {
    if matches!(source, PinnedHandler::Registered(_)) {
        let selection = discovery::Selection::inspect(paths)?;
        let candidate = discovery::classic(&selection, cascade?, blocked)?;
        return initialize(
            hwnd,
            paths,
            candidate.class,
            Some(HKEY(candidate.key.as_raw())),
        );
    }
    if !eligible(paths, source, blocked) {
        return None;
    }
    let (id, handler) = registration(source)?;
    let cls = GUID::from_u128(id);
    let name = format!("{{{cls:?}}}");
    if !policy_allows(&name) {
        return None;
    }
    // 混选时两类都必须明确注册同一处理器. 只构造一份完整选区, 不把首项的类套到其他项
    let mut files = false;
    let mut folders = false;
    for path in paths {
        if path.symlink_metadata().ok()?.is_dir() {
            folders = true;
        } else {
            files = true;
        }
    }
    let file_key = if files {
        Some(class_key("*", handler, &name)?)
    } else {
        None
    };
    let folder_key = if folders {
        Some(class_key("Directory", handler, &name)?)
    } else {
        None
    };
    let key = match (&file_key, &folder_key) {
        (Some(key), None) | (None, Some(key)) => Some(HKEY(key.as_raw())),
        _ => None,
    };
    initialize(hwnd, paths, cls, key)
}

fn initialize(hwnd: HWND, paths: &[PathBuf], cls: GUID, key: Option<HKEY>) -> Option<IContextMenu> {
    let data: IDataObject = items_ui_object(hwnd, paths).ok()?;
    initialize_with_data(&data, cls, key)
}

fn initialize_with_data(data: &IDataObject, cls: GUID, key: Option<HKEY>) -> Option<IContextMenu> {
    // 仅在已初始化 OLE 的隔离宿主 STA 调用, 数据对象和只读类键保持有效直到初始化返回
    // 同一 STA 负责查询, 处理子菜单消息和释放接口
    unsafe {
        let init: IShellExtInit = CoCreateInstance(&cls, None, CLSCTX_INPROC_SERVER).ok()?;
        init.Initialize(None, data, key).ok()?;
        init.cast().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_eligible_selections_and_explicit_classes_enter_the_host() {
        let files = [PathBuf::from(r"C:\sample\a"), PathBuf::from(r"C:\sample\b")];
        for source in [
            PinnedHandler::Bandizip,
            PinnedHandler::SevenZip,
            PinnedHandler::WinRar,
        ] {
            assert!(eligible(&files, source, &[]));
            let id = GUID::from_u128(registration(source).unwrap().0);
            assert!(!eligible(&files, source, &[format!("{{{id:?}}}")]));
            assert!(!eligible(
                &files,
                source,
                &[format!("{id:?}").to_ascii_lowercase()]
            ));
            assert!(!eligible(&[], source, &[]));
            assert!(!eligible(&[PathBuf::from(r"C:\")], source, &[]));
            assert!(!eligible(
                &[files[0].clone(), PathBuf::from(r"C:\other\b")],
                source,
                &[]
            ));
            assert!(!eligible(&vec![files[0].clone(); 65], source, &[]));
        }
        assert!(!eligible(&files, PinnedHandler::SendTo, &[]));
    }
}
