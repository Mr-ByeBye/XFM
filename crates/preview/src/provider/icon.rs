//! ICO 目录中的每一项都是独立图像. 只解码选中的那一项, 不从单张大图缩放出其它尺寸.
use super::*;

struct Frame<'a> {
    entry: &'a [u8],
    bytes: &'a [u8],
    source: (u32, u32),
    png: bool,
}

fn le32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

impl<'a> Frame<'a> {
    fn parse(entry: &'a [u8], data: &'a [u8], start: usize) -> Option<Self> {
        let len = le32(&entry[8..])? as usize;
        let offset = le32(&entry[12..])? as usize;
        if offset < start {
            return None;
        }
        let bytes = data.get(offset..offset.checked_add(len)?)?;
        let png = bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        let (w, h) = if png {
            let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
            let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
            (width, height)
        } else {
            // ICO 中 DIB 的高度还包括 AND 遮罩. 先校验头部, 避免信任目录中伪造的尺寸.
            let header = le32(bytes)? as usize;
            if header > bytes.len() {
                return None;
            }
            let (width, double) = match header {
                12 => (
                    u32::from(u16::from_le_bytes([bytes[4], bytes[5]])),
                    u32::from(u16::from_le_bytes([bytes[6], bytes[7]])),
                ),
                40 | 52 | 56 | 64 | 108 | 124 => (
                    le32(&bytes[4..])?,
                    i32::from_le_bytes(bytes[8..12].try_into().ok()?).unsigned_abs(),
                ),
                _ => return None,
            };
            if !double.is_multiple_of(2) {
                return None;
            }
            (width, double / 2)
        };
        // 目录中的 0 通常代表 256. 对带超大 PNG 的 ICO, 使用经校验的真实像素尺寸.
        let encoded = |side: u32| if side >= 256 { 0 } else { side as u8 };
        if !pixels_ok(w, h, 4_194_304) || entry[0] != encoded(w) || entry[1] != encoded(h) {
            return None;
        }
        Some(Self {
            entry,
            bytes,
            source: (w, h),
            png,
        })
    }

    fn edge(&self) -> u32 {
        self.source.0.max(self.source.1)
    }

    fn pixels(&self) -> Option<RgbaImage> {
        // 普通 PNG 可直接解码. 位图交给 ICO 解码器读取透明遮罩, 使用只有一项的目录,
        // 使其不能自行挑选另一尺寸, 也不会越过本项末尾读取相邻图像.
        let mut single;
        let (bytes, format) = if self.png {
            (self.bytes, ImageFormat::Png)
        } else {
            single = Vec::with_capacity(22 + self.bytes.len());
            single.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
            single.extend_from_slice(&self.entry[..12]);
            single.extend_from_slice(&22_u32.to_le_bytes());
            single.extend_from_slice(self.bytes);
            (single.as_slice(), ImageFormat::Ico)
        };
        let decoder = still_decoder(bytes, format).ok()?;
        if decoder.dimensions() != self.source || decoder.total_bytes() > 32 * 1024 * 1024 {
            return None;
        }
        Some(bgra(DynamicImage::from_decoder(decoder).ok()?.into_rgba8()))
    }
}

fn frames(data: &[u8]) -> Option<Vec<Frame<'_>>> {
    let header = data.get(..6)?;
    if header[..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([header[4], header[5]]));
    let start = 6 + 16 * count;
    let mut frames: Vec<_> = data
        .get(6..start)?
        .as_chunks::<16>()
        .0
        .iter()
        .filter_map(|entry| Frame::parse(entry, data, start))
        .collect();
    frames.sort_unstable_by_key(|f| {
        (
            f.edge(),
            f.source.0 * f.source.1,
            u16::from_le_bytes([f.entry[6], f.entry[7]]),
        )
    });
    Some(frames)
}

/// 瀑布流取足够清晰的最小图层, 沿用单图校验和损坏回退逻辑.
pub fn exact(data: &[u8], edge: u32) -> Option<RgbaImage> {
    frames(data)?
        .iter()
        .rev()
        .filter(|f| f.edge() == edge)
        .take(8)
        .find_map(Frame::pixels)
}
pub(crate) fn thumbnail(data: &[u8], edge: u32, cancel: impl Fn() -> bool) -> Option<Bitmap> {
    let frames = frames(data)?;
    let preferred = frames
        .iter()
        .find(|f| f.edge() >= edge)
        .map_or(u32::MAX, Frame::edge);
    let high_first = frames.iter().rev();
    for frame in high_first
        .clone()
        .filter(|f| f.edge() <= preferred)
        .chain(high_first.filter(|f| f.edge() > preferred))
        .take(8)
    {
        if cancel() {
            return None;
        }
        let Some(mut pixels) = frame.pixels() else {
            continue;
        };
        if frame.edge() > edge {
            pixels = DynamicImage::ImageRgba8(pixels)
                .resize(edge, edge, image::imageops::FilterType::Triangle)
                .into_rgba8();
        }
        return Some((pixels, frame.source));
    }
    None
}

