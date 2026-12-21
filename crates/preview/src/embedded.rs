//! 仅读取文件内的发布预览, 不显影,不执行 PostScript, 也不打开外部资源.
use image::{ImageFormat, RgbaImage};
use std::io::{Read, Seek, SeekFrom};
use xfm_platform::Platform;

mod design;
mod raw;

const MIB: usize = 1024 * 1024;
const IMAGE: usize = 16 * MIB;
const RAW: &[&str] = &[
    "cr2", "cr3", "crw", "dng", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef",
    "rwl", "srw", "3fr", "erf", "mef", "mos", "mrw", "kdc", "dcr", "iiq", "x3f", "raw", "fff",
    "gpr",
];
pub fn supports(ext: &str) -> bool {
    RAW.iter()
        .chain(["psd", "psb", "ai", "epub"].iter())
        .any(|v| ext.eq_ignore_ascii_case(v))
}

// 解析器无权按输入中的长度无限分配, 读取预算覆盖重复引用及回退扫描.
struct Source<'a, R> {
    file: &'a mut R,
    len: usize,
    left: usize,
    cancel: &'a dyn Fn() -> bool,
}
impl<R: Read + Seek> Source<'_, R> {
    fn at(&mut self, off: usize, n: usize) -> Option<Vec<u8>> {
        if off.checked_add(n)? > self.len || n > self.left || (self.cancel)() {
            return None;
        }
        self.left -= n;
        self.file.seek(SeekFrom::Start(off as u64)).ok()?;
        let mut data = vec![0; n];
        for chunk in data.chunks_mut(65536) {
            if (self.cancel)() {
                return None;
            }
            self.file.read_exact(chunk).ok()?;
        }
        Some(data)
    }
}
fn be(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}
fn extract<R: Read + Seek>(
    f: &mut R,
    len: usize,
    ext: &str,
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    let mut input = Source {
        file: f,
        len,
        left: 64 * MIB,
        cancel,
    };
    match ext {
        "epub" => crate::package::cover(input.at(0, len)?, cancel),
        "psd" | "psb" => design::photoshop(&mut input),
        "ai" => design::illustrator(&mut input),
        _ if supports(ext) => raw::preview(&mut input),
        _ => None,
    }
}

pub(crate) fn decode(
    platform: &dyn Platform,
    file: &mut std::fs::File,
    len: usize,
    ext: &str,
    edge: u32,
    cancel: &dyn Fn() -> bool,
) -> Option<(RgbaImage, (u32, u32))> {
    let data = extract(file, len, ext, cancel)?;
    if data.len() > IMAGE || cancel() {
        return None;
    }
    let fmt = image::guess_format(&data).ok()?;
    if !matches!(
        fmt,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return None;
    }
    crate::provider::still(platform, &data, fmt, edge, 64_000_000, cancel).ok()
}

#[cfg(test)]
mod tests;
