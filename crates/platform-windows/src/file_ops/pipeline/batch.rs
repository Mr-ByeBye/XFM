//! Windows 11 支持把普通数据流从一个已验证句柄直接复制到另一个.
//! 如果当前系统没有此接口, 继续用原有复制路径.
use super::*;
use std::{
    io::{Read, Seek, SeekFrom, Write},
    sync::OnceLock,
};
use windows::Wdk::Storage::FileSystem::NtFlushBuffersFileEx;
use windows::Win32::System::SystemServices::FLUSH_FLAGS_NO_SYNC;
use windows::Win32::{
    Foundation::{
        NTSTATUS, RtlNtStatusToDosError, STATUS_INVALID_DEVICE_REQUEST, STATUS_INVALID_PARAMETER,
        STATUS_NOT_IMPLEMENTED, STATUS_NOT_SUPPORTED, STATUS_PENDING, WAIT_OBJECT_0,
    },
    System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    System::Threading::{INFINITE, WaitForSingleObject},
};

// 与 ntifs.h 的 NtCopyFileChunk 签名一致, 在旧版 Windows 上不引入静态导入.
pub(super) type CopyChunk = unsafe extern "system" fn(
    HANDLE,
    HANDLE,
    HANDLE,
    *mut IO_STATUS_BLOCK,
    u32,
    *mut i64,
    *mut i64,
    *mut u32,
    *mut u32,
    u32,
) -> NTSTATUS;
pub(super) fn kernel_copy() -> Option<CopyChunk> {
    static COPY: OnceLock<Option<CopyChunk>> = OnceLock::new();
    *COPY.get_or_init(|| {
        // SAFETY: ntdll 在进程整个生命周期内驻留, 只解析固定名称的系统函数.
        unsafe {
            let module = GetModuleHandleW(windows::core::w!("ntdll.dll")).ok()?;
            let function = GetProcAddress(module, windows::core::s!("NtCopyFileChunk"))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                CopyChunk,
            >(function))
        }
    })
}

fn unsupported(status: NTSTATUS) -> bool {
    matches!(
        status,
        STATUS_NOT_SUPPORTED
            | STATUS_INVALID_PARAMETER
            | STATUS_INVALID_DEVICE_REQUEST
            | STATUS_NOT_IMPLEMENTED
    )
}

fn map_error(status: NTSTATUS) -> io::Error {
    // SAFETY: 只把 NT 状态码转换为 Win32 错误码.
    io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
}

// 只用于一次同步请求.即使驱动返回挂起, 在取回最终状态之前也保持参数地址不变.
#[derive(Default)]
struct Request {
    result: IO_STATUS_BLOCK,
    source: i64,
    dest: i64,
}

fn submit(
    output: &File,
    call: impl FnOnce(*mut Request) -> NTSTATUS,
) -> io::Result<(NTSTATUS, usize)> {
    let request = Box::into_raw(Box::<Request>::default());
    let status = call(request);
    // SAFETY: 每个新建的同步目标同时只有这一个请求.仅在内核完成后收回分配.
    // 若驱动异常导致等待本身失败, 保留这一个请求的内存, 中止此次复制.
    unsafe {
        if status == STATUS_PENDING
            && WaitForSingleObject(HANDLE(output.as_raw_handle()), INFINITE) != WAIT_OBJECT_0
        {
            return Err(io::Error::last_os_error());
        }
        let block = Box::from_raw(request);
        let status = if status == STATUS_PENDING {
            block.result.Anonymous.Status
        } else {
            status
        };
        Ok((status, block.result.Information))
    }
}

// 只把缓存的数据和元数据分批发给文件系统.此步骤不替代后续每个文件的 sync_all.
pub(crate) fn prepare_flush(output: &File) -> io::Result<()> {
    // SAFETY: 输出句柄有效, submit 持有请求结构直到完成.
    let (status, _) = submit(output, |request| unsafe {
        NtFlushBuffersFileEx(
            HANDLE(output.as_raw_handle()),
            FLUSH_FLAGS_NO_SYNC,
            std::ptr::null(),
            0,
            &raw mut (*request).result,
        )
    })?;
    if status.0 == 0 || unsupported(status) {
        Ok(())
    } else {
        Err(map_error(status))
    }
}

