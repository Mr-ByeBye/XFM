use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    path::{Component, Path, Prefix},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};
use windows::{
    Win32::{Foundation::E_ABORT, System::Com::*, UI::Shell::*},
    core::{HRESULT, PCWSTR, Ref, Result, implement},
};

pub(super) fn run(path: &Path) -> io::Result<Option<PathBuf>> {
    // Shell 不保证网络共享支持回收.仅传入本地路径,去掉 canonicalize 的盘符前缀.
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            xfm_core::tr("该位置不支持安全回收"),
        ));
    }
    let _guard = crate::diagnostics::recycle_guard();
    let name = super::wide_path(path)?;
    let name = if matches!(prefix.kind(), Prefix::VerbatimDisk(_)) {
        &name[4..]
    } else {
        &name
    };
    // IFileOperation 需要 STA,不能改变 GPUI 线程池现有 COM 模式.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                // 仅当前 STA 持有这些接口,在 CoUninitialize 之前释放.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                        .ok()
                        .map_err(io::Error::other)?;
                    let decision = Arc::new(RecycleState::default());
                    let result = perform(name, decision.clone()).map_err(|e| decision.failure(e));
                    CoUninitialize();
                    result
                }
            })?
            .join()
            .map_err(|_| io::Error::other(xfm_core::tr("回收站操作线程异常")))?
    })
}

#[derive(Default)]
struct RecycleState {
    receipt: Mutex<Option<PathBuf>>,
    refused: AtomicBool,
    item_error: AtomicI32,
}
impl RecycleState {
    // 有时 PerformOperations 只报告中止或成功, 真实的设备错误仅出现在单项回调.
    fn check_result(&self, result: Result<()>) -> Result<()> {
        let item = HRESULT(self.item_error.load(Ordering::Relaxed));
        item.ok()?;
        if self.refused.load(Ordering::Relaxed) {
            return Err(E_ABORT.into());
        }
        result
    }

    fn failure(&self, err: windows::core::Error) -> io::Error {
        if self.refused.load(Ordering::Relaxed) {
            return io::Error::new(
                io::ErrorKind::Unsupported,
                xfm_core::tr(
                    "此项目无法回收, 已阻止永久删除, 如需彻底删除请用 Shift+Delete 并确认",
                ),
            );
        }
        if err.code() == HRESULT::from_win32(windows::Win32::Foundation::ERROR_WRITE_PROTECT.0) {
            return io::Error::from_raw_os_error(
                windows::Win32::Foundation::ERROR_WRITE_PROTECT.0 as i32,
            );
        }
        if err.code() == E_ABORT {
            return io::Error::new(
                io::ErrorKind::Interrupted,
                xfm_core::tr("Windows 中止了回收, 请检查设备是否支持回收站"),
            );
        }
        io::Error::other(err)
    }
}

fn perform(name: &[u16], receipt: Arc<RecycleState>) -> Result<Option<PathBuf>> {
    // name 是在当前调用期间有效的 UTF-16 绝对路径.禁止关联删除及静默确认永久删除.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOF_ALLOWUNDO
                | FOF_WANTNUKEWARNING
                | FOF_NO_CONNECTED_ELEMENTS
                | FOF_SILENT
                | FOF_NOERRORUI
                | FOFX_EARLYFAILURE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        let guard: IFileOperationProgressSink = RecycleOnly(receipt.clone()).into();
        op.DeleteItem(&item, &guard)?;
        receipt.check_result(op.PerformOperations())?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(E_ABORT.into());
        }
    }
    Ok(receipt.receipt.lock().ok().and_then(|mut g| g.take()))
}

// 仅按回收操作返回的精确 Shell 项还原. 调用方另行核验文件标识和目标空缺.
pub(super) fn restore(item: &Path, dest: &Path) -> io::Result<()> {
    let _guard = crate::diagnostics::recycle_guard();
    let parent = dest.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let leaf = dest
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let source = super::wide_path(item)?;
    let mut target = super::wide_path(parent)?;
    if matches!(parent.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::VerbatimDisk(_)))
    {
        target.drain(..4);
    }
    std::thread::Builder::new()
        .spawn(move || -> Result<()> {
            // 所有字符串及 COM 对象仅在该 STA 内使用, 退出前释放
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                let result = (|| {
                    let op: IFileOperation =
                        CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                    op.SetOperationFlags(
                        FOF_NO_CONNECTED_ELEMENTS | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE,
                    )?;
                    let src: IShellItem =
                        SHCreateItemFromParsingName(PCWSTR(source.as_ptr()), None)?;
                    let dst: IShellItem =
                        SHCreateItemFromParsingName(PCWSTR(target.as_ptr()), None)?;
                    op.MoveItem(&src, &dst, PCWSTR(leaf.as_ptr()), None)?;
                    op.PerformOperations()?;
                    if op.GetAnyOperationsAborted()?.as_bool() {
                        return Err(E_ABORT.into());
                    }
                    Ok(())
                })();
                CoUninitialize();
                result
            }
        })?
        .join()
        .map_err(|_| io::Error::other(xfm_core::tr("回收站操作线程异常")))?
        .map_err(io::Error::other)
}

