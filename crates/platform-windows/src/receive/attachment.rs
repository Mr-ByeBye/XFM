//! 接收没有本地路径的文件. 在有界 OLE 工作线程上取到独立内容后才答复 COPY
//! 数据源可在 Drop 返回后销毁, 队列重试不再访问来源程序
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Write},
    os::windows::fs::FileExt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    System::{
        Com::{IDataObject, STGMEDIUM, TYMED_HGLOBAL, TYMED_ISTREAM},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::ReleaseStgMedium,
    },
    UI::Shell::{FD_ATTRIBUTES, FD_FILESIZE, FILEDESCRIPTORW},
};
use xfm_platform::DropFailure as Failure;
use xfm_platform::{DropFiles, ExportFiles, ExportItem, PortableEntry};

const LIMIT: u64 = 1 << 30;
const BLOCK: usize = 256 * 1024;
const MAX_ITEMS: usize = 4096;
struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: 每个 GetData 成功返回的所有权只释放一次, 借用在此之前已结束
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}
impl Medium {
    fn bytes<R>(&self, read: impl FnOnce(&[u8]) -> Result<R, Failure>) -> Result<R, Failure> {
        if self.0.tymed != TYMED_HGLOBAL.0 as u32 {
            return Err(Failure::Invalid);
        }
        // SAFETY: 只在介质有效且锁定期间访问系统报告的字节范围
        unsafe {
            let h = self.0.u.hGlobal;
            if h.is_invalid() {
                return Err(Failure::Invalid);
            }
            let n = GlobalSize(h);
            if n > LIMIT as usize {
                return Err(Failure::Limit);
            }
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                return Err(Failure::Invalid);
            }
            let result = read(std::slice::from_raw_parts(ptr.cast(), n));
            let _ = GlobalUnlock(h);
            result
        }
    }
}

pub(crate) fn manifest(bytes: &[u8]) -> Result<Vec<ExportItem>, Failure> {
    let count = u32::from_le_bytes(
        bytes
            .get(..4)
            .ok_or(Failure::Invalid)?
            .try_into()
            .map_err(|_| Failure::Invalid)?,
    ) as usize;
    let len = size_of::<FILEDESCRIPTORW>();
    if count > MAX_ITEMS {
        return Err(Failure::Limit);
    }
    if count == 0 || bytes.len() < 4 + count * len {
        return Err(Failure::Invalid);
    }
    let mut entries = Vec::new();
    let mut seen: HashMap<String, (String, bool)> = HashMap::new();
    let mut total = 0u64;
    for (i, chunk) in bytes[4..].chunks_exact(len).take(count).enumerate() {
        // SAFETY: 描述符为平凡数值字段, 已检查整条记录长度, 不依赖全局内存的对齐
        let d = unsafe { chunk.as_ptr().cast::<FILEDESCRIPTORW>().read_unaligned() };
        let raw = d.cFileName;
        let relative =
            String::from_utf16(&raw[..raw.iter().position(|c| *c == 0).ok_or(Failure::Invalid)?])
                .map_err(|_| Failure::Invalid)?;
        if relative.bytes().filter(|b| *b == b'\\').count() > xfm_platform::PORTABLE_MAX_DEPTH {
            return Err(Failure::Depth);
        }
        let folder = d.dwFlags & FD_ATTRIBUTES.0 as u32 != 0 && d.dwFileAttributes & 16 != 0;
        if d.dwFlags & FD_ATTRIBUTES.0 as u32 != 0 && d.dwFileAttributes & 0x400 != 0 {
            return Err(Failure::Invalid);
        }
        let size = (!folder && d.dwFlags & FD_FILESIZE.0 as u32 != 0)
            .then_some((d.nFileSizeHigh as u64) << 32 | d.nFileSizeLow as u64);
        total = total.checked_add(size.unwrap_or(0)).ok_or(Failure::Limit)?;
        if total > LIMIT {
            return Err(Failure::Limit);
        }
        let mut path = String::new();
        let mut parts = relative.split('\\').peekable();
        while let Some(part) = parts.next() {
            if part.is_empty()
                || part.ends_with(['.', ' '])
                || part.contains(['/', ':', '*', '?', '"', '<', '>', '|'])
                || part.chars().any(char::is_control)
                || xfm_platform::FileNameRules::reserved_device(part)
            {
                return Err(Failure::Invalid);
            }
            if !path.is_empty() {
                path.push('\\');
            }
            path.push_str(part);
            let dir = parts.peek().is_some() || folder;
            let key = path.to_lowercase();
            if let Some((prev, was_dir)) = seen.get(&key) {
                if !dir || !*was_dir || *prev != path {
                    return Err(Failure::Invalid);
                }
                continue;
            }
            if entries.len() >= MAX_ITEMS {
                return Err(Failure::Limit);
            }
            seen.insert(key, (path.clone(), dir));
            entries.push(ExportItem {
                relative: path.clone(),
                entry: PortableEntry {
                    name: part.to_owned(),
                    id: i.to_string(),
                    folder: dir,
                    available: true,
                    bytes: if dir { None } else { size },
                    modified: None,
                    capacity: None,
                    free: None,
                },
            });
        }
    }
    Ok(entries)
}

