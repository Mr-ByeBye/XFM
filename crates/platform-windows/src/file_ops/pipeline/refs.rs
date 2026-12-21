//! 仅对同卷 ReFS 普通大文件尝试块克隆.源保持只读保护, 目标是未发布的新文件.
//! 两个文件具有独立身份.不得用硬链接代替.
use super::*;
use windows::Win32::{
    Foundation::{
        ERROR_BLOCK_TOO_MANY_REFERENCES, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
        ERROR_NOT_CAPABLE, ERROR_NOT_SAME_DEVICE, ERROR_NOT_SUPPORTED,
    },
    Storage::FileSystem::GetVolumeInformationByHandleW,
    System::{
        IO::DeviceIoControl,
        Ioctl::{DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE},
        SystemServices::FILE_SUPPORTS_BLOCK_REFCOUNTING,
    },
};

fn volume(file: &File) -> Option<u32> {
    let mut serial = 0;
    let mut flags = 0;
    let mut fs = [0u16; 32];
    // SAFETY: 查询已打开的真实卷, 不重解析路径.所有输出在同步查询期间有效.
    unsafe {
        GetVolumeInformationByHandleW(
            HANDLE(file.as_raw_handle()),
            None,
            Some(&mut serial),
            None,
            Some(&mut flags),
            Some(&mut fs),
        )
        .ok()?;
    }
    (serial != 0
        && flags & FILE_SUPPORTS_BLOCK_REFCOUNTING != 0
        && fs[..5].iter().copied().eq("ReFS\0".encode_utf16()))
    .then_some(serial)
}

fn refused(error: &windows::core::Error) -> bool {
    [
        ERROR_NOT_SUPPORTED,
        ERROR_INVALID_FUNCTION,
        ERROR_NOT_SAME_DEVICE,
        ERROR_INVALID_PARAMETER,
        ERROR_NOT_CAPABLE,
        ERROR_BLOCK_TOO_MANY_REFERENCES,
    ]
    .iter()
    .any(|e| e.to_hresult() == error.code())
}

fn duplicate(
    input: &File,
    output: &File,
    event: &OwnedHandle,
    at: u64,
    n: u64,
) -> windows::core::Result<()> {
    let handle = HANDLE(output.as_raw_handle());
    let request = DUPLICATE_EXTENTS_DATA {
        FileHandle: HANDLE(input.as_raw_handle()),
        SourceFileOffset: at as i64,
        TargetFileOffset: at as i64,
        ByteCount: n as i64,
    };
    let mut state = OVERLAPPED {
        hEvent: HANDLE(event.as_raw_handle()),
        ..Default::default()
    };
    let mut returned = 0;
    // SAFETY: 偏移来自实际文件长度.每次只提交一个请求, 独占事件和栈上参数直到
    // 驱动完成.卷序号只是预筛, 两个句柄是否允许克隆最终由文件系统判定.
    unsafe {
        match DeviceIoControl(
            handle,
            FSCTL_DUPLICATE_EXTENTS_TO_FILE,
            Some((&raw const request).cast()),
            size_of_val(&request) as u32,
            None,
            0,
            None,
            Some(&raw mut state),
        ) {
            Err(err) if err.code() == ERROR_IO_PENDING.to_hresult() => {
                GetOverlappedResult(handle, &raw const state, &mut returned, true)
            }
            result => result,
        }
    }
}

pub(super) fn try_prefix(
    input: &File,
    output: &File,
    bytes: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<u64> {
    let Some(source) = volume(input) else {
        return Ok(0);
    };
    if volume(output) != Some(source) {
        return Ok(0);
    }
    // SAFETY: 成功后事件所有权只交给 OwnedHandle 一次, 最后一个请求结束后释放.
    let event =
        unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, true, false, PCWSTR::null())?.0) };
    xfm_copy_engine::clone_prefix(
        bytes,
        |at, n| match duplicate(input, output, &event, at, n) {
            Ok(()) => Ok(true),
            Err(e) if refused(&e) => Ok(false),
            Err(e) => Err(e.into()),
        },
        progress,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_CRC, ERROR_DISK_FULL, ERROR_OPERATION_ABORTED,
    };
    #[test]
    fn ordinary_io_errors_are_not_feature_refusals() {
        for code in [
            ERROR_DISK_FULL,
            ERROR_ACCESS_DENIED,
            ERROR_CRC,
            ERROR_OPERATION_ABORTED,
        ] {
            assert!(!refused(&windows::core::Error::from_hresult(
                code.to_hresult()
            )));
        }
        for code in [
            ERROR_NOT_SUPPORTED,
            ERROR_BLOCK_TOO_MANY_REFERENCES,
            ERROR_NOT_SAME_DEVICE,
        ] {
            assert!(refused(&windows::core::Error::from_hresult(
                code.to_hresult()
            )));
        }
    }

    #[test]
    fn verified_prefix_is_not_overwritten_by_ordinary_writes() {
        use std::fs;
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source.bin");
        let dst = root.path().join("unpublished.bin");
        let prefix = 65536;
        let len = prefix + 2 * BLOCK + 17;
        let mut expected = vec![0xa5; len];
        for (i, b) in expected[prefix..].iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        fs::write(&src, &expected).unwrap();
        // 用不同标记检测错误地从 0 写起, 也核对非对齐尾部.仅操作测试目录中的新文件.
        expected[..prefix].fill(0x37);
        let left = File::open(&src).unwrap();
        let right = File::open(&src).unwrap();
        fs::write(&dst, &expected[..prefix]).unwrap();
        let file = File::options()
            .write(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(
                FILE_FLAG_NO_BUFFERING.0 | FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_OPEN_REPARSE_POINT.0,
            )
            .open(&dst)
            .unwrap();
        file.set_len(len.next_multiple_of(ALIGN) as u64).unwrap();
        let mut last = prefix as u64;
        write_suffix(
            [&left, &right],
            &file,
            len as u64,
            prefix as u64,
            &mut |done| {
                assert!(done > last && done <= len as u64);
                last = done;
                true
            },
        )
        .unwrap();
        assert_eq!(last, len as u64);
        file.set_len(len as u64).unwrap();
        file.sync_all().unwrap();
        drop(file);
        assert!(fs::read(&dst).unwrap() == expected);
    }
}
