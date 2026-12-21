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

pub(super) fn run(handle: NonZeroIsize, data: impl FnOnce() -> Result<IDataObject>) -> Result<()> {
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
    // 两个 COM 接口均由当前调用持有到返回, 接收方只能请求复制.
    ACTIVE.set(true);
    let result = unsafe { DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect) };
    ACTIVE.set(false);
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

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
