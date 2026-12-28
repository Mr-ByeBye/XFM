//! 此电脑的原生操作. 只接受固定命令, 不从选区或配置读取程序名和参数
use std::{io, num::NonZeroIsize, thread};

use windows::{
    Win32::{
        Foundation::{E_ABORT, ERROR_CANCELLED, ERROR_ELEVATION_REQUIRED, HWND, WIN32_ERROR},
        NetworkManagement::WNet::{RESOURCETYPE_DISK, WNetConnectionDialog, WNetDisconnectDialog},
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        },
        UI::{
            Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, PCWSTR, w},
};
use xfm_platform::ComputerAction;

fn drive_result(status: WIN32_ERROR) -> io::Result<()> {
    match status {
        WIN32_ERROR(0 | u32::MAX) | ERROR_CANCELLED => Ok(()),
        error => Err(io::Error::from_raw_os_error(error.0 as i32)),
    }
}

fn open_system_tool(mut launch: impl FnMut(PCWSTR) -> windows::core::Result<()>) -> io::Result<()> {
    // 只在需要提升权限时请求系统授权, 拒绝授权后不重试
    let result = match launch(w!("open")) {
        Err(e) if e.code() == ERROR_ELEVATION_REQUIRED.to_hresult() => launch(w!("runas")),
        other => other,
    };
    match result {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() || e.code() == E_ABORT => Ok(()),
        other => other.map_err(io::Error::from),
    }
}

pub(super) fn perform(owner: NonZeroIsize, action: ComputerAction) -> io::Result<()> {
    let program = match action {
        ComputerAction::Manage => "mmc.exe",
        ComputerAction::Rename => "SystemPropertiesComputerName.exe",
        ComputerAction::MapDrive | ComputerAction::DisconnectDrive => {
            let hwnd = HWND(owner.get() as *mut _);
            // 只借用窗口句柄作为对话框所有者. 连接和断开均由用户在系统窗口中选择
            let status = unsafe {
                if action == ComputerAction::MapDrive {
                    WNetConnectionDialog(hwnd, RESOURCETYPE_DISK.0)
                } else {
                    WNetDisconnectDialog(Some(hwnd), RESOURCETYPE_DISK.0)
                }
            };
            return drive_result(status);
        }
    };
    thread::Builder::new()
        .name("xfm-computer-dialog".into())
        .spawn(move || {
            let system = super::terminal::system_directory()?;
            let directory = HSTRING::from(system.as_os_str());
            let file = HSTRING::from(system.join(program).as_os_str());
            let args = (action == ComputerAction::Manage).then(|| {
                let mut arg = std::ffi::OsString::from("\"");
                arg.push(system.join("compmgmt.msc"));
                arg.push("\"");
                HSTRING::from(arg.as_os_str())
            });
            // 独立 STA 在 Shell 完成交接后退出. 参数缓冲区在调用期间有效, 不取得进程句柄
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?
            };
            let result = open_system_tool(|verb| {
                let mut request = SHELLEXECUTEINFOW {
                    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                    hwnd: HWND(owner.get() as *mut _),
                    fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                    lpVerb: verb,
                    lpFile: PCWSTR(file.as_ptr()),
                    lpParameters: args.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
                    lpDirectory: PCWSTR(directory.as_ptr()),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                // 只转交固定的系统程序, HWND 保持由主窗口所有
                unsafe { ShellExecuteExW(&mut request) }
            });
            // 与本线程成功的初始化配对, 包括取消和失败路径
            unsafe { CoUninitialize() };
            result
        })?
        .join()
        .map_err(|_| io::Error::other(xfm_core::tr("Windows Shell 打开线程异常退出")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND};
    #[test]
    fn network_dialog_dismissal_is_not_a_failure() {
        for status in [WIN32_ERROR(0), WIN32_ERROR(u32::MAX), ERROR_CANCELLED] {
            assert!(drive_result(status).is_ok());
        }
        assert_eq!(
            drive_result(ERROR_ACCESS_DENIED).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn elevate_only_on_740_and_never_retry_a_cancelled_prompt() {
        for (code, count, success) in [
            (ERROR_ELEVATION_REQUIRED, 2, true),
            (ERROR_CANCELLED, 1, true),
            (ERROR_ACCESS_DENIED, 1, false),
            (ERROR_FILE_NOT_FOUND, 1, false),
        ] {
            let mut calls = 0;
            let result = open_system_tool(|verb| {
                calls += 1;
                // 测试回调只接收上方的静态 UTF-16 动词
                assert_eq!(
                    unsafe { verb.to_string() }.unwrap(),
                    if calls == 1 { "open" } else { "runas" }
                );
                Err(windows::core::Error::from_hresult(
                    if calls == 1 { code } else { ERROR_CANCELLED }.to_hresult(),
                ))
            });
            assert_eq!(calls, count);
            assert_eq!(result.is_ok(), success);
        }
        let mut calls = 0;
        open_system_tool(|_| {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
    }
}
