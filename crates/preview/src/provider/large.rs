use super::{
    Bitmap, DECODE_ERROR, PIXEL_LIMIT, READ_ERROR, decode_error, limits, oriented, pixels_ok,
};
use image::{ImageDecoder, ImageFormat, codecs::png::PngDecoder, metadata::Orientation};
use std::{
    io::{Cursor, Read, Seek},
    path::Path,
};
use xfm_platform::{FileId, LargeImageFormat, Platform};

const HEADER_LIMIT: usize = 1024 * 1024;
const HEADER_ERROR: &str = "无法在前 1 MiB 内识别图片信息";
const FORMAT_ERROR: &str = "大图预览仅支持格式与扩展名一致的静态 JPEG, PNG 和 BMP";

pub(super) fn supported(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "jpe" | "png" | "bmp")
}

// JPEG 解码器会复制整个输入. 这里只用定长前缀解析尺寸和方向, 不解码原始像素
pub(crate) fn header(
    data: &[u8],
    ext: &str,
) -> Result<(LargeImageFormat, (u32, u32), Orientation), &'static str> {
    let format = image::guess_format(data).map_err(|_| FORMAT_ERROR)?;
    let kind = match (format, ext) {
        (ImageFormat::Jpeg, "jpg" | "jpeg" | "jpe") => LargeImageFormat::Jpeg,
        (ImageFormat::Png, "png") => LargeImageFormat::Png,
        (ImageFormat::Bmp, "bmp") => LargeImageFormat::Bmp,
        _ => return Err(FORMAT_ERROR),
    };
    let mut decoder: Box<dyn ImageDecoder + '_> = if format == ImageFormat::Png {
        let decoder = PngDecoder::with_limits(Cursor::new(data), limits()).map_err(decode_error)?;
        if decoder.is_apng().map_err(decode_error)? {
            return Err(xfm_core::tr("动画 PNG 预览上限为 32 MiB"));
        }
        Box::new(decoder)
    } else {
        Box::new(super::still_decoder(data, format)?)
    };
    let (width, height) = decoder.dimensions();
    if !pixels_ok(width, height, 100_000_000) {
        return Err(PIXEL_LIMIT);
    }
    let orientation = decoder.orientation().map_err(|_| HEADER_ERROR)?;
    Ok((kind, (width, height), orientation))
}

pub(super) fn jpeg_header(data: &[u8]) -> Option<((u32, u32), Orientation)> {
    let short = data.len().min(64 * 1024);
    let (_, size, orientation) = header(&data[..short], "jpg")
        .or_else(|err| {
            if short < data.len() {
                header(&data[..data.len().min(HEADER_LIMIT)], "jpg")
            } else {
                Err(err)
            }
        })
        .ok()?;
    Some((size, orientation))
}

