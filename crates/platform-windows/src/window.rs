use std::{num::NonZeroIsize, sync::OnceLock};
use xfm_platform::TaskbarIcon;

use windows::Win32::{
    Foundation::{DRAGDROP_E_NOTREGISTERED, HWND, LPARAM, POINT, RECT, WPARAM},
    System::Ole::RevokeDragDrop,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::ReleaseCapture,
        Shell::{
            SHGSI_FLAGS, SHGSI_ICON, SHGSI_LARGEICON, SHGSI_SMALLICON, SHGetStockIconInfo,
            SHSTOCKICONINFO, SIID_FOLDER,
        },
        WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, GetCursorPos, GetWindowRect, HICON, HTCAPTION,
            ICON_BIG, ICON_SMALL, IsWindow, LR_DEFAULTCOLOR, PostMessageW, SC_MOVE, SW_RESTORE,
            SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow, WM_SETICON,
            WM_SYSCOMMAND,
        },
    },
};

pub(super) fn present_settings(owner: NonZeroIsize, settings: NonZeroIsize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_OWNER, GWL_EXSTYLE, GWLP_HWNDPARENT, GetWindow, GetWindowLongW, HWND_TOP, HWND_TOPMOST,
        SWP_NOMOVE, SWP_NOOWNERZORDER, SetWindowLongPtrW, WS_EX_TOPMOST,
    };
    let hwnd = HWND(settings.get() as *mut _);
    let main = HWND(owner.get() as *mut _);
    // 两个句柄均来自同一 UI 线程上存活的 GPUI 顶层窗口. 主窗口可能在设置创建前就已置顶
    unsafe {
        let pinned = GetWindowLongW(main, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        if GetWindow(hwnd, GW_OWNER).ok() != Some(main) {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner.get());
            if GetWindow(hwnd, GW_OWNER).ok() != Some(main) {
                return false;
            }
        }
        let top = if pinned { HWND_TOPMOST } else { HWND_TOP };
        if SetWindowPos(
            hwnd,
            Some(top),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
        )
        .is_err()
        {
            return false;
        }
    }
    super::tray::restore(hwnd);
    true
}

pub(super) fn disable_native_file_drop(handle: NonZeroIsize) -> windows::core::Result<()> {
    // GPUI 0.2.2 的 DragEnter 会把 HGLOBAL 当作 HDROP 指针解引用.拖出经过
    // 窗口边框或折返时,自己的数据也会触发 DragQueryFileW 访问冲突.
    // 在窗口的 OLE 线程注销默认接收器.主窗口随后注册安全的文件接收器.
    let hwnd = HWND(handle.get() as *mut _);
    match unsafe { RevokeDragDrop(hwnd) } {
        Err(error) if error.code() == DRAGDROP_E_NOTREGISTERED => Ok(()),
        result => result,
    }
}

