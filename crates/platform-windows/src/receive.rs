pub(crate) mod attachment;
pub(crate) mod bounded;
use bounded::Pending;
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL, S_OK},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            Ole::*,
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
    core::{Ref, Result, implement},
};
use xfm_platform::{DropEvent, DropFiles, DropKind};

#[implement(IDropTarget)]
struct Receiver {
    hwnd: HWND,
    pending: RefCell<Option<Pending<DropKind>>>,
    receive: xfm_platform::ReceiveDrop,
    source: Cell<Option<DropKind>>,
}

pub(super) fn install(hwnd: HWND, receive: xfm_platform::ReceiveDrop) -> Result<()> {
    let target: IDropTarget = Receiver {
        hwnd,
        pending: RefCell::default(),
        receive,
        source: Cell::new(None),
    }
    .into();
    // OLE 在窗口 STA 上持有接收器引用,GPUI 销毁 HWND 时 RevokeDragDrop.
    unsafe { RegisterDragDrop(hwnd, &target) }
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

fn shell_format() -> FORMATETC {
    let mut f = format();
    f.cfFormat = unsafe {
        windows::Win32::System::DataExchange::RegisterClipboardFormatW(
            windows::Win32::UI::Shell::CFSTR_SHELLIDLIST,
        )
    } as u16;
    f
}
pub(super) fn clipboard() -> Result<Option<xfm_platform::ShellRequest>> {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    // 仅在明确粘贴且缺少真实路径时读取 Shell 选择.
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok()
            || IsClipboardFormatAvailable(shell_format().cfFormat as u32).is_err()
        {
            return Ok(None);
        }
        crate::portable::capture(&OleGetClipboard()?).map(Some)
    }
}
fn paths(data: &IDataObject) -> Result<Option<Vec<PathBuf>>> {
    // CF_HDROP 的 HGLOBAL 本身就是 HDROP,不能解引用为指针.释放介质前复制所有路径.
    unsafe {
        let mut medium = data.GetData(&format())?;
        let files = (|| {
            if medium.tymed != TYMED_HGLOBAL.0 as u32 || medium.u.hGlobal.is_invalid() {
                return None;
            }
            let drop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            if count == 0 || count > 100_000 {
                return None;
            }
            (0..count)
                .map(|i| {
                    let n = DragQueryFileW(drop, i, None);
                    if n == 0 || n > 32768 {
                        return None;
                    }
                    let mut buf = vec![0; n as usize + 1];
                    if DragQueryFileW(drop, i, Some(&mut buf)) != n {
                        return None;
                    }
                    let path = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
                    path.is_absolute().then_some(path)
                })
                .collect()
        })();
        ReleaseStgMedium(&mut medium);
        Ok(files)
    }
}

// 只在有界的接收 STA 访问来源. 双格式先保留真实 WPD, 普通 Shell 虚拟项回退到文件描述符.
pub(crate) fn read_drop(
    data: &IDataObject,
    kind: DropKind,
    progress: &bounded::Progress,
) -> std::result::Result<DropFiles, xfm_platform::DropFailure> {
    use xfm_platform::DropFailure;
    if kind == DropKind::Paths
        && let Some(files) = paths(data).ok().flatten()
    {
        return Ok(DropFiles::Paths(files));
    }
    // SAFETY: 当前线程持有已解析的 IDataObject 代理, 格式结构只在此调用中借用.
    let descriptor = kind == DropKind::Virtual
        || unsafe { data.QueryGetData(&crate::exchange::formats()[0]) == S_OK };
    if kind == DropKind::Device {
        if !descriptor {
            return crate::portable::capture(data)
                .map(DropFiles::Device)
                .map_err(|_| DropFailure::Invalid);
        }
        if let Some(selection) = crate::portable::capture_device(data) {
            return Ok(DropFiles::Device(selection));
        }
    }
    if !descriptor {
        return Err(DropFailure::Invalid);
    }
    attachment::capture(data, progress)
}

