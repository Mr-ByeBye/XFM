//! 只接受可逐段核对的单卷普通文件. 本地头和中央目录各自保留, 不把一方的时间字段灌给另一方
use crate::zip_format::{
    Directory, LARGE, MAX_HEADERS, Record, fields, length, long, put16, put32, wide, word,
};
use std::{
    fs::File,
    io::{self, ErrorKind::*, Read, Seek, SeekFrom},
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct Archive {
    pub entries: Vec<Entry>,
    pub comment: Vec<u8>,
    pub zip64: bool,
}
pub(super) struct Entry {
    pub record: Record,
    pub local: Vec<u8>,
    pub start: u64,
    pub end: u64,
}

fn unsupported() -> io::Error {
    io::Error::other(xfm_core::tr(
        "XFM 暂不支持编辑此 ZIP, 无法安全保留扩展信息或注释",
    ))
}

fn validate_extra(data: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut path = None;
    fields(data, |id, f| {
        match id {
            1 | 0x000a | 0x5455 | 0x7875 => (),
            0x7075 if path.is_none() => path = Some(f.to_vec()),
            _ => return Err(unsupported()),
        }
        Ok(())
    })?;
    Ok(path)
}

impl Archive {
    pub fn read(file: &mut File, stop: &AtomicBool) -> io::Result<Self> {
        let cancelled = || stop.load(Ordering::Relaxed);
        let dir = Directory::read(file, &cancelled)?;
        std::str::from_utf8(&dir.comment).map_err(|_| unsupported())?;
        let records = dir.records(&cancelled)?;
        // 目录顺序可以与本地记录顺序不同. 按实际偏移划定边界, 拒绝别名重叠和无法说明的空隙
        let mut order: Vec<_> = records
            .iter()
            .enumerate()
            .map(|(i, r)| (r.offset, i))
            .collect();
        order.sort_unstable();
        let mut ends = vec![0; order.len()];
        let mut next = dir.offset;
        for (offset, i) in order.into_iter().rev() {
            if offset >= next {
                return Err(InvalidData.into());
            }
            ends[i] = next;
            next = offset;
        }
        if next != 0 {
            return Err(Unsupported.into());
        }
        let mut entries = Vec::with_capacity(records.len());
        let mut budget = MAX_HEADERS;
        for (record, end) in records.into_iter().zip(ends) {
            if cancelled() {
                return Err(Interrupted.into());
            }
            entries.push(Entry::read(file, record, end, &mut budget)?);
        }
        Ok(Self {
            entries,
            comment: dir.comment,
            zip64: dir.zip64,
        })
    }
}

impl Entry {
    fn read(file: &mut File, r: Record, end: u64, budget: &mut usize) -> io::Result<Self> {
        let flags = r.flags();
        let attrs = long(&r.head, 38)?;
        if flags & !0x080e != 0
            || !matches!(r.method(), 0 | 8)
            || (r.method() == 0 && r.packed != r.size)
            || !matches!((attrs >> 16) & 0xf000, 0 | 0x4000 | 0x8000)
            || attrs & 0x400 != 0
        {
            return Err(Unsupported.into());
        }
        let path = validate_extra(&r.extra)?;
        let name = r.label(true).map_err(|_| unsupported())?;
        if (path.is_some()
            && (r.name.ends_with(b"/") != name.ends_with('/')
                || super::valid(&String::from_utf8_lossy(&r.name)).is_err()))
            || std::str::from_utf8(&r.comment).is_err()
        {
            return Err(unsupported());
        }
        if name.ends_with('/') && r.size != 0 {
            return Err(InvalidData.into());
        }
        file.seek(SeekFrom::Start(r.offset))?;
        let mut local = vec![0; 30];
        file.read_exact(&mut local)?;
        if !local.starts_with(b"PK\x03\x04")
            || word(&local, 6)? != flags
            || word(&local, 8)? != r.method()
        {
            return Err(InvalidData.into());
        }
        let at = 30 + usize::from(word(&local, 26)?);
        let len = at + usize::from(word(&local, 28)?);
        *budget = budget.checked_sub(len).ok_or(FileTooLarge)?;
        let start = r.offset.checked_add(len as u64).ok_or(InvalidData)?;
        let data_end = start
            .checked_add(r.packed)
            .filter(|p| *p <= end)
            .ok_or(InvalidData)?;
        local.resize(len, 0);
        file.read_exact(&mut local[30..])?;
        if local[30..at] != r.name
            || validate_extra(&local[at..])?.is_some_and(|p| path.as_ref() != Some(&p))
        {
            return Err(unsupported());
        }
        let descriptor = flags & 8 != 0;
        let mut packed = long(&local, 18)? as u64;
        let mut size = long(&local, 22)? as u64;
        let mut has_zip64 = false;
        fields(&local[at..], |id, f| {
            if id == 1 {
                if has_zip64 || f.len() != 20 {
                    return Err(unsupported());
                }
                has_zip64 = true;
                let s = wide(f, 4)?;
                let p = wide(f, 12)?;
                if (size != LARGE && size != s) || (packed != LARGE && packed != p) {
                    return Err(InvalidData.into());
                }
                size = s;
                packed = p;
            }
            Ok(())
        })?;
        if !has_zip64 && (packed == LARGE || size == LARGE) {
            return Err(InvalidData.into());
        }
        let matches = |a, b| a == b || (descriptor && a == 0);
        if !matches(size, r.size)
            || !matches(packed, r.packed)
            || !matches(long(&local, 14)? as u64, r.crc() as u64)
        {
            return Err(InvalidData.into());
        }
        if descriptor {
            let gap = end - data_end;
            let n = if has_zip64 || r.size >= LARGE || r.packed >= LARGE {
                20
            } else {
                12
            };
            if gap != n && gap != n + 4 {
                return Err(InvalidData.into());
            }
            file.seek(SeekFrom::Start(data_end))?;
            let mut desc = [0; 24];
            file.read_exact(&mut desc[..gap as usize])?;
            let i = if gap == n {
                0
            } else {
                if !desc.starts_with(b"PK\x07\x08") {
                    return Err(InvalidData.into());
                }
                4
            };
            let lengths = if n == 20 {
                (wide(&desc, i + 4)?, wide(&desc, i + 12)?)
            } else {
                (long(&desc, i + 4)? as u64, long(&desc, i + 8)? as u64)
            };
            if long(&desc, i)? != r.crc() || lengths != (r.packed, r.size) {
                return Err(InvalidData.into());
            }
        } else if data_end != end {
            return Err(Unsupported.into());
        }
        Ok(Self {
            record: r,
            local,
            start,
            end,
        })
    }

    pub fn rename(&mut self, name: &str) -> io::Result<()> {
        if self.record.label(true)? == name {
            return Ok(());
        }
        let at = 30 + self.record.name.len();
        let extra = without(&self.local[at..], 0x7075)?;
        self.local.truncate(30);
        self.local.extend(name.as_bytes());
        self.local.extend(&extra);
        let r = &mut self.record;
        r.name = name.as_bytes().to_vec();
        r.extra = without(&r.extra, 0x7075)?;
        let flags = r.flags() | 0x800;
        put16(&mut r.head, 8, flags);
        put16(&mut self.local, 6, flags);
        put16(&mut self.local, 26, length(name.len())?);
        put16(&mut self.local, 28, length(extra.len())?);
        Ok(())
    }
}

fn without(data: &[u8], skip: u16) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    fields(data, |id, field| {
        if id != skip {
            out.extend_from_slice(field)
        }
        Ok(())
    })?;
    Ok(out)
}

