//! 只处理已确认本机内置 SSD 上的新副本.写入时禁止共享读写和删除.
//! 目标名称在枚举中可能提前可见, 但文件内容在关闭句柄前不可打开.
use super::*;
use std::{fs::Metadata, io::Write};
use windows::Win32::{
    Foundation::GENERIC_WRITE,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_FLAG_ON_CLOSE, FILE_DISPOSITION_INFO_EX,
        FILE_FLAG_DELETE_ON_CLOSE, FILE_LIST_DIRECTORY, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileDispositionInfoEx, GetVolumeInformationByHandleW, SetFileInformationByHandle,
    },
};

pub(super) fn guard(path: &Path) -> Option<File> {
    // 必须有真实的目录读访问, 仅请求属性不能保证禁止删除共享生效.
    let dir = File::options()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()?;
    let mut fs = [0u16; 16];
    // SAFETY: dir 在整个同步查询期间有效, 系统只写入给定的栈缓冲区.
    unsafe {
        GetVolumeInformationByHandleW(
            HANDLE(dir.as_raw_handle()),
            None,
            None,
            None,
            None,
            Some(&mut fs),
        )
        .ok()?;
    }
    fs.starts_with(&[78, 84, 70, 83, 0]).then_some(dir) // NTFS
}

pub(super) fn write(target: &Path, metadata: &Metadata, data: &[u8]) -> io::Result<File> {
    if data.len() as u64 != metadata.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // CREATE_NEW 是最终冲突裁决.DELETE 权限只针对本次新建的对象.
    let mut out = File::options()
        .access_mode(GENERIC_WRITE.0 | DELETE.0)
        .share_mode(0)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(target)?;
    out.write_all(data)?;
    pipeline::preserve(&out, metadata)?;
    Ok(out)
}

pub(super) fn publish(output: &File) -> io::Result<()> {
    // ON_CLOSE 且不带 DELETE 仅解除当前句柄的关闭删除标志.
    // 旧 FileDispositionInfo 不能解除创建时设置的 DELETE_ON_CLOSE.
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_ON_CLOSE,
    };
    // SAFETY: 句柄由当前批次独占, info 为固定大小的系统结构体.
    // 调用同步完成, 不转移句柄所有权, 不保留指针.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(output.as_raw_handle()),
            FileDispositionInfoEx,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )?;
    }
    Ok(())
}
