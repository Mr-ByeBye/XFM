use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    path::{Component, Path, Prefix},
    sync::{Arc, Mutex},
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
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                    let result = perform(name);
                    CoUninitialize();
                    result
                }
            })?
            .join()
            .map_err(|_| io::Error::other(xfm_core::tr("回收站操作线程异常")))?
            .map_err(io::Error::other)
    })
}

fn perform(name: &[u16]) -> Result<Option<PathBuf>> {
    let receipt = Arc::new(Mutex::new(None));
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
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(E_ABORT.into());
        }
    }
    Ok(receipt.lock().ok().and_then(|mut g| g.take()))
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
struct RecycleOnly(Arc<Mutex<Option<PathBuf>>>);
type Item<'a> = Ref<'a, IShellItem>;

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item<'_>) -> Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            Err(E_ABORT.into())
        } else {
            Ok(())
        }
    }
    fn PostDeleteItem(&self, _: u32, _: Item<'_>, result: HRESULT, item: Item<'_>) -> Result<()> {
        result.ok()?;
        // Shell 可能不返回目标, 此时保留删除结果但不猜测同名回收项
        if let Some(item) = item.as_ref()
            && let Ok(mut slot) = self.0.lock()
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
