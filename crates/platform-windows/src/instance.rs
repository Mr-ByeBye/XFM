use std::{
    ffi::OsString,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    num::NonZeroIsize,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::PortableDevices::GUID_DEVINTERFACE_WPD,
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::WindowsAndMessaging::{
            DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W,
            DEVICE_NOTIFY_WINDOW_HANDLE, EnumWindows, GetPropW, HDEVNOTIFY, IsIconic,
            IsWindowVisible, RegisterDeviceNotificationW, RemovePropW, SMTO_ABORTIFHUNG,
            SMTO_BLOCK, SW_RESTORE, SW_SHOW, SendMessageTimeoutW, SetForegroundWindow, SetPropW,
            ShowWindowAsync, UnregisterDeviceNotification, WM_COPYDATA, WM_DEVICECHANGE, WM_HOTKEY,
            WM_NCDESTROY,
        },
        UI::{
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        },
    },
    core::{BOOL, HSTRING, PCWSTR, w},
};
use xfm_platform::ExternalTarget;

// 同一配置目录沿用 SessionStore 的独占写锁. 标记只附在主窗口上, 与标题,托盘或预览窗口无关
pub struct Instance(HSTRING);

struct Search<'a> {
    key: &'a HSTRING,
    found: Option<HWND>,
}