impl<I: Clone + Send + 'static> Request<I> {
    pub(super) fn icon(
        &self,
        data: &[u8],
        cache: Option<&Mutex<Cache<I>>>,
    ) -> Result<(), &'static str> {
        let frames = frames(data).ok_or(DECODE_ERROR)?;
        let mut sizes: Vec<_> = frames.iter().map(Frame::edge).collect();
        sizes.dedup();
        // 同一尺寸可能有多个色深. 优先高色深, 损坏时允许有限次数的回退.
        for frame in frames
            .iter()
            .rev()
            .filter(|f| self.icon_size == 0 || self.icon_size == f.edge())
            .take(8)
        {
            if self.out.is_closed() {
                return Err(READ_ERROR);
            }
            let key = Key::image(cache.is_some(), "ico-frame", frame.edge(), frame.bytes);
            let image = if let Some(Payload::Image { frame, .. }) =
                cache.and_then(|c| lookup(c, key.as_ref()))
            {
                frame
            } else {
                let Some(pixels) = frame.pixels() else {
                    continue;
                };
                if self.out.is_closed() {
                    return Err(READ_ERROR);
                }
                let bytes = pixels.as_raw().capacity();
                let image = (self.render)(pixels);
                if let (Some(cache), Some(key)) = (cache, key)
                    && let Ok(mut cache) = cache.lock()
                {
                    cache.insert(
                        key,
                        Payload::Image {
                            frame: image.clone(),
                            source: frame.source,
                            bytes,
                        },
                    );
                }
                image
            };
            return self
                .out
                .send_blocking(Output::Icon {
                    image,
                    source: frame.source,
                    sizes,
                })
                .map_err(|_| READ_ERROR);
        }
        Err(DECODE_ERROR)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{MemoryOnly, entry};
    use super::*;
    use image::{
        ExtendedColorType,
        codecs::ico::{IcoEncoder, IcoFrame},
    };

    fn sample() -> Vec<u8> {
        let png = |edge: u32, color: [u8; 4]| {
            IcoFrame::as_png(
                &color.repeat((edge * edge) as usize),
                edge,
                edge,
                ExtendedColorType::Rgba8,
            )
            .unwrap()
        };
        let mut bytes = Vec::new();
        IcoEncoder::new(&mut bytes)
            .encode_images(&[
                png(48, [0, 255, 0, 255]),
                png(16, [255, 0, 0, 255]),
                png(256, [0, 0, 255, 128]),
                png(48, [0, 255, 0, 255]),
            ])
            .unwrap();
        bytes
    }

    #[test]
    fn exact_export_keeps_selected_size_and_alpha() {
        let bytes = sample();
        assert!(exact(&bytes, 32).is_none());
        let img = exact(&bytes, 256).unwrap();
        assert_eq!(img.dimensions(), (256, 256));
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 128]);
        assert_eq!(exact(&bytes, 16).unwrap().dimensions(), (16, 16));
    }
    #[test]
    fn ico_reports_distinct_real_sizes_and_loads_the_chosen_pixels() {
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        let source = StationSource::Clipboard(sample().into());
        for (size, actual, bgra) in [
            (0, 256, [255, 0, 0, 128]),
            (16, 16, [0, 0, 255, 255]),
            (48, 48, [0, 255, 0, 255]),
        ] {
            let output = if size == 0 {
                provider.request(entry("ICO"), 1024, Some(source.clone()), false)
            } else {
                provider.request_station_icon(entry("ico"), 1024, source.clone(), size)
            };
            let Output::Icon {
                image,
                source,
                sizes,
            } = output.recv_blocking().unwrap()
            else {
                panic!()
            };
            assert_eq!(sizes, [16, 48, 256]);
            assert_eq!(source, (actual, actual));
            assert_eq!(image.dimensions(), source);
            assert_eq!(image.get_pixel(0, 0).0, bgra);
        }
    }

    #[test]
    fn station_pane_keeps_the_selected_clipboard_icon_size() {
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        let source = StationSource::Clipboard(sample().into());
        let output = provider.request_station_pane(entry("ico"), 1024, source, 16, false);
        assert!(matches!(
            output.recv_blocking(),
            Ok(Output::Icon { source: (16, 16), sizes, .. }) if sizes == [16, 48, 256]
        ));
    }

    #[test]
    fn ico_ignores_invalid_offsets_and_mismatched_dimensions() {
        let mut data = sample();
        data[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        data[22] = 30;
        data[50..54].copy_from_slice(&6_u32.to_le_bytes());
        let only = frames(&data).unwrap();
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].source, (48, 48));
        for n in 0..70 {
            assert!(frames(&data[..n]).is_none());
        }
    }

    #[test]
    fn ico_dib_applies_transparency_mask_inside_selected_entry() {
        let mut bytes = vec![0; 40];
        bytes[..4].copy_from_slice(&40_u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&2_u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&4_u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&[1, 0, 32, 0]);
        bytes.extend_from_slice(&[10, 20, 30, 255].repeat(4));
        bytes.extend_from_slice(&[128, 0, 0, 0, 0, 0, 0, 0]);
        let dib = IcoFrame::with_encoded(bytes, 2, 2, ExtendedColorType::Rgba8).unwrap();
        let mut data = Vec::new();
        IcoEncoder::new(&mut data).encode_images(&[dib]).unwrap();
        let frame = frames(&data).unwrap().pop().unwrap();
        let pixels = frame.pixels().unwrap();
        assert_eq!(pixels.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(pixels.get_pixel(0, 1).0[3], 0);
    }
}
