//! 仅从已检查的文件句柄解析目录, 不向解析库传递路径, 不查找相邻分卷
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use xfm_platform::{FileId, ObjectKind, Platform};

mod export;
pub use export::read_member;
#[cfg(test)]
mod tests;

const MAX_ENTRIES: usize = 20_000;
const HEADER_BYTES: usize = 8 * 1024 * 1024;
const READ_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct Member {
    pub name: String,
    pub directory: bool,
    pub size: u64,
    // 固实块中的单个文件可能没有独立的压缩大小
    pub packed: Option<u64>,
}

#[derive(Debug)]
pub struct Index {
    pub entries: Vec<Member>,
    pub packed_total: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Access,
    Changed,
    Cancelled,
    Invalid,
    Encrypted,
    Volume,
    Limit,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Access
    }
}

type Cancel = Arc<dyn Fn() -> bool + Send + Sync>;

// rars 持有 'static 的可定位读取器. 共享计数器让调用者在读取器被消费后仍可核对读取量
struct Source {
    file: File,
    cancel: Cancel,
    bytes: Arc<AtomicUsize>,
}
impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // read_exact 会自动重试 Interrupted, 取消时必须结束读取
        if (self.cancel)() {
            return Err(io::Error::other("archive preview cancelled"));
        }
        let remaining = READ_BYTES.saturating_sub(self.bytes.load(Ordering::Relaxed));
        if remaining == 0 && !buf.is_empty() {
            return Err(io::Error::other("archive read limit"));
        }
        let len = buf.len().min(remaining).min(65536);
        let n = self.file.read(&mut buf[..len])?;
        self.bytes.fetch_add(n, Ordering::Relaxed);
        Ok(n)
    }
}
impl Seek for Source {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        if (self.cancel)() {
            return Err(io::Error::other("archive preview cancelled"));
        }
        self.file.seek(pos)
    }
}