struct Snapshot {
    items: Vec<ExportItem>,
    offsets: HashMap<String, u64>,
    file: File,
}
impl ExportFiles for Snapshot {
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        Ok(self.items.clone())
    }
    fn stream(
        &self,
        item: &PortableEntry,
        cancelled: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        let mut offset = *self
            .offsets
            .get(&item.id)
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut left = item.bytes.ok_or(io::ErrorKind::InvalidData)?;
        let mut buf = vec![0u8; left.min(256 * 1024) as usize];
        while left > 0 {
            if cancelled.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = left.min(buf.len() as u64) as usize;
            let got = self.file.seek_read(&mut buf[..n], offset)?;
            if got == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            out.write_all(&buf[..got])?;
            offset += got as u64;
            left -= got as u64;
        }
        Ok(())
    }
}

pub(crate) fn capture(
    data: &IDataObject,
    progress: &super::bounded::Progress,
) -> Result<DropFiles, Failure> {
    let until = Instant::now() + Duration::from_millis(925);
    let [desc, _, _] = crate::exchange::formats();
    // SAFETY: 代理仅在当前 OLE 单元调用, 介质已交给 RAII 包装
    let items =
        Medium(unsafe { data.GetData(&desc) }.map_err(|_| Failure::Invalid)?).bytes(manifest)?;
    let mut staging = Staging::new(&items)?;
    pump(
        data,
        &items,
        || Instant::now() < until && progress.touch(),
        |chunk| staging.append(chunk),
    )?;
    Ok(DropFiles::Virtual(staging.finish(items)?))
}

// 拖入和剪贴板都将每个文件写入独立的快照区间. 空帧标记文件末尾, 允许零字节文件.
pub(crate) struct Staging {
    file: File,
    sizes: Vec<Option<u64>>,
    total: u64,
    start: u64,
    index: usize,
}
impl Staging {
    pub(crate) fn new(items: &[ExportItem]) -> Result<Self, Failure> {
        Ok(Self {
            file: tempfile::tempfile().map_err(|_| Failure::Storage)?,
            sizes: items
                .iter()
                .filter(|i| !i.entry.folder)
                .map(|i| i.entry.bytes)
                .collect(),
            total: 0,
            start: 0,
            index: 0,
        })
    }
    pub(crate) fn append(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        let size = self.sizes.get_mut(self.index).ok_or(Failure::Invalid)?;
        self.total = self
            .total
            .checked_add(bytes.len() as u64)
            .ok_or(Failure::Limit)?;
        if self.total > LIMIT || bytes.len() > BLOCK {
            return Err(Failure::Limit);
        }
        let n = self.total - self.start;
        if size.is_some_and(|expected| n > expected || bytes.is_empty() && n != expected) {
            return Err(Failure::Invalid);
        }
        if bytes.is_empty() {
            *size = Some(n);
            self.start = self.total;
            self.index += 1;
        } else {
            self.file.write_all(bytes).map_err(|_| Failure::Storage)?;
        }
        Ok(())
    }
    pub(crate) fn finish(
        self,
        mut items: Vec<ExportItem>,
    ) -> Result<Arc<dyn ExportFiles>, Failure> {
        if self.index != self.sizes.len() {
            return Err(Failure::Invalid);
        }
        let mut offsets = HashMap::new();
        let mut pos = 0;
        for (item, size) in items.iter_mut().filter(|i| !i.entry.folder).zip(self.sizes) {
            offsets.insert(item.entry.id.clone(), pos);
            item.entry.bytes = size;
            pos += size.ok_or(Failure::Invalid)?;
        }
        Ok(Arc::new(Snapshot {
            items,
            offsets,
            file: self.file,
        }))
    }
}

