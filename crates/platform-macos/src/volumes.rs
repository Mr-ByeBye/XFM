use super::*;
use objc2_foundation::{NSNumber, NSString};
use xfm_platform::DriveKind;

pub(super) fn flag(url: &NSURL, key: &NSString) -> Option<bool> {
    let mut value = None;
    // 使用 Foundation 资源键, 输出值限于当前自动释放池, 类型检查后取值
    unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
    Some(value?.downcast::<NSNumber>().ok()?.boolValue())
}

pub(super) fn token(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if !path.starts_with("/Volumes") || path.parent() != Some(Path::new("/Volumes")) {
        return None;
    }
    autoreleasepool(|_| {
        let mounts = search::mounts().ok()?;
        let url = file_url(path, true).ok()?;
        if kind(&url, &mounts) != Some(DriveKind::Removable) {
            return None;
        }
        let m = std::fs::symlink_metadata(path).ok()?;
        if !m.is_dir() {
            return None;
        }
        let mut value = None;
        // 使用本地可弹出卷的系统 UUID, 不对名称相同的其他卷复用授权
        unsafe {
            url.getResourceValue_forKey_error(
                &mut value,
                objc2_foundation::NSURLVolumeUUIDStringKey,
            )
        }
        .ok()?;
        let uuid = value?.downcast::<NSString>().ok()?.to_string();
        (!uuid.is_empty()).then(|| format!("{}:{}:{}", m.dev(), m.ino(), uuid))
    })
}

pub(super) fn alias(path: &Path, dir: &Path) -> io::Result<()> {
    use xfm_platform::FileOps;
    let mut leaf = path
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_os_string();
    leaf.push(".alias");
    let dest = dir.join(leaf);
    let guard = Mac.guard_directory(dir)?;
    let stamp = Mac.inspect_open_file(&guard)?.stamp;
    let file = file_url(path, std::fs::symlink_metadata(path)?.is_dir())?;
    let data = file
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            objc2_foundation::NSURLBookmarkCreationOptions::SuitableForBookmarkFile,
            None,
            None,
        )
        .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
    let tmp = dir.join(format!(
        ".xfm-alias-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir(&tmp)?;
    let stage = tmp.join("item");
    let result = (|| {
        let url = file_url(&stage, false)?;
        NSURL::writeBookmarkData_toURL_options_error(&data, &url, 0)
            .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
        if Mac.inspect(dir)?.stamp.id != stamp.id {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Mac.rename_exclusive(&stage, &dest)
    })();
    if result.is_err() && Mac.inspect(dir).is_ok_and(|v| v.stamp.id == stamp.id) {
        let _ = std::fs::remove_file(stage);
    }
    let _ = std::fs::remove_dir(tmp);
    result
}

pub(super) fn kind(url: &NSURL, mounts: &[(PathBuf, u32)]) -> Option<DriveKind> {
    let path = url_path(url);
    let (_, flags) = mounts.iter().find(|(p, _)| p == &path)?;
    if flags & libc::MNT_LOCAL as u32 == 0 {
        return Some(DriveKind::Network);
    }
    // 只查询本地挂载点. 通过系统常量取得属性, 不根据卷名推断介质
    Some(
        if path != Path::new("/")
            && flag(url, unsafe { objc2_foundation::NSURLVolumeIsEjectableKey }) == Some(true)
        {
            DriveKind::Removable
        } else {
            DriveKind::Fixed
        },
    )
}

#[test]
fn make_and_resolve_finder_alias_without_overwriting() -> io::Result<()> {
    let base = std::env::temp_dir().canonicalize()?.join(format!(
        "xfm-alias-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&base)?;
    let path = base.join("文档 1.txt");
    std::fs::write(&path, b"ok")?;
    Mac.create_shortcuts(std::slice::from_ref(&path), &base)?;
    let link = base.join("文档 1.txt.alias");
    assert_eq!(shortcut(&link).as_deref(), path.to_str());
    assert!(
        Mac.create_shortcuts(std::slice::from_ref(&path), &base)
            .is_err()
    );
    assert_eq!(std::fs::read(&path)?, b"ok");
    assert!(token(&base).is_none());
    std::fs::remove_file(link)?;
    std::fs::remove_file(path)?;
    std::fs::remove_dir(base)
}
pub(super) fn shortcut(path: &Path) -> Option<String> {
    if let Ok(target) = std::fs::read_link(path) {
        return target.into_os_string().into_string().ok();
    }
    autoreleasepool(|_| {
        use objc2_foundation::{NSURLBookmarkResolutionOptions as Options, NSURLIsAliasFileKey};
        let url = file_url(path, false).ok()?;
        // 只在本地检查 Finder 替身, 禁止解析时弹窗或自动挂载目标
        if flag(&url, unsafe { NSURLIsAliasFileKey }) != Some(true) {
            return None;
        }
        let dest = NSURL::URLByResolvingAliasFileAtURL_options_error(
            &url,
            Options::WithoutUI | Options::WithoutMounting,
        )
        .ok()?;
        if !dest.isFileURL() {
            return None;
        }
        url_path(&dest).into_os_string().into_string().ok()
    })
}
