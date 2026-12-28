use std::{
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, symlink_dir, symlink_file},
        io::AsRawHandle,
    },
    path::Path,
};

use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FileAttributeTagInfo,
            FileBasicInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
            MOVEFILE_WRITE_THROUGH, MoveFileExW,
        },
        System::SystemServices::IO_REPARSE_TAG_SYMLINK,
    },
    core::PCWSTR,
};
use xfm_platform::{FileId, FileOps, FileStamp, InspectedFile, LinkKind, ObjectKind};

use crate::Windows;

mod by_name;
mod locality;
mod native_copy;
mod pipeline;
mod recycle;
mod reserved;
mod storage;
mod streams;
pub(super) use storage::search_storage;

// 仅限已选择永久删除的普通只读目录. 不改 ACL 或属性, 由系统在同一句柄上检查删除权和目录为空
fn remove_readonly_dir(path: &Path, expected: FileStamp) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_INFO_EX, FILE_READ_ATTRIBUTES, FileDispositionInfoEx,
        SetFileInformationByHandle,
    };
    let file = File::options()
        .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let now = Windows.inspect_open_file(&file)?.stamp;
    if now.id != expected.id
        || now.kind != ObjectKind::Directory
        || now.attributes != expected.attributes
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: windows::Win32::Storage::FileSystem::FILE_DISPOSITION_INFO_EX_FLAGS(
            FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
        ),
    };
    // file 持有句柄, 同步调用只读取当前栈帧中固定大小的 info
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfoEx,
            (&info as *const FILE_DISPOSITION_INFO_EX).cast(),
            std::mem::size_of_val(&info) as u32,
        )?;
    }
    Ok(())
}

