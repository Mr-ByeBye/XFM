use super::{Mac, file_url, preview};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSMenu, NSPasteboard, NSPasteboardTypeFileURL, NSResponder,
    NSServicesMenuRequestor, NSView,
};
use objc2_foundation::{NSArray, NSObjectProtocol, NSString, NSURL, NSURLBookmarkCreationOptions};
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use xfm_platform::{FileOps, PreviewAccess};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

pub(super) fn alias(source: &Path) -> io::Result<PathBuf> {
    if preview::checked_access(source) != PreviewAccess::Local {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let folder = source.parent().ok_or_else(invalid)?;
    let name = source.file_name().ok_or_else(invalid)?;
    let meta = fs::symlink_metadata(source)?;
    if meta.is_symlink() || !(meta.is_dir() || meta.is_file()) {
        return Err(invalid());
    }
    // Foundation 写入会覆盖已有文件. 在本目录私有临时目录中制作真正的 Finder 替身, 再由内核排他提交
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let stage = folder.join(format!(".xfm-alias-{}-{nonce}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    let file = stage.join("bookmark");
    let result = autoreleasepool(|_| {
        let data = file_url(source, meta.is_dir())?
            .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
                NSURLBookmarkCreationOptions::SuitableForBookmarkFile,
                None,
                None,
            )
            .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
        NSURL::writeBookmarkData_toURL_options_error(&data, &*file_url(&file, false)?, 0)
            .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
        for i in 1..=1000 {
            let mut label = name.to_owned();
            label.push(" ");
            label.push(xfm_core::tr("替身"));
            if i > 1 {
                label.push(format!(" {i}"));
            }
            let dest = folder.join(label);
            match Mac.rename_exclusive(&file, &dest) {
                Ok(()) => return Ok(dest),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    });
    if result.is_err()
        && let Err(err) = fs::remove_file(&file)
        && err.kind() != io::ErrorKind::NotFound
    {
        eprintln!("alias staging: {:?}", err.kind());
    }
    if let Err(err) = fs::remove_dir(stage) {
        eprintln!("alias directory: {:?}", err.kind());
    }
    result
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn parse_shortcut(line: &str) -> Option<(String, String)> {
    let (name, tail) = line.strip_suffix(')')?.rsplit_once(" (")?;
    (!name.trim().is_empty() && !name.chars().any(char::is_control) && uuid(tail))
        .then(|| (name.to_owned(), tail.to_owned()))
}

pub(super) fn shortcuts() -> io::Result<Vec<(String, String)>> {
    let output = Command::new("/usr/bin/shortcuts")
        .args(["list", "--show-identifiers"])
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut rows = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse_shortcut)
        .collect::<Vec<_>>();
    rows.sort_unstable();
    // 不按重名匹配, 也不向菜单暴露脚本内容
    rows.dedup();
    for chunk in rows.chunk_by_mut(|a, b| a.0 == b.0) {
        if chunk.len() > 1 {
            for (name, id) in chunk {
                name.push_str(&format!(" ({})", &id[..8]));
            }
        }
    }
    if rows.is_empty() && !output.stdout.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(rows)
}

pub(super) fn run_shortcut(id: &str, paths: &[PathBuf]) -> io::Result<()> {
    if !uuid(id)
        || paths.is_empty()
        || paths
            .iter()
            .any(|p| !p.is_absolute() || fs::symlink_metadata(p).is_err())
    {
        return Err(invalid());
    }
    let status = Command::new("/usr/bin/shortcuts")
        .args(["run", id, "-i"])
        .args(paths)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(xfm_core::tr("快捷指令未完成")));
    }
    Ok(())
}

define_class!(
    // 仅在服务菜单跟踪期间拥有焦点, 不读写通用剪贴板, 不接受服务回写文件
    #[unsafe(super = NSResponder)]
    #[thread_kind = MainThreadOnly]
    #[name = "XFMFileServicesResponder"]
    #[ivars = Vec<Retained<NSURL>>]
    struct FileServices;
    unsafe impl NSObjectProtocol for FileServices {}
    impl FileServices {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> bool { true }

        #[unsafe(method(validRequestorForSendType:returnType:))]
        fn requestor(&self, send: Option<&NSString>, receive: Option<&NSString>) -> *mut AnyObject {
            // NSPasteboardTypeFileURL 为 AppKit 的静态字符串, self 由 services 保持至同步菜单关闭
            if (send == Some(unsafe { NSPasteboardTypeFileURL }) || send == Some(&super::file_services::filenames())) && receive.is_none_or(|v|v.is_empty()) {
                std::ptr::from_ref(self).cast_mut().cast()
            } else { std::ptr::null_mut() }
        }
    }
    unsafe impl NSServicesMenuRequestor for FileServices {
        #[unsafe(method(writeSelectionToPasteboard:types:))]
        fn write(&self, board: &NSPasteboard, types: &NSArray<NSString>) -> bool {
            // 服务声明决定写入路径列表还是文件 URL
            if types.containsObject(&super::file_services::filenames()) {
                super::file_services::write_names(board,self.ivars())
            } else if !types.containsObject(unsafe { NSPasteboardTypeFileURL }) { false } else {
            let items = self.ivars().iter().cloned().map(ProtocolObject::from_retained).collect::<Vec<_>>();
            board.clearContents();
            board.writeObjects(&NSArray::from_retained_slice(&items))
            }
        }
    }
);

pub(super) unsafe fn services(
    view: std::ptr::NonNull<std::ffi::c_void>,
    paths: &[PathBuf],
) -> io::Result<()> {
    let main = MainThreadMarker::new().ok_or_else(invalid)?;
    if paths.is_empty() {
        return Err(invalid());
    }
    autoreleasepool(|_| {
        // 主线程持有内容视图和选区, 跟踪结束后恢复窗口响应者和原服务菜单
        let view =
            unsafe { Retained::retain(view.cast::<NSView>().as_ptr()) }.ok_or_else(invalid)?;
        let window = view.window().ok_or_else(invalid)?;
        let urls = paths
            .iter()
            .map(|p| file_url(p, false))
            .collect::<io::Result<Vec<_>>>()?;
        let responder = FileServices::alloc(main).set_ivars(urls);
        let responder: Retained<FileServices> = unsafe { msg_send![super(responder), init] };
        let old = window.firstResponder();
        if !window.makeFirstResponder(Some(&responder)) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let app = NSApplication::sharedApplication(main);
        let previous = app.servicesMenu();
        let menu = NSMenu::new(main);
        // AppKit 静态类型在整个应用生命周期有效
        let types = NSArray::from_slice(&[
            unsafe { NSPasteboardTypeFileURL },
            &super::file_services::filenames(),
        ]);
        app.registerServicesMenuSendTypes_returnTypes(&types, &NSArray::new());
        app.setServicesMenu(Some(&menu));
        menu.update();
        let available = menu.numberOfItems() > 0;
        if available {
            let point =
                view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
            menu.popUpMenuPositioningItem_atLocation_inView(None, point, Some(&view));
        }
        app.setServicesMenu(previous.as_deref());
        if window
            .firstResponder()
            .is_some_and(|current| std::ptr::eq::<NSResponder>(&*current, &**responder))
        {
            window.makeFirstResponder(old.as_deref());
        }
        if !available {
            return Err(io::Error::other(xfm_core::tr("暂无可用项")));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_require_system_ids_and_paths() {
        let id = "CCB7EE1E-F4B5-4192-8419-D48A18001C79";
        assert_eq!(
            parse_shortcut(&format!("Copy (PDF) ({id})")),
            Some(("Copy (PDF)".into(), id.into()))
        );
        assert!(parse_shortcut("Title (--help)").is_none());
        assert!(run_shortcut(id, &["relative".into()]).is_err());
        assert!(run_shortcut("--help", &["/".into()]).is_err());
    }
    #[test]
    fn alias_is_a_real_bookmark_and_does_not_replace_an_existing_file() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("xfm-alias-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let source = root.join("Example.txt");
        fs::write(&source, b"original").unwrap();
        let first = alias(&source).unwrap();
        let second = alias(&source).unwrap();
        assert_ne!(first, second);
        for file in [first, second] {
            assert!(!fs::symlink_metadata(&file).unwrap().is_symlink());
            assert!(
                NSURL::bookmarkDataWithContentsOfURL_error(&file_url(&file, false).unwrap())
                    .is_ok()
            );
            fs::remove_file(file).unwrap();
        }
        assert_eq!(fs::read(&source).unwrap(), b"original");
        fs::remove_file(source).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
