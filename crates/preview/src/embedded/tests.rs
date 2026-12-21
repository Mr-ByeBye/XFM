use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Cursor;

fn jpeg() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(72, 46, image::Rgb([120, 56, 17]))
        .write_to(&mut out, ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}
fn read(data: &[u8], ext: &str) -> Option<Vec<u8>> {
    extract(&mut Cursor::new(data), data.len(), ext, &|| false)
}

#[test]
fn raw_embedded_jpegs_and_cancel() {
    let j = jpeg();
    let mut data = b"II*\x00\x08\x00\x00\x00\x02\x00".to_vec();
    for (tag, v) in [(513u16, 38u32), (514, j.len() as u32)] {
        data.extend(tag.to_le_bytes());
        data.extend([4, 0, 1, 0, 0, 0]);
        data.extend(v.to_le_bytes());
    }
    data.extend([0; 4]);
    data.extend(&j);
    for ext in ["dng", "nef", "arw", "cr2"] {
        assert_eq!(read(&data, ext).unwrap(), j);
    }
    assert!(extract(&mut Cursor::new(&data), data.len(), "dng", &|| true).is_none());
    assert!(read(&data[..data.len() - 2], "dng").is_none());
    let mut raf = vec![0; 100];
    raf[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
    raf[84..88].copy_from_slice(&100u32.to_be_bytes());
    raf[88..92].copy_from_slice(&(j.len() as u32).to_be_bytes());
    raf.extend(&j);
    assert_eq!(read(&raf, "raf").unwrap(), j);
    let mut cr3 = b"\x00\x00\x00\x0cftypcrx ".to_vec();
    cr3.extend(((j.len() + 48) as u32).to_be_bytes());
    cr3.extend(b"uuid");
    cr3.extend([0; 40]);
    cr3.extend(&j);
    assert_eq!(read(&cr3, "cr3").unwrap(), j);
}

#[test]
fn design_thumbnails_respect_section_boundaries() {
    let j = jpeg();
    for version in [1, 2] {
        let mut v = b"8BPS".to_vec();
        v.extend([0, version]);
        v.resize(30, 0);
        v.extend((40 + j.len() as u32).to_be_bytes());
        v.extend(b"8BIM\x04\x0c\x00\x00");
        v.extend((28 + j.len() as u32).to_be_bytes());
        v.extend(1u32.to_be_bytes());
        v.extend([0; 16]);
        v.extend((j.len() as u32).to_be_bytes());
        v.extend([0; 4]);
        v.extend(&j);
        assert_eq!(read(&v, "psd").unwrap(), j);
        v[30..34].copy_from_slice(&4u32.to_be_bytes());
        assert!(read(&v, "psb").is_none());
    }
    let text = format!(
        "%PDF-1.6\n<xmpGImg:image>{}</xmpGImg:image>",
        STANDARD.encode(&j)
    );
    assert_eq!(read(text.as_bytes(), "ai").unwrap(), j);
    assert!(
        read(
            b"%PDF-1.6 <xmpGImg:image>http://example.org</xmpGImg:image>",
            "ai"
        )
        .is_none()
    );
}
#[test]
fn malformed_prefixes_do_not_escape_limits() {
    for data in [
        &b"II*\0\xff\xff\xff\xff"[..],
        b"8BPS\0\x02",
        b"FUJIFILMCCD-RAW ",
        b"PK\x03\x04",
        b"\xff\xd8\xff",
        b"%!PS",
    ] {
        for ext in ["raf", "psd", "epub", "ai", "dng"] {
            assert!(read(data, ext).is_none());
        }
    }
}

#[test]
fn raw_sensor_stream_does_not_hide_the_preview() {
    let preview = jpeg();
    let mut raw = preview.clone();
    let sof = raw.windows(2).position(|p| p == [255, 192]).unwrap();
    raw[sof + 1] = 195;
    raw.splice(2..2, [255, 225, 0, 4, 0, 0]);
    assert!(read(&raw, "dng").is_none());
    raw.extend(&preview);
    assert_eq!(read(&raw, "dng").unwrap(), preview);
}
