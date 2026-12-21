//! 只提取照片面板实际使用的字段. 不解析 GPS,序列号或 MakerNote.
use super::{
    BLOCK, MIB,
    exif::{self, Ifd},
    read_to,
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhotoInfo {
    pub taken: Option<String>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub exposure: Option<String>,
    pub aperture: Option<String>,
    pub iso: Option<String>,
    pub focal_length: Option<String>,
    pub orientation: Option<u8>,
}

/// 从调用者已核验的句柄读取. JPEG 和 TIFF 最多看前 1 MiB.
/// WebP 的 EXIF 常在压缩像素之后, 沿容器的块边界跳过像素.
pub fn read_photo_info(file: &mut File, cancel: impl Fn() -> bool) -> Option<PhotoInfo> {
    if cancel() {
        return None;
    }
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    file.rewind().ok()?;
    let mut prefix = Vec::new();
    read_to(file, &mut prefix, len.min(BLOCK), &cancel)?;
    if cancel() {
        return None;
    }
    from_prefix(file, len, &mut prefix, cancel)
}

pub(super) fn from_prefix(
    file: &mut File,
    len: usize,
    prefix: &mut Vec<u8>,
    cancel: impl Fn() -> bool,
) -> Option<PhotoInfo> {
    let info = if prefix.starts_with(b"\xff\xd8") {
        let tiff = match exif::jpeg(prefix) {
            Ok(tiff) => tiff?,
            Err(_) if len > BLOCK => {
                read_to(file, prefix, len.min(MIB), &cancel)?;
                exif::jpeg(prefix).ok()??
            }
            _ => return None,
        };
        parse(tiff)?
    } else if prefix.starts_with(b"II\x2a\0") || prefix.starts_with(b"MM\0\x2a") {
        read_to(file, prefix, len.min(MIB), &cancel)?;
        parse(prefix)?
    } else {
        chunks(file, len, prefix, &cancel)?
    };
    (!cancel()).then_some(info)
}

fn chunks(
    file: &mut File,
    len: usize,
    prefix: &[u8],
    cancel: &impl Fn() -> bool,
) -> Option<PhotoInfo> {
    let png = prefix.starts_with(b"\x89PNG\r\n\x1a\n");
    let (mut offset, end): (usize, usize) = if png {
        (8, len)
    } else {
        if !prefix.starts_with(b"RIFF") || prefix.get(8..12)? != b"WEBP" {
            return None;
        }
        let size = u32::from_le_bytes(prefix.get(4..8)?.try_into().ok()?) as usize;
        (12, len.min(size.checked_add(8)?))
    };
    // 限制损坏文件以及大量细碎 IDAT 块产生的远端往返次数.
    for _ in 0..64 {
        let start = offset.checked_add(8)?;
        if start > end || cancel() {
            return None;
        }
        let mut header = [0; 8];
        if let Some(data) = prefix.get(offset..start) {
            header.copy_from_slice(data);
        } else {
            file.seek(SeekFrom::Start(offset as u64)).ok()?;
            file.read_exact(&mut header).ok()?;
        }
        let (size, found) = if png {
            if &header[4..] == b"IEND" {
                return None;
            }
            (
                u32::from_be_bytes(header[..4].try_into().ok()?),
                &header[4..] == b"eXIf",
            )
        } else {
            (
                u32::from_le_bytes(header[4..].try_into().ok()?),
                &header[..4] == b"EXIF",
            )
        };
        let size = size as usize;
        let stop = start.checked_add(size)?;
        offset = stop.checked_add(if png { 4 } else { size % 2 })?;
        if offset > end {
            return None;
        }
        if found {
            if size > MIB {
                return None;
            }
            let mut data = Vec::new();
            let bytes = if let Some(bytes) = prefix.get(start..stop) {
                bytes
            } else {
                file.seek(SeekFrom::Start(start as u64)).ok()?;
                read_to(file, &mut data, size, cancel)?;
                &data
            };
            return parse(bytes.strip_prefix(b"Exif\0\0").unwrap_or(bytes));
        }
    }
    None
}

fn model(make: Option<&str>, name: Option<&str>) -> Option<String> {
    match (make, name) {
        (Some(make), Some(name))
            if !name
                .get(..make.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(make)) =>
        {
            Some(format!("{make} {name}"))
        }
        _ => name.or(make).map(str::to_owned),
    }
}

fn timestamp(value: &str, offset: Option<&str>) -> Option<String> {
    // DateTimeOriginal 是相机当地时间, 不按运行 XFM 的电脑所在时区二次换算.
    let b = value.as_bytes();
    if b.len() != 19
        || b[4] != b':'
        || b[7] != b':'
        || b[10] != b' '
        || b[13] != b':'
        || b[16] != b':'
        || !value.is_ascii()
    {
        return None;
    }
    let digits = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let year = digits(&value[..4])?;
    let month = digits(&value[5..7])?;
    let day = digits(&value[8..10])?;
    let days = match month {
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if year == 0
        || day == 0
        || day > days
        || digits(&value[11..13])? > 23
        || digits(&value[14..16])? > 59
        || digits(&value[17..])? > 59
    {
        return None;
    }
    let mut text = value.replacen(':', "-", 2);
    if let Some(zone) = offset
        && zone.is_ascii()
        && zone.len() == 6
        && zone.starts_with(['+', '-'])
        && zone.as_bytes()[3] == b':'
        && digits(&zone[1..3]).is_some_and(|v| v <= 23)
        && digits(&zone[4..]).is_some_and(|v| v <= 59)
    {
        text.push(' ');
        text.push_str(zone);
    }
    Some(text)
}

fn decimal(n: f64) -> String {
    format!("{n:.3}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn exposure(seconds: f64) -> Option<String> {
    if !(0.0000001..=86400.).contains(&seconds) {
        return None;
    }
    let denominator = seconds.recip();
    if seconds <= 0.5 && (seconds < 0.01 || (denominator - denominator.round()).abs() < 0.01) {
        Some(format!("1/{denominator:.0} s"))
    } else {
        Some(format!("{} s", decimal(seconds)))
    }
}

fn parse(bytes: &[u8]) -> Option<PhotoInfo> {
    let main = Ifd::root(bytes)?;
    let photo = main.photo().unwrap_or(main);
    let iso = photo
        .uint(0x8827)
        .filter(|v| *v != 0 && *v != 65535)
        .or_else(|| {
            [0x8833, 0x8832, 0x8831]
                .into_iter()
                .find_map(|tag| photo.uint(tag).filter(|v| *v > 0))
        });
    // 无直接测量值时由 APEX 快门和光圈值还原. 空项不使用文件时间或等效焦距填补.
    let seconds = photo
        .number(0x829a)
        .filter(|v| *v > 0.)
        .or_else(|| photo.number(0x9201).map(|s| (-s).exp2()));
    let aperture = photo
        .number(0x829d)
        .filter(|v| *v > 0.)
        .or_else(|| photo.number(0x9202).map(|a| (a / 2.).exp2()));
    let info = PhotoInfo {
        taken: photo
            .text(0x9003)
            .and_then(|d| timestamp(d, photo.text(0x9011))),
        camera: model(main.text(0x10f), main.text(0x110)),
        lens: model(photo.text(0xa433), photo.text(0xa434)),
        exposure: seconds.and_then(exposure),
        aperture: aperture
            .filter(|f| (0.1..=1024.).contains(f))
            .map(|f| format!("f/{}", decimal(f))),
        iso: iso.map(|v| v.to_string()),
        focal_length: photo
            .number(0x920a)
            .filter(|f| (0.001..=1_000_000.).contains(f))
            .map(|f| format!("{} mm", decimal(f))),
        orientation: main
            .uint(0x112)
            .filter(|v| (1..=8).contains(v))
            .map(|v| v as u8),
    };
    (info != PhotoInfo::default()).then_some(info)
}
