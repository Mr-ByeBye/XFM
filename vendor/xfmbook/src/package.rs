type ZipFileReader = async_zip::base::read::seek::ZipFileReader<futures_lite::io::BufReader<Local>>;
use futures_lite::{future::block_on, io::AsyncReadExt};
fn binary(zip: &mut ZipFileReader, i: usize, cancelled: &AtomicBool) -> io::Result<Vec<u8>> {
    let entry = zip.file().entries().get(i).ok_or(io::ErrorKind::NotFound)?;
    let (crc, len) = (entry.crc32(), entry.uncompressed_size());
    if len > 8 << 20 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut data = vec![0; len as usize];
    block_on(async {
        let mut reader = zip.reader_with_entry(i).await.map_err(|_| invalid())?;
        for chunk in data.chunks_mut(64 * 1024) {
            if cancelled.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            reader.read_exact(chunk).await?;
        }
        if reader.read(&mut [0]).await? != 0 || reader.compute_hash() != crc {
            return Err(invalid());
        }
        Ok(data)
    })
}
fn reader(mut f: File) -> io::Result<ZipFileReader> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    // async_zip 会根据 ZIP64 中的条目数量预分配, 在进入解析前拒绝 ZIP64 及超大目录
    let n = f.metadata()?.len().min(65535 + 42);
    f.seek(std::io::SeekFrom::End(-(n as i64)))?;
    let mut bytes = vec![0u8; n as usize];
    f.read_exact(&mut bytes)?;
    let tail = &bytes[..];
    if tail.windows(4).any(|s| s == b"PK\x06\x07") {
        return Err(invalid());
    }
    let pos = tail
        .windows(4)
        .rposition(|s| s == b"PK\x05\x06")
        .ok_or_else(invalid)?;
    let end = tail.get(pos..).ok_or_else(invalid)?;
    if end.len() < 22
        || end.len() != 22 + u16::from_le_bytes([end[20], end[21]]) as usize
        || u16::from_le_bytes([end[10], end[11]]) > 20000
    {
        return Err(invalid());
    }
    block_on(ZipFileReader::new(futures_lite::io::BufReader::new(Local(
        f,
    ))))
    .map_err(|_| invalid())
}
struct Local(File);
use std::{
    pin::Pin,
    task::{Context, Poll},
};
impl futures_lite::io::AsyncRead for Local {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        b: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(self.0.read(b))
    }
}
impl futures_lite::io::AsyncSeek for Local {
    fn poll_seek(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        p: std::io::SeekFrom,
    ) -> Poll<std::io::Result<u64>> {
        Poll::Ready(self.0.seek(p))
    }
}
use crate::epub::BookSource;
use std::{
    fs::File,
    io::{self, Read, Seek},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// Seekable archive with a sorted list of central directory positions.
pub struct Package {
    order: Box<[u16]>,
    zip: Mutex<ZipFileReader>,
    cancelled: Arc<AtomicBool>,
}
impl Package {
    /// Open an EPUB on a worker thread. The caller can cancel outstanding reads.
    pub fn open(path: impl AsRef<std::path::Path>, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Self::from_file(File::open(path)?, cancelled)
    }
    /// Read from a file already opened by the host's access checks.
    pub fn from_file(file: File, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        let zip = reader(file)?;
        let entries = zip.file().entries();
        if entries.len() > 20_000 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        for entry in entries {
            let name = entry
                .filename()
                .as_str()
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if name.is_empty()
                || name.starts_with('/')
                || name.contains(['\\', ':', '\0'])
                || name.split('/').any(|s| s == "." || s == "..")
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        // 不复制 ZIP 已保存的路径. 目录项数已限制在 u16 范围内
        let mut order: Vec<_> = (0..entries.len() as u16).collect();
        let name = |i: u16| entries[usize::from(i)].filename().as_bytes();
        order.sort_unstable_by(|a, b| name(*a).cmp(name(*b)));
        if order.windows(2).any(|pair| name(pair[0]) == name(pair[1])) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            order: order.into_boxed_slice(),
            zip: Mutex::new(zip),
            cancelled,
        })
    }
    fn find(&self, zip: &ZipFileReader, name: &str) -> Option<usize> {
        let entries = zip.file().entries();
        let pos = self
            .order
            .binary_search_by(|&i| {
                entries[usize::from(i)]
                    .filename()
                    .as_bytes()
                    .cmp(name.as_bytes())
            })
            .ok()?;
        Some(usize::from(self.order[pos]))
    }
}
impl BookSource for Package {
    fn contains(&self, name: &str) -> bool {
        // 锁异常时让 load 返回错误, 不将错误视为缺失目录
        match self.zip.lock() {
            Ok(zip) => self.find(&zip, name).is_some(),
            Err(_) => true,
        }
    }
    fn load(&self, name: &str) -> io::Result<Vec<u8>> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut zip = self
            .zip
            .lock()
            .map_err(|_| io::Error::other("Archive unavailable"))?;
        let i = self.find(&zip, name).ok_or(io::ErrorKind::NotFound)?;
        binary(&mut zip, i, &self.cancelled)
    }
}