impl FileOps for Windows {
    fn local_delete_volume(&self, path: &Path) -> bool {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        if !path.is_absolute()
            || !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        {
            return false;
        }
        matches!(
            crate::drive_kind(&path.components().take(2).collect::<std::path::PathBuf>()),
            xfm_platform::DriveKind::Fixed | xfm_platform::DriveKind::Removable
        )
    }
    fn preview_session(
        &self,
        device: &str,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        run: &mut (dyn FnMut(&dyn xfm_platform::PortableIo) + Send),
    ) -> io::Result<()> {
        crate::portable::transfer(device, false, cancel, run, true)
    }
    fn portable_session(
        &self,
        device: &str,
        write: bool,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        run: &mut (dyn FnMut(&dyn xfm_platform::PortableIo) + Send),
    ) -> io::Result<()> {
        crate::portable::transfer(device, write, cancel, run, false)
    }
    fn available_bytes(&self, directory: &std::path::Path) -> Option<u64> {
        xfm_platform::Platform::volume_space(self, directory).map(|s| s.available)
    }
    fn remove_child(&self, _parent: &File, path: &Path, expected: FileStamp) -> io::Result<()> {
        match expected.kind {
            ObjectKind::File | ObjectKind::Link(LinkKind::File) => std::fs::remove_file(path),
            ObjectKind::Directory if expected.attributes & 1 != 0 => {
                remove_readonly_dir(path, expected)
            }
            ObjectKind::Directory | ObjectKind::Link(LinkKind::Directory) => {
                std::fs::remove_dir(path)
            }
            ObjectKind::Unsupported => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    fn prepare_batch_flush(&self, output: &File) -> io::Result<()> {
        pipeline::prepare_flush(output)
    }
    fn supports_parallel_copy(&self, directory: &Path) -> bool {
        storage::no_seek_penalty(directory).unwrap_or(false)
    }

    fn supports_individual_copy(&self, stamp: FileStamp) -> bool {
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
        };
        let allowed = FILE_ATTRIBUTE_ARCHIVE
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_NORMAL
            | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
            | FILE_ATTRIBUTE_READONLY
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_SPARSE_FILE;
        stamp.kind == ObjectKind::File && stamp.attributes & !allowed.0 == 0
    }

    fn prefers_one_large_file(&self, source: &Path, target: &Path, bytes: u64) -> bool {
        pipeline::ordered_candidate(source, target, bytes) == Some(storage::SsdPair::SameDisk)
    }

    fn begin_copy(
        &self,
        source: &Path,
        stamp: FileStamp,
        target: &Path,
        progress: Option<&mut dyn FnMut(u64) -> bool>,
    ) -> io::Result<xfm_platform::PendingCopy> {
        begin(self, source, stamp, target, progress, CopyMode::Sync)
    }

    fn supports_cached_copy(&self, directory: &Path) -> bool {
        storage::internal_ssd(directory) == Some(true)
    }

    fn copy_worker_setup(&self, workers: usize) -> Option<xfm_platform::WorkerSetup> {
        locality::setup(workers)
    }

    fn guard_copy_destination(&self, directory: &Path) -> Option<File> {
        self.supports_batch_stamp(directory)
            .then(|| reserved::guard(directory))?
    }

    fn open_plain_source(
        &self,
        path: &Path,
        stamp: FileStamp,
    ) -> io::Result<Option<(File, std::fs::Metadata)>> {
        let (file, info) = locked_source(self, path, stamp)?;
        Ok(pipeline::plain(&file).then_some((file, info.metadata)))
    }

    fn reserve_copy(
        &self,
        target: &Path,
        metadata: &std::fs::Metadata,
        data: &[u8],
    ) -> io::Result<File> {
        reserved::write(target, metadata, data)
    }

    fn publish_copy(&self, output: &File) -> io::Result<()> {
        reserved::publish(output)
    }

    fn begin_cached_batch_file(
        &self,
        source: &Path,
        stamp: FileStamp,
        target: &Path,
        buffer: &mut xfm_platform::CopyBuffer,
    ) -> io::Result<xfm_platform::PendingCopy> {
        begin(self, source, stamp, target, None, CopyMode::Batch(buffer))
    }

    fn copy_cached(&self, source: &Path, stamp: FileStamp, target: &Path) -> io::Result<()> {
        begin(self, source, stamp, target, None, CopyMode::SystemCached)?.verify_source(self, stamp)
    }

    fn supports_parallel_delete(&self, directory: &Path) -> bool {
        storage::no_seek_penalty(directory).unwrap_or(false)
    }

    fn guard_directory(&self, path: &Path) -> io::Result<File> {
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        File::options()
            .access_mode(0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
    }

    fn check_move_attributes(&self, path: &Path) -> io::Result<()> {
        streams::check_plain(path)
    }
    fn move_zone(&self, path: &Path, expected: FileStamp) -> io::Result<Option<Vec<u8>>> {
        streams::read(self, path, expected)
    }
    fn write_move_zone(&self, path: &Path, expected: FileStamp, data: &[u8]) -> io::Result<()> {
        streams::write(self, path, expected, data)
    }
    fn recycle(&self, path: &Path) -> io::Result<()> {
        recycle::run(path).map(|_| ())
    }
    fn recycle_tracked(&self, path: &Path) -> io::Result<Option<std::path::PathBuf>> {
        recycle::run(path)
    }
    fn restore_recycled(&self, item: &Path, dest: &Path) -> io::Result<()> {
        recycle::restore(item, dest)
    }
    fn supports_batch_stamp(&self, directory: &Path) -> bool {
        by_name::available() && crate::preview::local_candidate(directory)
    }
    fn batch_stamp(&self, path: &Path) -> io::Result<FileStamp> {
        if let Some(stamp) = by_name::ordinary(path) {
            return Ok(stamp);
        }
        self.inspect(path).map(|entry| entry.stamp)
    }
    fn inspect(&self, path: &Path) -> io::Result<InspectedFile> {
        let handle = File::options()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        self.inspect_open_file(&handle)
    }

    fn inspect_open_file(&self, file: &File) -> io::Result<InspectedFile> {
        let metadata = file.metadata()?;
        let attributes = metadata.file_attributes();
        let handle = HANDLE(file.as_raw_handle());
        let kind = if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
            // 句柄以 OPEN_REPARSE_POINT 打开,API 仅写入有效的定长缓冲区.
            unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    FileAttributeTagInfo,
                    (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                    std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
                )?;
            }
            if tag.ReparseTag == IO_REPARSE_TAG_SYMLINK {
                ObjectKind::Link(if attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                    LinkKind::Directory
                } else {
                    LinkKind::File
                })
            } else {
                ObjectKind::Unsupported
            }
        } else if metadata.is_dir() {
            ObjectKind::Directory
        } else if metadata.is_file() {
            ObjectKind::File
        } else {
            ObjectKind::Unsupported
        };
        let mut identity = BY_HANDLE_FILE_INFORMATION::default();
        let mut basic = FILE_BASIC_INFO::default();
        // File 持有有效句柄.两个 API 仅在调用期间写入对应大小的结构体.
        unsafe {
            GetFileInformationByHandle(handle, &mut identity)?;
            GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                (&mut basic as *mut FILE_BASIC_INFO).cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            )?;
        }
        let index = (u64::from(identity.nFileIndexHigh) << 32) | u64::from(identity.nFileIndexLow);
        let stamp = FileStamp {
            id: FileId(u64::from(identity.dwVolumeSerialNumber), index),
            kind,
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
            changed: i128::from(basic.ChangeTime),
            attributes,
        };
        Ok(InspectedFile { stamp, metadata })
    }

    fn open_source(&self, path: &Path) -> io::Result<File> {
        File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
    }

    fn rename_exclusive(&self, source: &Path, target: &Path) -> io::Result<()> {
        let source = wide_path(source)?;
        let target = wide_path(target)?;
        // UTF-16 缓冲区在同步调用期间有效.省略 REPLACE_EXISTING 和 COPY_ALLOWED.
        unsafe {
            MoveFileExW(
                PCWSTR(source.as_ptr()),
                PCWSTR(target.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )?;
        }
        Ok(())
    }

    fn create_link(&self, value: &Path, path: &Path, kind: LinkKind) -> io::Result<()> {
        match kind {
            LinkKind::File => symlink_file(value, path),
            LinkKind::Directory => symlink_dir(value, path),
        }
    }
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("路径包含空字符"),
        ));
    }
    wide.push(0);
    Ok(wide)
}

