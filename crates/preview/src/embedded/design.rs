use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) fn photoshop<R: Read + Seek>(s: &mut Source<R>) -> Option<Vec<u8>> {
    let h = s.at(0, 30)?;
    if &h[..4] != b"8BPS" || !matches!(&h[4..6], [0, 1] | [0, 2]) {
        return None;
    }
    // PSB 的图像资源段仍使用 32 位长度, 不接触后续图层数据.
    let mut pos = 30 + be(&h, 26)?;
    let end = pos + 4 + be(&s.at(pos, 4)?, 0)?;
    if end > s.len {
        return None;
    }
    pos += 4;
    let mut xmp = None;
    for _ in 0..2048 {
        if pos + 12 > end {
            break;
        }
        let header = s.at(pos, 7)?;
        if &header[..4] != b"8BIM" {
            break;
        }
        let id = u16::from_be_bytes([header[4], header[5]]);
        pos += 6 + (1 + header[6] as usize).next_multiple_of(2);
        if pos + 4 > end {
            break;
        }
        let n = be(&s.at(pos, 4)?, 0)?;
        pos += 4;
        if pos + n > end {
            return None;
        }
        if matches!(id, 1033 | 1036) && n > 28 {
            let tag = s.at(pos, 28)?;
            let size = be(&tag, 20)?;
            if be(&tag, 0)? == 1 && (4..=IMAGE.min(n - 28)).contains(&size) {
                let bytes = s.at(pos + 28, size)?;
                if bytes.starts_with(b"\xff\xd8") {
                    return Some(bytes);
                }
            }
        } else if id == 1060 && n <= 4 * MIB {
            xmp = Some((pos, n))
        }
        pos += n.next_multiple_of(2);
    }
    let (pos, n) = xmp?;
    thumbnail(&s.at(pos, n)?)
}

pub(super) fn illustrator<R: Read + Seek>(s: &mut Source<R>) -> Option<Vec<u8>> {
    let n = s.len.min(4 * MIB);
    let head = s.at(0, n)?;
    if !(head.starts_with(b"%PDF-") || head.starts_with(b"%!PS") || head.starts_with(b"<?xpacket"))
    {
        return None;
    }
    thumbnail(&head).or_else(|| {
        (s.len > n).then_some(())?;
        thumbnail(&s.at(s.len - n, n)?)
    })
}

fn thumbnail(data: &[u8]) -> Option<Vec<u8>> {
    let xml = String::from_utf8_lossy(data);
    for prefix in ["xmpGImg", "xapGImg"] {
        let tag = format!("{prefix}:image");
        for text in xml.split(&tag).skip(1).take(16) {
            let Some(contents) = text
                .trim_start()
                .strip_prefix('>')
                .and_then(|t| t.split_once('<').map(|v| v.0))
                .or_else(|| {
                    text.trim_start()
                        .strip_prefix("=\"")
                        .and_then(|t| t.split_once('"').map(|v| v.0))
                })
            else {
                continue;
            };
            let clean = ["&#xA;", "&#xD;", "&#10;", "&#13;"]
                .iter()
                .fold(contents.to_owned(), |s, pat| s.replace(pat, ""));
            let bytes = clean
                .bytes()
                .filter(|b| !b.is_ascii_whitespace())
                .collect::<Vec<_>>();
            if let Ok(out) = STANDARD.decode(bytes)
                && image::guess_format(&out).is_ok()
            {
                return Some(out);
            }
        }
    }
    None
}