// 若 Shell 准备执行无回收标记的删除,直接中止整个操作.
#[implement(IFileOperationProgressSink)]
struct RecycleOnly(Arc<RecycleState>);
type Item<'a> = Ref<'a, IShellItem>;

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item<'_>) -> Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.0.refused.store(true, Ordering::Relaxed);
            Err(E_ABORT.into())
        } else {
            Ok(())
        }
    }
    fn PostDeleteItem(&self, _: u32, _: Item<'_>, result: HRESULT, item: Item<'_>) -> Result<()> {
        if result.is_err() {
            self.0.item_error.store(result.0, Ordering::Relaxed);
        }
        result.ok()?;
        // Shell 可能不返回目标, 此时保留删除结果但不猜测同名回收项
        if let Some(item) = item.as_ref()
            && let Ok(mut slot) = self.0.receipt.lock()
        {
            // 字符串由 Shell 分配, 复制后立即释放
            unsafe {
                if let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    if let Ok(s) = p.to_string() {
                        *slot = Some(PathBuf::from(s))
                    }
                    CoTaskMemFree(Some(p.0.cast()));
                }
            }
        }
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, result: HRESULT) -> Result<()> {
        result.ok()
    }
    fn PreRenameItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        result: HRESULT,
        _: Item<'_>,
    ) -> Result<()> {
        result.ok()
    }
    fn PreMoveItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: Item<'_>,
        _: &PCWSTR,
        result: HRESULT,
        _: Item<'_>,
    ) -> Result<()> {
        result.ok()
    }
    fn PreCopyItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: Item<'_>,
        _: &PCWSTR,
        result: HRESULT,
        _: Item<'_>,
    ) -> Result<()> {
        result.ok()
    }
    fn PreNewItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        result: HRESULT,
        _: Item<'_>,
    ) -> Result<()> {
        result.ok()
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn device_failure_survives_shell_abort() {
    let decision = Arc::new(RecycleState::default());
    let sink: IFileOperationProgressSink = RecycleOnly(decision.clone()).into();
    let protected = HRESULT::from_win32(windows::Win32::Foundation::ERROR_WRITE_PROTECT.0);
    // 模拟本地回调, 错误分支不解引用 Shell 项.
    unsafe {
        assert!(sink.PostDeleteItem(0, None, protected, None).is_err());
    }
    for outcome in [Ok(()), Err(E_ABORT.into())] {
        let err = decision.check_result(outcome).unwrap_err();
        assert_eq!(decision.failure(err).raw_os_error(), Some(19));
    }
}

#[test]
fn no_recycle_flag_explains_abort_and_preserves_guard() {
    let decision = Arc::new(RecycleState::default());
    assert_eq!(
        decision.failure(E_ABORT.into()).kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(
        decision
            .failure(HRESULT::from_win32(19).into())
            .raw_os_error(),
        Some(19)
    );
    let sink: IFileOperationProgressSink = RecycleOnly(decision.clone()).into();
    // 只调用本进程的标志检查, 不触发实际 Shell 删除. 此回调不访问可空的 item.
    unsafe {
        sink.PreDeleteItem(TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32, None)
            .unwrap();
        assert!(!decision.refused.load(Ordering::Relaxed));
        let abort = sink.PreDeleteItem(0, None).unwrap_err();
        assert_eq!(abort.code(), E_ABORT);
        assert!(decision.check_result(Ok(())).is_err());
        let message = decision.failure(abort);
        assert_eq!(message.kind(), io::ErrorKind::Unsupported, "{message}");
        assert!(!message.to_string().contains("0x80004004"));
    }
}

#[test]
#[ignore = "需要 Windows Shell 回收站, 仅处理临时样本"]
fn recycle_exact_roundtrip() {
    let dir = tempfile::tempdir_in(std::env::var_os("XFM_SESSION_DIR").unwrap()).unwrap();
    let p = dir.path().canonicalize().unwrap().join("测试 样本.txt");
    std::fs::write(&p, b"unique").unwrap();
    let receipt = run(&p).unwrap().unwrap();
    assert!(!p.exists());
    assert_eq!(std::fs::read(&receipt).unwrap(), b"unique");
    restore(&receipt, &p).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"unique");
    assert!(!receipt.exists());
}
