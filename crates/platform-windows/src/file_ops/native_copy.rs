//! 系统回调仅在同步调用期间借用, 不跨越 FFI 传播 panic.
use std::{
    ffi::c_void,
    fs::File,
    io,
    os::windows::io::BorrowedHandle,
    panic::{AssertUnwindSafe, catch_unwind},
};
use windows::{
    Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, HANDLE},
        Storage::FileSystem::{
            COPY_FILE_ENABLE_SPARSE_COPY, COPYFILE_FLAGS, COPYFILE2_CALLBACK_CHUNK_FINISHED,
            COPYFILE2_CALLBACK_STREAM_FINISHED, COPYFILE2_EXTENDED_PARAMETERS_V2,
            COPYFILE2_MESSAGE, COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL,
            COPYFILE2_PROGRESS_CONTINUE, COPYPROGRESSROUTINE_PROGRESS, CopyFile2, CopyFileExW,
            LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        },
    },
    core::PCWSTR,
};

struct Progress<'a> {
    update: &'a mut dyn FnMut(u64) -> bool,
    stopped: bool,
    done: u64,
    output: Option<File>,
}

// 系统在返回前可能已将副本设为只读.保留主流的写句柄用于核验和刷盘,
// 不通过临时清除只读属性来重开.调用方只在系统同步回调内传入借来的句柄.
unsafe fn duplicate_output(handle: HANDLE) -> Option<File> {
    if handle.is_invalid() {
        return None;
    }
    // SAFETY: 系统仍持有原句柄, 仅将独立的副本交给 File.
    unsafe { BorrowedHandle::borrow_raw(handle.0) }
        .try_clone_to_owned()
        .ok()
        .map(File::from)
}

impl Progress<'_> {
    fn report(&mut self, done: u64) -> bool {
        self.done = self.done.max(done);
        if !self.stopped {
            self.stopped =
                !catch_unwind(AssertUnwindSafe(|| (self.update)(self.done))).unwrap_or(false);
        }
        !self.stopped
    }
}

unsafe extern "system" fn on_chunk(
    _: i64,
    done: i64,
    _: i64,
    _: i64,
    stream: u32,
    _: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _: HANDLE,
    output: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // SAFETY: with_progress 在当前线程同步调用, data 指向栈上独占的 Progress.
    let state = unsafe { &mut *data.cast_mut().cast::<Progress<'_>>() };
    if stream == 1 && state.output.is_none() {
        // SAFETY: output 由 CopyFileExW 在本次主流回调中提供.
        state.output = unsafe { duplicate_output(output) };
    }
    if state.report(done.max(0) as u64) {
        PROGRESS_CONTINUE
    } else {
        PROGRESS_CANCEL
    }
}

pub(super) fn with_progress(
    src: &[u16],
    dst: &[u16],
    flags: COPYFILE_FLAGS,
    update: &mut dyn FnMut(u64) -> bool,
) -> io::Result<Option<File>> {
    if src.last() != Some(&0) || dst.last() != Some(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut state = Progress {
        update,
        stopped: false,
        done: 0,
        output: None,
    };
    // SAFETY: 两条路径都以 NUL 结尾, 回调上下文在 CopyFileExW 返回前有效.
    unsafe {
        CopyFileExW(
            PCWSTR(src.as_ptr()),
            PCWSTR(dst.as_ptr()),
            Some(on_chunk),
            Some(std::ptr::from_mut(&mut state).cast()),
            None,
            flags,
        )?;
    }
    if state.stopped {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(state.output)
}

unsafe extern "system" fn sparse_progress(
    message: *const COPYFILE2_MESSAGE,
    data: *const c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    // SAFETY: sparse 同步调用, 上下文独占借用到返回为止, 按消息类型读取联合体.
    let state = unsafe { &mut *data.cast_mut().cast::<Progress<'_>>() };
    let message = unsafe { &*message };
    if message.Type == COPYFILE2_CALLBACK_STREAM_FINISHED {
        // SAFETY: 消息类型已核对, 回调期间主流句柄由系统持有.
        let info = unsafe { message.Info.StreamFinished };
        if info.dwStreamNumber == 1 && state.output.is_none() {
            state.output = unsafe { duplicate_output(info.hDestinationFile) };
        }
    }
    let done = if message.Type == COPYFILE2_CALLBACK_CHUNK_FINISHED {
        unsafe { message.Info.ChunkFinished.uliTotalBytesTransferred }
    } else {
        state.done
    };
    if state.report(done) {
        COPYFILE2_PROGRESS_CONTINUE
    } else {
        COPYFILE2_PROGRESS_CANCEL
    }
}

pub(super) fn sparse(
    src: &[u16],
    dst: &[u16],
    flags: COPYFILE_FLAGS,
    progress: Option<&mut dyn FnMut(u64) -> bool>,
) -> io::Result<Option<File>> {
    if src.last() != Some(&0) || dst.last() != Some(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut ignore = |_| true;
    let mut state = Progress {
        update: progress.unwrap_or(&mut ignore),
        stopped: false,
        done: 0,
        output: None,
    };
    let params = COPYFILE2_EXTENDED_PARAMETERS_V2 {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS_V2>() as u32,
        dwCopyFlags: flags | COPY_FILE_ENABLE_SPARSE_COPY,
        pProgressRoutine: Some(sparse_progress),
        pvCallbackContext: std::ptr::from_mut(&mut state).cast(),
        ..Default::default()
    };
    // SAFETY: SDK 的 V2 参数以 V1 开头, dwSize 指明完整布局.路径以 NUL 结尾,
    // 回调及上下文只在此次同步调用期间有效.
    let result = unsafe {
        CopyFile2(
            PCWSTR(src.as_ptr()),
            PCWSTR(dst.as_ptr()),
            Some((&raw const params).cast()),
        )
    };
    if state.stopped {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if let Err(err) = result {
        // 旧系统可能不支持 V2.只在没有传输时回退, 仍保留独占新建和取消语义.
        if state.done == 0
            && [ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED]
                .iter()
                .any(|code| err.code() == code.to_hresult())
        {
            return with_progress(src, dst, flags, state.update);
        }
        return Err(err.into());
    }
    Ok(state.output)
}

// 只借用同步 CopyFile2 回调提供的主流句柄, 复制出自己的句柄供返回后核对和设置时间.
// 不接管系统句柄.若无法取得副本, 调用方会按原路径重新打开新文件.
pub(super) unsafe extern "system" fn capture_output(
    message: *const windows::Win32::Storage::FileSystem::COPYFILE2_MESSAGE,
    context: *const c_void,
) -> windows::Win32::Storage::FileSystem::COPYFILE2_MESSAGE_ACTION {
    use std::sync::OnceLock;
    // SAFETY: 调用方保持 OnceLock 和消息有效到回调返回.按 Type 读取联合体, 仅复制有效的流句柄.
    unsafe {
        if !message.is_null()
            && !context.is_null()
            && (*message).Type == COPYFILE2_CALLBACK_STREAM_FINISHED
        {
            let info = (*message).Info.StreamFinished;
            let slot = &*context.cast::<OnceLock<File>>();
            if info.dwStreamNumber == 1
                && slot.get().is_none()
                && let Some(file) = duplicate_output(info.hDestinationFile)
            {
                let _ = slot.set(file);
            }
        }
    }
    COPYFILE2_PROGRESS_CONTINUE
}
