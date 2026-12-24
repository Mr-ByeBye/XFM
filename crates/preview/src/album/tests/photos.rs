use super::*;
use std::{
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

fn sample<T>(data: &[u8], visit: impl FnOnce(&mut File) -> T) -> T {
    let serial = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("xfm-exif-{}-{serial}", std::process::id()));
    let mut file = File::create_new(&path).unwrap();
    file.write_all(data).unwrap();
    let result = visit(&mut file);
    drop(file);
    std::fs::remove_file(&path).unwrap();
    result
}

// 添加标准小端 TIFF 表, 返回各表和各值的偏移供构造异常样本.
fn directory(bytes: &mut Vec<u8>, tags: &[(u16, u16, &[u8])]) -> usize {
    let start = bytes.len();
    bytes.extend((tags.len() as u16).to_le_bytes());
    bytes.resize(start + 6 + tags.len() * 12, 0);
    for (index, (tag, kind, data)) in tags.iter().enumerate() {
        let at = start + 2 + index * 12;
        bytes[at..at + 2].copy_from_slice(&tag.to_le_bytes());
        bytes[at + 2..at + 4].copy_from_slice(&kind.to_le_bytes());
        let count = if *kind == 2 { data.len() as u32 } else { 1 };
        bytes[at + 4..at + 8].copy_from_slice(&count.to_le_bytes());
        if data.len() <= 4 {
            bytes[at + 8..at + 8 + data.len()].copy_from_slice(data);
        } else {
            let offset = bytes.len() as u32;
            bytes[at + 8..at + 12].copy_from_slice(&offset.to_le_bytes());
            bytes.extend(*data);
        }
    }
    start
}

fn fraction(a: i32, b: i32) -> Vec<u8> {
    [a.to_le_bytes(), b.to_le_bytes()].concat()
}

fn tiff() -> Vec<u8> {
    let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
    let start = directory(
        &mut bytes,
        &[
            (0x10f, 2, b"Acme\0"),
            (0x110, 2, b"Acme Photo\0"),
            (0x112, 3, &6u16.to_le_bytes()),
            (0x8769, 4, &[0; 4]),
        ],
    );
    let photo = directory(
        &mut bytes,
        &[
            (0x829a, 5, &fraction(2, 500)),
            (0x829d, 5, &fraction(28, 10)),
            (0x8827, 3, &200u16.to_le_bytes()),
            (0x9003, 2, b"2024:02:29 09:01:55\0"),
            (0x9011, 2, b"+08:00\0"),
            (0x920a, 5, &fraction(251, 10)),
            (0xa433, 2, b"Sky\0"),
            (0xa434, 2, b"25mm\0"),
        ],
    );
    bytes[start + 46..start + 50].copy_from_slice(&(photo as u32).to_le_bytes());
    bytes
}

fn with_thumbnail(w: u32, h: u32, rotation: Option<u16>) -> Vec<u8> {
    let mut jpeg = Vec::new();
    JpegEncoder::new(&mut jpeg)
        .encode_image(&RgbImage::from_pixel(w, h, Rgb([255, 0, 0])))
        .unwrap();
    let mut bytes = tiff();
    let offset = (bytes.len() + 6 + 12 * (3 + usize::from(rotation.is_some()))) as u32;
    let start = (bytes.len() as u32).to_le_bytes();
    bytes[58..62].copy_from_slice(&start);
    let ptr = offset.to_le_bytes();
    let size = (jpeg.len() as u32).to_le_bytes();
    let mut fields: Vec<(u16, u16, &[u8])> =
        vec![(0x103, 3, &[6, 0]), (0x201, 4, &ptr), (0x202, 4, &size)];
    let rotation = rotation.map(u16::to_le_bytes);
    if let Some(tag) = &rotation {
        fields.push((0x112, 3, tag));
    }
    directory(&mut bytes, &fields);
    assert_eq!(bytes.len(), offset as usize);
    bytes.extend(jpeg);
    bytes
}

fn jpeg(exif: Vec<u8>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new(&mut bytes);
    encoder.set_exif_metadata(exif).unwrap();
    encoder
        .encode_image(&RgbImage::from_pixel(480, 240, Rgb([0, 0, 255])))
        .unwrap();
    bytes
}

#[test]
fn window_jpeg_draft_preserves_rotated_dimensions_with_or_without_thumbnail() {
    for (meta, available) in [
        (with_thumbnail(160, 80, None), true),
        (with_thumbnail(160, 120, None), false),
        (tiff(), false),
    ] {
        let bytes = jpeg(meta);
        let (_, size, rotation) = large::header(&bytes, "jpg").unwrap();
        let image = jpeg_draft(&bytes, size, rotation, &|| false);
        assert_eq!(displayed(size, rotation), (240, 480));
        assert_eq!(
            image.map(|i| i.dimensions()),
            available.then_some((80, 160))
        );
        assert!(jpeg_draft(&bytes, size, rotation, &|| true).is_none());
    }
    assert!(large::header(b"not a JPEG", "jpg").is_err());
}