pub(super) fn drag(handle: NonZeroIsize, restore: Option<xfm_platform::MaximizedDrag>) {
    let hwnd = HWND(handle.get() as *mut _);
    // 在拥有此窗口的 UI 线程上执行,且不持有 GPUI 窗口借用.
    // GPUI 在客户区按下时捕获鼠标,释放后交给系统的移动消息循环.
    unsafe {
        let mut cursor = POINT::default();
        if !IsWindow(Some(hwnd)).as_bool() || GetCursorPos(&mut cursor).is_err() {
            return;
        }
        let _ = ReleaseCapture();
        if let Some(restore) = restore {
            // 系统不移动最大化窗口.先恢复原尺寸,把标题栏放回鼠标下,再开始移动.
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let x = ((rect.right - rect.left) as f32 * restore.horizontal_fraction).round();
                let y = (restore.caption_y * GetDpiForWindow(hwnd) as f32 / 96.).round();
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    cursor.x - x as i32,
                    cursor.y - y as i32,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        let position = u32::from(cursor.x as u16) | (u32::from(cursor.y as u16) << 16);
        let _ = PostMessageW(
            Some(hwnd),
            WM_SYSCOMMAND,
            WPARAM((SC_MOVE | HTCAPTION) as usize),
            LPARAM(position as isize),
        );
    }
}

// HICON 是进程内的 User32 句柄, 不保留 COM 接口或 Shell 内存, 可交给 UI 线程使用
struct OwnedIcon(NonZeroIsize);

impl OwnedIcon {
    fn folder(size: SHGSI_FLAGS) -> Option<Self> {
        let mut info = SHSTOCKICONINFO {
            cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        // Shell 只在调用期间写入结构体,返回的图标由 OwnedIcon 持有.
        unsafe { SHGetStockIconInfo(SIID_FOLDER, SHGSI_ICON | size, &mut info) }.ok()?;
        NonZeroIsize::new(info.hIcon.0 as isize).map(Self)
    }

    fn from_svg(svg: &[u8], size: u16) -> Option<Self> {
        use resvg::{tiny_skia, usvg};
        let tree = usvg::Tree::from_data(svg, &Default::default()).ok()?;
        let mut pixels = tiny_skia::Pixmap::new(size.into(), size.into())?;
        let scale = f32::from(size) / tree.size().width().max(tree.size().height());
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixels.as_mut(),
        );
        Self::from_pixels(pixels, size)
    }

    fn from_pixels(pixels: resvg::tiny_skia::Pixmap, size: u16) -> Option<Self> {
        let png = pixels.encode_png().ok()?;
        // 仅处理本地重新编码的像素. User32 同步读取完整 PNG 资源, 非共享 HICON 由本线程持有和释放.
        unsafe {
            CreateIconFromResourceEx(
                &png,
                true,
                0x0003_0000,
                size.into(),
                size.into(),
                LR_DEFAULTCOLOR,
            )
        }
        .ok()
        .and_then(|icon| NonZeroIsize::new(icon.0 as isize).map(Self))
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // 仅释放未发布的 Shell 图标, 或 UI 线程退出时已无窗口使用的内置图标
        unsafe {
            let _ = DestroyIcon(HICON(self.0.get() as *mut _));
        }
    }
}

// 进程内只发布一对系统图标, 所有窗口共用到进程退出. get() 从不等待加载
static FOLDER_ICONS: OnceLock<[OwnedIcon; 2]> = OnceLock::new();

// 子进程仅传回固定尺寸 BGRA, 主进程重新创建自己的 HICON
pub(super) fn folder_pixels() -> Option<Vec<u8>> {
    prepare_taskbar_folder_icon();
    let icons = FOLDER_ICONS.get()?;
    let mut data = Vec::new();
    for (icon, side) in icons.iter().zip([16, 32]) {
        // 进程持有这些 HICON, icon_pixels 不转移所有权
        data.extend(unsafe { super::icons::icon_pixels(HICON(icon.0.get() as *mut _), side) }?);
    }
    Some(data)
}

pub(super) fn load_taskbar_folder_icon() -> bool {
    if FOLDER_ICONS.get().is_some() {
        return true;
    }
    fn convert(data: &[u8], size: u16) -> Option<OwnedIcon> {
        let mut pixels = resvg::tiny_skia::Pixmap::new(size.into(), size.into())?;
        pixels.data_mut().copy_from_slice(data);
        for pixel in pixels.data_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        OwnedIcon::from_pixels(pixels, size)
    }
    if let Some(data) = super::shell_worker::folder()
        && data.len() == (16 * 16 + 32 * 32) * 4
        && let (Some(a), Some(b)) = (convert(&data[..1024], 16), convert(&data[1024..], 32))
    {
        let _ = FOLDER_ICONS.set([a, b]);
    }
    FOLDER_ICONS.get().is_some()
}

// 以下系统图标查询只由 Shell 子进程调用
pub(super) fn small_system_folder_icon() -> Option<HICON> {
    prepare_taskbar_folder_icon();
    FOLDER_ICONS
        .get()
        .map(|icons| HICON(icons[0].0.get() as *mut _))
}

pub(super) fn prepare_taskbar_folder_icon() -> bool {
    use windows::Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    };
    if FOLDER_ICONS.get().is_some() {
        return true;
    }
    // 首次并发调用不同 Shell 图标接口可能取得空图标. 仅串行化后台初始化,
    // 失败不写入 OnceLock, 允许下次重试
    static INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = INIT.lock() else {
        return false;
    };
    if FOLDER_ICONS.get().is_some() {
        return true;
    }
    // 后台线程只在这里进入 COM, 遇到已有单元时不改变其模式或引用计数
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if com.is_err() && com != RPC_E_CHANGED_MODE {
        return false;
    }
    let icons = [
        OwnedIcon::folder(SHGSI_SMALLICON),
        OwnedIcon::folder(SHGSI_LARGEICON),
    ];
    if com.is_ok() {
        // 与当前线程的 CoInitializeEx 成功调用配对
        unsafe { CoUninitialize() };
    }
    if let [Some(small), Some(big)] = icons {
        let _ = FOLDER_ICONS.set([small, big]);
    }
    FOLDER_ICONS.get().is_some()
}

