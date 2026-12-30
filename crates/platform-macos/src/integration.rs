use super::{file_url, url_path};
use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSError, NSString, NSURL};
use std::{fs, io, path::Path, sync::mpsc, time::Duration};
use xfm_platform::{ExternalTarget, FolderHandler};

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSRegisterURL(url: *const std::ffi::c_void, update: u8) -> i32;
}

fn register_viewer(app: &NSURL) -> io::Result<()> {
    // NSURL 与 CFURLRef 可桥接. 借用有效的本机应用包 URL, 同步刷新本应用的声明
    let status = unsafe { LSRegisterURL(std::ptr::from_ref(app).cast(), 1) };
    if status != 0 {
        return Err(io::Error::other(format!(
            "Launch Services (OSStatus {status})"
        )));
    }
    Ok(())
}

pub(super) fn target(text: &str) -> io::Result<ExternalTarget> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("仅支持本机文件地址"),
        )
    };
    if !text.starts_with("file:///") && !text.starts_with("file://localhost/")
        || text.to_ascii_lowercase().contains("%00")
    {
        return Err(invalid());
    }
    let url = NSURL::URLWithString(&NSString::from_str(text)).ok_or_else(invalid)?;
    if !url.isFileURL() || url.path().is_none() {
        return Err(invalid());
    }
    let path = url_path(&url);
    if !path.is_absolute() {
        return Err(invalid());
    }
    if fs::symlink_metadata(&path)?.is_dir() {
        Ok(ExternalTarget::Folder(path))
    } else {
        Ok(ExternalTarget::Reveal(path))
    }
}

fn current(workspace: &NSWorkspace, folder: &NSURL) -> io::Result<FolderHandler> {
    let app = workspace
        .URLForApplicationToOpenURL(folder)
        .ok_or_else(|| io::Error::other(xfm_core::tr("无法读取默认文件浏览器")))?;
    Ok(FolderHandler {
        app: url_path(&app),
        installed: std::env::current_exe()?
            == Path::new("/Applications/XFM.app/Contents/MacOS/XFM"),
    })
}

// NSWorkspace 按目标文件类型设置默认程序. 用独立的普通文件夹探测, 不借用用户选中的目录或应用包
pub(super) fn handler(change: Option<(FolderHandler, bool)>) -> io::Result<FolderHandler> {
    let dir = std::env::temp_dir().join(format!(
        "xfm-handler-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let result = file_url(&dir, true).and_then(|folder| update(&folder, change));
    fs::remove_dir(&dir)?;
    result
}

fn update(folder: &NSURL, change: Option<(FolderHandler, bool)>) -> io::Result<FolderHandler> {
    let workspace = NSWorkspace::sharedWorkspace();
    let state = current(&workspace, folder)?;
    let Some((expected, xfm)) = change else {
        return Ok(state);
    };
    if !state.installed || state != expected {
        return Err(io::Error::other(xfm_core::tr(
            "请从应用程序启动 XFM 并刷新当前设置",
        )));
    }
    if !state.xfm() && !state.finder() {
        return Err(io::Error::other(xfm_core::tr(
            "检测到其他文件浏览器, 未更改关联",
        )));
    }
    if state.xfm() == xfm {
        return Ok(state);
    }
    if !objc2::available!(macos = 12.0) {
        return Err(io::Error::other(xfm_core::tr("需要 macOS 12 或更高版本")));
    }
    let app = if xfm {
        let url = file_url(Path::new("/Applications/XFM.app"), true)?;
        register_viewer(&url)?;
        // 刷新注册不会授权改变默认程序, 如系统已切换至其他文件管理器则停止
        let actual = current(&workspace, folder)?;
        if actual.xfm() {
            return Ok(actual);
        }
        if actual != expected {
            return Err(io::Error::other(xfm_core::tr(
                "检测到其他文件浏览器, 未更改关联",
            )));
        }
        url
    } else {
        workspace
            .URLForApplicationWithBundleIdentifier(&NSString::from_str("com.apple.finder"))
            .ok_or_else(|| io::Error::other(xfm_core::tr("未找到访达")))?
    };
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |error: *mut NSError| {
        let _ = tx.send(error.is_null());
    });
    workspace.setDefaultApplicationAtURL_toOpenContentTypeOfFileAtURL_completionHandler(
        &app,
        folder,
        Some(&done),
    );
    // 仅在后台线程等待系统确认. 超时后不重试, 避免用户收到重复弹窗
    if !rx
        .recv_timeout(Duration::from_secs(90))
        .map_err(|_| io::Error::other(xfm_core::tr("等待系统确认超时, 请刷新")))?
    {
        return Err(io::Error::other(xfm_core::tr(
            "系统未批准或已取消, 请刷新确认",
        )));
    }
    // 系统完成回调有时早于关联生效. 只重读, 不重复提交或弹出确认
    for delay in [0, 80, 160, 320, 640] {
        std::thread::sleep(Duration::from_millis(delay));
        let after = current(&workspace, folder)?;
        if (xfm && after.xfm()) || (!xfm && after.finder()) {
            return Ok(after);
        }
        if !after.finder() && !after.xfm() {
            break;
        }
    }
    Err(io::Error::other(xfm_core::tr(
        "系统尚未切换默认程序, 请刷新确认",
    )))
}
