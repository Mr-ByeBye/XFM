//! 预览只取轨道与章节.SeekPosition 相对 Segment 的数据起点, 且可能来自损坏的文件.
use super::*;

pub(super) fn children(mut data: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, a) = EbmlVint::read_element_id(data, 0).ok()?;
        let (size, b) = EbmlVint::read_element_size(data, a).ok()?;
        let end = (a + b).checked_add(usize::try_from(size?).ok()?)?;
        let payload = data.get(a + b..end)?;
        data = &data[end..];
        Some((id, payload))
    })
}

#[derive(Default)]
pub(super) struct Index {
    refs: Vec<(usize, u32)>,
    pub(super) heads: usize,
}

impl Index {
    pub(super) fn collect(&mut self, head: &[u8]) {
        if self.heads >= 2 || head.len() > 1024 * 1024 {
            return;
        }
        self.heads += 1;
        for (_, entry) in children(head).take(4096).filter(|(id, _)| *id == 0x4dbb) {
            let mut key = None;
            let mut pos = None;
            for (id, data) in children(entry).take(8) {
                match id {
                    0x53ab if data.len() == 4 => {
                        key = ebml_uint(data).and_then(|v| u32::try_from(v).ok())
                    }
                    0x53ac => pos = ebml_uint(data).and_then(|v| usize::try_from(v).ok()),
                    _ => {}
                }
            }
            if let (Some(id @ (0x114d9b74 | 0x1254c367 | 0x1043a770 | 0x1941a469)), Some(offset)) =
                (key, pos)
                && self.refs.len() < 32
                && !self.refs.contains(&(offset, id))
            {
                self.refs.push((offset, id));
            }
        }
    }

    pub(super) fn finish(mut self, segment: &[u8], start: usize, report: &mut MediaReport) {
        // 只跟随一个额外的 SeekHead, 不顺着任意 Cues 或 Cluster 指针访问媒体数据.
        let mut i = 0;
        let mut budget = 16 * 1024 * 1024;
        while let Some(&(offset, id)) = self.refs.get(i) {
            i += 1;
            if offset < start {
                continue;
            }
            let Some(tail) = segment.get(offset..) else {
                continue;
            };
            let Some((found, data)) = children(tail).next() else {
                continue;
            };
            if found != id || data.len() > budget {
                continue;
            }
            budget -= data.len();
            match id {
                0x114d9b74 => self.collect(data),
                0x1254c367 => MatroskaDemuxer::parse_tags(data, report),
                0x1043a770 => MatroskaDemuxer::parse_chapters(data, report),
                0x1941a469 => MatroskaDemuxer::parse_attachments(data, report),
                _ => {}
            }
        }
    }
}

pub(super) fn vision(mapping: &[u8]) -> Option<DolbyVisionInfo> {
    let mut kind = None;
    let mut config = None;
    for (id, bytes) in children(mapping).take(16) {
        match id {
            0x41e7 => kind = Some(bytes),
            0x41ed => config = Some(bytes),
            _ => {}
        }
    }
    let b = config?;
    if !matches!(kind?, b"dvcC" | b"dvvC") || b.len() < 5 || b[0] != 1 || b[3] & 4 == 0 {
        return None;
    }
    Some(DolbyVisionInfo {
        profile: DolbyVisionProfile::from_u8(b[2] >> 1),
        level: ((b[2] & 1) << 5) | (b[3] >> 3),
        rpu_present: true,
        el_present: b[3] & 2 != 0,
        bl_present: b[3] & 1 != 0,
        bl_signal_compatibility_id: Some(b[4] >> 4),
        dm_version: None,
    })
}