#[test]
fn draft_uses_embedded_pixels_then_reopens_original_when_zooming() {
    for meta in [
        with_thumbnail(160, 80, None),
        with_thumbnail(80, 160, Some(1)),
    ] {
        let data = jpeg(meta);
        sample(&data, |file| {
            file.set_len((BLOCK * 4) as u64).unwrap();
            let (draft, dims) = draft(file, 320, || false).unwrap();
            assert_eq!(dims, (240, 480));
            assert_eq!(draft.dimensions(), (80, 160));
            assert!(draft.get_pixel(0, 0).0[2] > 230);
            assert!(file.stream_position().unwrap() <= BLOCK as u64);
            let normal = |f: &mut File, edge| {
                decode(&NoCodec, f, BLOCK * 4, "jpg", edge, &|| false)
                    .unwrap()
                    .0
            };
            let small = normal(file, 128);
            assert_eq!(small.dimensions(), (64, 128));
            assert!(small.get_pixel(0, 0).0[2] > 230);
            let large = normal(file, 320);
            assert_eq!(large.dimensions(), (160, 320));
            assert!(large.get_pixel(0, 0).0[0] > 230);
        });
    }
}

#[test]
fn mismatched_tiny_and_invalid_thumbnails_fall_back() {
    let mut corrupt = with_thumbnail(160, 80, None);
    corrupt.pop();
    for exif in [
        with_thumbnail(160, 120, None),
        with_thumbnail(40, 20, None),
        corrupt,
        tiff(),
    ] {
        let data = jpeg(exif);
        sample(&data, |file| {
            assert!(draft(file, 128, || false).is_none());
            let (image, dims) = decode(&NoCodec, file, data.len(), "jpg", 128, &|| false).unwrap();
            assert_eq!(dims, (240, 480));
            assert!(image.get_pixel(0, 0).0[0] > 230);
        });
    }
}

#[test]
fn dates_and_lens_are_read_from_exif_only() {
    let expected = PhotoInfo {
        taken: Some("2024-02-29 09:01:55 +08:00".into()),
        camera: Some("Acme Photo".into()),
        lens: Some("Sky 25mm".into()),
        exposure: Some("1/250 s".into()),
        aperture: Some("f/2.8".into()),
        iso: Some("200".into()),
        focal_length: Some("25.1 mm".into()),
        orientation: Some(6),
    };
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_exif_metadata(tiff()).unwrap();
    encoder
        .write_image(&[0; 3], 1, 1, ExtendedColorType::Rgb8)
        .unwrap();
    let mut webp = b"RIFF\0\0\0\0WEBPVP8 ".to_vec();
    webp.extend(((BLOCK + 1) as u32).to_le_bytes());
    webp.resize(20 + BLOCK + 2, 0);
    webp.extend(b"EXIF");
    webp.extend(((tiff().len() + 6) as u32).to_le_bytes());
    webp.extend(b"Exif\0\0");
    webp.extend(tiff());
    if webp.len() % 2 == 1 {
        webp.push(0);
    }
    let size = (webp.len() as u32 - 8).to_le_bytes();
    webp[4..8].copy_from_slice(&size);
    for data in [tiff(), jpeg(tiff()), png, webp] {
        assert_eq!(
            sample(&data, |f| read_photo_info(f, || false)),
            Some(expected.clone())
        );
    }
}

#[test]
fn bounded_fields_skip_zero_denominators_invalid_dates_and_control_text() {
    let mut data = b"II\x2a\0\x08\0\0\0".to_vec();
    directory(
        &mut data,
        &[
            (0x110, 2, b"Control\nbreak\0"),
            (0x9003, 2, b"2023:02:29 09:01:55\0"),
            (0x920a, 5, &fraction(24, 0)),
            (0x9201, 10, &fraction(-2, 1)),
            (0x9202, 5, &fraction(4, 1)),
            (0x8827, 3, &u16::MAX.to_le_bytes()),
            (0x8833, 4, &80000u32.to_le_bytes()),
        ],
    );
    let info = sample(&data, |f| read_photo_info(f, || false)).unwrap();
    assert_eq!(
        info,
        PhotoInfo {
            exposure: Some("4 s".into()),
            aperture: Some("f/4".into()),
            iso: Some("80000".into()),
            ..Default::default()
        }
    );
    let be = b"MM\0\x2a\0\0\0\x08\0\x01\x88\x27\0\x03\0\0\0\x01\x01\x90\0\0\0\0\0\0";
    assert_eq!(
        sample(be, |f| read_photo_info(f, || false))
            .unwrap()
            .iso
            .as_deref(),
        Some("400")
    );
}

#[test]
fn invalid_offsets_and_cancelled_images_never_escape_their_segment() {
    let mut data = tiff();
    data[54..58].copy_from_slice(&u32::MAX.to_le_bytes());
    data[58..62].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(
        sample(&jpeg(data), |f| read_photo_info(f, || false))
            .unwrap()
            .iso,
        None
    );
    let bytes = jpeg(with_thumbnail(160, 80, None));
    sample(&bytes, |file| {
        let pos = file.stream_position().unwrap();
        assert!(draft(file, 128, || true).is_none());
        assert!(read_photo_info(file, || true).is_none());
        assert!(decode(&NoCodec, file, bytes.len(), "jpg", 128, &|| true).is_none());
        assert_eq!(file.stream_position().unwrap(), pos);
    });
}