pub(super) fn decode(
    platform: &dyn Platform,
    path: &Path,
    expected: Option<FileId>,
    ext: &str,
    choose_edge: impl FnOnce(&[u8], (u32, u32), Orientation) -> Option<u32>,
    cancel: impl Fn() -> bool,
) -> Result<Bitmap, &'static str> {
    xfm_filesystem::preview::large_image_checked(platform, path, expected, &cancel, |file| {
        let mut prefix = Vec::new();
        let (kind, dimensions, orientation) = if matches!(ext, "jpg" | "jpeg" | "jpe") {
            // 走此路径的文件至少 1 MiB. 常见 JPEG 只需读取前 64 KiB
            crate::album::header(file, &mut prefix, HEADER_LIMIT, ext, &cancel)
                .ok_or(READ_ERROR)??
        } else {
            prefix.resize(HEADER_LIMIT, 0);
            file.read_exact(&mut prefix).map_err(|_| READ_ERROR)?;
            header(&prefix, ext)?
        };
        file.rewind().map_err(|_| READ_ERROR)?;
        if cancel() {
            return Err(READ_ERROR);
        }
        let edge = choose_edge(&prefix, dimensions, orientation).ok_or(DECODE_ERROR)?;
        drop(prefix);
        // Windows 未缩放的普通 JPEG 仍走原像素解码器, 只为本来就要交给 WIC 缩放的照片省掉整文件副本
        if cfg!(windows)
            && matches!(kind, LargeImageFormat::Jpeg)
            && dimensions.0.max(dimensions.1) <= edge
            && file
                .metadata()
                .is_ok_and(|meta| meta.len() <= 32 * 1024 * 1024)
        {
            return Err(DECODE_ERROR);
        }
        if cancel() {
            return Err(READ_ERROR);
        }
        let image = platform
            .decode_large_preview(file, kind, edge)
            .ok_or(DECODE_ERROR)?;
        if cancel()
            || image.source != dimensions
            || image.width == 0
            || image.height == 0
            || image.width.max(image.height) > edge
        {
            return Err(READ_ERROR);
        }
        oriented(image, orientation).ok_or(DECODE_ERROR)
    })
    .map_err(|error| match error.kind() {
        std::io::ErrorKind::FileTooLarge => {
            xfm_core::tr("本地静态 JPEG, PNG 和 BMP 预览上限为 128 MiB")
        }
        std::io::ErrorKind::Unsupported => xfm_core::tr("此位置的图片预览上限为 32 MiB"),
        _ => READ_ERROR,
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;

    fn sample(format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(40, 20)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn headers_require_matching_content_and_honor_camera_rotation() {
        let png = sample(ImageFormat::Png);
        assert_eq!(header(&png, "png").unwrap().1, (40, 20));
        assert!(matches!(header(&png, "jpg"), Err(FORMAT_ERROR)));
        assert_eq!(
            header(&sample(ImageFormat::Bmp), "bmp").unwrap().1,
            (40, 20)
        );
        let bitmap = xfm_platform::PreviewBitmap {
            source: (40, 20),
            width: 2,
            height: 1,
            bgra: vec![0; 8],
        };
        let (rotated, original) = oriented(bitmap, Orientation::Rotate90).unwrap();
        assert_eq!((rotated.dimensions(), original), ((1, 2), (20, 40)));
    }

    #[test]
    fn exif_survives_prefix_only_reads_of_encoded_images() {
        use image::{
            ExtendedColorType, ImageEncoder,
            codecs::{jpeg::JpegEncoder, png::PngEncoder},
        };
        // 用高熵像素产生实际编码数据, 不在文件尾补零模拟大图
        let (width, height) = if cfg!(debug_assertions) {
            (1024, 512)
        } else {
            (4096, 3072)
        };
        let mut state = 3u32;
        let pixels = (0..width * height * 3)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect::<Vec<_>>();
        let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        for ext in ["jpeg", "png"] {
            let mut bytes = Vec::new();
            if ext == "jpeg" {
                let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 100);
                encoder.set_exif_metadata(exif.to_vec()).unwrap();
                encoder
                    .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
                    .unwrap();
            } else {
                let mut encoder = PngEncoder::new(&mut bytes);
                encoder.set_exif_metadata(exif.to_vec()).unwrap();
                encoder
                    .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
                    .unwrap();
            }
            println!("{ext}: {} bytes", bytes.len());
            assert!(
                bytes.len()
                    > if cfg!(debug_assertions) {
                        HEADER_LIMIT
                    } else {
                        32 * 1024 * 1024
                    }
            );
            let (_, dimensions, rotation) = header(&bytes[..HEADER_LIMIT], ext).unwrap();
            assert_eq!(dimensions, (width, height));
            assert_eq!(rotation, Orientation::Rotate90);
        }
    }

    #[test]
    fn oversized_source_stops_at_the_header() {
        let mut bmp = sample(ImageFormat::Bmp);
        bmp[18..22].copy_from_slice(&12000u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&12000u32.to_le_bytes());
        assert!(matches!(header(&bmp, "bmp"), Err(PIXEL_LIMIT)));
    }
}