pub(crate) fn pump(
    data: &IDataObject,
    items: &[ExportItem],
    ready: impl Fn() -> bool,
    mut send: impl FnMut(&[u8]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let [_, mut content, _] = crate::exchange::formats();
    let mut block = vec![0u8; BLOCK];
    for item in items.iter().filter(|item| !item.entry.folder) {
        if !ready() {
            return Err(Failure::Timeout);
        }
        content.lindex = item.entry.id.parse().map_err(|_| Failure::Invalid)?;
        content.tymed = (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32;
        // SAFETY: 数据对象和返回的介质在当前 STA 有效, 校验 tymed 后才读联合体
        let medium = Medium(unsafe { data.GetData(&content) }.map_err(|_| Failure::Invalid)?);
        if medium.0.tymed == TYMED_ISTREAM.0 as u32 {
            // SAFETY: 只在本介质被释放前借用 IStream, 每次只允许写入这块缓冲区
            let stream = unsafe { medium.0.u.pstm.as_ref() }.ok_or(Failure::Invalid)?;
            loop {
                if !ready() {
                    return Err(Failure::Timeout);
                }
                let mut n = 0;
                unsafe { stream.Read(block.as_mut_ptr().cast(), block.len() as u32, Some(&mut n)) }
                    .ok()
                    .map_err(|_| Failure::Invalid)?;
                if n == 0 {
                    break;
                }
                send(block.get(..n as usize).ok_or(Failure::Invalid)?)?;
            }
        } else if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
            return Err(Failure::Invalid);
        } else if item.entry.bytes != Some(0) {
            // GlobalSize 可能包含分配器对齐的尾部, 只接收声明了有效长度的内存附件
            let n = item.entry.bytes.ok_or(Failure::Invalid)?;
            medium.bytes(|bytes| {
                for block in bytes
                    .get(..n as usize)
                    .ok_or(Failure::Invalid)?
                    .chunks(BLOCK)
                {
                    if !ready() {
                        return Err(Failure::Timeout);
                    }
                    send(block)?;
                }
                Ok(())
            })?;
        }
        send(&[])?;
    }
    Ok(())
}

#[test]
fn manifest_checks_depth_before_materializing_directories() {
    let build = |depth| {
        let mut buf = vec![0; 4 + size_of::<FILEDESCRIPTORW>()];
        buf[0] = 1;
        let name = format!("{}leaf.txt", "a\\".repeat(depth));
        let start = 4 + std::mem::offset_of!(FILEDESCRIPTORW, cFileName);
        for (chunk, c) in buf[start..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(name.encode_utf16())
        {
            chunk.copy_from_slice(&c.to_le_bytes());
        }
        manifest(&buf)
    };
    let max = xfm_platform::PORTABLE_MAX_DEPTH;
    assert_eq!(build(max).unwrap().len(), max + 1);
    assert!(matches!(build(max + 1), Err(Failure::Depth)));
}