enum CopyMode<'a> {
    Sync,
    Batch(&'a mut xfm_platform::CopyBuffer),
    SystemCached,
}

fn locked_source(
    ops: &Windows,
    source: &Path,
    stamp: FileStamp,
) -> io::Result<(File, InspectedFile)> {
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
    // 仅用于普通文件, 复制期间禁止替换或写入源文件.
    let input = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(source)?;
    let changed = || io::Error::other(xfm_core::tr("源文件已改变"));
    let inspected = ops.inspect_open_file(&input)?;
    if stamp.kind != ObjectKind::File || inspected.stamp != stamp {
        return Err(changed());
    }
    Ok((input, inspected))
}

fn begin(
    ops: &Windows,
    source: &Path,
    stamp: FileStamp,
    target: &Path,
    mut progress: Option<&mut dyn FnMut(u64) -> bool>,
    mode: CopyMode<'_>,
) -> io::Result<xfm_platform::PendingCopy> {
    use windows::Win32::Storage::FileSystem::{
        COPY_FILE_COPY_SYMLINK, COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_EXTENDED_PARAMETERS, CopyFile2,
        FILE_SHARE_READ,
    };
    let (input, inspected) = locked_source(ops, source, stamp)?;
    let cached = !matches!(mode, CopyMode::Sync);
    let sparse = stamp.attributes & FILE_ATTRIBUTE_SPARSE_FILE.0 != 0;
    // 普通连续读写会把洞写成零块.稀疏源必须在所有大小阈值之前分流.
    let direct = if sparse {
        None
    } else if stamp.bytes >= pipeline::MIN_BYTES
        && let Some(update) = progress.as_mut()
        && ops.supports_parallel_copy(source)
        && ops.supports_parallel_copy(target.parent().unwrap_or(target))
    {
        pipeline::try_copy(source, &input, &inspected.metadata, target, *update)?
    } else if progress.is_none() {
        match mode {
            CopyMode::Batch(buffer) => {
                pipeline::small(&input, &inspected.metadata, target, Some(buffer))?
            }
            CopyMode::Sync => pipeline::small(&input, &inspected.metadata, target, None)?,
            CopyMode::SystemCached => None,
        }
    } else {
        None
    };
    let output = if let Some(file) = direct {
        file
    } else {
        let src = wide_path(source)?;
        let dst = wide_path(target)?;
        let mut params = COPYFILE2_EXTENDED_PARAMETERS {
            dwSize: std::mem::size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
            dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_COPY_SYMLINK,
            ..Default::default()
        };
        // 同步调用, 参数及以 NUL 结尾的路径在返回前有效, 不跨线程借用回调.
        let captured = std::sync::OnceLock::<File>::new();
        let output = if sparse {
            native_copy::sparse(&src, &dst, params.dwCopyFlags, progress)?
        } else if let Some(progress) = progress {
            native_copy::with_progress(&src, &dst, params.dwCopyFlags, progress)?
        } else {
            if cached || inspected.metadata.permissions().readonly() {
                params.pProgressRoutine = Some(native_copy::capture_output);
                params.pvCallbackContext = std::ptr::from_ref(&captured).cast_mut().cast();
            }
            // SAFETY: CopyFile2 返回前 captured 始终有效, 回调不保留借用.
            // 路径由 wide_path 生成, 缓冲区和参数在同步调用返回前均有效.
            unsafe { CopyFile2(PCWSTR(src.as_ptr()), PCWSTR(dst.as_ptr()), Some(&params))? };
            captured.into_inner()
        };
        // 系统可能不发出流结束通知, 或句柄复制不可用.只重开目标, 不再复制数据.
        match output {
            Some(file) => file,
            None => File::options()
                .write(true)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(target)?,
        }
    };
    let actual = ops.inspect_open_file(&output)?.stamp;
    if actual.kind != ObjectKind::File || actual.id == stamp.id || actual.bytes != stamp.bytes {
        return Err(io::Error::other(xfm_core::tr(
            "副本校验未通过, 已保留源项目",
        )));
    }
    // CopyFile2 默认可能使用新建时间.先确认暂存对象,再统一恢复普通属性和时间.
    pipeline::preserve(&output, &inspected.metadata)?;
    Ok(xfm_platform::PendingCopy {
        source: input,
        output,
    })
}