unsafe extern "system" fn visit(window: HWND, param: LPARAM) -> BOOL {
    // EnumWindows 同步回调, 期间调用方独占 Search, 系统不保留其地址
    let state = unsafe { &mut *(param.0 as *mut Search<'_>) };
    if unsafe { GetPropW(window, PCWSTR(state.key.as_ptr())) }.0 as usize == 1 {
        state.found = Some(window);
        return BOOL(0);
    }
    BOOL(1)
}

impl Instance {
    pub fn navigation(args: &[OsString]) -> Option<ExternalTarget> {
        let action = args.first()?.to_str()?;
        match args {
            [_] => match action {
                "home" => Some(ExternalTarget::Home),
                "computer" => Some(ExternalTarget::Drives),
                "trash" => Some(ExternalTarget::Trash),
                _ => None,
            },
            [_, path] => {
                let code = match action {
                    "open" => NAVIGATE,
                    "tab" => NEW_TAB,
                    "reveal" => REVEAL,
                    _ => return None,
                };
                decode_target(code, &path.encode_wide().collect::<Vec<_>>())
            }
            _ => None,
        }
    }
    pub fn for_profile(path: &Path) -> Self {
        let mut hash = DefaultHasher::new();
        path.canonicalize()
            .as_deref()
            .unwrap_or(path)
            .hash(&mut hash);
        Self(HSTRING::from(format!("XFM.Main.{:016x}", hash.finish())))
    }
    pub fn register(&self, handle: NonZeroIsize) -> windows::core::Result<()> {
        // 用户界面线程借用主窗口, 属性只存固定标记值, 不保存 Rust 指针
        unsafe {
            SetPropW(
                HWND(handle.get() as *mut _),
                &self.0,
                Some(HANDLE(std::ptr::dangling_mut())),
            )
        }
    }
    pub fn activate_existing(
        &self,
        wait_for_owner: bool,
        target: Option<ExternalTarget>,
        silent: bool,
    ) -> bool {
        let start = Instant::now();
        loop {
            let mut search = Search {
                key: &self.0,
                found: None,
            };
            // 搜索包含托盘隐藏的顶层窗口. 窗口可能已销毁, 只向系统传递句柄
            unsafe {
                let _ = EnumWindows(
                    Some(visit),
                    LPARAM(std::ptr::from_mut(&mut search) as isize),
                );
                if let Some(window) = search.found {
                    if silent {
                        return true;
                    }
                    if let Some(request) = target.as_ref()
                        && !forward(window, request)
                    {
                        return false;
                    }
                    if IsIconic(window).as_bool() {
                        let _ = ShowWindowAsync(window, SW_RESTORE);
                    } else if !IsWindowVisible(window).as_bool() {
                        let _ = ShowWindowAsync(window, SW_SHOW);
                    }
                    let _ = SetForegroundWindow(window);
                    return true;
                }
            }
            // 冷启动时持锁实例可能尚在创建 GPU 窗口. 旧版没有窗口标记, 避免无限等待
            if !wait_for_owner || start.elapsed() >= Duration::from_secs(4) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

const OPEN_FOLDER: usize = 0x58464d24;
const OPEN_COMPUTER: usize = 0x58464d25;
const NAVIGATE: usize = 0x58464d26;
const NEW_TAB: usize = 0x58464d27;
const REVEAL: usize = 0x58464d28;
const HOME: usize = 0x58464d29;
const DRIVES: usize = 0x58464d2a;
const TRASH: usize = 0x58464d2b;
const WIN_E: usize = 0x58464d2c;
const HOTKEY_A: i32 = 0x5841;
const HOTKEY_B: i32 = 0x5842;
const MAX_UNITS: usize = 32767;

fn forward(window: HWND, target: &ExternalTarget) -> bool {
    let (code, mut data): (usize, Vec<u16>) = match target {
        ExternalTarget::Folder(path) => (OPEN_FOLDER, path.as_os_str().encode_wide().collect()),
        ExternalTarget::Computer => (OPEN_COMPUTER, vec![0]),
        ExternalTarget::WinE => (WIN_E, vec![0]),
        ExternalTarget::Navigate(path) => (NAVIGATE, path.as_os_str().encode_wide().collect()),
        ExternalTarget::Tab(path) => (NEW_TAB, path.as_os_str().encode_wide().collect()),
        ExternalTarget::Reveal(path) => (REVEAL, path.as_os_str().encode_wide().collect()),
        ExternalTarget::Home => (HOME, vec![0]),
        ExternalTarget::Drives => (DRIVES, vec![0]),
        ExternalTarget::Trash => (TRASH, vec![0]),
    };
    if data.is_empty() || data.len() > MAX_UNITS {
        return false;
    }
    let packet = COPYDATASTRUCT {
        dwData: code,
        cbData: (data.len() * 2) as u32,
        lpData: data.as_mut_ptr().cast(),
    };
    let mut accepted = 0;
    // WM_COPYDATA 由系统跨进程复制, 数据只借用到同步调用结束. 旧版或无响应时保留原路径另开
    unsafe {
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(std::ptr::from_ref(&packet) as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            2000,
            Some(&mut accepted),
        )
        .0 != 0
            && accepted == code
    }
}

fn decode_path(data: &[u16]) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    if data.len() > MAX_UNITS || data.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(data));
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    // 仅接受文件系统绝对目录, 不接受设备, 管道, Shell 动词或命令行
    let normal = match prefix.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            server != "."
                && server != "?"
                && !server.is_empty()
                && !share.is_empty()
                && !["pipe", "ipc$"]
                    .iter()
                    .any(|v| share.eq_ignore_ascii_case(std::ffi::OsStr::new(v)))
        }
        _ => false,
    };
    (normal && path.is_absolute()).then_some(path)
}

fn decode_target(code: usize, data: &[u16]) -> Option<ExternalTarget> {
    match code {
        OPEN_FOLDER => decode_path(data).map(ExternalTarget::Folder),
        OPEN_COMPUTER if data == [0] => Some(ExternalTarget::Computer),
        WIN_E if data == [0] => Some(ExternalTarget::WinE),
        NAVIGATE => decode_path(data).map(ExternalTarget::Navigate),
        NEW_TAB => decode_path(data).map(ExternalTarget::Tab),
        REVEAL => decode_path(data)
            .filter(|p| p.file_name().is_some())
            .map(ExternalTarget::Reveal),
        HOME if data == [0] => Some(ExternalTarget::Home),
        DRIVES if data == [0] => Some(ExternalTarget::Drives),
        TRASH if data == [0] => Some(ExternalTarget::Trash),
        _ => None,
    }
}

type Receiver = Box<dyn Fn(ExternalTarget) -> bool>;

struct Hooks {
    receiver: Receiver,
    devices: Option<HDEVNOTIFY>,
}

impl Drop for Hooks {
    fn drop(&mut self) {
        // 仅在注册窗口的线程释放一次. 子类安装失败和窗口销毁都由同一所有者清理
        if let Some(handle) = self.devices.take() {
            unsafe {
                let _ = UnregisterDeviceNotification(handle);
            }
        }
    }
}

pub(super) fn receive(window: HWND, receiver: Receiver) -> io::Result<()> {
    // 便携设备往往没有盘符, 额外订阅 WPD 接口到达和移除. 注册失败仍有普通设备广播和定时校验
    let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        dbcc_classguid: GUID_DEVINTERFACE_WPD,
        ..Default::default()
    };
    // HWND 由当前窗口提供. user32 在调用期复制过滤器, 返回句柄随 Hooks 释放
    let devices = unsafe {
        RegisterDeviceNotificationW(
            HANDLE(window.0),
            std::ptr::from_ref(&filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok()
    };
    let ptr = Box::into_raw(Box::new(Hooks { receiver, devices }));
    // 主窗口线程注册一次. 失败时立即回收, 成功后由 WM_NCDESTROY 唯一释放
    unsafe {
        if !SetWindowSubclass(window, Some(events), OPEN_FOLDER, ptr as usize).as_bool() {
            drop(Box::from_raw(ptr));
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn current_key(window: HWND) -> i32 {
    // 属性仅保存热键编号, 不解引用
    unsafe { GetPropW(window, w!("XFM.Summon")).0 as usize as i32 }
}

pub(super) fn summon(window: HWND, key: Option<xfm_platform::SummonKey>) -> io::Result<()> {
    let old = current_key(window);
    // 同一窗口线程操作, 先注册备用编号, 新组合冲突时保留旧组合
    unsafe {
        if let Some(key) = key {
            let next = if old == HOTKEY_A { HOTKEY_B } else { HOTKEY_A };
            let mut mods = MOD_NOREPEAT;
            if key.control {
                mods |= MOD_CONTROL
            }
            if key.alt {
                mods |= MOD_ALT
            }
            if key.shift {
                mods |= MOD_SHIFT
            }
            RegisterHotKey(Some(window), next, mods, key.key.into())?;
            if let Err(e) = SetPropW(
                window,
                w!("XFM.Summon"),
                Some(HANDLE(std::ptr::without_provenance_mut(next as usize))),
            ) {
                let _ = UnregisterHotKey(Some(window), next);
                return Err(e.into());
            }
        } else {
            let _ = RemovePropW(window, w!("XFM.Summon"));
        }
        if matches!(old, HOTKEY_A | HOTKEY_B) {
            let _ = UnregisterHotKey(Some(window), old);
        }
    }
    Ok(())
}

// 热插拔未必改变盘符. 只记一代变化, 不在主窗口回调内访问 COM 或枚举设备
static DEVICE_EPOCH: AtomicUsize = AtomicUsize::new(0);

pub(super) fn device_epoch() -> usize {
    DEVICE_EPOCH.load(Ordering::Relaxed)
}

unsafe extern "system" fn events(
    window: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    ptr: usize,
) -> LRESULT {
    // 只在该主窗口线程内执行. WM_COPYDATA 的系统缓冲区仅在本次回调内有效
    unsafe {
        if msg == WM_NCDESTROY {
            let _ = summon(window, None);
            let _ = RemoveWindowSubclass(window, Some(events), id);
            drop(Box::from_raw(ptr as *mut Hooks));
        } else if msg == WM_DEVICECHANGE {
            DEVICE_EPOCH.fetch_add(1, Ordering::Relaxed);
        } else if msg == WM_HOTKEY
            && matches!(wp.0 as i32, HOTKEY_A | HOTKEY_B)
            && current_key(window) == wp.0 as i32
        {
            super::tray::restore(window);
            return LRESULT(0);
        } else if msg == WM_COPYDATA && lp.0 != 0 {
            let packet = &*(lp.0 as *const COPYDATASTRUCT);
            if matches!(packet.dwData, OPEN_FOLDER..=WIN_E) {
                let n = packet.cbData as usize;
                if packet.lpData.is_null() || !n.is_multiple_of(2) || n > MAX_UNITS * 2 {
                    return LRESULT(0);
                }
                let bytes = std::slice::from_raw_parts(packet.lpData.cast::<u8>(), n);
                let data: Vec<_> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes(*p))
                    .collect();
                let receiver = &(*(ptr as *const Hooks)).receiver;
                if decode_target(packet.dwData, &data).is_some_and(receiver) {
                    return LRESULT(packet.dwData as isize);
                }
                return LRESULT(0);
            }
        }
        DefSubclassProc(window, msg, wp, lp)
    }
}

#[cfg(test)]
#[test]
fn computer_is_an_explicit_request_only() {
    assert_eq!(
        decode_target(OPEN_COMPUTER, &[0]),
        Some(ExternalTarget::Computer)
    );
    assert_eq!(decode_target(WIN_E, &[0]), Some(ExternalTarget::WinE));
    for data in [&[][..], &[1], &[0, 0]] {
        assert!(decode_target(WIN_E, data).is_none());
        assert!(decode_target(OPEN_COMPUTER, data).is_none());
    }
    assert!(decode_target(OPEN_FOLDER, &[0]).is_none());
    assert!(decode_target(OPEN_FOLDER, &"--this-pc".encode_utf16().collect::<Vec<_>>()).is_none());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_protocol_is_bounded_and_never_executes_commands() {
        for action in ["open", "tab", "reveal"] {
            let ok = Instance::navigation(&[action.into(), r"C:\资料\m & n.txt".into()]).unwrap();
            assert!(ok.explicit_path());
            for arg in [
                "relative",
                r"\\.\pipe\local",
                "powershell.exe",
                "https://host",
            ] {
                assert!(Instance::navigation(&[action.into(), arg.into()]).is_none());
            }
        }
        assert!(Instance::navigation(&["reveal".into(), r"C:\".into()]).is_none());
        assert!(Instance::navigation(&["trash".into(), r"C:\file".into()]).is_none());
        assert!(Instance::navigation(&["delete".into(), r"C:\file".into()]).is_none());
        assert_eq!(
            Instance::navigation(&["computer".into()]),
            Some(ExternalTarget::Drives)
        );
    }
    #[test]
    fn only_accept_absolute_directory_requests() {
        for text in [r"c:\中文 路径", r"\\host\share\dir", r"\\?\C:\long"] {
            assert_eq!(
                decode_path(&text.encode_utf16().collect::<Vec<_>>()),
                Some(text.into())
            );
        }
        for text in [
            "",
            "--login",
            "C:relative",
            "C:\\a\0b",
            r"\\.\pipe\test",
            r"\\host\pipe\test",
            "shell:desktop",
        ] {
            assert!(decode_path(&text.encode_utf16().collect::<Vec<_>>()).is_none())
        }
    }
}
