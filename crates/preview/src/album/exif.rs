//! 只跟踪 TIFF 的主 IFD,Exif IFD 和缩略图 IFD 这三张表.
//! 所有偏移均相对当前 EXIF 块, 不跟踪厂商私有数据或多级指针.
use super::{Bitmap, MAX_EDGE};
use image::{
    DynamicImage, ImageDecoder, codecs::jpeg::JpegDecoder, imageops::FilterType,
    metadata::Orientation,
};
use std::io::Cursor;

pub(super) struct Incomplete;

/// 仅解析扫描数据前的 JPEG 标记. 不在压缩像素或 XMP 字段中搜索 EXIF 签名.
/// Incomplete 表示前缀不足, 可在总预算内重试.
pub(super) fn jpeg(data: &[u8]) -> Result<Option<&[u8]>, Incomplete> {
    let Some(mut rest) = data.strip_prefix(b"\xff\xd8") else {
        return Ok(None);
    };
    for _ in 0..512 {
        if rest.first().ok_or(Incomplete)? != &0xff {
            break;
        }
        while let Some(tail) = rest.strip_prefix(&[0xff]) {
            rest = tail;
        }
        let (&marker, block) = rest.split_first().ok_or(Incomplete)?;
        match marker {
            0x00 | 0xd8..=0xda => break,
            0x01 | 0xd0..=0xd7 => {
                rest = block;
                continue;
            }
            _ => {}
        }
        let Some(&[hi, lo]) = block.get(..2) else {
            return Err(Incomplete);
        };
        let len = u16::from_be_bytes([hi, lo]) as usize;
        if len < 2 {
            break;
        }
        let payload = block.get(2..len).ok_or(Incomplete)?;
        if marker == 0xe1
            && let Some(tiff) = payload.strip_prefix(b"Exif\0\0")
        {
            return Ok(Some(tiff));
        }
        rest = &block[len..];
    }
    Ok(None)
}