fn copy_chunk(copy: CopyChunk, input: &File, output: &File, size: u32) -> io::Result<bool> {
    // SAFETY: 两个句柄均为同步打开, 目标在本次操作中独占新建.
    // submit 持有偏移和状态直到完成.
    let (status, written) = submit(output, |request| unsafe {
        copy(
            HANDLE(input.as_raw_handle()),
            HANDLE(output.as_raw_handle()),
            HANDLE::default(),
            &raw mut (*request).result,
            size,
            &raw mut (*request).source,
            &raw mut (*request).dest,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    })?;
    check_copy(status, written, size)
}

pub(super) fn check_copy(status: NTSTATUS, written: usize, size: u32) -> io::Result<bool> {
    if unsupported(status) && written == 0 {
        return Ok(false);
    }
    if status.0 != 0 {
        return Err(map_error(status));
    }
    if written as u64 != u64::from(size) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(true)
}

pub(in crate::file_ops) fn small(
    mut input: &File,
    metadata: &std::fs::Metadata,
    target: &Path,
    buffer: Option<&mut xfm_platform::CopyBuffer>,
) -> io::Result<Option<File>> {
    let size = metadata.len();
    let buffered = buffer.is_some();
    if size > xfm_platform::BATCH_COPY_LIMIT {
        return Ok(None);
    }
    let kernel = kernel_copy();
    if (!buffered && size >= ALIGN as u64 && kernel.is_none()) || !plain(input) {
        return Ok(None);
    }
    // 输入句柄已限制写入和删除.先读后建缩短持有未写完的目标句柄的时间,
    // 含其他流或扩展属性的文件在上面返回, 继续走系统复制.
    let data = buffer.map(|buf| buf.read_file(input, size)).transpose()?;
    let direct = !buffered && size > 0 && size.is_multiple_of(ALIGN as u64);
    let create = |extra| {
        File::options()
            .write(true)
            .share_mode(FILE_SHARE_READ.0)
            .create_new(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | extra)
            .open(target)
    };
    let mut output = match create(if direct { FILE_FLAG_NO_BUFFERING.0 } else { 0 }) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            return Ok(None);
        }
        f => f?,
    };
    if let Some(bytes) = data {
        output.write_all(bytes)?;
    } else if size > 0 {
        let copied = if let Some(copy) = kernel {
            copy_chunk(copy, input, &output, size as u32)?
        } else {
            false
        };
        if !copied {
            // 只在系统不支持且尚未写入数据时回退.继续使用同一个独占目标.
            if output.metadata()?.len() != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            input.seek(SeekFrom::Start(0))?;
            output.seek(SeekFrom::Start(0))?;
            let n = size as usize;
            if n < ALIGN {
                let mut buffer = [0u8; ALIGN];
                input.read_exact(&mut buffer[..n])?;
                output.write_all(&buffer[..n])?;
            } else {
                let mut storage = vec![0u8; n + ALIGN];
                let offset = storage.as_ptr().align_offset(ALIGN);
                let data = &mut storage[offset..offset + n];
                input.read_exact(data)?;
                if output.write(data)? != n {
                    return Err(io::ErrorKind::WriteZero.into());
                }
            }
        }
    }
    Ok(Some(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_status_must_cover_the_whole_chunk() {
        assert!(check_copy(NTSTATUS(0), 4096, 4096).unwrap());
        for bytes in [0, 4095, 4097] {
            assert_eq!(
                check_copy(NTSTATUS(0), bytes, 4096).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
    }

    #[test]
    fn fallback_requires_unsupported_and_no_partial_write() {
        assert!(!check_copy(STATUS_NOT_SUPPORTED, 0, 4096).unwrap());
        assert!(check_copy(STATUS_NOT_SUPPORTED, 1, 4096).is_err());
        assert!(check_copy(windows::Win32::Foundation::STATUS_DISK_FULL, 0, 4096).is_err());
    }
}
