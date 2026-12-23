//! 只查询系统注册和用户明确选择的目录. 所有可能等待同步客户端的调用在短命 Shell 进程中执行.
use crate::shell_worker::Worker;
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    time::{Duration, Instant},
};
use windows::{
    Storage::Provider::StorageProviderSyncRootManager as Manager,
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle, QueryDosDeviceW,
        },
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
    core::PCWSTR,
};
use xfm_platform::{CloudRoot, DriveKind, Platform};

pub(super) const DISCOVER: u8 = 14;
pub(super) const VERIFY: u8 = 15;

fn request(data: Vec<u8>) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = Worker::start()?.exchange(data, deadline)?;
    if result.is_empty() {
        return Err(io::ErrorKind::NotConnected.into());
    }
    Ok(result)
}

pub(super) fn discover() -> io::Result<Vec<CloudRoot>> {
    Ok(serde_json::from_slice(&request(vec![DISCOVER])?)?)
}

pub(super) fn verify(path: &Path) -> io::Result<String> {
    let name = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let mut data = vec![VERIFY];
    data.extend_from_slice(name.as_bytes());
    String::from_utf8(request(data)?).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn disk(path: &Path) -> Option<u8> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    (matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|s| matches!(s, Component::Normal(_)))
        && !path.to_str()?.get(2..)?.contains([':', '\0']))
    .then_some(letter)
}