pub fn read_index(
    platform: &dyn Platform,
    path: &Path,
    ext: &str,
    cancel: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<Index, Failure> {
    read_index_checked(platform, path, ext, None, cancel)
}

pub fn read_index_checked(
    platform: &dyn Platform,
    path: &Path,
    ext: &str,
    expected: Option<FileId>,
    cancel: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<Index, Failure> {
    measured_index(platform, path, ext, expected, Arc::new(cancel)).map(|(index, _)| index)
}

fn measured_index(
    platform: &dyn Platform,
    path: &Path,
    ext: &str,
    expected: Option<FileId>,
    cancel: Cancel,
) -> Result<(Index, usize), Failure> {
    if cancel() {
        return Err(Failure::Cancelled);
    }
    if !platform.preview_access(path).readable() {
        return Err(Failure::Access);
    }
    let ops = platform.file_ops().ok_or(Failure::Access)?;
    let file = ops.open_source(path)?;
    let stamp = ops.inspect_open_file(&file)?.stamp;
    if stamp.kind != ObjectKind::File || !platform.preview_attributes_allowed(stamp.attributes) {
        return Err(Failure::Access);
    }
    if expected.is_some_and(|id| stamp.id != id) {
        return Err(Failure::Changed);
    }
    let bytes = Arc::new(AtomicUsize::new(0));
    let source = Source {
        file: file.try_clone()?,
        cancel: cancel.clone(),
        bytes: bytes.clone(),
    };
    let result = match ext {
        "7z" => seven(source, &cancel),
        "rar" => rar(source, &cancel),
        _ => return Err(Failure::Invalid),
    };
    if cancel() {
        return Err(Failure::Cancelled);
    }
    let read = bytes.load(Ordering::Relaxed);
    if result.is_err() && read >= READ_BYTES {
        return Err(Failure::Limit);
    }
    let index = result?;
    if ops.inspect_open_file(&file)?.stamp != stamp {
        return Err(Failure::Changed);
    }
    if index.packed_total > stamp.bytes {
        return Err(Failure::Invalid);
    }
    Ok((index, read))
}

fn seven(mut source: Source, cancel: &Cancel) -> Result<Index, Failure> {
    use sevenz_rust2::{Archive, Error, Password};
    // 仅解码目录头, 不调用遍历解压 API. 库的上限适用于头缓冲和解码字典, 不是进程总内存
    let archive = Archive::read_with_memory_limit(&mut source, &Password::empty(), 16 * 1024)
        .map_err(|e| match e {
            Error::PasswordRequired | Error::MaybeBadPassword(_) => Failure::Encrypted,
            // 未启用 AES 功能时, 加密索引以不支持的编码方法返回
            Error::UnsupportedCompressionMethod(name)
                if name == sevenz_rust2::EncoderMethod::AES256_SHA256.name() =>
            {
                Failure::Encrypted
            }
            Error::MaxMemLimited { .. } | Error::EntryLimitExceeded { .. } => Failure::Limit,
            _ => Failure::Invalid,
        })?;
    if archive.files.len() > MAX_ENTRIES {
        return Err(Failure::Limit);
    }
    let streams = archive.pack_sizes();
    let sum = |s: &[u64]| {
        s.iter()
            .try_fold(0u64, |a, &b| a.checked_add(b))
            .ok_or(Failure::Invalid)
    };
    let packed_total = sum(streams)?;
    let map = &archive.stream_map;
    let starts = map.block_first_pack_stream_index();
    let mut counts = vec![0usize; archive.blocks.len()];
    for (i, file) in archive.files.iter().enumerate() {
        if file.has_stream {
            let block = map
                .file_block_index
                .get(i)
                .copied()
                .flatten()
                .ok_or(Failure::Invalid)?;
            *counts.get_mut(block).ok_or(Failure::Invalid)? += 1;
        }
    }
    let mut entries = Vec::with_capacity(archive.files.len());
    for (i, file) in archive.files.iter().enumerate() {
        if cancel() {
            return Err(Failure::Cancelled);
        }
        if file.is_anti_item {
            return Err(Failure::Invalid);
        }
        // 7z 把整块大小记在首文件上. 只有独占该块时才显示单项大小, 同时合计 BCJ2 等多流块
        let packed = if file.has_stream {
            let block = map.file_block_index[i].ok_or(Failure::Invalid)?;
            if counts[block] == 1 {
                let first = *starts.get(block).ok_or(Failure::Invalid)?;
                let end = starts.get(block + 1).copied().unwrap_or(streams.len());
                Some(sum(streams.get(first..end).ok_or(Failure::Invalid)?)?)
            } else {
                None
            }
        } else {
            Some(0)
        };
        entries.push(Member {
            name: file.name.clone(),
            directory: file.is_directory,
            size: file.size,
            packed,
        });
    }
    Ok(Index {
        entries,
        packed_total,
    })
}

fn rar(source: Source, cancel: &Cancel) -> Result<Index, Failure> {
    use rars::{ArchiveReadOptions, ArchiveReader, Error};
    let opts = ArchiveReadOptions::default()
        .with_max_header_count(MAX_ENTRIES as u64 + 128)
        .with_max_header_bytes(HEADER_BYTES as u64);
    let archive = ArchiveReader::read_reader_with_options(source, opts).map_err(|e| match e {
        Error::NeedPassword
        | Error::FeatureDisabled {
            feature: "encryption",
        } => Failure::Encrypted,
        Error::HeaderCountLimitExceeded { .. } | Error::HeaderBytesLimitExceeded { .. } => {
            Failure::Limit
        }
        _ => Failure::Invalid,
    })?;
    if archive.is_volume() || archive.has_next_volume() == Some(true) {
        return Err(Failure::Volume);
    }
    if archive.has_encrypted_headers() {
        return Err(Failure::Encrypted);
    }
    let mut entries = Vec::new();
    let mut packed_total = 0u64;
    for member in archive.members() {
        if cancel() {
            return Err(Failure::Cancelled);
        }
        if entries.len() >= MAX_ENTRIES {
            return Err(Failure::Limit);
        }
        let unicode = member.name_is_unicode();
        let meta = member.meta;
        if meta.is_split_before || meta.is_split_after {
            return Err(Failure::Volume);
        }
        let name = match String::from_utf8(meta.name) {
            Ok(name) => name,
            Err(err) if !unicode => encoding_rs::GB18030.decode(err.as_bytes()).0.into_owned(),
            Err(_) => return Err(Failure::Invalid),
        };
        packed_total = packed_total
            .checked_add(meta.packed_size)
            .ok_or(Failure::Invalid)?;
        entries.push(Member {
            name,
            directory: meta.is_directory,
            size: meta.unpacked_size,
            packed: Some(meta.packed_size),
        });
    }
    Ok(Index {
        entries,
        packed_total,
    })
}
