#![cfg(windows)]

mod bucket_key;
mod cloud;
mod computer;
mod git;
mod menu_apps;
mod network;
mod picker;
use std::{
    ffi::OsString,
    fs::Metadata,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    thread,
};

use windows::{
    Win32::{
        Foundation::HWND,
        Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, GetDiskFreeSpaceExW, GetLogicalDrives},
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
            CoUninitialize,
        },
        UI::{
            Shell::{
                FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
                FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos,
                KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
            },
            WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync},
        },
    },
    core::{GUID, PCWSTR},
};
use xfm_platform::{Place, PlaceKind, Platform};

pub struct Windows;

// 这些进程与主程序共用 GUI 子系统, 却只同步等管道. 进入一次零超时的消息等待,
// 让 Windows 知道该进程已就绪. 不取走消息, 不切换全局光标, 也不影响主窗口.
pub fn worker_ready() {
    use windows::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjectsEx, QS_ALLINPUT};
    // SAFETY: 无外部句柄, 仅由私有子进程入口在自己的主线程调用一次.
    let status = unsafe { MsgWaitForMultipleObjectsEx(None, 0, QS_ALLINPUT, Default::default()) };
    if status == windows::Win32::Foundation::WAIT_FAILED {
        eprintln!("XFM worker startup: {}", io::Error::last_os_error());
    }
}

// 仅在启动选择配置和退出后迁移期间持有, 防止其他实例在两次目录改名中间启动.
// Windows mutex 必须由获得它的线程释放, 因此不能跨线程移动.
pub struct ProfileGate(
    std::os::windows::io::OwnedHandle,
    std::marker::PhantomData<std::rc::Rc<()>>,
);
impl ProfileGate {
    pub fn acquire() -> io::Result<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows::{
            Win32::{
                Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
                System::Threading::{CreateMutexW, WaitForSingleObject},
            },
            core::w,
        };
        // SAFETY: 固定 UTF-16 名称, 只接管新取得的句柄一次, 等待期间句柄保持有效.
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\XFM.ProfileSwitch.v1"))?;
            let owned = std::os::windows::io::OwnedHandle::from_raw_handle(handle.0);
            match WaitForSingleObject(handle, 15_000) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(owned, std::marker::PhantomData)),
                _ => Err(io::ErrorKind::TimedOut.into()),
            }
        }
    }
}
impl Drop for ProfileGate {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: 对象只能在成功取得互斥量的线程上销毁, 此时句柄尚未关闭.
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(
                windows::Win32::Foundation::HANDLE(self.0.as_raw_handle()),
            );
        }
    }
}

