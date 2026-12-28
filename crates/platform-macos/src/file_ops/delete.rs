use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSData, NSDictionary, NSNumber, NSPropertyListReadOptions, NSPropertyListSerialization,
    NSString,
};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io,
    mem::MaybeUninit,
    os::unix::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
    },
    path::Path,
    process::Command,
};
use xfm_platform::{FileStamp, ObjectKind};

fn name(path: &Path) -> io::Result<CString> {
    let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok(CString::new(leaf.as_bytes())?)
}

pub(super) fn open_child(parent: &File, path: &Path) -> io::Result<File> {
    let name = name(path)?;
    // 只打开父句柄下的一个目录项, 禁止跟随链接.成功时将新描述符唯一交给 File
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let child = unsafe { File::from_raw_fd(fd) };
    if child.metadata()?.dev() != parent.metadata()?.dev() {
        return Err(io::Error::other(xfm_core::tr("不能跨越挂载点删除")));
    }
    Ok(child)
}

pub(super) fn remove_child(parent: &File, path: &Path, expected: FileStamp) -> io::Result<()> {
    let name = name(path)?;
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    let fd = parent.as_raw_fd();
    // 父句柄和单个 NUL 结尾的名称在两次调用期间均有效, 只检查链接自身
    if unsafe {
        libc::fstatat(
            fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    let (kind, flags) = match expected.kind {
        ObjectKind::Directory => (libc::S_IFDIR, libc::AT_REMOVEDIR),
        ObjectKind::Link(_) => (libc::S_IFLNK, 0),
        ObjectKind::File => (libc::S_IFREG, 0),
        ObjectKind::Unsupported => return Err(io::ErrorKind::Unsupported.into()),
    };
    if stat.st_dev as u32 != expected.id.0 as u32
        || stat.st_ino != expected.id.1
        || stat.st_mode & libc::S_IFMT != kind
    {
        return Err(io::Error::other(xfm_core::tr("删除目标已改变")));
    }
    // unlinkat 不递归, 不跟随符号链接.核对身份与删除是两次系统调用
    if unsafe { libc::unlinkat(fd, name.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn local_disk(directory: &Path) -> Option<std::ffi::OsString> {
    let dir = CString::new(directory.as_os_str().as_bytes()).ok()?;
    let mut volume = MaybeUninit::<libc::statfs>::uninit();
    // statfs 成功后 f_mntfromname 为内核写入的 NUL 结尾设备名
    if unsafe { libc::statfs(dir.as_ptr(), volume.as_mut_ptr()) } != 0 {
        return None;
    }
    let volume = unsafe { volume.assume_init() };
    if volume.f_flags & (libc::MNT_LOCAL as u32) == 0 {
        return None;
    }
    let device = unsafe { CStr::from_ptr(volume.f_mntfromname.as_ptr()) }.to_bytes();
    if !device.starts_with(b"/dev/disk") {
        return None;
    }
    Some(OsStr::from_bytes(device).to_owned())
}

// 只在后台快速删除任务开始时查询一次卷信息, 不把 APFS 或内置卷直接视作 SSD
pub(super) fn local_ssd(directory: &Path) -> Option<bool> {
    let output = Command::new("/usr/sbin/diskutil")
        .args(["info", "-plist"])
        .arg(local_disk(directory)?)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    autoreleasepool(|_| {
        let data = NSData::with_bytes(&output.stdout);
        // 传入空的可选格式输出指针, 解析只读系统属性列表, 使用前核实对象类型
        let plist = unsafe {
            NSPropertyListSerialization::propertyListWithData_options_format_error(
                &data,
                NSPropertyListReadOptions::Immutable,
                std::ptr::null_mut(),
            )
        }
        .ok()?;
        let values = plist.downcast_ref::<NSDictionary>()?;
        let flag = values.objectForKey(&NSString::from_str("SolidState"))?;
        Some(flag.downcast_ref::<NSNumber>()?.boolValue())
    })
}
