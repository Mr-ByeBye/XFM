//! 只读查看任意本地文件. 分页或查找时重新检查文件状态, 不常驻持有文件句柄
use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};
use xfm_platform::{FileStamp, Platform};

pub const STRIDE: usize = 16;
pub const PAGE: u64 = 4096;
pub enum Request {
    Offset(u64),
    Find { from: u64, bytes: Vec<u8> },
}
pub struct Page {
    pub stamp: FileStamp,
    pub start: u64,
    pub data: Vec<u8>,
    pub cursor: u64,
    pub count: usize,
}
pub fn offset(value: &str) -> Option<u64> {
    let s = value.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        s.parse().ok()
    }
}
pub fn pattern(value: &str) -> Option<Vec<u8>> {
    let s = value.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    let chars = s
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect::<Vec<_>>();
    if !(2..=512).contains(&chars.len())
        || !chars.len().is_multiple_of(2)
        || !chars.iter().all(u8::is_ascii_hexdigit)
    {
        return None;
    }
    chars
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}
fn find(
    f: &mut (impl Read + Seek),
    len: u64,
    start: u64,
    pat: &[u8],
    cancel: &impl Fn() -> bool,
) -> io::Result<Option<u64>> {
    if pat.is_empty() || pat.len() > 256 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // KMP 保留跨读取块的前缀, 不让长串重复字节拖垮搜索
    let mut skip = vec![0; pat.len()];
    let mut k = 0;
    for i in 1..pat.len() {
        while k > 0 && pat[k] != pat[i] {
            k = skip[k - 1];
        }
        k += usize::from(pat[k] == pat[i]);
        skip[i] = k;
    }
    let start = start.min(len);
    let mut buf = [0; 65536];
    for (mut at, end) in [
        (start, len),
        (0, (start.saturating_add(pat.len() as u64 - 1)).min(len)),
    ] {
        if at >= end {
            continue;
        }
        f.seek(SeekFrom::Start(at))?;
        let mut k = 0;
        while at < end {
            if cancel() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = (end - at).min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..n])?;
            for (i, &value) in buf[..n].iter().enumerate() {
                while k > 0 && pat[k] != value {
                    k = skip[k - 1];
                }
                k += usize::from(pat[k] == value);
                if k == pat.len() {
                    return Ok(Some(at + i as u64 + 1 - pat.len() as u64));
                }
            }
            at += n as u64;
        }
    }
    Ok(None)
}
pub fn load(
    platform: &dyn Platform,
    path: &Path,
    expected: Option<FileStamp>,
    request: Request,
    cancel: impl Fn() -> bool,
) -> io::Result<Option<Page>> {
    let (mut f, stamp) = xfm_filesystem::preview::local_text(platform, path)?;
    let result = read_page(&mut f, stamp, expected, request, &cancel)?;
    let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    if cancel() || ops.inspect_open_file(&f)?.stamp != stamp || ops.inspect(path)?.stamp != stamp {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(result)
}
pub fn load_child(
    platform: &dyn Platform,
    album: &crate::album::Album,
    index: usize,
    expected: Option<FileStamp>,
    request: Request,
    cancel: impl Fn() -> bool,
) -> io::Result<Option<Page>> {
    if album.remote {
        return Err(io::ErrorKind::Unsupported.into());
    }
    album
        .read_child(
            platform,
            index,
            crate::font::LIMIT as u64,
            &cancel,
            |file, stamp| Some(read_page(file, stamp, expected, request, &cancel)),
        )
        .ok_or(io::ErrorKind::InvalidData)?
}
fn read_page(
    f: &mut std::fs::File,
    stamp: FileStamp,
    expected: Option<FileStamp>,
    request: Request,
    cancel: impl Fn() -> bool,
) -> io::Result<Option<Page>> {
    if expected.is_some_and(|s| s != stamp) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let (cursor, count) = match request {
        Request::Offset(at) if at == 0 || at < stamp.bytes => (Some(at), 1),
        Request::Offset(_) => return Err(io::ErrorKind::InvalidInput.into()),
        Request::Find { from, bytes } => {
            (find(f, stamp.bytes, from, &bytes, &cancel)?, bytes.len())
        }
    };
    let result = if let Some(cursor) = cursor {
        let start = cursor / PAGE * PAGE;
        let span = PAGE.max(cursor - start + count as u64);
        let mut data = vec![0; span.min(stamp.bytes - start) as usize];
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut data)?;
        Some(Page {
            stamp,
            start,
            data,
            cursor,
            count,
        })
    } else {
        None
    };
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_patterns_and_offsets() {
        assert_eq!(pattern("0xAB cd 20"), Some(vec![0xab, 0xcd, 32]));
        for input in ["", "1", "fg", "43 1"] {
            assert!(pattern(input).is_none())
        }
        assert_eq!(offset("0x100000001"), Some(4294967297));
        assert_eq!(offset("1234"), Some(1234));
        assert!(offset("-1").is_none());
    }
    #[test]
    fn finds_across_blocks_and_wraps() {
        let mut bytes = vec![0x55; 131072];
        bytes[65534..65538].copy_from_slice(&[1, 2, 3, 4]);
        let len = bytes.len() as u64;
        let mut f = io::Cursor::new(bytes);
        for from in [0, 65535, 70000] {
            assert_eq!(
                find(&mut f, len, from, &[1, 2, 3, 4], &|| false).unwrap(),
                Some(65534)
            );
        }
        assert!(find(&mut f, len, 0, &[1, 2, 3], &|| true).is_err());
        assert!(
            find(&mut f, len, 0, &[4, 3, 2], &|| false)
                .unwrap()
                .is_none()
        );
    }
}
