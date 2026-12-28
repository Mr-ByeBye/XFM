use std::{
    ffi::OsString,
    io,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
};

use windows::Win32::System::{
    SystemInformation::GetSystemDirectoryW, Threading::CREATE_NEW_CONSOLE,
};
use xfm_platform::TerminalKind;

pub(super) fn program(directory: &Path, kind: TerminalKind) -> io::Result<(PathBuf, &'static str)> {
    if matches!(kind, TerminalKind::Cmd)
        && matches!(
            directory.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            xfm_core::tr("CMD 无法以网络共享路径作为当前目录"),
        ));
    }
    let system = system_directory()?;
    let (program, argument) = match kind {
        TerminalKind::Cmd => ("cmd.exe", "/D"),
        TerminalKind::PowerShell => ("WindowsPowerShell/v1.0/powershell.exe", "-NoLogo"),
    };
    Ok((system.join(program), argument))
}

pub(super) fn system_directory() -> io::Result<PathBuf> {
    let mut path = [0; 1024];
    // Windows 写入调用者提供的 UTF-16 缓冲区.
    let count = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if count == 0 {
        return Err(io::Error::last_os_error());
    }
    if count >= path.len() {
        return Err(io::Error::other(xfm_core::tr("无法读取 Windows 系统目录")));
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..count])))
}

pub(super) fn unlock_hint(code: windows::core::HRESULT) -> xfm_platform::UnlockHint {
    use windows::Win32::Foundation::{E_ACCESSDENIED, FVE_E_LOCKED_VOLUME};
    match code {
        FVE_E_LOCKED_VOLUME => xfm_platform::UnlockHint::Locked,
        E_ACCESSDENIED => xfm_platform::UnlockHint::CheckAccess,
        _ => xfm_platform::UnlockHint::None,
    }
}
#[test]
fn no_bitlocker_prompt_for_empty_or_unready_media() {
    use windows::Win32::Foundation::*;
    use xfm_platform::UnlockHint;
    for code in [ERROR_NO_MEDIA_IN_DRIVE, ERROR_NOT_READY, ERROR_DISK_CHANGE] {
        assert_eq!(unlock_hint(code.to_hresult()), UnlockHint::None);
    }
    assert_eq!(unlock_hint(E_ACCESSDENIED), UnlockHint::CheckAccess);
    assert_eq!(unlock_hint(FVE_E_LOCKED_VOLUME), UnlockHint::Locked);
}

fn unlock_command(root: &Path) -> io::Result<Command> {
    // 仅传递 X:\ 形式的盘符. 用户直接在 Windows 解锁界面输入凭据
    let raw = root.as_os_str().as_encoded_bytes();
    if !matches!(raw, [letter,b':',b'\\'] if letter.is_ascii_alphabetic()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut cmd = Command::new(system_directory()?.join("bdeunlock.exe"));
    cmd.arg(root);
    Ok(cmd)
}

pub(super) fn unlock_drive(root: &Path) -> io::Result<()> {
    if !matches!(
        crate::drive_kind(root),
        xfm_platform::DriveKind::Fixed | xfm_platform::DriveKind::Removable
    ) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    unlock_command(root)?.spawn().map(|_| ())
}

#[test]
fn unlock_only_sends_a_local_root_to_windows() {
    for invalid in [r"\\host\share", r"C:\dir", "C:", "C:\\..", "D:\\ /x"] {
        assert!(unlock_command(Path::new(invalid)).is_err());
    }
    let cmd = unlock_command(Path::new(r"D:\")).unwrap();
    assert_eq!(cmd.get_args().count(), 1);
    assert_eq!(
        Path::new(cmd.get_program()),
        system_directory().unwrap().join("bdeunlock.exe")
    );
}
pub(super) fn open(directory: &Path, kind: TerminalKind) -> io::Result<()> {
    let (program, argument) = program(directory, kind)?;
    // 当前目录单独传给系统,路径不会被当作命令的一部分.
    Command::new(program)
        .arg(argument)
        .current_dir(directory)
        .creation_flags(CREATE_NEW_CONSOLE.0)
        .spawn()?;
    Ok(())
}