#[derive(Clone, Copy)]
struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn word(self, bytes: &[u8]) -> Option<u16> {
        let b = bytes.get(..2)?.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn long(self, bytes: &[u8]) -> Option<u32> {
        let b = bytes.get(..4)?.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    fn directory(self, offset: u32) -> Option<Ifd<'a>> {
        if offset < 8 {
            return None;
        }
        let at = self.data.get(offset as usize..)?;
        let count = usize::from(self.word(at)?);
        if count > 1024 {
            return None;
        }
        let end = 2 + count * 12;
        Some(Ifd {
            file: self,
            fields: at.get(2..end)?,
            next: self.long(&at[end..]),
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Ifd<'a> {
    file: Tiff<'a>,
    fields: &'a [u8],
    next: Option<u32>,
}

impl<'a> Ifd<'a> {
    pub(super) fn root(data: &'a [u8]) -> Option<Self> {
        let little = match data.get(..4)? {
            b"II\x2a\0" => true,
            b"MM\0\x2a" => false,
            _ => return None,
        };
        let file = Tiff { data, little };
        file.directory(file.long(&data[4..])?)
    }

    pub(super) fn photo(self) -> Option<Self> {
        self.file.directory(self.uint(0x8769)?)
    }

    fn entry(self, tag: u16) -> Option<&'a [u8]> {
        self.fields
            .as_chunks::<12>()
            .0
            .iter()
            .map(|e| e.as_slice())
            .find(|e| self.file.word(e) == Some(tag))
    }

    // 只接受短文本和本模块使用的几个标量. 不按文件中声明的个数分配缓冲区.
    fn value(self, tag: u16) -> Option<(u16, &'a [u8])> {
        let entry = self.entry(tag)?;
        let kind = self.file.word(&entry[2..])?;
        let count = self.file.long(&entry[4..])?;
        let len = match (kind, count) {
            (2 | 129, 1..=256) => count as usize,
            (3, 1) => 2,
            (4, 1) => 4,
            (5 | 10, 1) => 8,
            _ => return None,
        };
        let field = &entry[8..];
        let bytes = if len <= 4 {
            field
        } else {
            let offset = self.file.long(field)?;
            if offset < 8 {
                return None;
            }
            self.file.data.get(offset as usize..)?
        };
        Some((kind, bytes.get(..len)?))
    }

    pub(super) fn uint(self, tag: u16) -> Option<u32> {
        match self.value(tag)? {
            (3, data) => self.file.word(data).map(u32::from),
            (4, data) => self.file.long(data),
            _ => None,
        }
    }

    pub(super) fn number(self, tag: u16) -> Option<f64> {
        let (kind, bytes) = self.value(tag)?;
        if !matches!(kind, 5 | 10) {
            return None;
        }
        let cast = |v: u32| {
            if kind == 10 {
                f64::from(v as i32)
            } else {
                f64::from(v)
            }
        };
        let denominator = cast(self.file.long(&bytes[4..])?);
        if denominator == 0.0 {
            return None;
        }
        Some(cast(self.file.long(bytes)?) / denominator)
    }

    pub(super) fn text(self, tag: u16) -> Option<&'a str> {
        let (2 | 129, data) = self.value(tag)? else {
            return None;
        };
        let bytes = data.split(|b| *b == 0).next()?;
        let text = std::str::from_utf8(bytes).ok()?.trim();
        if text.is_empty()
            || text.chars().any(|c| {
                c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return None;
        }
        Some(text)
    }

    fn small_image(self, orientation: Orientation) -> Option<(&'a [u8], Orientation)> {
        let small = self.file.directory(self.next?)?;
        if small.entry(0x103).is_some() && small.uint(0x103) != Some(6) {
            return None;
        }
        let offset = small.uint(0x201)? as usize;
        let len = small.uint(0x202)? as usize;
        let jpeg = self.file.data.get(offset..)?.get(..len)?;
        if !jpeg.starts_with(b"\xff\xd8") || !jpeg.ends_with(b"\xff\xd9") {
            return None;
        }
        // 有些相机会预先旋转小图并写入独立方向, 缺失时继承原图方向.
        let orientation = if small.entry(0x112).is_some() {
            Orientation::from_exif(small.uint(0x112)?.try_into().ok()?)?
        } else {
            orientation
        };
        Some((jpeg, orientation))
    }
}

pub(crate) fn displayed((w, h): (u32, u32), orientation: Orientation) -> (u32, u32) {
    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (h, w),
        _ => (w, h),
    }
}

pub(super) fn thumbnail(
    prefix: &[u8],
    source: (u32, u32),
    orientation: Orientation,
    edge: u32,
    draft: bool,
    cancel: &impl Fn() -> bool,
) -> Option<Bitmap> {
    let directory = Ifd::root(jpeg(prefix).ok()??)?;
    let (data, rotation) = directory.small_image(orientation)?;
    if cancel() {
        return None;
    }
    let decoder = JpegDecoder::new(Cursor::new(data)).ok()?;
    let (w, h) = displayed(decoder.dimensions(), rotation);
    let (sw, sh) = displayed(source, orientation);
    let required = if draft {
        edge.div_ceil(4).max(96).min(edge)
    } else {
        edge
    };
    let a = u64::from(w) * u64::from(sh);
    let b = u64::from(h) * u64::from(sw);
    // 丢弃裁切/补边导致的比例差异, 给相机的整像素舍入留 2% 余量.
    // JPEG 尺寸在解码前单独校验, 防止很短的内嵌数据解压出巨幅图像.
    if w.min(h) == 0
        || w.max(h) > MAX_EDGE
        || w.max(h) < required
        || w > sw
        || h > sh
        || a.abs_diff(b) * 50 > a.max(b)
        || cancel()
    {
        return None;
    }
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if cancel() {
        return None;
    }
    image.apply_orientation(rotation);
    if w.max(h) > edge {
        image = image.resize(edge, edge, FilterType::Triangle);
    }
    let mut pixels = image.into_rgba8();
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    (!cancel()).then_some((pixels, (sw, sh)))
}
