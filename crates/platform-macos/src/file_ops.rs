use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata},
    io,
    mem::MaybeUninit,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, symlink},
    },
    path::Path,
};

use xfm_platform::{
    FileId, FileNameRules, FileOps, FileStamp, InspectedFile, LinkKind, ObjectKind,
};

use crate::Mac;
mod clone;
mod delete;

impl FileOps for Mac {
    fn local_delete_volume(&self, path: &Path) -> bool {
        delete::local_disk(path).is_some()
    }
    fn clone_candidate(&self, stamp: FileStamp) -> bool {
        stamp.kind == ObjectKind::File && stamp.attributes & 0o7000 == 0
    }
    fn clone_batch(
        &self,
        directory: &Path,
        volume: u64,
    ) -> Option<Box<dyn xfm_platform::CloneBatch>> {
        clone::begin(directory, volume)
    }
    fn available_bytes(&self, directory: &std::path::Path) -> Option<u64> {
        xfm_platform::Platform::volume_space(self, directory).map(|s| s.available)
    }
    fn supports_parallel_delete(&self, directory: &Path) -> bool {
        delete::local_ssd(directory).unwrap_or(false)
    }

    fn guard_directory(&self, path: &Path) -> io::Result<File> {
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
            .open(path)
    }

    fn guard_child_directory(&self, parent: &File, path: &Path) -> io::Result<File> {
        delete::open_child(parent, path)
    }

    fn remove_child(&self, parent: &File, path: &Path, expected: FileStamp) -> io::Result<()> {
        delete::remove_child(parent, path, expected)
    }

    fn check_move_attributes(&self, path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.mode() & 0o7000 != 0 || metadata.is_file() && metadata.nlink() > 1 {
            return Err(io::Error::other(xfm_core::tr(
                "跨卷无法保留特殊权限或硬链接关系",
            )));
        }
        Ok(())
    }

    fn copy_move_metadata(&self, source: &Path, target: &Path) -> io::Result<()> {
        let src = CString::new(source.as_os_str().as_bytes())?;
        let dst = CString::new(target.as_os_str().as_bytes())?;
        // 仅为暂存副本补充 ACL 和扩展属性 (含资源分支), 不重新复制数据或更改所有者
        let flags = libc::COPYFILE_NOFOLLOW | libc::COPYFILE_ACL | libc::COPYFILE_XATTR;
        // 两个路径在同步调用期间有效, 空状态由系统管理, 不跟随两端的符号链接
        if unsafe { libc::copyfile(src.as_ptr(), dst.as_ptr(), std::ptr::null_mut(), flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn recycle(&self, path: &Path) -> io::Result<()> {
        self.recycle_tracked(path).map(drop)
    }

    fn recycle_tracked(&self, path: &Path) -> io::Result<Option<std::path::PathBuf>> {
        objc2::rc::autoreleasepool(|_| {
            let url = crate::file_url(path, fs::symlink_metadata(path)?.is_dir())?;
            let mut receipt = None;
            objc2_foundation::NSFileManager::defaultManager()
                .trashItemAtURL_resultingItemURL_error(&url, Some(&mut receipt))
                .map_err(|err| io::Error::other(err.localizedDescription().to_string()))?;
            // Finder 可能修改名称.只信任系统返回的文件 URL, 由历史栈核对卷号,inode 和目录快照.
            Ok(receipt
                .filter(|url| url.isFileURL())
                .map(|url| crate::url_path(&url))
                .filter(|p| p.is_absolute() && p.file_name().is_some() && p != path)
                .inspect(|p| crate::trash::record(path, p)))
        })
    }

    fn restore_recycled(&self, item: &Path, dest: &Path) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let anchor = |p: &Path| -> io::Result<_> {
            let parent = p
                .parent()
                .filter(|p| p.is_absolute())
                .ok_or(io::ErrorKind::InvalidInput)?;
            let name = CString::new(p.file_name().ok_or(io::ErrorKind::InvalidInput)?.as_bytes())?;
            Ok((self.guard_directory(parent)?, name))
        };
        let (from, src) = anchor(item)?;
        let (to, dst) = anchor(dest)?;
        // 历史回放先验证两端目录和对象.固定父目录句柄, 仅允许同卷排他改名.
        // 描述符及两个 NUL 结尾的叶名称在调用期间有效, 不跟随末端链接.
        if unsafe {
            libc::renameatx_np(
                from.as_raw_fd(),
                src.as_ptr(),
                to.as_raw_fd(),
                dst.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn case_sensitive_names(&self, directory: &Path) -> bool {
        let Ok(path) = CString::new(directory.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: path 在调用期间保持有效且以 NUL 结尾, 返回 -1 时按不区分大小写处理
        unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) > 0 }
    }

    fn file_name_rules(&self, directory: &Path) -> io::Result<FileNameRules> {
        let directory = CString::new(directory.as_os_str().as_bytes())?;
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        // 成功时内核填充整个统计结构及 NUL 结尾的文件系统类型.
        if unsafe { libc::statfs(directory.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        let kind = unsafe { CStr::from_ptr(info.f_fstypename.as_ptr()) };
        Ok(match kind.to_bytes() {
            b"msdos" | b"exfat" => FileNameRules::Fat,
            _ => FileNameRules::Posix,
        })
    }
    fn inspect(&self, path: &Path) -> io::Result<InspectedFile> {
        fs::symlink_metadata(path).map(inspected)
    }

    fn inspect_open_file(&self, file: &File) -> io::Result<InspectedFile> {
        file.metadata().map(inspected)
    }

    fn open_source(&self, path: &Path) -> io::Result<File> {
        File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    }

    fn rename_exclusive(&self, source: &Path, target: &Path) -> io::Result<()> {
        let source = CString::new(source.as_os_str().as_bytes())?;
        let target = CString::new(target.as_os_str().as_bytes())?;
        // 两个 C 字符串在调用期间有效.RENAME_EXCL 由内核执行同卷无覆盖检查.
        if unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn create_link(&self, value: &Path, path: &Path, _: LinkKind) -> io::Result<()> {
        symlink(value, path)
    }
}

fn inspected(metadata: Metadata) -> InspectedFile {
    let kind = if metadata.is_symlink() {
        ObjectKind::Link(LinkKind::File)
    } else if metadata.is_dir() {
        ObjectKind::Directory
    } else if metadata.is_file() {
        ObjectKind::File
    } else {
        ObjectKind::Unsupported
    };
    let stamp = FileStamp {
        id: FileId(metadata.dev(), metadata.ino()),
        kind,
        bytes: metadata.len(),
        modified: metadata.modified().ok(),
        changed: i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec()),
        attributes: metadata.mode(),
    };
    InspectedFile { stamp, metadata }
}
