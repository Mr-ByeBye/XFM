//! 只克隆已经打开并核对过的普通文件.目录,冲突和提交由复制队列处理.
use super::*;
use std::os::{macos::fs::MetadataExt as DarwinMetadataExt, unix::io::AsRawFd};
use xfm_platform::CloneBatch;

struct Batch {
    volume: u64,
    last: Option<File>,
}

pub(super) fn begin(directory: &Path, volume: u64) -> Option<Box<dyn CloneBatch>> {
    let path = CString::new(directory.as_os_str().as_bytes()).ok()?;
    let mut info = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: 路径在调用期间有效, statfs 成功时内核已写入完整结构和 NUL 结尾的类型名.
    let local_apfs = unsafe {
        if libc::statfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return None;
        }
        let info = info.assume_init();
        info.f_flags & libc::MNT_LOCAL as u32 != 0
            && CStr::from_ptr(info.f_fstypename.as_ptr()).to_bytes() == b"apfs"
    };
    local_apfs.then(|| Box::new(Batch { volume, last: None }) as Box<dyn CloneBatch>)
}

impl CloneBatch for Batch {
    fn try_clone(&mut self, source: &File, expected: FileStamp, target: &Path) -> io::Result<bool> {
        if !Mac.clone_candidate(expected) || expected.id.0 != self.volume {
            return Ok(false);
        }
        let source_info = inspected(source.metadata()?);
        if source_info.stamp != expected {
            return Err(io::Error::other(xfm_core::tr("源文件已改变")));
        }
        // 不复制不可变,只追加或离线等特殊标志, 避免产生无法撤回的暂存项.
        if source_info.metadata.st_flags() & !libc::UF_HIDDEN != 0 {
            return Ok(false);
        }
        let leaf = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let name = CString::new(leaf.as_bytes())?;
        let parent = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(target.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        if parent.metadata()?.dev() != self.volume {
            return Err(io::Error::other(xfm_core::tr("目标目录已改变")));
        }
        // sys/clonefile.h 的 CLONE_NOOWNERCOPY.目标所有者按新建文件决定.
        const NO_OWNER_COPY: u32 = 0x0002;
        // SAFETY: 两个借用句柄和叶名称贯穿同步系统调用, 内核拒绝已存在的目标.
        if unsafe {
            libc::fclonefileat(
                source.as_raw_fd(),
                parent.as_raw_fd(),
                name.as_ptr(),
                NO_OWNER_COPY,
            )
        } != 0
        {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::ENOTSUP | libc::EXDEV | libc::ENOSYS) => Ok(false),
                _ => Err(error),
            };
        }
        let output = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(target)?;
        let actual = inspected(output.metadata()?).stamp;
        if actual.kind != ObjectKind::File
            || actual.id.0 != self.volume
            || actual.id == expected.id
            || actual.bytes != expected.bytes
            || actual.modified != expected.modified
            || actual.attributes != expected.attributes
        {
            return Err(io::Error::other(xfm_core::tr("目标内容已改变")));
        }
        // 每个克隆先同步至设备.整个根项目在同一卷, 最后一次统一等待设备缓存刷出.
        // SAFETY: fd 由 output 持有, 在本线程同步使用, 任何失败均阻止发布.
        if unsafe { libc::fsync(output.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.last = Some(output);
        Ok(true)
    }

    fn finish(&mut self) -> io::Result<()> {
        if let Some(last) = self.last.take() {
            // SAFETY: last 在调用期间持有描述符.不将设备同步失败降级为成功.
            if unsafe { libc::fcntl(last.as_raw_fd(), libc::F_FULLFSYNC) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}