/// 重建与尺寸,偏移有关的字段. 其余扩展和注释按各自原始字节写回
pub(super) fn append(mut r: Record, offset: u64, out: &mut Vec<u8>) -> io::Result<()> {
    let mut extra = without(&r.extra, 1)?;
    let mut values = Vec::<u8>::new();
    for (pos, value) in [(24, r.size), (20, r.packed), (42, offset)] {
        if value >= LARGE || long(&r.head, pos)? == u32::MAX {
            values.extend(value.to_le_bytes());
            put32(&mut r.head, pos, u32::MAX);
        } else {
            put32(&mut r.head, pos, value as u32);
        }
    }
    if !values.is_empty() {
        extra.extend(1u16.to_le_bytes());
        extra.extend(length(values.len())?.to_le_bytes());
        extra.extend(values);
        let version = word(&r.head, 6)?.max(45);
        put16(&mut r.head, 6, version);
    }
    put16(&mut r.head, 34, 0);
    put16(&mut r.head, 28, length(r.name.len())?);
    put16(&mut r.head, 30, length(extra.len())?);
    put16(&mut r.head, 32, length(r.comment.len())?);
    if out.len() + 46 + r.name.len() + extra.len() + r.comment.len() > MAX_HEADERS {
        return Err(FileTooLarge.into());
    }
    out.extend(r.head);
    out.extend(r.name);
    out.extend(extra);
    out.extend(r.comment);
    Ok(())
}

