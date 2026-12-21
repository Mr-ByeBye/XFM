use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

const TRAY: u32 = WM_APP + 0x427;
const ID: usize = 0x58464d;

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut info = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
        uCallbackMessage: TRAY,
        ..Default::default()
    };
    // 使用 exe 内的共享资源,避免任务栏文件夹图标设置影响托盘.
    unsafe {
        info.hIcon = GetModuleHandleW(None)
            .and_then(|module| {
                LoadIconW(Some(module.into()), PCWSTR(std::ptr::without_provenance(1)))
            })
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default();
    }
    info.szTip[..3].copy_from_slice(&[88, 70, 77]);
    info
}

fn installed(hwnd: HWND) -> bool {
    // 部分系统的 comctl32 不按名称导出 GetWindowSubclass.
    // 仅在此窗口上记录注册状态,不依赖应用清单选择的控件版本.
    unsafe { GetPropW(hwnd, w!("XFM.Tray")).0 == hwnd.0 }
}

const RESULT: u32 = TRAY + 1;
const ADD: u8 = 1;
const HIDE: u8 = 2;
const DELETE: u8 = 3;
const INFO: u8 = 4;
const WARNING: u8 = 5;

fn balloon(icon: &mut NOTIFYICONDATAW, text: &[u8], warning: bool) -> std::io::Result<()> {
    let invalid = std::io::ErrorKind::InvalidInput;
    let text = std::str::from_utf8(text).map_err(|_| invalid)?;
    if text.is_empty() || text.contains('\0') || text.encode_utf16().count() >= icon.szInfo.len() {
        return Err(invalid.into());
    }
    icon.uFlags = NIF_INFO | NIF_REALTIME;
    icon.dwInfoFlags =
        NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME | if warning { NIIF_WARNING } else { NIIF_INFO };
    icon.szInfoTitle[..3].copy_from_slice(&[88, 70, 77]);
    for (slot, ch) in icon.szInfo.iter_mut().zip(text.encode_utf16()) {
        *slot = ch;
    }
    Ok(())
}

// 后台调用. Explorer 的通知调用仍隔离在限时子进程内, 不创建第二个托盘图标
pub(super) fn transfer(hwnd: HWND, text: &str, warning: bool) {
    let in_background = || {
        let mut owner = 0;
        // SAFETY: 仅查询系统句柄及进程号, 不解引用 HWND, 窗口可能已关闭
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            owner == std::process::id() && GetForegroundWindow() != hwnd
        }
    };
    if !in_background() {
        return;
    }
    let action = if warning { WARNING } else { INFO };
    if installed(hwnd)
        && crate::interaction::tray_message(hwnd.0 as isize, action, text).unwrap_or(false)
    {
        return;
    }
    if in_background() {
        let flash = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_TRAY,
            uCount: 3,
            dwTimeout: 0,
        };
        // SAFETY: 同步调用期间结构体有效, 只闪烁任务栏按钮, 不激活窗口
        unsafe {
            let _ = FlashWindowEx(&flash);
        }
    }
}

pub(super) fn notify(input: &[u8]) -> std::io::Result<Vec<u8>> {
    let invalid = std::io::ErrorKind::InvalidInput;
    let (&action, raw) = input.split_first().ok_or(invalid)?;
    let (handle, payload) = raw.split_at_checked(size_of::<isize>()).ok_or(invalid)?;
    let hwnd = HWND(isize::from_le_bytes(handle.try_into().map_err(|_| invalid)?) as *mut _);
    if !matches!(action, INFO | WARNING) && !payload.is_empty() {
        return Err(invalid.into());
    }
    // 子进程只使用调用方已登记的窗口 ID, 不操作窗口的可见性
    let mut icon = data(hwnd);
    let ok = unsafe {
        match action {
            DELETE => Shell_NotifyIconW(NIM_DELETE, &icon).as_bool(),
            ADD if installed(hwnd) => {
                Shell_NotifyIconW(NIM_ADD, &icon).as_bool()
                    || Shell_NotifyIconW(NIM_MODIFY, &icon).as_bool()
            }
            HIDE if installed(hwnd) => Shell_NotifyIconW(NIM_MODIFY, &icon).as_bool(),
            INFO | WARNING if installed(hwnd) && GetForegroundWindow() != hwnd => {
                balloon(&mut icon, payload, action == WARNING)?;
                Shell_NotifyIconW(NIM_MODIFY, &icon).as_bool()
            }
            _ => false,
        }
    };
    Ok(vec![ok as u8])
}

fn enqueue(hwnd: HWND, action: u8) -> bool {
    use std::sync::{OnceLock, mpsc::*};
    static QUEUE: OnceLock<Option<SyncSender<(isize, u8, usize)>>> = OnceLock::new();
    let tx = QUEUE.get_or_init(|| {
        let (tx, rx) = sync_channel::<(isize, u8, usize)>(16);
        std::thread::Builder::new()
            .name("xfm-tray".into())
            .spawn(move || {
                for (id, action, token) in rx {
                    let ok = crate::interaction::tray(id, action).unwrap_or(false);
                    if action != DELETE {
                        // 消息在原窗口处理, 过期请求不再隐藏窗口
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(id as *mut _)),
                                RESULT,
                                WPARAM(token),
                                LPARAM(if ok { action as isize } else { 0 }),
                            );
                        }
                    }
                }
            })
            .ok()?;
        Some(tx)
    });
    static SERIAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    let ticket = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if action != DELETE
        && unsafe {
            SetPropW(
                hwnd,
                w!("XFM.TrayTicket"),
                Some(windows::Win32::Foundation::HANDLE(ticket as *mut _)),
            )
        }
        .is_err()
    {
        return false;
    }
    let sent = tx
        .as_ref()
        .is_some_and(|tx| tx.try_send((hwnd.0 as isize, action, ticket)).is_ok());
    if !sent && action != DELETE {
        // SAFETY: 当前窗口线程提交失败, 不保留永远等不到响应的请求编号
        unsafe {
            let _ = RemovePropW(hwnd, w!("XFM.TrayTicket"));
        }
    }
    sent
}

