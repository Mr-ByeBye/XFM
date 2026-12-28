//! ZIP 和 ZIP64 共用的单卷目录. 所有绝对位置保留 u64, 只在检查预算后分配目录内存
use crate::preview::archive::{Index, Member};
use std::io::{self, ErrorKind::*, Read, Seek, SeekFrom, Write};

pub(crate) const MAX_ENTRIES: usize = 100_000;
pub(crate) const MAX_HEADERS: usize = 16 << 20;
pub(crate) const LARGE: u64 = u32::MAX as u64;
pub(crate) const MANY: u64 = u16::MAX as u64;

fn bytes<const N: usize>(b: &[u8], at: usize) -> io::Result<[u8; N]> {
    b.get(at..at + N)
        .and_then(|s| s.try_into().ok())
        .ok_or(InvalidData.into())
}
pub(crate) fn word(b: &[u8], at: usize) -> io::Result<u16> {
    Ok(u16::from_le_bytes(bytes(b, at)?))
}
pub(crate) fn long(b: &[u8], at: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(bytes(b, at)?))
}
pub(crate) fn wide(b: &[u8], at: usize) -> io::Result<u64> {
    Ok(u64::from_le_bytes(bytes(b, at)?))
}
pub(crate) fn put16(b: &mut [u8], at: usize, value: u16) {
    b[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
pub(crate) fn put32(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
pub(crate) fn length(n: usize) -> io::Result<u16> {
    n.try_into().map_err(|_| FileTooLarge.into())
}
pub(crate) fn take<'a>(data: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    let (head, tail) = data.split_at_checked(len).ok_or(InvalidData)?;
    *data = tail;
    Ok(head)
}

pub(crate) struct Directory {
    pub offset: u64,
    pub data: Vec<u8>,
    pub count: usize,
    pub comment: Vec<u8>,
    pub zip64: bool,
}

fn consistent(small: u64, big: u64, marker: u64) -> io::Result<u64> {
    if small != marker && small != big {
        return Err(InvalidData.into());
    }
    Ok(big)
}
impl Directory {
    pub fn read(reader: &mut (impl Read + Seek), cancel: &dyn Fn() -> bool) -> io::Result<Self> {
        if cancel() {
            return Err(Interrupted.into());
        }
        let len = reader.seek(SeekFrom::End(0))?;
        let tail_len = len.min(MANY + 22);
        let mut tail = vec![0; tail_len as usize];
        reader.seek(SeekFrom::Start(len - tail_len))?;
        reader.read_exact(&mut tail)?;
        let pos = tail
            .windows(22)
            .enumerate()
            .rev()
            .find(|(i, w)| {
                w.starts_with(b"PK\x05\x06")
                    && *i + 22 + u16::from_le_bytes([w[20], w[21]]) as usize == tail.len()
            })
            .map(|(i, _)| i)
            .ok_or(InvalidData)?;
        let end = &tail[pos..];
        let mut boundary = len - end.len() as u64;
        if end[4..8] != [0; 4] || word(end, 8)? != word(end, 10)? {
            return Err(Unsupported.into());
        }
        let mut count = u64::from(word(end, 10)?);
        let mut size = u64::from(long(end, 12)?);
        let mut offset = u64::from(long(end, 16)?);
        let mut locator = [0u8; 20];
        if boundary >= 20 {
            reader.seek(SeekFrom::Start(boundary - 20))?;
            reader.read_exact(&mut locator)?;
        }
        let zip64 = locator.starts_with(b"PK\x06\x07");
        if zip64 {
            let start = wide(&locator, 8)?;
            if long(&locator, 4)? != 0
                || long(&locator, 16)? != 1
                || start.checked_add(76) != Some(boundary)
            {
                // 暂不接受 ZIP64 扩展结束区, 多卷及中央目录加密
                return Err(Unsupported.into());
            }
            let mut z = [0; 56];
            reader.seek(SeekFrom::Start(start))?;
            reader.read_exact(&mut z)?;
            if !z.starts_with(b"PK\x06\x06")
                || wide(&z, 4)? != 44
                || z[16..24] != [0; 8]
                || wide(&z, 24)? != wide(&z, 32)?
            {
                return Err(InvalidData.into());
            }
            count = consistent(count, wide(&z, 32)?, MANY)?;
            size = consistent(size, wide(&z, 40)?, LARGE)?;
            offset = consistent(offset, wide(&z, 48)?, LARGE)?;
            boundary = start;
        }
        if count > MAX_ENTRIES as u64 || size > MAX_HEADERS as u64 {
            return Err(FileTooLarge.into());
        }
        if offset.checked_add(size) != Some(boundary) || count * 46 > size {
            return Err(InvalidData.into());
        }
        let mut data = vec![0; size as usize];
        reader.seek(SeekFrom::Start(offset))?;
        for chunk in data.chunks_mut(65536) {
            if cancel() {
                return Err(Interrupted.into());
            }
            reader.read_exact(chunk)?;
        }
        Ok(Self {
            offset,
            data,
            count: count as usize,
            comment: end[22..].to_vec(),
            zip64,
        })
    }
    pub fn records(&self, cancel: &dyn Fn() -> bool) -> io::Result<Vec<Record>> {
        let mut data = &self.data[..];
        let mut entries = Vec::with_capacity(self.count);
        for _ in 0..self.count {
            if cancel() {
                return Err(Interrupted.into());
            }
            entries.push(Record::parse(&mut data)?);
        }
        if !data.is_empty() {
            return Err(Unsupported.into());
        }
        Ok(entries)
    }
    pub fn image(mut self) -> io::Result<Vec<u8>> {
        let size = self.data.len() as u64;
        finish(&mut self.data, 0, size, self.count, &[], self.zip64)?;
        Ok(self.data)
    }
}

pub(crate) fn finish(
    out: &mut impl Write,
    offset: u64,
    size: u64,
    count: usize,
    comment: &[u8],
    force: bool,
) -> io::Result<()> {
    let n = count as u64;
    let mut end = Vec::with_capacity(98);
    if force || offset >= LARGE || size >= LARGE || n >= MANY {
        end.extend(b"PK\x06\x06");
        end.extend(44u64.to_le_bytes());
        end.extend([45, 0, 45, 0]);
        end.extend([0; 8]);
        for v in [n, n, size, offset] {
            end.extend(v.to_le_bytes());
        }
        end.extend(b"PK\x06\x07");
        end.extend([0; 4]);
        end.extend(offset.checked_add(size).ok_or(InvalidData)?.to_le_bytes());
        end.extend(1u32.to_le_bytes());
    }
    end.extend(b"PK\x05\x06");
    end.extend([0; 4]);
    for _ in 0..2 {
        end.extend((n.min(MANY) as u16).to_le_bytes());
    }
    end.extend((size.min(LARGE) as u32).to_le_bytes());
    end.extend((offset.min(LARGE) as u32).to_le_bytes());
    end.extend(length(comment.len())?.to_le_bytes());
    out.write_all(&end)?;
    out.write_all(comment)
}

// 中央目录 ZIP64 字段仅包含对应常规字段为哨兵值的项目, 顺序由 APPNOTE 4.5.3 固定
pub(crate) fn fields(
    mut data: &[u8],
    mut visit: impl FnMut(u16, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    while !data.is_empty() {
        let id = word(data, 0)?;
        let len = usize::from(word(data, 2)?);
        let field = take(&mut data, 4 + len)?;
        visit(id, field)?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(crate) struct Record {
    pub head: [u8; 46],
    pub name: Vec<u8>,
    pub extra: Vec<u8>,
    pub comment: Vec<u8>,
    pub size: u64,
    pub packed: u64,
    pub offset: u64,
}

impl Record {
    fn parse(data: &mut &[u8]) -> io::Result<Self> {
        let head: [u8; 46] = bytes(take(data, 46)?, 0)?;
        if !head.starts_with(b"PK\x01\x02") {
            return Err(InvalidData.into());
        }
        let name = take(data, word(&head, 28)? as usize)?.to_vec();
        let extra = take(data, word(&head, 30)? as usize)?.to_vec();
        let comment = take(data, word(&head, 32)? as usize)?.to_vec();
        let mut size = long(&head, 24)? as u64;
        let mut packed = long(&head, 20)? as u64;
        let mut offset = long(&head, 42)? as u64;
        let mut disk = word(&head, 34)? as u32;
        let mut seen = false;
        fields(&extra, |id, f| {
            if id != 1 {
                return Ok(());
            }
            if seen {
                return Err(InvalidData.into());
            }
            seen = true;
            let mut values = &f[4..];
            for n in [&mut size, &mut packed, &mut offset] {
                if *n == LARGE {
                    *n = wide(take(&mut values, 8)?, 0)?;
                }
            }
            if disk == u16::MAX as u32 {
                disk = long(take(&mut values, 4)?, 0)?;
            }
            if !values.is_empty() {
                return Err(Unsupported.into());
            }
            Ok(())
        })?;
        if disk != 0 || (!seen && [size, packed, offset].contains(&LARGE)) {
            return Err(InvalidData.into());
        }
        Ok(Self {
            head,
            name,
            extra,
            comment,
            size,
            packed,
            offset,
        })
    }
    pub fn flags(&self) -> u16 {
        u16::from_le_bytes([self.head[8], self.head[9]])
    }
    pub fn method(&self) -> u16 {
        u16::from_le_bytes([self.head[10], self.head[11]])
    }
    pub fn crc(&self) -> u32 {
        u32::from_le_bytes([self.head[16], self.head[17], self.head[18], self.head[19]])
    }
    pub fn label(&self, editing: bool) -> io::Result<String> {
        let mut unicode = None;
        fields(&self.extra, |id, f| {
            if id != 0x7075 {
                return Ok(());
            }
            if unicode.is_some()
                || f.len() <= 9
                || f[4] != 1
                || long(f, 5)? != crc32fast::hash(&self.name)
            {
                return Err(Unsupported.into());
            }
            let value = std::str::from_utf8(&f[9..]).map_err(|_| Unsupported)?;
            if self.flags() & 0x800 != 0 && value.as_bytes() != self.name {
                return Err(Unsupported.into());
            }
            unicode = Some(value.to_owned());
            Ok(())
        })?;
        if let Some(name) = unicode {
            return Ok(name);
        }
        match std::str::from_utf8(&self.name) {
            Ok(s) if editing || s.is_ascii() || self.flags() & 0x800 != 0 => Ok(s.to_owned()),
            _ if editing => Err(Unsupported.into()),
            _ => Ok(encoding_rs::GB18030.decode(&self.name).0.into_owned()),
        }
    }
}

pub(crate) fn member(
    file: &mut (impl Read + Seek),
    r: &Record,
    end: u64,
    limit: u64,
) -> Option<Vec<u8>> {
    if r.flags() & 1 != 0 || r.size > limit || r.packed > limit || r.offset >= end {
        return None;
    }
    file.seek(SeekFrom::Start(r.offset)).ok()?;
    let mut h = [0; 30];
    file.read_exact(&mut h).ok()?;
    if &h[..4] != b"PK\x03\x04"
        || word(&h, 6).ok()? != r.flags()
        || word(&h, 8).ok()? != r.method()
        || usize::from(word(&h, 26).ok()?) != r.name.len()
    {
        return None;
    }
    let mut name = vec![0; r.name.len()];
    file.read_exact(&mut name).ok()?;
    let offset = file
        .seek(SeekFrom::Current(i64::from(word(&h, 28).ok()?)))
        .ok()?;
    if name != r.name || offset.checked_add(r.packed)? > end {
        return None;
    }
    let mut src = file.take(r.packed);
    let mut data = Vec::with_capacity(r.size as usize);
    match r.method() {
        0 if r.size == r.packed => src.read_to_end(&mut data).ok()?,
        8 => flate2::read::DeflateDecoder::new(src)
            .take(r.size + 1)
            .read_to_end(&mut data)
            .ok()?,
        _ => return None,
    };
    if data.len() as u64 != r.size || crc32fast::hash(&data) != r.crc() {
        return None;
    }
    Some(data)
}

pub(crate) fn index(bytes: &[u8], cancel: &dyn Fn() -> bool) -> io::Result<Index> {
    let dir = Directory::read(&mut io::Cursor::new(bytes), cancel)?;
    let mut entries = Vec::with_capacity(dir.count);
    let mut total = 0u64;
    let mut data = &dir.data[..];
    for _ in 0..dir.count {
        if cancel() {
            return Err(Interrupted.into());
        }
        let r = Record::parse(&mut data)?;
        let name = r.label(false)?;
        total = total.checked_add(r.packed).ok_or(InvalidData)?;
        entries.push(Member {
            directory: name.ends_with(['/', '\\']),
            name,
            size: r.size,
            packed: Some(r.packed),
        });
    }
    if !data.is_empty() {
        return Err(Unsupported.into());
    }
    Ok(Index {
        entries,
        packed_total: total,
    })
}
