use super::*;
use std::collections::BTreeSet;

fn number(b: &[u8], le: bool) -> usize {
    if le {
        b.iter().rev().fold(0, |x, &v| x * 256 + usize::from(v))
    } else {
        b.iter().fold(0, |x, &v| x * 256 + usize::from(v))
    }
}

// 仅接受 SOI 起始的 JPEG, TIFF 的未压缩条带不能作为缩略图解码.
fn tiff<R: Read + Seek>(s: &mut Source<R>, h: &[u8]) -> Vec<(usize, usize)> {
    let le = &h[..2] == b"II";
    let mut dirs = vec![number(&h[4..8], le)];
    let mut seen = BTreeSet::new();
    let mut candidates = Vec::new();
    while let Some(pos) = dirs.pop() {
        if pos == 0 || !seen.insert(pos) {
            continue;
        }
        if seen.len() > 32 || (s.cancel)() {
            break;
        }
        let Some(count) = s.at(pos, 2) else { continue };
        let count = number(&count, le);
        if count > 2048 {
            continue;
        }
        let Some(dir) = s.at(pos + 2, count * 12 + 4) else {
            continue;
        };
        dirs.push(number(&dir[count * 12..], le));
        let mut pairs = [(0, 0); 3];
        for entry in dir.as_chunks::<12>().0 {
            let tag = number(&entry[..2], le);
            let count = number(&entry[4..8], le);
            let kind = number(&entry[2..4], le);
            if tag == 330
                && kind == 4
                && (2..=32).contains(&count)
                && dirs.len() < 64
                && let Some(list) = s.at(number(&entry[8..], le), count * 4)
            {
                dirs.extend(list.as_chunks::<4>().0.iter().map(|v| number(v, le)));
            }
            if count != 1 {
                continue;
            }
            let v = match kind {
                3 => number(&entry[8..10], le),
                4 | 13 => number(&entry[8..], le),
                _ => continue,
            };
            match tag {
                330 | 34665 => dirs.push(v),
                513 => pairs[0].0 = v,
                514 => pairs[0].1 = v,
                273 => pairs[1].0 = v,
                279 => pairs[1].1 = v,
                324 => pairs[2].0 = v,
                325 => pairs[2].1 = v,
                _ => {}
            }
        }
        candidates.extend(
            pairs
                .into_iter()
                .filter(|&(a, n)| a > 0 && (4..=IMAGE).contains(&n) && a + n <= s.len),
        );
    }
    candidates
}

// 跳过 APP 段里的小缩略图, 只在熵编码数据之外识别结束标记.
fn jpeg_len(data: &[u8]) -> Option<usize> {
    if !data.starts_with(b"\xff\xd8\xff") {
        return None;
    }
    let mut pos = 2;
    let mut scan = false;
    let mut frame = false;
    loop {
        if scan {
            pos += data.get(pos..)?.iter().position(|&b| b == 255)?
        }
        if *data.get(pos)? != 255 {
            return None;
        }
        while *data.get(pos)? == 255 {
            pos += 1
        }
        let marker = data[pos];
        pos += 1;
        match marker {
            0xd9 => return (frame && scan).then_some(pos),
            // 无损 JPEG 经常是 RAW 传感器数据, 不能让它抢占真正的预览.
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return None,
            0x00 | 0xd0..=0xd7 if scan => continue,
            0xd8 | 0 => return None,
            _ => {
                let n = number(data.get(pos..pos + 2)?, false);
                if n < 2 {
                    return None;
                }
                if matches!(marker, 0xc0..=0xc2) {
                    if n < 8 || *data.get(pos + 2)? != 8 {
                        return None;
                    }
                    let w = number(data.get(pos + 5..pos + 7)?, false);
                    let h = number(data.get(pos + 3..pos + 5)?, false);
                    frame = (1..=64_000_000).contains(&(w * h));
                }
                pos += n;
                scan = marker == 0xda;
            }
        }
    }
}

pub(super) fn preview<R: Read + Seek>(s: &mut Source<R>) -> Option<Vec<u8>> {
    let h = s.at(0, s.len.min(100))?;
    if h.len() < 12 {
        return None;
    }
    let mut photos = if matches!(&h[..2], b"II" | b"MM") {
        tiff(s, &h)
    } else if h.starts_with(b"FUJIFILMCCD-RAW ") {
        vec![(be(&h, 84)?, be(&h, 88)?)]
    } else if &h[4..8] == b"ftyp" && &h[8..12] == b"crx " {
        // CR3 的 PRVW 位于顶层 UUID 内, 允许跳过巨大的 mdat.
        let mut pos = 0;
        let mut previews = vec![];
        for _ in 0..128 {
            let Some(b) = s.at(pos, 48) else { break };
            let n = be(&b, 0)?;
            if n < 8 || pos + n > s.len {
                break;
            }
            if &b[4..8] == b"uuid" && n > 48 && n <= IMAGE + 64 {
                let body = s.at(pos, n)?;
                if let Some(offset) = body.windows(3).position(|v| v == b"\xff\xd8\xff") {
                    previews.push((pos + offset, n - offset));
                }
            }
            pos += n;
        }
        previews
    } else {
        vec![]
    };
    photos.sort_unstable_by_key(|&(_, len)| std::cmp::Reverse(len));
    let mut best = None;
    for (pos, n) in photos.into_iter().take(16) {
        if !(4..=IMAGE).contains(&n) || s.at(pos, 3).as_deref() != Some(b"\xff\xd8\xff") {
            continue;
        }
        if let Some(mut data) = s.at(pos, n)
            && let Some(end) = jpeg_len(&data)
        {
            data.truncate(end);
            if end >= 128 * 1024 {
                return Some(data);
            }
            best = Some(data);
            break;
        }
    }
    // 厂商私有目录的限额回退. 不对整个 RAW 做全盘扫描.
    let Some(head) = s.at(0, s.len.min(8 * MIB)) else {
        return best;
    };
    let mut pos = 0;
    for _ in 0..64 {
        if (s.cancel)() {
            return None;
        }
        let Some(i) = head[pos..].windows(3).position(|v| v == b"\xff\xd8\xff") else {
            break;
        };
        pos += i;
        if let Some(n) = jpeg_len(&head[pos..]) {
            if best.as_ref().is_none_or(|b| n > b.len()) {
                best = Some(head[pos..pos + n].to_vec())
            }
            pos += n;
        } else {
            pos += 3
        }
    }
    best
}