pub(super) fn set(hwnd: HWND, show: bool) -> bool {
    if installed(hwnd) == show {
        return true;
    }
    // 窗口销毁时由 WM_NCDESTROY 同步解除子类并删除托盘图标.
    unsafe {
        if !show {
            let _ = RemovePropW(hwnd, w!("XFM.TrayTicket"));
            enqueue(hwnd, DELETE);
            let _ = RemovePropW(hwnd, w!("XFM.Tray"));
            return RemoveWindowSubclass(hwnd, Some(proc), ID).as_bool();
        }
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        if !SetWindowSubclass(hwnd, Some(proc), ID, created as usize).as_bool() {
            return false;
        }
        if SetPropW(
            hwnd,
            w!("XFM.Tray"),
            Some(windows::Win32::Foundation::HANDLE(hwnd.0)),
        )
        .is_err()
            || !enqueue(hwnd, ADD)
        {
            let _ = RemovePropW(hwnd, w!("XFM.Tray"));
            let _ = RemoveWindowSubclass(hwnd, Some(proc), ID);
            return false;
        }
    }
    true
}

pub(super) fn hide(hwnd: HWND) -> bool {
    installed(hwnd) && enqueue(hwnd, HIDE)
}

pub(super) fn pin(hwnd: HWND, pin: bool) -> bool {
    // 不移动或激活窗口,只调整 Z 顺序.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(if pin { HWND_TOPMOST } else { HWND_NOTOPMOST }),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .is_ok()
            && (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0) == pin
    }
}

pub(super) fn restore(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(
            hwnd,
            if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        // 启动器指定 SW_HIDE 时首次 ShowWindow 会沿用启动参数, 确保一次呼出即可显示
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

unsafe extern "system" fn proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    created: usize,
) -> LRESULT {
    // Win32 在 UI 线程调用,菜单只在同步 TrackPopupMenu 期间有效.
    unsafe {
        if msg == WM_NCDESTROY {
            set(hwnd, false);
        } else if created != 0 && msg as usize == created {
            if !enqueue(hwnd, ADD) {
                restore(hwnd);
            }
        } else if msg == RESULT {
            if GetPropW(hwnd, w!("XFM.TrayTicket")).0 as usize == wp.0 && installed(hwnd) {
                let _ = RemovePropW(hwnd, w!("XFM.TrayTicket"));
                if lp.0 == HIDE as isize {
                    let _ = ShowWindowAsync(hwnd, SW_HIDE);
                } else if lp.0 == 0 {
                    restore(hwnd);
                    set(hwnd, false);
                }
            }
            return LRESULT(0);
        } else if msg == TRAY {
            match lp.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => restore(hwnd),
                WM_RBUTTONUP => {
                    if let Ok(menu) = CreatePopupMenu() {
                        let mut pt = POINT::default();
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING,
                            1,
                            &windows::core::HSTRING::from(xfm_core::tr("打开 XFM")),
                        );
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING,
                            2,
                            &windows::core::HSTRING::from(xfm_core::tr("退出 XFM")),
                        );
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let choice = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            pt.x,
                            pt.y,
                            None,
                            hwnd,
                            None,
                        )
                        .0;
                        let _ = DestroyMenu(menu);
                        if choice == 1 {
                            restore(hwnd);
                        }
                        if choice == 2 {
                            restore(hwnd);
                            set(hwnd, false);
                            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notification_text_is_bounded_and_quiet() {
        let mut icon = NOTIFYICONDATAW::default();
        balloon(&mut icon, "测试".as_bytes(), true).unwrap();
        assert_eq!(icon.szInfoTitle[..4], [88, 70, 77, 0]);
        assert_eq!(icon.szInfo[..3], [0x6d4b, 0x8bd5, 0]);
        assert_eq!(
            icon.dwInfoFlags,
            NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME | NIIF_WARNING
        );
        assert!(balloon(&mut icon, &[0xff], false).is_err());
        assert!(balloon(&mut icon, b"a\0b", false).is_err());
        assert!(balloon(&mut icon, &[65; 256], false).is_err());
        assert!(notify(&[INFO, 1]).is_err());
    }
    #[test]
    #[ignore = "需要运行中的 Windows Explorer 托盘"]
    fn temporary_window_tray_round_trip() -> windows::core::Result<()> {
        // 仅测试本线程创建的临时窗口,消息循环限于该句柄.
        unsafe {
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                160,
                100,
                None,
                None,
                None,
                None,
            )?;
            assert!(!hide(hwnd));
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            assert!(pin(hwnd, true));
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            let pinned = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0;
            assert!(pin(hwnd, false));
            assert_eq!(
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0,
                0
            );
            assert!(set(hwnd, true));
            assert!(hide(hwnd));
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            assert!(!IsWindowVisible(hwnd).as_bool());
            SendMessageW(
                hwnd,
                TRAY,
                Some(WPARAM(1)),
                Some(LPARAM(WM_LBUTTONUP as isize)),
            );
            assert!(IsWindowVisible(hwnd).as_bool());
            assert!(set(hwnd, false));
            assert!(!hide(hwnd));
            DestroyWindow(hwnd)?;
            assert_ne!(pinned, 0);
        }
        Ok(())
    }
}