// 文件名, 卷标和盘符都可能重用. 用只读属性句柄核对卷序列号和目录 ID, 不请求正文或跟随末级链接.
fn fingerprint(path: &Path) -> Option<String> {
    let letter = disk(path)?;
    let root = PathBuf::from(format!("{}:\\", char::from(letter)));
    if !matches!(
        crate::drive_kind(&root),
        DriveKind::Fixed | DriveKind::Removable
    ) || path.is_symlink()
    {
        return None;
    }
    let handle = OpenOptions::new()
        .access_mode(0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // 借用的句柄在同步调用完成前有效. 不移交所有权.
    unsafe { GetFileInformationByHandle(HANDLE(handle.as_raw_handle()), &mut info).ok()? };
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || (info.nFileIndexLow == 0 && info.nFileIndexHigh == 0 && info.dwVolumeSerialNumber == 0)
    {
        return None;
    }
    Some(format!(
        "{:08x}-{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

pub(super) fn identity(path: &Path) -> Option<Vec<u8>> {
    fingerprint(path).map(String::into_bytes)
}

fn brand(id: &str) -> &'static str {
    // 不显示注册 ID 中的 SID, 账号名或本地化资源串.
    let id = id
        .split('!')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if id.contains("icloud") {
        "iCloud Drive"
    } else if id.contains("google") || id.contains("drivefs") {
        "Google Drive"
    } else if id.contains("onedrive") || id.contains("skydrive") {
        "OneDrive"
    } else if id.contains("dropbox") {
        "Dropbox"
    } else if id.contains("baidunetdisk")
        || id.contains("baiduyunguanjia")
        || id.contains("百度网盘")
    {
        "百度网盘"
    } else if id.contains("aliyundrive") || id.contains("alipan") || id.contains("阿里云盘") {
        "阿里云盘"
    } else if id.contains("quarkdrive")
        || id.contains("quarkcloud")
        || id.contains("quarkpan")
        || id.contains("夸克网盘")
    {
        "夸克网盘"
    } else if id.contains("weiyun") || id.contains("腾讯微云") {
        "腾讯微云"
    } else if id.contains("189cloud") || id.contains("tianyicloud") || id.contains("天翼云盘") {
        "天翼云盘"
    } else if id.contains("115drive") || id.contains("115cloud") || id.contains("115网盘") {
        "115网盘"
    } else {
        ""
    }
}

fn add(roots: &mut Vec<CloudRoot>, path: PathBuf, provider: &str, id: &str) {
    if roots.len() >= 128 || disk(&path).is_none() || id.is_empty() {
        return;
    }
    let mut registration = String::with_capacity(64);
    for byte in Sha256::digest(id.as_bytes()) {
        use std::fmt::Write;
        let _ = write!(registration, "{byte:02x}");
    }
    if roots.iter().any(|r| {
        r.registration == registration || r.path.as_os_str().eq_ignore_ascii_case(path.as_os_str())
    }) {
        return;
    }
    roots.push(CloudRoot {
        path,
        provider: provider.into(),
        registration,
    });
}

fn registered(roots: &mut Vec<CloudRoot>) -> windows::core::Result<()> {
    let list = Manager::GetCurrentSyncRoots()?;
    for i in 0..list.Size()?.min(128) {
        let Ok(info) = list.GetAt(i) else { continue };
        let (Ok(id), Ok(path)) = (info.Id(), info.Path().and_then(|p| p.Path())) else {
            continue;
        };
        let id = id.to_string_lossy();
        add(roots, PathBuf::from(path.to_os_string()), brand(&id), &id);
    }
    Ok(())
}

fn device_provider(target: &str) -> Option<(&'static str, &'static str)> {
    // 只看设备名, 不读取卷内文件, 也不匹配共享名, 盘符标签或用户目录.
    let name = target.strip_prefix(r"\device\")?.split('\\').next()?;
    if name.starts_with("drivefs") || name.starts_with("googledrivefs") {
        return Some(("drivefs", "Google Drive"));
    }
    for key in [
        "baidunetdisk",
        "baiduyunguanjia",
        "aliyundrive",
        "alipan",
        "quarkdrive",
        "quarkcloud",
        "quarkpan",
        "weiyun",
        "189cloud",
        "tianyicloud",
        "115drive",
        "115cloud",
        "iclouddrive",
        "onedrive",
        "dropbox",
    ] {
        if name.strip_prefix(key).is_some_and(|tail| {
            tail.trim_start_matches("fs")
                .bytes()
                .next()
                .is_none_or(|b| b.is_ascii_digit() || b"-_{".contains(&b))
        }) {
            return Some((key, brand(key)));
        }
    }
    None
}

fn drive_fs(path: &Path) -> Option<(&'static str, String)> {
    let name = [disk(path)? as u16, b':' as u16, 0];
    let mut device = [0; 1024];
    // 只查 DOS 设备映射, 不探测盘内目录. 输入以 NUL 结束, 输出缓冲区由当前栈帧拥有.
    if unsafe { QueryDosDeviceW(PCWSTR(name.as_ptr()), Some(&mut device)) } == 0 {
        return None;
    }
    let target = String::from_utf16(&device[..device.iter().position(|x| *x == 0)?])
        .ok()?
        .to_ascii_lowercase();
    let (key, provider) = device_provider(&target)?;
    Some((provider, format!("{key}!{target}!{}", fingerprint(path)?)))
}

pub(super) fn registrations() -> Option<Vec<u8>> {
    let mut roots = Vec::new();
    // 独立进程首次初始化 WinRT. registered 返回后所有接口均已释放, 同线程配对退出.
    let mut ok = false;
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
        ok = registered(&mut roots).is_ok();
        unsafe { RoUninitialize() };
    }
    for path in crate::Windows.drive_roots() {
        if let Some((provider, id)) = drive_fs(&path) {
            add(&mut roots, path, provider, &id);
        }
    }
    if !ok && roots.is_empty() {
        return None;
    }
    serde_json::to_vec(&roots).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_paths_are_local_and_directory_replacement_invalidates_the_link() {
        for name in [
            r"\\host\share",
            r"C:dir",
            r"C:\a\..\b",
            r"\\?\C:\",
            r"C:\foo:ads",
        ] {
            assert_eq!(disk(Path::new(name)), None);
        }
        let lab = tempfile::tempdir().unwrap();
        let path = lab.path().join("资料");
        std::fs::create_dir(&path).unwrap();
        let before = fingerprint(&path).unwrap();
        std::fs::rename(&path, lab.path().join("old")).unwrap();
        assert!(identity(&path).is_none());
        std::fs::create_dir(&path).unwrap();
        assert_ne!(fingerprint(&path).unwrap(), before);
    }

    #[test]
    fn redact_accounts_and_collapse_only_matching_registration_or_directory() {
        let mut roots = vec![];
        for (id, path) in [
            ("OneDrive!private-a", r"C:\one"),
            ("OneDrive!private-b", r"C:\two"),
            ("Other!private", r"c:\ONE"),
        ] {
            add(&mut roots, path.into(), brand(id), id);
        }
        assert_eq!(roots.len(), 2);
        assert_ne!(roots[0].registration, roots[1].registration);
        assert!(!serde_json::to_string(&roots).unwrap().contains("private"));
    }

    #[test]
    fn match_registered_provider_or_device_without_inspecting_account_or_share_names() {
        for (id, label) in [
            ("BaiduNetdisk!private", "百度网盘"),
            ("AliyunDrive!private", "阿里云盘"),
            ("QuarkDrive!private", "夸克网盘"),
            ("TencentWeiyun!private", "腾讯微云"),
            ("iCloudDrive!user", "iCloud Drive"),
            ("DriveFS!user", "Google Drive"),
        ] {
            assert_eq!(brand(id), label)
        }
        assert_eq!(brand("Other!BaiduNetdisk"), "");
        assert_eq!(
            device_provider(r"\device\drivefs123"),
            Some(("drivefs", "Google Drive"))
        );
        assert_eq!(
            device_provider(r"\device\alipanfs-123"),
            Some(("alipan", "阿里云盘"))
        );
        for id in [
            r"\device\harddiskvolume4\quarkdrive",
            r"\device\mup\server\aliyundrive",
            r"\device\alipanother",
            r"\??\c:\OneDrive",
        ] {
            assert!(device_provider(id).is_none())
        }
    }

    #[test]
    #[ignore = "仅在本机核对 WinRT, 不输出个人标识"]
    fn native_discovery() {
        let roots: Vec<CloudRoot> = serde_json::from_slice(&registrations().unwrap()).unwrap();
        eprintln!("registered roots = {}", roots.len());
    }
}