// 新文件预留 ZIP64 大小字段后再压缩, 允许不可压缩内容跨过 4 GiB
pub(super) fn added(
    name: &str,
    size: u64,
    packed: u64,
    crc: u32,
    original: Option<&Entry>,
    modified: std::time::SystemTime,
) -> io::Result<(Vec<u8>, Record)> {
    let wide = size >= LARGE - (LARGE / 16);
    if !wide && packed >= LARGE {
        return Err(FileTooLarge.into());
    }
    let mut head = original.map_or([0; 46], |e| e.record.head);
    let mut extra = Vec::new();
    let mut central = Vec::new();
    let mut comment = Vec::new();
    let mut raw = name.as_bytes();
    let flags = if let Some(e) = original {
        // 替换内容沿用原条目的名称, 属性, 时间和注释, 重新生成和压缩有关的字段
        raw = &e.record.name;
        extra = without(&e.local[30 + raw.len()..], 1)?;
        central = without(&e.record.extra, 1)?;
        comment = e.record.comment.clone();
        e.record.flags() & 0x800
    } else {
        use chrono::{Datelike, Timelike};
        let time: chrono::DateTime<chrono::Local> = modified.into();
        let date = if (1980..=2107).contains(&time.year()) {
            ((time.year() as u16 - 1980) << 9) | ((time.month() as u16) << 5) | time.day() as u16
        } else {
            0x21
        };
        put16(
            &mut head,
            12,
            ((time.hour() as u16) << 11)
                | ((time.minute() as u16) << 5)
                | ((time.second() / 2) as u16),
        );
        put16(&mut head, 14, date);
        put16(&mut head, 4, 45);
        0x800
    };
    head[..4].copy_from_slice(b"PK\x01\x02");
    put16(&mut head, 6, if wide { 45 } else { 20 });
    put16(&mut head, 8, flags);
    if name.ends_with('/') {
        if size != 0 || packed != 0 || original.is_some() {
            return Err(InvalidData.into());
        }
        put16(&mut head, 10, 0);
        put32(&mut head, 38, 0x10);
    } else {
        put16(&mut head, 10, 8);
    }
    put32(&mut head, 16, crc);
    put32(&mut head, 20, if wide { u32::MAX } else { packed as u32 });
    put32(&mut head, 24, if wide { u32::MAX } else { size as u32 });
    put16(&mut head, 28, length(raw.len())?);
    put16(
        &mut head,
        30,
        length(extra.len() + if wide { 20 } else { 0 })?,
    );
    let mut local = b"PK\x03\x04".to_vec();
    local.extend_from_slice(&head[6..32]);
    local.extend_from_slice(raw);
    local.extend(extra);
    if wide {
        local.extend([1, 0, 16, 0]);
        local.extend(size.to_le_bytes());
        local.extend(packed.to_le_bytes());
    }
    Ok((
        local,
        Record {
            head,
            name: raw.to_vec(),
            extra: central,
            comment,
            size,
            packed,
            offset: 0,
        },
    ))
}
