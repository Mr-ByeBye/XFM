use super::*;
use image::{
    DynamicImage, ExtendedColorType, ImageEncoder, Rgb, RgbImage, codecs::jpeg::JpegEncoder,
};
use std::{cell::Cell, io::Cursor, path::Path};

mod photos;

struct NoCodec;
impl Platform for NoCodec {
    fn places(&self) -> Vec<xfm_platform::Place> {
        unreachable!()
    }
    fn open(&self, _: &Path) -> std::io::Result<()> {
        unreachable!()
    }
    fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
        unreachable!()
    }
}

#[test]
fn remote_caps_are_independent_of_automatic_folder_permission() {
    assert_eq!(limit("jpg", true, 8), 8 << 20);
    assert_eq!(limit("png", true, 128), 32 << 20);
    assert_eq!(limit("svg", true, 64), 2 << 20);
    assert_eq!(limit("jpg", false, 8), 128 << 20);
    assert_eq!(limit("webp", false, 128), 32 << 20);
    assert_eq!(limit("svg", false, 128), 2 << 20);
}
#[test]
fn incremental_reads_cancel_and_preserve_the_prefix() {
    let data = vec![156u8; BLOCK * 4];
    let mut input = Cursor::new(&data);
    let mut buf = vec![];
    let checks = Cell::new(0);
    assert!(
        read_to(&mut input, &mut buf, data.len(), &|| {
            checks.set(checks.get() + 1);
            checks.get() == 3
        })
        .is_none()
    );
    assert_eq!(buf.len(), 2 * BLOCK);
    assert_eq!(input.position(), 2 * BLOCK as u64);
    read_to(&mut input, &mut buf, data.len(), &|| false).unwrap();
    assert_eq!(buf, data);
}
#[test]
fn thumbnails_keep_source_ratio_and_use_bgra() {
    for fmt in [
        ImageFormat::Png,
        ImageFormat::Bmp,
        ImageFormat::Gif,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Tiff,
        ImageFormat::Ico,
    ] {
        let mut data = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_pixel(48, 24, Rgb([255, 0, 0])))
            .write_to(&mut data, fmt)
            .unwrap();
        let (thumb, source) = decode_bytes(&NoCodec, data.get_ref(), "img", 12, &|| false)
            .unwrap_or_else(|| panic!("failed {fmt:?}"));
        assert_eq!(source, (48, 24));
        assert_eq!(thumb.dimensions(), (12, 6));
        assert!(thumb.get_pixel(0, 0).0[2] > 220);
        assert_eq!(thumb.get_pixel(0, 0).0[3], 255);
    }
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="400"/>"#;
    let (thumb, source) = decode_bytes(&NoCodec, svg, "svg", 32, &|| false).unwrap();
    assert_eq!(source, (800, 400));
    assert_eq!(thumb.dimensions(), (32, 16));
    assert!(decode_bytes(&NoCodec, b"invalid", "jpg", 64, &|| false).is_none());
}
#[test]
fn rotation_is_applied_to_thumb_and_reported_dimensions() {
    let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new(&mut bytes);
    encoder.set_exif_metadata(exif.to_vec()).unwrap();
    encoder
        .write_image(&[77; 48 * 24 * 3], 48, 24, ExtendedColorType::Rgb8)
        .unwrap();
    let (thumb, source) = decode_bytes(&NoCodec, &bytes, "jpg", 12, &|| false).unwrap();
    assert_eq!(source, (24, 48));
    assert_eq!(thumb.dimensions(), (6, 12));
}
