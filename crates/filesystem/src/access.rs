//! 只解释这一次枚举的错误, 不再次探测可能离线的卷或网络共享
use std::{io, path::Path};
#[cfg(windows)]
use windows::Win32::Foundation::*;
use xfm_platform::DriveKind;

#[cfg(target_os = "macos")]
pub fn directory_hint(path: &Path, drive: Option<DriveKind>, error: &io::Error) -> &'static str {
    use io::ErrorKind::*;
    let network = drive == Some(DriveKind::Network);
    match error.kind() {
        TimedOut => "读取超时, 请检查连接后重试",
        PermissionDenied if network => "网络访问被拒绝, 请检查凭据和共享权限",
        PermissionDenied => "访问被拒绝, 请检查文件夹权限和系统设置中的隐私与安全性 > 文件与文件夹",
        NetworkUnreachable | HostUnreachable | NotConnected | ConnectionReset
        | ConnectionAborted => "网络位置不可用, 请检查网络和共享路径",
        NotFound if network => "网络位置不可用, 请检查网络和共享路径",
        NotFound if path.parent() == Some(Path::new("/Volumes")) => {
            "磁盘已断开或未挂载, 请检查连接"
        }
        NotFound => "找不到文件夹, 请检查路径",
        _ if network => "网络位置不可用, 请检查网络和共享路径",
        _ => "无法读取目录",
    }
}
#[cfg(target_os = "macos")]
#[test]
fn mounted_directory_failures_do_not_guess_volume_encryption() {
    for (drive, code, expected) in [
        (
            Some(DriveKind::Network),
            io::ErrorKind::PermissionDenied,
            "网络访问被拒绝",
        ),
        (None, io::ErrorKind::NotFound, "磁盘已断开"),
        (None, io::ErrorKind::TimedOut, "读取超时"),
    ] {
        assert!(
            directory_hint(Path::new("/Volumes/Test"), drive, &code.into()).starts_with(expected)
        )
    }
}

#[cfg(windows)]
pub fn directory_hint(path: &Path, drive: Option<DriveKind>, error: &io::Error) -> &'static str {
    let root = path.is_absolute() && path.parent().is_none();
    let network = drive == Some(DriveKind::Network);
    let code = error.raw_os_error().unwrap_or_default();
    if code == FVE_E_LOCKED_VOLUME.0 {
        return "BitLocker 卷已锁定, 请解锁后重试";
    }
    match WIN32_ERROR(code as u32) {
        ERROR_NOT_READY | ERROR_NO_MEDIA_IN_DRIVE | ERROR_DISK_CHANGE => {
            "驱动器未就绪, 请检查介质后重试"
        }
        ERROR_BAD_NETPATH
        | ERROR_NETNAME_DELETED
        | ERROR_BAD_NET_NAME
        | ERROR_CONNECTION_UNAVAIL
        | ERROR_NETWORK_UNREACHABLE
        | ERROR_NO_NET_OR_BAD_PATH
        | ERROR_NO_NETWORK
        | ERROR_NOT_CONNECTED
        | ERROR_HOST_UNREACHABLE => "网络位置不可用, 请检查网络和共享路径",
        ERROR_NETWORK_ACCESS_DENIED | ERROR_LOGON_FAILURE => "网络访问被拒绝, 请检查凭据和共享权限",
        ERROR_DEVICE_NOT_CONNECTED
        | ERROR_DEV_NOT_EXIST
        | ERROR_INVALID_DRIVE
        | ERROR_DEVICE_NOT_AVAILABLE
            if !network =>
        {
            "设备已断开或盘符不可用, 请检查连接"
        }
        ERROR_IO_DEVICE | ERROR_DISK_CORRUPT | ERROR_FILE_CORRUPT | ERROR_UNRECOGNIZED_VOLUME => {
            "无法读取磁盘数据, 请检查设备和文件系统"
        }
        ERROR_SEM_TIMEOUT | ERROR_TIMEOUT => "读取超时, 请检查连接后重试",
        _ => match error.kind() {
            io::ErrorKind::TimedOut => "读取超时, 请检查连接后重试",
            io::ErrorKind::PermissionDenied if network => "网络访问被拒绝, 请检查凭据和共享权限",
            io::ErrorKind::PermissionDenied if root => "访问被拒绝, 请检查权限或确认磁盘是否已解锁",
            io::ErrorKind::PermissionDenied => "访问被拒绝, 请检查文件夹权限",
            io::ErrorKind::NotFound if root && network => "网络位置不可用, 请检查网络和共享路径",
            io::ErrorKind::NotFound if root => "设备已断开或盘符不可用, 请检查连接",
            io::ErrorKind::NotFound => "找不到文件夹, 请检查路径",
            _ => "无法读取目录",
        },
    }
}

#[cfg(windows)]
#[test]
fn diagnose_without_probing_or_assuming_encryption() {
    let hint = |path: &str, kind, code| {
        directory_hint(Path::new(path), kind, &io::Error::from_raw_os_error(code))
    };
    let root = r"X:\";
    assert!(hint(root, None, 21).contains("未就绪"));
    assert!(hint(root, Some(DriveKind::Removable), 1167).contains("断开"));
    assert!(hint(root, None, FVE_E_LOCKED_VOLUME.0).contains("BitLocker"));
    assert!(!hint(root, None, 5).contains("BitLocker"));
    assert!(hint(root, Some(DriveKind::Network), 5).contains("凭据"));
    assert!(hint(r"\\host\share", Some(DriveKind::Network), 53).contains("网络"));
    assert!(hint(root, None, 3).contains("盘符"));
    assert!(hint(r"X:\missing", None, 3).contains("文件夹"));
    assert!(hint(root, None, 121).contains("超时"));
}
