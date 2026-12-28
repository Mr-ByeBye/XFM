use std::{
    fs::{File, Metadata},
    io,
    path::Path,
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileId(pub u64, pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    File,
    Directory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    File,
    Directory,
    Link(LinkKind),
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub id: FileId,
    pub kind: ObjectKind,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub changed: i128,
    pub attributes: u32,
}

pub struct InspectedFile {
    pub stamp: FileStamp,
    pub metadata: Metadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileNameRules {
    Posix,
    Win32,
    Fat,
}

impl FileNameRules {
    #[inline]
    pub fn reserved_device(text: &str) -> bool {
        let stem = text
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let port = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"));
        matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || matches!(
            port,
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
    }

    pub const NATIVE: Self = if cfg!(windows) {
        Self::Win32
    } else {
        Self::Posix
    };
}

#[cfg(windows)]
pub trait PortableIo {
    fn rename(&self, _parent: &str, _item: &crate::PortableEntry, _name: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn remove_one(&self, _parent: &str, _item: &crate::PortableEntry) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 返回 false 表示在发出请求之前确认不支持. 任何已发出请求的失败均不能自动重试为复制删除.
    fn relocate(
        &self,
        _parent: &str,
        _item: &crate::PortableEntry,
        _dest: &str,
    ) -> io::Result<bool> {
        Ok(false)
    }
    fn validate_target(&self, _source: &crate::PortableEntry, _parent: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn confirm(&self, parent: &str, item: &crate::PortableEntry) -> io::Result<()> {
        if self.children(parent)?.contains(item) {
            Ok(())
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }
    fn children(&self, parent: &str) -> io::Result<Vec<crate::PortableEntry>>;
    fn preview_thumbnail(
        &self,
        _entry: &crate::PortableEntry,
        _sink: &mut dyn io::Write,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn download(
        &self,
        entry: &crate::PortableEntry,
        sink: &mut (dyn io::Write + Send),
    ) -> io::Result<()>;
    fn create_folder(&self, parent: &str, name: &str) -> io::Result<String>;
    fn upload(
        &self,
        parent: &str,
        name: &str,
        size: u64,
        source: &mut dyn io::Read,
    ) -> io::Result<()>;
}

pub use xfm_copy_engine::{BATCH_COPY_LIMIT, CopyBuffer, WorkerSetup};

/// 一个暂存根内的写时复制.返回 false 时必须尚未创建目标, 错误则中止发布.
pub trait CloneBatch {
    fn try_clone(&mut self, source: &File, expected: FileStamp, target: &Path) -> io::Result<bool>;
    fn finish(&mut self) -> io::Result<()>;
}

/// 原生复制只写入新暂存文件.保留两个句柄到完成要求的刷盘及源复核, 中途失败不得发布.
#[must_use]
pub struct PendingCopy {
    pub source: File,
    pub output: File,
}
impl PendingCopy {
    pub fn finish(self, ops: &dyn FileOps, expected: FileStamp) -> io::Result<()> {
        self.flush_checked(ops, expected)
    }
    /// 批量模式在整组刷盘完毕前不关闭句柄, 确保同一个检查也适用于分批提交.
    pub fn flush_checked(&self, ops: &dyn FileOps, expected: FileStamp) -> io::Result<()> {
        self.output.sync_all()?;
        self.verify_source(ops, expected)
    }
    pub fn verify_source(&self, ops: &dyn FileOps, expected: FileStamp) -> io::Result<()> {
        if ops.inspect_open_file(&self.source)?.stamp != expected {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

pub trait FileOps: Send + Sync {
    fn local_delete_volume(&self, _path: &Path) -> bool {
        false
    }
    fn clone_candidate(&self, _stamp: FileStamp) -> bool {
        false
    }
    /// 仅用于同卷新建的独立副本.调用者在发布前完成这一批的同步.
    fn clone_batch(&self, _directory: &Path, _volume: u64) -> Option<Box<dyn CloneBatch>> {
        None
    }
    #[cfg(windows)]
    fn preview_session(
        &self,
        device: &str,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        run: &mut (dyn FnMut(&dyn PortableIo) + Send),
    ) -> io::Result<()> {
        self.portable_session(device, false, cancel, run)
    }
    #[cfg(windows)]
    fn portable_session(
        &self,
        _device: &str,
        _write: bool,
        _cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        _run: &mut (dyn FnMut(&dyn PortableIo) + Send),
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 后台查询目标目录所在卷的用户可用字节数, 不可用时保留实际写入检查
    fn available_bytes(&self, _directory: &Path) -> Option<u64> {
        None
    }
    /// 可选的文件系统预刷写.之后仍须对每个目标执行完整刷盘与源复核.
    fn prepare_batch_flush(&self, _output: &File) -> io::Result<()> {
        Ok(())
    }

    /// 只有能在本地卷独占创建并刷写临时副本的平台才启用.
    fn supports_parallel_copy(&self, _directory: &Path) -> bool {
        false
    }
    /// 单个暂存文件是否需要平台复制以保留数据流等属性.与并行,延迟刷盘能力无关.
    fn supports_individual_copy(&self, _stamp: FileStamp) -> bool {
        false
    }
    /// 指定这批大文件是否应当一次传一个, 只保留文件内部的预读并发.
    /// 只影响调度, 不表示允许延迟刷盘或跳过任何校验.
    fn prefers_one_large_file(&self, _source: &Path, _target: &Path, _bytes: u64) -> bool {
        false
    }
    /// 仅限已确认的内置固态盘.普通副本可按系统的缓存策略写回, 不适用于移动和覆盖.
    fn supports_cached_copy(&self, _directory: &Path) -> bool {
        false
    }
    /// 仅用于新建的短期复制线程, 不修改队列线程或调用者的调度策略.
    fn copy_worker_setup(&self, _workers: usize) -> Option<WorkerSetup> {
        None
    }
    /// 仅供保留原件的普通新副本使用.目录句柄在整批期间阻止重命名.
    fn guard_copy_destination(&self, _directory: &Path) -> Option<File> {
        None
    }
    /// 锁定无其他数据流的普通源文件.不支持时仍使用临时目录和平台复制.
    fn open_plain_source(
        &self,
        _path: &Path,
        _stamp: FileStamp,
    ) -> io::Result<Option<(File, Metadata)>> {
        Ok(None)
    }
    /// 占用新名称.未提交的文件在句柄关闭时由系统清理, 禁止按路径删除.
    fn reserve_copy(&self, _target: &Path, _metadata: &Metadata, _data: &[u8]) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn publish_copy(&self, _output: &File) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 已确认允许缓存的单批复制.保留两个句柄, 由调用者复核源后关闭.
    fn begin_cached_batch_file(
        &self,
        _source: &Path,
        _stamp: FileStamp,
        _target: &Path,
        _buffer: &mut CopyBuffer,
    ) -> io::Result<PendingCopy> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 普通小文件复制到独占新建的暂存目标.完成前仍须验证源和目标.
    fn copy_cached(&self, _source: &Path, _stamp: FileStamp, _target: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 进度为累计字节, 返回 false 中止本次复制.仅在原生复制可用时调用.
    fn begin_copy(
        &self,
        _source: &Path,
        _stamp: FileStamp,
        _target: &Path,
        _progress: Option<&mut dyn FnMut(u64) -> bool>,
    ) -> io::Result<PendingCopy> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 仅对确认没有寻道开销的本地卷启用并行删除
    fn supports_parallel_delete(&self, _directory: &Path) -> bool {
        false
    }
    fn guard_directory(&self, _path: &Path) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn guard_child_directory(&self, _parent: &File, path: &Path) -> io::Result<File> {
        self.guard_directory(path)
    }
    /// 仅解除单个文件,链接或空目录, 不在此方法内递归
    fn remove_child(&self, _parent: &File, _path: &Path, _expected: FileStamp) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn check_move_attributes(&self, _path: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(target_os = "macos")]
    fn copy_move_metadata(&self, _source: &Path, _target: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Windows 跨盘移动在临时目标写入来源标记, 发布前后均读回校验.
    #[cfg(windows)]
    fn move_zone(&self, path: &Path, _expected: FileStamp) -> io::Result<Option<Vec<u8>>> {
        self.check_move_attributes(path)?;
        Ok(None)
    }
    #[cfg(windows)]
    fn write_move_zone(&self, _path: &Path, _expected: FileStamp, _data: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn recycle_tracked(&self, path: &Path) -> io::Result<Option<std::path::PathBuf>> {
        self.recycle(path).map(|_| None)
    }
    fn restore_recycled(&self, _item: &Path, _dest: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn recycle(&self, _path: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// 无法确定卷属性时, 保守地检查仅大小写不同的目标名称
    fn case_sensitive_names(&self, _directory: &Path) -> bool {
        false
    }
    fn file_name_rules(&self, _directory: &Path) -> io::Result<FileNameRules> {
        Ok(FileNameRules::NATIVE)
    }
    fn inspect(&self, path: &Path) -> io::Result<InspectedFile>;
    /// 串行读取一组快照时能否使用平台的轻量查询.与并行写入和刷盘策略无关.
    fn supports_batch_stamp(&self, _directory: &Path) -> bool {
        false
    }
    /// 本地批量枚举只需要身份和变更信息.打开待复制文件后仍须通过句柄核对.
    fn batch_stamp(&self, path: &Path) -> io::Result<FileStamp> {
        self.inspect(path).map(|entry| entry.stamp)
    }
    fn inspect_open_file(&self, file: &File) -> io::Result<InspectedFile>;
    fn open_source(&self, path: &Path) -> io::Result<File>;
    fn rename_exclusive(&self, source: &Path, target: &Path) -> io::Result<()>;
    fn create_link(&self, value: &Path, path: &Path, kind: LinkKind) -> io::Result<()>;
}
