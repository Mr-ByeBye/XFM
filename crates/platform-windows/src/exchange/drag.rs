//! 在源窗口的 STA 内交接鼠标, 保证 OLE 能收到同一消息队列的松键和取消事件.
use std::{cell::Cell, num::NonZeroIsize};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::IDataObject,
            Ole::*,
            SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS},
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, GetCapture, ReleaseCapture, VK_LBUTTON},
            WindowsAndMessaging::GetWindowThreadProcessId,
        },
    },
    core::{BOOL, HRESULT, Result, implement},
};

pub(crate) fn drag_over_other_window(source: HWND, x: i32, y: i32) -> bool {
    use windows::Win32::{
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint},
    };
    let mut point = POINT { x, y };
    // 只在源窗口线程比较顶层句柄. 子控件仍属原窗口, 命中失败时保留内部拖放
    unsafe {
        if !ClientToScreen(source, &mut point).as_bool() {
            return false;
        }
        let hit = WindowFromPoint(point);
        if hit.is_invalid() {
            return false;
        }
        let root = GetAncestor(hit, GA_ROOT);
        !root.is_invalid() && root != source
    }
}

// 只有请求 Shell 格式的接收器才需要 PIDL. 单个后台 STA 有界等待, 慢盘和大选区保留 CF_HDROP
pub(super) fn shell_ids(paths: &[std::path::PathBuf]) -> Option<Vec<u8>> {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    static BUSY: AtomicBool = AtomicBool::new(false);
    if paths.is_empty() || BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    struct Worker;
    impl Drop for Worker {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let worker = Worker;
    let paths = paths.to_vec();
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("xfm-drag-ids".into())
        .spawn(move || {
            let _worker = worker;
            // OLE 初始化和释放均在本线程完成, 只向拖放线程传递字节
            unsafe {
                if OleInitialize(None).is_ok() {
                    let value = crate::shell_menu::drag_id_list(&paths);
                    OleUninitialize();
                    let _ = tx.send(value);
                }
            }
        })
        .ok()?;
    rx.recv_timeout(std::time::Duration::from_millis(50)).ok()?
}

fn left_down() -> bool {
    // 只查询当前输入桌面的按键状态, 不修改输入.
    unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 }
}

fn decision(escape: bool, keys: MODIFIERKEYS_FLAGS, down: bool) -> HRESULT {
    if escape || keys.contains(MK_RBUTTON) {
        DRAGDROP_S_CANCEL
    } else if !keys.contains(MK_LBUTTON) {
        DRAGDROP_S_DROP
    } else if !down {
        // 已失去输入桌面或按键消息丢失, 不向未知目标提交.
        DRAGDROP_S_CANCEL
    } else {
        S_OK
    }
}

#[implement(IDropSource)]
struct DragSource;

#[allow(non_snake_case)]
impl IDropSource_Impl for DragSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        decision(escape.as_bool(), keys, left_down())
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

pub(super) fn run(
    handle: NonZeroIsize,
    allowed: DROPEFFECT,
    data: impl FnOnce() -> Result<IDataObject>,
) -> Result<()> {
    thread_local! { static ACTIVE: Cell<bool> = const { Cell::new(false) }; }
    let hwnd = HWND(handle.get() as *mut _);
    // GPUI 已在窗口线程初始化 OLE. 只释放本窗口的捕获, 即使松键早于异步任务或数据准备失败.
    unsafe {
        if GetWindowThreadProcessId(hwnd, None) != GetCurrentThreadId() {
            return Err(RPC_E_WRONG_THREAD.into());
        }
        let captured = GetCapture();
        if captured == hwnd {
            ReleaseCapture()?;
        } else if !captured.is_invalid() {
            return Ok(());
        }
    }
    if ACTIVE.get() || !left_down() {
        return Ok(());
    }
    let data = data()?;
    if !left_down() {
        return Ok(());
    }
    let source: IDropSource = DragSource.into();
    let mut effect = DROPEFFECT_NONE;
    // OLE 的嵌套消息循环可能重入窗口, 同一线程同时只允许一次拖放.
    // 两个 COM 接口均由当前调用持有到返回, 真实路径允许复制和创建快捷方式, 虚拟文件只允许复制
    ACTIVE.set(true);
    let result = unsafe { DoDragDrop(&data, &source, allowed, &mut effect) };
    ACTIVE.set(false);
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Creates visible test windows on an isolated Windows desktop"]
    fn drag_recognizes_an_overlapping_window_but_not_a_child() -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::*;
        // 仅在隔离桌面运行, 只创建和销毁本线程的测试窗口, 不移动鼠标
        unsafe {
            let create = |owner: Option<HWND>, style, offset| {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    windows::core::w!("BUTTON"),
                    None,
                    style | WS_VISIBLE,
                    offset,
                    offset,
                    100,
                    100,
                    owner,
                    None,
                    None,
                    None,
                )
            };
            let source = create(None, WS_POPUP, 200)?;
            let child = create(Some(source), WS_CHILD, 5)?;
            assert!(!drag_over_other_window(source, 20, 20));
            let overlay = create(None, WS_POPUP, 210)?;
            assert!(drag_over_other_window(source, 20, 20));
            DestroyWindow(overlay)?;
            assert!(!drag_over_other_window(source, 20, 20));
            DestroyWindow(child)?;
            DestroyWindow(source)?;
        }
        Ok(())
    }

    #[test]
    fn only_normal_release_commits_the_drag() {
        assert_eq!(decision(false, MK_LBUTTON, true), S_OK);
        assert_eq!(
            decision(false, MODIFIERKEYS_FLAGS(0), false),
            DRAGDROP_S_DROP
        );
        assert_eq!(decision(true, MK_LBUTTON, true), DRAGDROP_S_CANCEL);
        assert_eq!(
            decision(true, MODIFIERKEYS_FLAGS(0), false),
            DRAGDROP_S_CANCEL
        );
        assert_eq!(decision(false, MK_RBUTTON, false), DRAGDROP_S_CANCEL);
        assert_eq!(decision(false, MK_LBUTTON, false), DRAGDROP_S_CANCEL);
    }
}