impl Receiver_Impl {
    fn dispatch(
        &self,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
        data: Option<&IDataObject>,
    ) -> Result<()> {
        // OLE 保证 effect 在回调内可读写;仅接受源允许的复制,绝不回报移动.
        let effect = unsafe { effect.as_mut() }.ok_or(windows::Win32::Foundation::E_POINTER)?;
        let copy = effect.0 & DROPEFFECT_COPY.0 != 0;
        *effect = DROPEFFECT_NONE;
        let pending = self.pending.take();
        if let Some(probe) = pending {
            if let Some(kind) = probe.poll(if data.is_some() { 120 } else { 0 }) {
                self.source.set(kind);
            } else if data.is_none() {
                self.pending.replace(Some(probe));
            } else if copy {
                let mut pos = POINT { x: pt.x, y: pt.y };
                if unsafe { ScreenToClient(self.hwnd, &mut pos) }.as_bool() {
                    (self.receive)(
                        pos.x,
                        pos.y,
                        DropEvent::Rejected(DropKind::Virtual, xfm_platform::DropFailure::Timeout),
                    );
                }
            }
        }
        let mut pos = POINT { x: pt.x, y: pt.y };
        if copy
            && let Some(kind) = self.source.get()
            && unsafe { ScreenToClient(self.hwnd, &mut pos) }.as_bool()
            && (self.receive)(pos.x, pos.y, DropEvent::Hover(kind))
        {
            if let Some(data) = data {
                let files = if kind == DropKind::Virtual
                    && let Some(source) = crate::exchange::current_drag()
                {
                    DropFiles::Virtual(source)
                } else {
                    match bounded::receive(data, kind) {
                        Ok(files) => files,
                        Err(why) => {
                            (self.receive)(pos.x, pos.y, DropEvent::Rejected(kind, why));
                            return Ok(());
                        }
                    }
                };
                if !(self.receive)(pos.x, pos.y, DropEvent::Drop(files)) {
                    return Ok(());
                }
            }
            *effect = DROPEFFECT_COPY;
        }
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for Receiver_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        self.pending.take();
        self.source.set(None);
        if crate::exchange::current_drag().is_some() {
            self.source.set(Some(DropKind::Virtual))
        } else if let Some(probe) = Pending::start(data, bounded::kind) {
            if let Some(kind) = probe.poll(20) {
                self.source.set(kind)
            } else {
                self.pending.replace(Some(probe));
            }
        }
        self.dispatch(pt, effect, None)
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.dispatch(pt, effect, None)
    }
    fn DragLeave(&self) -> Result<()> {
        if let Some(kind) = self.source.get() {
            (self.receive)(0, 0, DropEvent::Leave(kind));
        }
        self.pending.take();
        self.source.set(None);
        Ok(())
    }
    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        let result = self.dispatch(pt, effect, Some(data));
        if let Some(kind) = self.source.get() {
            (self.receive)(0, 0, DropEvent::Leave(kind));
        }
        self.pending.take();
        self.source.set(None);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outgoing_paths_are_transferred_without_shell_resolution() -> Result<()> {
        // 枚举后文件可能消失. 拖出只交接路径, 不在鼠标消息内重新解析文件.
        let root = tempfile::tempdir().unwrap();
        let expected = [root.path().join("离线 path.txt")];
        // SAFETY: 测试线程独立初始化 OLE, 接口在离开闭包时释放
        unsafe {
            OleInitialize(None)?;
            let actual = crate::exchange::path_data(&expected).and_then(|data| paths(&data));
            OleUninitialize();
            assert_eq!(actual?.as_deref(), Some(expected.as_slice()));
        }
        Ok(())
    }

    #[test]
    fn drag_across_parents_preserves_both_paths_even_with_identical_names() -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("子目录");
        std::fs::create_dir(&nested).unwrap();
        let expected = [root.path().join("同名.txt"), nested.join("同名.txt")];
        for path in &expected {
            std::fs::File::create_new(path).unwrap();
        }
        // 独立 STA 仅读取临时文件的拖放数据,数据对象先于 OLE 环境释放.
        unsafe {
            OleInitialize(None)?;
            let actual = crate::exchange::path_data(&expected).and_then(|data| paths(&data));
            OleUninitialize();
            assert_eq!(actual?.as_deref(), Some(expected.as_slice()));
        }
        Ok(())
    }

    #[test]
    fn shell_drop_ignores_cancel_and_move_only_then_copies_all_paths() -> Result<()> {
        use std::{cell::RefCell, os::windows::process::CommandExt, process::Command, rc::Rc};
        // 与并发初始化和退出 OLE 的其他测试隔离, 保留首次 DragEnter 的严格断言
        const ISOLATED: &str = "XFM_TEST_ISOLATED_SHELL_DROP";
        if std::env::var_os(ISOLATED).is_none() {
            let current = std::thread::current();
            let name = current.name().unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env(ISOLATED, "1")
                .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && log.contains("1 passed"),
                "{log}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return Ok(());
        }
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
        let root = tempfile::tempdir().unwrap();
        let expected = [root.path().join("XFM.exe"), root.path().join("中文.txt")];
        for path in &expected {
            std::fs::File::create_new(path).unwrap();
        }
        // 独立 STA 与测试窗口.只取临时文件的路径, 不提交文件操作.
        unsafe {
            OleInitialize(None)?;
            let hwnd = CreateWindowExW(
                Default::default(),
                windows::core::w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )?;
            let shell: IDataObject = crate::shell_menu::items_ui_object(hwnd, &expected)?;
            for data in [shell, crate::exchange::path_data(&expected)?] {
                let actual = Rc::new(RefCell::new(Vec::new()));
                let got = actual.clone();
                let target: IDropTarget = Receiver {
                    hwnd,
                    pending: RefCell::default(),
                    source: Cell::new(None),
                    receive: Box::new(move |x, _, event| {
                        if x < 0 || event.kind() != DropKind::Paths {
                            return false;
                        }
                        if let DropEvent::Drop(DropFiles::Paths(files)) = event {
                            *got.borrow_mut() = files;
                        }
                        true
                    }),
                }
                .into();
                let mut effect = DROPEFFECT_COPY;
                let pt = POINTL { x: 10, y: 10 };
                target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
                assert_eq!(effect, DROPEFFECT_COPY);
                target.DragLeave()?;
                assert!(actual.borrow().is_empty());
                effect = DROPEFFECT_MOVE;
                target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
                assert_eq!(effect, DROPEFFECT_NONE);
                effect = DROPEFFECT_COPY;
                target.DragOver(MODIFIERKEYS_FLAGS(0), POINTL { x: -10, y: 10 }, &mut effect)?;
                assert_eq!(effect, DROPEFFECT_NONE);
                effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
                target.Drop(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
                assert_eq!(effect, DROPEFFECT_COPY);
                assert_eq!(actual.borrow().as_slice(), expected);
                drop(target);
            }
            DestroyWindow(hwnd)?;
            OleUninitialize();
            Ok(())
        }
    }
}