pub fn profile_error(message: &str) {
    use windows::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        core::HSTRING,
    };
    // SAFETY: GPUI 已退出, 本线程没有父窗口, 两个字符串持续到阻塞式消息框返回.
    unsafe {
        let _ = MessageBoxW(
            None,
            &HSTRING::from(message),
            &HSTRING::from("XFM"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub mod diagnostics;
mod file_ops;
mod icons;
mod instance;
mod integration;
pub use integration::open_in_explorer;
mod media;
pub mod media_worker;
pub mod open_worker;
mod pdf;
mod portable;
mod preview;
pub mod shell_worker;
pub use instance::Instance;
mod clipboard;
mod console;
mod eject;
mod exchange;
pub mod interaction;
mod jump_list;
pub fn release_temporary_exports() {
    exchange::cleanup()
}
mod receive;
mod shell_menu;
pub use shell_menu::host::run_if_requested as run_menu_host;
mod terminal;
mod tray;
mod window;

fn drive_kind(root: &Path) -> xfm_platform::DriveKind {
    use windows::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_FIXED, DRIVE_REMOTE, DRIVE_REMOVABLE,
    };
    use xfm_platform::DriveKind;
    match preview::drive_type(root) {
        DRIVE_FIXED => DriveKind::Fixed,
        DRIVE_REMOTE => DriveKind::Network,
        DRIVE_REMOVABLE => DriveKind::Removable,
        DRIVE_CDROM => DriveKind::Optical,
        _ => DriveKind::Other,
    }
}

fn low_memory_headroom(physical: u64, commit: u64) -> bool {
    physical.min(commit) < (512 << 20)
}

#[test]
fn low_memory_checks_both_limits_and_allows_exact_threshold() {
    let limit = 512 << 20;
    assert!(!low_memory_headroom(limit, limit));
    assert!(low_memory_headroom(limit - 1, u64::MAX));
    assert!(low_memory_headroom(u64::MAX, limit - 1));
}

impl Platform for Windows {
    fn is_memory_low(&self) -> bool {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: 已填写结构大小, 同步调用期间独占本地缓冲区, 无线程亲和性
        // 查询失败时保守处理, 避免继续预读或保留空闲菜单进程
        unsafe { GlobalMemoryStatusEx(&mut status) }.is_err()
            || low_memory_headroom(status.ullAvailPhys, status.ullAvailPageFile)
    }

    fn recommended_menu_programs(
        &self,
        extension: &str,
    ) -> io::Result<Vec<xfm_platform::MenuRecommendation>> {
        menu_apps::recommended(extension)
    }

    fn registered_menu_extensions(&self) -> Vec<xfm_platform::PinnedHandler> {
        shell_menu::pinned::registered()
    }

    fn installed_menu_programs(&self, open_with: bool) -> Vec<PathBuf> {
        menu_apps::installed(open_with)
    }
    fn bind_menu_program(&self, path: &Path) -> io::Result<(PathBuf, String)> {
        menu_apps::bind(path)
    }
    fn launch_menu_program(
        &self,
        program: &Path,
        digest: &str,
        args: &[OsString],
        items: &[xfm_platform::MenuInput],
    ) -> io::Result<()> {
        menu_apps::launch(program, digest, args, items)
    }

    fn bucket_key(&self, id: &str) -> io::Result<Vec<u8>> {
        bucket_key::read(id)
    }
    fn set_bucket_key(&self, id: &str, data: Option<&[u8]>) -> io::Result<()> {
        bucket_key::set(id, data)
    }
    fn integration(
        &self,
        change: Option<(xfm_platform::Integration, xfm_platform::Integration)>,
    ) -> io::Result<xfm_platform::Integration> {
        integration::settings(change)
    }
    fn create_shortcuts(&self, paths: &[std::path::PathBuf], parent: &Path) -> io::Result<()> {
        icons::shortcut::batch(paths, parent)
    }
    fn bin_items(&self) -> io::Result<Vec<xfm_platform::BinItem>> {
        shell_worker::bin::items()
    }
    fn restore_bin(
        &self,
        items: &[xfm_platform::BinItem],
        stop: &std::sync::atomic::AtomicBool,
    ) -> (usize, io::Result<()>) {
        shell_worker::bin::restore(items, stop, |item| {
            self.file_ops()
                .ok_or(io::ErrorKind::Unsupported)?
                .restore_recycled(&item.item, &item.original)
        })
    }
    fn erase_bin(&self, items: &[xfm_platform::BinItem]) -> io::Result<()> {
        shell_worker::bin::erase(items)
    }
    fn computer_action(
        &self,
        owner: std::num::NonZeroIsize,
        action: xfm_platform::ComputerAction,
    ) -> io::Result<()> {
        computer::perform(owner, action)
    }

    fn system_bin(&self) -> io::Result<()> {
        std::process::Command::new(
            std::env::var_os("SystemRoot")
                .map(std::path::PathBuf::from)
                .ok_or(io::ErrorKind::NotFound)?
                .join("explorer.exe"),
        )
        .arg("shell:RecycleBinFolder")
        .spawn()
        .map(|_| ())
    }
    fn tab_window_ready(&self, handle: std::num::NonZeroIsize) {
        use windows::Win32::{
            Foundation::{HANDLE, HWND},
            UI::WindowsAndMessaging::SetPropW,
        };
        // 仅标记当前 UI 线程创建的窗口, 不传递地址, 销毁窗口即失效
        let h = HWND(handle.get() as *mut _);
        let _ = unsafe { SetPropW(h, windows::core::w!("XFM.TabReady"), Some(HANDLE(h.0))) };
    }

    fn detach_tab(&self, path: &Path, data: Vec<u8>) -> io::Result<()> {
        use windows::Win32::{
            Foundation::{HWND, LPARAM},
            UI::WindowsAndMessaging::*,
        };
        use windows::core::BOOL;
        // EnumWindows 同步调用回调, 参数只在枚举过程中借用
        unsafe extern "system" fn check(h: HWND, l: LPARAM) -> BOOL {
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(h, Some(&mut pid));
                let state = &mut *(l.0 as *mut (u32, bool));
                if pid == state.0
                    && IsWindowVisible(h).as_bool()
                    && GetPropW(h, windows::core::w!("XFM.TabReady")).0 == h.0
                {
                    state.1 = true;
                }
            }
            true.into()
        }
        if !path.is_absolute() || !path.is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        // 通过继承的匿名临时文件交接状态, 不把选区和历史写进命令行或配置
        use std::io::{Seek, Write};
        let mut input = tempfile::tempfile()?;
        input.write_all(&data)?;
        input.rewind()?;
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .arg("--detach-tab")
            .arg(path)
            .arg("--state")
            .stdin(input)
            .spawn()?;
        let mut state = (child.id(), false);
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(80));
            if child.try_wait()?.is_some() {
                break;
            }
            // 同步枚举不会在返回后继续使用 state
            unsafe {
                EnumWindows(Some(check), LPARAM(std::ptr::from_mut(&mut state) as isize))?;
            }
            if state.1 {
                return Ok(());
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
    fn usb_token(&self, root: &Path) -> Option<String> {
        if !matches!(
            drive_kind(root),
            xfm_platform::DriveKind::Fixed | xfm_platform::DriveKind::Removable
        ) {
            return None;
        }
        eject::identify(root).map(|v| v.0)
    }
    fn open_with_program(
        &self,
        program: &Path,
        stamp: xfm_platform::FileStamp,
        paths: &[PathBuf],
    ) -> io::Result<()> {
        if !program.is_absolute()
            || stamp.kind != xfm_platform::ObjectKind::File
            || !program
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(std::ffi::OsStr::new("exe")))
            || paths.is_empty()
            || paths.iter().any(|p| !p.is_absolute() || p == program)
            || self
                .file_ops()
                .ok_or(io::ErrorKind::Unsupported)?
                .inspect(program)?
                .stamp
                != stamp
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // 每个文件是独立参数. 不通过 cmd 拼接, 不调用快捷方式内的命令行
        std::process::Command::new(program)
            .args(paths)
            .spawn()
            .map(|_| ())
    }
    fn unlock_drive(&self, root: &Path) -> io::Result<()> {
        terminal::unlock_drive(root)
    }
    fn eject_usb(&self, root: &Path, token: &str) -> io::Result<()> {
        eject::request(root, token)
    }
    fn taskbar_progress(&self, hwnd: std::num::NonZeroIsize, value: xfm_platform::TaskProgress) {
        shell_worker::progress(hwnd, value)
    }
    fn cloud_status(&self, path: &Path) -> Option<xfm_platform::CloudStatus> {
        network::cloud(path)
    }
    fn cloud_roots(&self) -> io::Result<Vec<xfm_platform::CloudRoot>> {
        cloud::discover()
    }
    fn cloud_identity(&self, path: &Path) -> io::Result<String> {
        cloud::verify(path)
    }
    fn explore_directory(&self, path: &Path) -> io::Result<()> {
        open_in_explorer(path)
    }
    fn server_shares(&self, host: &str) -> io::Result<Vec<PathBuf>> {
        network::shares(host)
    }

    fn drive_info(&self, root: &Path) -> xfm_platform::DriveInfo {
        use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
        let path: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
        let name = PCWSTR(path.as_ptr());
        // 在后台读取, 盘符字符串以 NUL 结尾, 两个独立的缓冲区在同步调用期间有效.
        let kind = drive_kind(root);
        let (space, unlock) = self.volume_status(root);
        let mut label = [0; 261];
        let mut fs = [0; 261];
        // 空光驱等未就绪设备不再查询卷标, 仍然显示盘符和驱动器类型.
        let known = space.is_some()
            && unsafe {
                GetVolumeInformationW(name, Some(&mut label), None, None, None, Some(&mut fs))
                    .is_ok()
            };
        let string = |buf: &[u16]| {
            if !known {
                return String::new();
            }
            String::from_utf16_lossy(buf.split(|&u| u == 0).next().unwrap_or_default())
        };
        xfm_platform::DriveInfo {
            unlock,
            usb: if known
                && matches!(
                    kind,
                    xfm_platform::DriveKind::Fixed | xfm_platform::DriveKind::Removable
                ) {
                eject::identify(root).map(|p| p.0)
            } else {
                None
            },
            kind,
            label: string(&label),
            file_system: string(&fs),
            space,
        }
    }
    fn map_network_drive(
        &self,
        owner: std::num::NonZeroIsize,
        share: &str,
        drive: Option<char>,
        persist: bool,
    ) -> io::Result<bool> {
        use windows::{
            Win32::NetworkManagement::WNet::*,
            core::{PCWSTR, PWSTR},
        };
        if share.contains('\0') || drive.is_some_and(|c| !c.is_ascii_uppercase()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut remote: Vec<_> = share.encode_utf16().chain([0]).collect();
        let mut local = [drive.unwrap_or_default() as u16, 58, 0];
        let resource = NETRESOURCEW {
            dwType: RESOURCETYPE_DISK,
            lpRemoteName: PWSTR(remote.as_mut_ptr()),
            lpLocalName: if drive.is_some() {
                PWSTR(local.as_mut_ptr())
            } else {
                PWSTR::null()
            },
            ..Default::default()
        };
        let flags = if persist && drive.is_some() {
            CONNECT_INTERACTIVE | CONNECT_UPDATE_PROFILE
        } else {
            CONNECT_INTERACTIVE
        };
        // SAFETY: 两个 UTF-16 缓冲区在同步调用期间有效, 凭据提示由系统托管, 不接管已有映射
        let result = unsafe {
            WNetAddConnection3W(
                Some(HWND(owner.get() as *mut _)),
                &resource,
                PCWSTR::null(),
                PCWSTR::null(),
                flags,
            )
        };
        match result.0 {
            0 => Ok(true),
            u32::MAX | 1223 => Ok(false),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
    fn drive_roots(&self) -> Vec<PathBuf> {
        // GetLogicalDrives 只返回盘符掩码, 不同步探测网络卷或可移动介质
        let drives = unsafe { GetLogicalDrives() };
        (0..26)
            .filter(|&bit| drives & (1 << bit) != 0)
            .map(|bit| PathBuf::from(format!("{}:\\", char::from(b'A' + bit))))
            .collect()
    }
    fn device_epoch(&self) -> usize {
        instance::device_epoch()
    }
    fn portable_devices(&self) -> io::Result<Vec<xfm_platform::PortableDevice>> {
        shell_worker::devices()
    }
    fn portable_children(
        &self,
        device: &str,
        parent: Option<&str>,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> io::Result<Vec<xfm_platform::PortableEntry>> {
        portable::children(device, parent, cancel)
    }
    fn open_portable_device(&self, id: &str) -> io::Result<()> {
        portable::open(id)
    }
    fn receive_folders(
        &self,
        handle: std::num::NonZeroIsize,
        receive: Box<dyn Fn(xfm_platform::ExternalTarget) -> bool>,
    ) -> io::Result<()> {
        instance::receive(HWND(handle.get() as *mut _), receive)
    }
    fn summon_key(
        &self,
        handle: std::num::NonZeroIsize,
        key: Option<xfm_platform::SummonKey>,
    ) -> io::Result<()> {
        instance::summon(HWND(handle.get() as *mut _), key)
    }
    fn set_clipboard_files(
        &self,
        hwnd: std::num::NonZeroIsize,
        paths: &[PathBuf],
        cut: bool,
        expected_sequence: Option<u32>,
    ) -> io::Result<u32> {
        clipboard::set(hwnd, paths, cut, expected_sequence)
    }
    fn file_dialog(
        &self,
        owner: std::num::NonZeroIsize,
        path: &Path,
        dialog: xfm_platform::FileDialog,
    ) -> io::Result<()> {
        use windows::Win32::UI::Shell::{
            OAIF_EXEC, OAIF_HIDE_REGISTRATION, OPENASINFO, SHOP_FILEPATH, SHObjectProperties,
            SHOpenWithDialog,
        };
        if !path.is_absolute() || path.as_os_str().encode_wide().any(|c| c == 0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        // 同 open, 在独立 STA 调用 Shell. 弹窗是用户主动请求的, 无需命令行拼接.
        thread::Builder::new()
            .name("xfm-file-dialog".into())
            .spawn(move || {
                let owner = Some(HWND(owner.get() as *mut _));
                let name = PCWSTR(path.as_ptr());
                // 路径和结构体在同步调用期间存活, 不接管调用方的 HWND.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
                    let result = match dialog {
                        xfm_platform::FileDialog::Properties => {
                            SHObjectProperties(owner, SHOP_FILEPATH, name, PCWSTR::null()).ok()
                        }
                        xfm_platform::FileDialog::OpenWith => SHOpenWithDialog(
                            owner,
                            &OPENASINFO {
                                pcszFile: name,
                                pcszClass: PCWSTR::null(),
                                oaifInFlags: OAIF_EXEC | OAIF_HIDE_REGISTRATION,
                            },
                        ),
                    };
                    CoUninitialize();
                    match result {
                        Err(e)
                            if e.code()
                                == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult()
                                || e.code() == windows::Win32::Foundation::E_ABORT =>
                        {
                            Ok(())
                        }
                        other => other.map_err(io::Error::from),
                    }
                }
            })?
            .join()
            .map_err(|_| io::Error::other(xfm_core::tr("Windows Shell 打开线程异常退出")))?
    }
    fn export_files(
        &self,
        source: std::sync::Arc<dyn xfm_platform::ExportFiles>,
        drag: Option<std::num::NonZeroIsize>,
    ) -> io::Result<u32> {
        Ok(exchange::publish(source, drag)?)
    }
    fn virtual_clipboard(&self) -> Option<std::sync::Arc<dyn xfm_platform::ExportFiles>> {
        exchange::clipboard()
    }
    fn mark_device_copy(&self, owner: std::num::NonZeroIsize) -> io::Result<u32> {
        clipboard::device_copy(owner)
    }
    fn clipboard_sequence(&self) -> Option<u32> {
        Some(clipboard::sequence())
    }
    fn set_clipboard_text(
        &self,
        owner: std::num::NonZeroIsize,
        text: &str,
        sequence: Option<u32>,
    ) -> io::Result<()> {
        clipboard::set_text(owner, text, sequence)
    }
    fn set_clipboard_path(&self, owner: std::num::NonZeroIsize, path: &Path) -> io::Result<()> {
        clipboard::set_path(owner, path)
    }
    fn prepare_clipboard_bitmap(
        &self,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> io::Result<Box<dyn xfm_platform::PreparedBitmap>> {
        clipboard::prepare_bitmap(width, height, bgra)
    }
    fn recycle_slow(&self) -> bool {
        diagnostics::recycle_slow()
    }
    fn read_paste(
        &self,
        content: bool,
        device: bool,
        sequence: u32,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> io::Result<(u32, xfm_platform::PasteData)> {
        interaction::paste(content, device, sequence, cancel)
    }
    fn clear_clipboard_cut(&self, hwnd: std::num::NonZeroIsize, sequence: u32) -> io::Result<()> {
        clipboard::clear(hwnd, sequence)
    }
    fn console(
        &self,
        dir: &Path,
        kind: xfm_platform::TerminalKind,
        cols: u16,
        rows: u16,
    ) -> io::Result<xfm_platform::ConsoleSession> {
        console::start(dir, kind, cols, rows)
    }
    fn pdf_text(&self, path: &Path, cancel: &std::sync::atomic::AtomicBool) -> Option<String> {
        pdf::extract(path, cancel)
    }
    fn open_pdf(&self, path: &Path) -> Option<Box<dyn xfm_platform::PdfPreview>> {
        pdf::open(path)
    }
    fn open_device_media(
        &self,
        id: &str,
        item: &xfm_platform::PortableEntry,
        mime: &str,
    ) -> io::Result<(xfm_platform::Track, Box<dyn xfm_platform::Playback>)> {
        media_worker::device(id, item, mime)
    }
    fn open_media(
        &self,
        path: &Path,
        mime: &str,
    ) -> io::Result<(xfm_platform::Track, Box<dyn xfm_platform::Playback>)> {
        media_worker::open(path, mime)
    }
    fn resize_preview(&self, handle: std::num::NonZeroIsize, size: (f32, f32)) -> io::Result<()> {
        window::resize_preview(handle, size).map_err(io::Error::other)
    }
    fn preview_summary_access(&self, path: &Path) -> xfm_platform::PreviewAccess {
        preview::summary_access(path)
    }
    fn default_program(&self, path: &Path) -> Option<String> {
        use windows::Win32::UI::Shell::{
            ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NOTRUNCATE, ASSOCSTR_FRIENDLYAPPNAME,
            AssocQueryStringW,
        };
        use windows::core::PWSTR;
        let mut ext = std::ffi::OsString::from(".");
        ext.push(path.extension()?);
        let ext = ext.encode_wide().chain([0]).collect::<Vec<_>>();
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: 扩展名以 NUL 结尾, 输出长度按 UTF-16 码元计, 两个缓冲区在调用期间有效.
        unsafe {
            AssocQueryStringW(
                ASSOCF_NOTRUNCATE | ASSOCF_INIT_IGNOREUNKNOWN,
                ASSOCSTR_FRIENDLYAPPNAME,
                PCWSTR(ext.as_ptr()),
                PCWSTR::null(),
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut len,
            )
            .ok()
            .ok()?;
        }
        let end = buffer.iter().position(|v| *v == 0)?;
        (end > 0).then(|| String::from_utf16_lossy(&buffer[..end]))
    }

    fn property_fields(&self, path: &std::path::Path) -> Vec<(&'static str, String)> {
        shell_worker::property_fields(path).unwrap_or_default()
    }
    fn column_properties(&self, path: &Path, keys: &[&str]) -> Vec<(String, String)> {
        shell_worker::columns::get(path, keys).unwrap_or_default()
    }
    fn shortcut_target(&self, path: &Path) -> Option<String> {
        shell_worker::shortcut_target(path)
    }
    fn registered_git_executable(&self) -> Option<PathBuf> {
        git::registered()
    }
    fn preview_access(&self, path: &Path) -> xfm_platform::PreviewAccess {
        preview::access(path)
    }
    fn preview_attributes_allowed(&self, attrs: u32) -> bool {
        preview::blocked(attrs).is_none()
    }
    fn decode_preview(&self, data: &[u8], edge: u32) -> Option<xfm_platform::PreviewBitmap> {
        preview::decode(data, edge)
    }
    fn decode_large_preview(
        &self,
        file: &std::fs::File,
        format: xfm_platform::LargeImageFormat,
        edge: u32,
    ) -> Option<xfm_platform::PreviewBitmap> {
        preview::decode_large(file, format, edge)
    }
    fn disable_native_file_drop(&self, handle: std::num::NonZeroIsize) -> io::Result<()> {
        window::disable_native_file_drop(handle).map_err(io::Error::other)
    }

    fn double_click_interval(&self) -> std::time::Duration {
        // 读取当前系统设置, 无需持有窗口或缓存用户的双击速度
        std::time::Duration::from_millis(unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime().into()
        })
    }
    fn drag_over_other_window(&self, source: std::num::NonZeroIsize, x: i32, y: i32) -> bool {
        exchange::drag_over_other_window(HWND(source.get() as *mut _), x, y)
    }
    fn pick_paths(
        &self,
        owner: std::num::NonZeroIsize,
        start: Option<&Path>,
        folders: bool,
    ) -> io::Result<Vec<PathBuf>> {
        picker::open(HWND(owner.get() as *mut _), start, folders).map_err(io::Error::other)
    }

    fn receive_files(
        &self,
        handle: std::num::NonZeroIsize,
        receive: xfm_platform::ReceiveDrop,
    ) -> io::Result<()> {
        receive::install(HWND(handle.get() as *mut _), receive).map_err(io::Error::other)
    }
    fn show_tray(&self, handle: std::num::NonZeroIsize, show: bool) -> bool {
        tray::set(HWND(handle.get() as *mut _), show)
    }
    fn notify_transfer(&self, handle: std::num::NonZeroIsize, text: &str, warning: bool) {
        tray::transfer(HWND(handle.get() as *mut _), text, warning)
    }
    fn hide_to_tray(&self, handle: std::num::NonZeroIsize) -> bool {
        tray::hide(HWND(handle.get() as *mut _))
    }
    fn pin_window(&self, handle: std::num::NonZeroIsize, pin: bool) -> bool {
        tray::pin(HWND(handle.get() as *mut _), pin)
    }

    fn present_settings(
        &self,
        owner: std::num::NonZeroIsize,
        settings: std::num::NonZeroIsize,
    ) -> bool {
        window::present_settings(owner, settings)
    }

    fn windows_drag_files(
        &self,
        hwnd: std::num::NonZeroIsize,
        files: &[PathBuf],
    ) -> io::Result<()> {
        exchange::drag_files(hwnd, files).map_err(io::Error::other)
    }

    fn menu_incidents(&self) -> (u32, u32) {
        shell_menu::host::incidents()
    }

    fn reset_menu_host(&self) {
        shell_menu::host::reset_idle()
    }

    fn menu_window_active(&self, active: bool) {
        shell_menu::host::window_active(active)
    }

    fn diagnose_menu(
        &self,
        blocked: Vec<String>,
        cancel: &std::sync::atomic::AtomicBool,
        progress: &dyn Fn(usize, usize),
    ) -> io::Result<xfm_platform::MenuReport> {
        shell_menu::probe::scan(blocked, cancel, progress)
    }

    fn shell_labels(
        &self,
        samples: Vec<PathBuf>,
        blocked: Vec<String>,
        background: bool,
        drive: bool,
    ) -> io::Result<Vec<xfm_platform::ShellLabel>> {
        shell_worker::labels(samples, blocked, background, drive)
    }

    fn recent_shell_labels(&self) -> Vec<String> {
        shell_menu::recent_labels()
    }

    fn shell_menu(
        &self,
        handle: std::num::NonZeroIsize,
        position: (i32, i32),
        directory: &Path,
        items: &[PathBuf],
        options: xfm_platform::ShellMenuOptions,
        cancel: xfm_platform::ShellInteraction,
    ) -> io::Result<xfm_platform::ShellMenuAction> {
        shell_menu::host::request(handle, position, directory, items, options, cancel)
    }

    fn open_terminal(&self, directory: &Path, kind: xfm_platform::TerminalKind) -> io::Result<()> {
        terminal::open(directory, kind)
    }

    fn drag_window(
        &self,
        handle: std::num::NonZeroIsize,
        restore: Option<xfm_platform::MaximizedDrag>,
    ) {
        window::drag(handle, restore);
    }

    fn prepare_taskbar_folder_icon(&self) -> bool {
        window::load_taskbar_folder_icon()
    }

    fn set_taskbar_icon(&self, handle: std::num::NonZeroIsize, icon: xfm_platform::TaskbarIcon) {
        window::set_taskbar_icon(handle, icon);
    }

    fn restore_window(&self, handle: std::num::NonZeroIsize) {
        // 命令由持有此 HWND 的 UI 线程发出,由 Windows 将窗口还原到原有尺寸.
        unsafe {
            let _ = ShowWindowAsync(HWND(handle.get() as *mut _), SW_RESTORE);
        }
    }

    fn file_icon(&self, kind: &xfm_platform::FileIconKind) -> Option<xfm_platform::FileIcon> {
        if matches!(
            kind,
            xfm_platform::FileIconKind::Program(_)
                | xfm_platform::FileIconKind::MenuExtension(_)
                | xfm_platform::FileIconKind::MenuBranch(_)
        ) {
            icons::file_icon(kind)
        } else {
            shell_worker::icon(kind)
        }
    }

    fn file_ops(&self) -> Option<&dyn xfm_platform::FileOps> {
        Some(self)
    }

    fn config_directory(&self) -> Option<PathBuf> {
        known_folder(&FOLDERID_LocalAppData).map(|dir| dir.join("XFM"))
    }

    fn ui_language(&self) -> String {
        use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
        let mut name = [0u16; 85];
        // SAFETY: 读取当前用户的 UI 语言, 同步写入本地缓冲区, 长度包含终止符
        let len =
            unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), Some(&mut name), 0) };
        if len > 1 {
            String::from_utf16_lossy(&name[..len as usize - 1])
        } else {
            String::new()
        }
    }
    fn mount_points(&self) -> Option<Vec<PathBuf>> {
        let paths = self.drive_roots();
        (!paths.is_empty()).then_some(paths)
    }

    fn places(&self) -> Vec<Place> {
        let mut places = [
            (PlaceKind::Home, FOLDERID_Profile),
            (PlaceKind::Desktop, FOLDERID_Desktop),
            (PlaceKind::Documents, FOLDERID_Documents),
            (PlaceKind::Downloads, FOLDERID_Downloads),
            (PlaceKind::Pictures, FOLDERID_Pictures),
            (PlaceKind::Music, FOLDERID_Music),
            (PlaceKind::Videos, FOLDERID_Videos),
        ]
        .into_iter()
        .filter_map(|(kind, id)| {
            let path = known_folder(&id)?;
            // 可选媒体目录可能只注册了路径, 不创建缺失目录, 不为重定向的网络目录探活
            if matches!(kind, PlaceKind::Music | PlaceKind::Videos)
                && preview::local_candidate(&path)
                && !path.is_dir()
            {
                return None;
            }
            Some(Place {
                drive_kind: None,
                kind,
                path,
                volume_name: None,
            })
        })
        .collect::<Vec<_>>();

        // 跟此电脑一样先列盘符. 在这里逐一 is_dir 会让断线映射盘拖住整个侧边栏
        places.extend(self.drive_roots().into_iter().filter_map(|path| {
            use xfm_platform::DriveKind;
            let kind = drive_kind(&path);
            // 空读卡器和光驱仍只在此电脑显示, 避免侧栏多占一格
            if matches!(kind, DriveKind::Removable | DriveKind::Optical) && !path.is_dir() {
                return None;
            }
            Some(Place {
                kind: PlaceKind::Volume,
                drive_kind: Some(kind),
                volume_name: None,
                path,
            })
        }));
        places
    }

    fn can_list_directory(&self, path: &Path) -> bool {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_LIST_DIRECTORY,
        };
        // 只请求列举权限, 避免 FindFirstFile 重读首批目录项
        std::fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY.0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)
            .is_ok_and(|file| {
                file.metadata().is_ok_and(|m| {
                    m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
                })
            })
    }

    fn corrected_search_name(&self, path: &Path) -> io::Result<Option<OsString>> {
        use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        // 只查询一个目录项,不允许损坏的缓存名变成查找通配符
        if name
            .as_encoded_bytes()
            .iter()
            .any(|c| matches!(c, b'*' | b'?' | b'<' | b'>' | b'"'))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut wide = Vec::with_capacity(path.as_os_str().len() + 5);
        if path.as_os_str().len() >= 248
            && matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            let absolute = std::path::absolute(path)?;
            wide.extend(r"\\?\".encode_utf16());
            wide.extend(absolute.as_os_str().encode_wide());
        } else {
            wide.extend(path.as_os_str().encode_wide());
        }
        if wide.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        wide.push(0);
        let mut entry = WIN32_FIND_DATAW::default();
        // SAFETY: 后台线程同步调用,路径以 NUL 终止,结构独占可写,成功取得的句柄只关闭一次
        unsafe {
            let handle = FindFirstFileW(PCWSTR(wide.as_ptr()), &mut entry)?;
            FindClose(handle)?;
        }
        let n = entry
            .cFileName
            .iter()
            .position(|&ch| ch == 0)
            .ok_or(io::ErrorKind::InvalidData)?;
        let current = &entry.cFileName[..n];
        if name.encode_wide().eq(current.iter().copied()) {
            return Ok(None);
        }
        let actual = OsString::from_wide(current);
        if Path::new(&actual).file_name() != Some(actual.as_os_str()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(actual))
    }

    fn search_volume(&self, root: &Path) -> Option<String> {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
        if !preview::local(root) {
            return None;
        }
        let drive = root.ancestors().last()?;
        let wide: Vec<_> = drive.as_os_str().encode_wide().chain([0]).collect();
        let mut guid = [0u16; 64];
        // 调用期间盘符根路径以 NUL 结尾, 输出缓冲区由本线程持有
        unsafe {
            GetVolumeNameForVolumeMountPointW(windows::core::PCWSTR(wide.as_ptr()), &mut guid)
                .ok()?;
        }
        String::from_utf16(&guid[..guid.iter().position(|v| *v == 0)?]).ok()
    }
    fn mapped_share(&self, root: &Path) -> Option<String> {
        use windows::{
            Win32::NetworkManagement::WNet::WNetGetConnectionW,
            core::{HSTRING, PWSTR},
        };
        if drive_kind(root) != xfm_platform::DriveKind::Network {
            return None;
        }
        let device = HSTRING::from(root.to_str()?.get(..2)?);
        let mut buf = [0u16; 2048];
        let mut len = buf.len() as u32;
        // SAFETY: 盘符字符串和输出缓冲区在同步调用期间有效, 长度以 UTF-16 单元计
        unsafe { WNetGetConnectionW(&device, Some(PWSTR(buf.as_mut_ptr())), &mut len) }
            .ok()
            .ok()?;
        let unc = String::from_utf16(&buf[..buf.iter().position(|n| *n == 0)?]).ok()?;
        unc.starts_with(r"\\").then_some(unc)
    }
    fn search_storage(&self, path: &Path) -> xfm_platform::SearchStorage {
        file_ops::search_storage(path)
    }

    fn volume_space(&self, root: &Path) -> Option<xfm_platform::VolumeSpace> {
        self.volume_status(root).0
    }
    fn volume_status(
        &self,
        root: &Path,
    ) -> (Option<xfm_platform::VolumeSpace>, xfm_platform::UnlockHint) {
        let path: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut available, mut total) = (0, 0);
        // 在后台线程同步读取用户配额内的可用字节和总量,路径和输出变量在调用期间有效.
        if let Err(error) = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(path.as_ptr()),
                Some(&mut available),
                Some(&mut total),
                None,
            )
        } {
            return (None, terminal::unlock_hint(error.code()));
        }
        (
            (total > 0 && available <= total)
                .then_some(xfm_platform::VolumeSpace { available, total }),
            xfm_platform::UnlockHint::None,
        )
    }

    fn open(&self, path: &Path) -> io::Result<()> {
        open_worker::open(path)
    }

    fn use_windows_directory_info(&self, path: &Path) -> bool {
        matches!(path.components().next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_)))
            && preview::local_candidate(path)
    }

    fn is_hidden(&self, _: &Path, metadata: Option<&Metadata>) -> bool {
        metadata.is_some_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0)
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // Shell 返回内存由调用方释放.复制 UTF-16 后再释放,路径不经过 Unicode 有损转换.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        if path.is_null() {
            return None;
        }
        let value = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        (!value.is_empty()).then(|| PathBuf::from(value))
    }
}