thread_local! {
    static XFM_FOLDER: [Option<OwnedIcon>; 2] = [32, 64].map(|size|
        OwnedIcon::from_svg(include_bytes!("../../../assets/icons/color/folder.svg"), size));
    static XFM_DISK: [Option<OwnedIcon>; 2] = [32, 64].map(|size|
        OwnedIcon::from_svg(include_bytes!("../../../assets/icons/color/disk.svg"), size));
}

pub(super) fn set_taskbar_icon(handle: NonZeroIsize, icon: TaskbarIcon) {
    let hwnd = HWND(handle.get() as *mut _);
    let builtin = |icons: &[Option<OwnedIcon>; 2]| {
        icons
            .each_ref()
            .map(|i| i.as_ref().map_or(0, |i| i.0.get()))
    };
    let handles = match icon {
        TaskbarIcon::Application => [0, 0],
        TaskbarIcon::SystemFolder => FOLDER_ICONS
            .get()
            .map(|icons| icons.each_ref().map(|i| i.0.get()))
            .unwrap_or_else(|| XFM_FOLDER.with(builtin)),
        TaskbarIcon::XfmFolder => XFM_FOLDER.with(builtin),
        TaskbarIcon::XfmDisk => XFM_DISK.with(builtin),
    };
    // 仅投递句柄值, 不在 GPUI 更新期间同步重入窗口过程. 句柄寿命覆盖整个窗口
    for (kind, handle) in [ICON_SMALL, ICON_BIG].into_iter().zip(handles) {
        if let Err(error) = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_SETICON,
                WPARAM(kind as usize),
                LPARAM(handle),
            )
        } {
            eprintln!("无法更新任务栏图标: {error}");
        }
    }
}

// 切换预览类型时保持内容中心, 在工作区边界内展开. 在主线程释放 GPUI 窗口借用后调用
pub(super) fn resize_preview(handle: NonZeroIsize, size: (f32, f32)) -> windows::core::Result<()> {
    use windows::Win32::{
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{GetClientRect, IsZoomed},
    };
    let hwnd = HWND(handle.get() as *mut _);
    // hwnd 来自仍存活的预览窗口, 所有输出结构体在同步调用期间有效
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || IsZoomed(hwnd).as_bool() {
            return Ok(());
        }
        let mut rect = RECT::default();
        let mut client = RECT::default();
        GetWindowRect(hwnd, &mut rect)?;
        GetClientRect(hwnd, &mut client)?;
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        // 传入的是 GPUI 视口乘以当前窗口完整缩放后的客户区物理像素.
        let area = info.rcWork;
        let fit = |from: i32, to: i32, old: i32, new: f32, low: i32, high: i32| {
            let length = (new.round() as i32 + (to - from - old)).min(high - low);
            (((from + to - length) / 2).clamp(low, high - length), length)
        };
        let (x, w) = fit(
            rect.left,
            rect.right,
            client.right,
            size.0,
            area.left,
            area.right,
        );
        let (y, h) = fit(
            rect.top,
            rect.bottom,
            client.bottom,
            size.1,
            area.top,
            area.bottom,
        );
        SetWindowPos(hwnd, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, WS_OVERLAPPEDWINDOW,
        },
        core::w,
    };

    #[test]
    fn taskbar_icons_are_posted_in_order_to_the_owning_window() -> windows::core::Result<()> {
        assert!(
            std::thread::spawn(prepare_taskbar_folder_icon)
                .join()
                .unwrap()
        );
        // 在当前测试线程创建不可见窗口, 仅读取它的图标消息, 不切换前台或接触用户窗口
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
            let id = NonZeroIsize::new(hwnd.0 as isize).unwrap();
            for icon in [
                TaskbarIcon::SystemFolder,
                TaskbarIcon::XfmFolder,
                TaskbarIcon::Application,
            ] {
                set_taskbar_icon(id, icon);
            }
            let mut msg = MSG::default();
            let mut queue = Vec::new();
            while PeekMessageW(&mut msg, Some(hwnd), WM_SETICON, WM_SETICON, PM_REMOVE).as_bool() {
                queue.push((msg.wParam.0, msg.lParam.0));
            }
            DestroyWindow(hwnd)?;
            assert_eq!(queue.len(), 6);
            for pair in queue.as_chunks::<2>().0 {
                assert_eq!(pair[0].0, ICON_SMALL as usize);
                assert_eq!(pair[1].0, ICON_BIG as usize);
            }
            assert!(queue[..4].iter().all(|(_, h)| *h != 0));
            assert_ne!(queue[0].1, queue[2].1);
            assert_ne!(queue[1].1, queue[3].1);
            assert!(queue[4..].iter().all(|(_, h)| *h == 0));
        }
        Ok(())
    }
}
