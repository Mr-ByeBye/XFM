pub mod album;
pub mod archive;

mod summary;

pub mod thumbs;

pub use summary::{Summary, child_summary, summary};

use std::path::PathBuf;
pub struct ClipboardPng {
    pub path: PathBuf,
    _dir: tempfile::TempDir,
}
impl ClipboardPng {
    pub fn new(platform: &dyn Platform, name: &Path, bytes: &[u8]) -> io::Result<Self> {
        let dir = tempfile::Builder::new().prefix("xfm-png-").tempdir()?;
        let path = crate::save_clip(
            platform.file_ops().ok_or(io::ErrorKind::Unsupported)?,
            dir.path(),
            name,
            bytes,
        )
        .map_err(io::Error::other)?;
        Ok(Self { path, _dir: dir })
    }
}

use std::{
    io::{self, Read},
    path::Path,
};
use xfm_platform::{FileId, ObjectKind, Platform};

// 先排除占位文件和链接, 再按句柄核对类型及大小. 不按扩展名分配任意大小的缓冲
pub fn read_preview(
    platform: &dyn Platform,
    path: &Path,
    limit: usize,
    cancel: impl Fn() -> bool,
) -> io::Result<Vec<u8>> {
    read_checked(platform, path, None, limit, cancel)
}

/// 驿站路径需在读取用的同一个文件句柄上核对原始身份
pub fn read_checked(
    platform: &dyn Platform,
    path: &Path,
    expected: Option<FileId>,
    limit: usize,
    cancel: impl Fn() -> bool,
) -> io::Result<Vec<u8>> {
    with_checked_file(platform, path, expected, limit, &cancel, |file, len| {
        let mut bytes = Vec::with_capacity(len);
        let mut part = [0; 65536];
        loop {
            if cancel() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = file.read(&mut part)?;
            if n == 0 {
                break;
            }
            if n > len - bytes.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            bytes.extend_from_slice(&part[..n]);
        }
        if bytes.len() != len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bytes)
    })
}

/// 只向分块阅读器出借本地只读文件. 每次请求都重新检查路径和句柄,
/// 不在两次请求之间占用写入者的文件, 轮转后也不会继续读取旧句柄.
pub fn local_text(
    platform: &dyn Platform,
    path: &Path,
) -> io::Result<(std::fs::File, xfm_platform::FileStamp)> {
    if platform.preview_summary_access(path) != xfm_platform::PreviewAccess::Local {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    let file = ops.open_source(path)?;
    let stamp = ops.inspect_open_file(&file)?.stamp;
    if stamp.kind != ObjectKind::File
        || !platform.preview_attributes_allowed(stamp.attributes)
        || ops.inspect(path)?.stamp.id != stamp.id
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((file, stamp))
}

// 在同一句柄上核对来源, 属性和实际长度. 文件变化或身份不匹配不能误报为超限
pub fn with_checked_file<T>(
    platform: &dyn Platform,
    path: &Path,
    expected: Option<FileId>,
    limit: usize,
    cancel: &impl Fn() -> bool,
    read: impl FnOnce(&mut std::fs::File, usize) -> io::Result<T>,
) -> io::Result<T> {
    if cancel() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !platform.preview_access(path).readable() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    let mut file = ops.open_source(path)?;
    let stamp = ops.inspect_open_file(&file)?.stamp;
    if stamp.kind != ObjectKind::File
        || !platform.preview_attributes_allowed(stamp.attributes)
        || expected.is_some_and(|id| stamp.id != id)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if stamp.bytes > limit as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let output = read(&mut file, stamp.bytes as usize)?;
    if cancel() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if ops.inspect_open_file(&file)?.stamp != stamp {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(output)
}

/// 本地大图只向解码器出借已检查的只读句柄. 路径经过共享或重解析点时保留普通读取限额
pub fn large_image_checked<T>(
    platform: &dyn Platform,
    path: &Path,
    expected: Option<FileId>,
    cancel: impl Fn() -> bool,
    decode: impl FnOnce(&mut std::fs::File) -> T,
) -> io::Result<T> {
    if platform.preview_summary_access(path) != xfm_platform::PreviewAccess::Local {
        return Err(io::ErrorKind::Unsupported.into());
    }
    with_checked_file(
        platform,
        path,
        expected,
        xfm_platform::LARGE_IMAGE_BYTES,
        &cancel,
        |file, _| {
            let value = decode(file);
            // 解码过程可能较长, 还要确认原路径没有被换成另一份文件
            let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
            if ops.inspect(path)?.stamp != ops.inspect_open_file(file)?.stamp {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(value)
        },
    )
}

// ZIP 预览只读尾部索引, 大文件也不读条目正文. 只接受单卷标准目录
pub fn zip_directory(
    platform: &dyn Platform,
    path: &Path,
    cancel: impl Fn() -> bool,
) -> io::Result<Vec<u8>> {
    zip_directory_checked(platform, path, None, cancel)
}

pub fn zip_directory_checked(
    platform: &dyn Platform,
    path: &Path,
    expected: Option<FileId>,
    cancel: impl Fn() -> bool,
) -> io::Result<Vec<u8>> {
    use std::io::ErrorKind;
    if cancel() || !platform.preview_access(path).readable() {
        return Err(ErrorKind::Unsupported.into());
    }
    let ops = platform.file_ops().ok_or(ErrorKind::Unsupported)?;
    let mut file = ops.open_source(path)?;
    let stamp = ops.inspect_open_file(&file)?.stamp;
    if stamp.kind != ObjectKind::File
        || !platform.preview_attributes_allowed(stamp.attributes)
        || expected.is_some_and(|id| stamp.id != id)
        || stamp.bytes < 22
    {
        return Err(ErrorKind::InvalidData.into());
    }
    let directory = crate::zip_format::Directory::read(&mut file, &cancel)?;
    if ops.inspect_open_file(&file)?.stamp != stamp {
        return Err(ErrorKind::InvalidData.into());
    }
    directory.image()
}

/// 按需读取同一个已验证句柄上的 Office 部件, 不把视频等无关素材复制到内存
pub struct OfficeParts<'a> {
    file: std::cell::RefCell<&'a mut std::fs::File>,
    records: Vec<crate::zip_format::Record>,
    end: u64,
    remaining: std::cell::Cell<u64>,
}
impl<'a> OfficeParts<'a> {
    pub fn open(file: &'a mut std::fs::File, cancel: &dyn Fn() -> bool) -> io::Result<Self> {
        let dir = crate::zip_format::Directory::read(file, cancel)?;
        if dir.count > 20000 || dir.data.len() > 4 * 1024 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            file: std::cell::RefCell::new(file),
            records: dir.records(cancel)?,
            end: dir.offset,
            remaining: std::cell::Cell::new(40 * 1024 * 1024),
        })
    }
    pub fn count(&self) -> usize {
        self.records.len()
    }
    pub fn info(&self, i: usize) -> Option<(&str, u64)> {
        let r = self.records.get(i)?;
        Some((std::str::from_utf8(&r.name).ok()?, r.size))
    }
    pub fn read(&self, i: usize, limit: usize) -> Option<Vec<u8>> {
        let r = self.records.get(i)?;
        self.remaining.set(
            self.remaining
                .get()
                .checked_sub(r.packed.max(r.size).max(256))?,
        );
        crate::zip_format::member(
            &mut **self.file.try_borrow_mut().ok()?,
            r,
            self.end,
            limit.min(4 << 20) as u64,
        )
    }
}

pub fn zip_members(bytes: &[u8], cancel: impl Fn() -> bool) -> io::Result<archive::Index> {
    crate::zip_format::index(bytes, &cancel)
}
