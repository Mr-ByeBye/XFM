//! 仅在本地 NTFS 使用 R oplock. 它允许其他应用正常写入, 但写入或建立可写映射
//! 会使本次编辑的依据失效. 不能换用旧式 Level 2, 后者不会因可写映射而中断.
use super::*;
use std::{
    cell::UnsafeCell,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
};
use windows::Win32::{
    Foundation::{ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, HANDLE},
    Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES,
        GetVolumeInformationByHandleW,
    },
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
        Ioctl::{
            FSCTL_REQUEST_OPLOCK, OPLOCK_LEVEL_CACHE_READ, REQUEST_OPLOCK_CURRENT_VERSION,
            REQUEST_OPLOCK_INPUT_BUFFER, REQUEST_OPLOCK_INPUT_FLAG_REQUEST,
            REQUEST_OPLOCK_OUTPUT_BUFFER,
        },
    },
};

#[derive(Default)]
struct Request {
    io: OVERLAPPED,
    input: REQUEST_OPLOCK_INPUT_BUFFER,
    output: REQUEST_OPLOCK_OUTPUT_BUFFER,
}

pub(in crate::zip_edit) struct Watch {
    file: File,
    request: Box<UnsafeCell<Request>>,
}

// SAFETY: 唯一的异步请求独占堆上固定地址和专用文件句柄. 提交后 Rust 不再
// 解引用请求内存, 各线程只能通过系统查询完成状态. 最后一个引用释放时才取消并等待完成.
unsafe impl Send for Watch {}
unsafe impl Sync for Watch {}

impl Watch {
    // 调用方先取得禁止写入的句柄, 确保请求生效前没有遗留的写句柄或可写映射.
    pub(in crate::zip_edit) fn start(path: &Path, id: u128) -> Option<Self> {
        // 只请求读取属性. 不与 ReplaceFileW 对替换文件的独占数据访问冲突.
        let file = File::options()
            .read(true)
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .custom_flags((FILE_FLAG_OVERLAPPED | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)
            .ok()?;
        if identity(&file).ok()? != id || crate::blocked(&file.metadata().ok()?) {
            return None;
        }
        let handle = HANDLE(file.as_raw_handle());
        let mut fs = [0u16; 32];
        // SAFETY: file 在调用期间有效, fs 是可写的本地缓冲区.
        unsafe { GetVolumeInformationByHandleW(handle, None, None, None, None, Some(&mut fs)) }
            .ok()?;
        if !fs.starts_with(&[78, 84, 70, 83, 0]) {
            return None;
        }
        let request = Box::new(UnsafeCell::new(Request {
            input: REQUEST_OPLOCK_INPUT_BUFFER {
                StructureVersion: REQUEST_OPLOCK_CURRENT_VERSION as u16,
                StructureLength: size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u16,
                RequestedOplockLevel: OPLOCK_LEVEL_CACHE_READ,
                Flags: REQUEST_OPLOCK_INPUT_FLAG_REQUEST,
            },
            ..Request::default()
        }));
        let ptr = request.get();
        // SAFETY: 三块互不重叠的缓冲区随请求存活. 句柄只用于这一次 I/O, 可直接
        // 等待文件句柄. 只有 ERROR_IO_PENDING 表示请求已挂起并授予缓存权.
        let result = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_REQUEST_OPLOCK,
                Some((&raw const (*ptr).input).cast()),
                size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u32,
                Some((&raw mut (*ptr).output).cast()),
                size_of::<REQUEST_OPLOCK_OUTPUT_BUFFER>() as u32,
                None,
                Some(&raw mut (*ptr).io),
            )
        };
        if result.is_err_and(|e| e.code() == ERROR_IO_PENDING.to_hresult()) {
            Some(Self { file, request })
        } else {
            None
        }
    }

    pub(in crate::zip_edit) fn intact(&self) -> bool {
        let mut bytes = 0;
        // SAFETY: 查询专用句柄的唯一请求, 不触碰内核仍可能修改的字段.
        unsafe {
            GetOverlappedResult(
                HANDLE(self.file.as_raw_handle()),
                &raw const (*self.request.get()).io,
                &mut bytes,
                false,
            )
        }
        .is_err_and(|e| e.code() == ERROR_IO_INCOMPLETE.to_hresult())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let handle = HANDLE(self.file.as_raw_handle());
        // SAFETY: 即使取消与正常完成同时发生也等待最终状态, 在此之前不能释放 OVERLAPPED.
        unsafe {
            let io = &raw const (*self.request.get()).io;
            let _ = CancelIoEx(handle, Some(io));
            let _ = GetOverlappedResult(handle, io, &mut 0, true);
        }
    }
}
