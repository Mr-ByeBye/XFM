use crate::document::Document;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

// 仅在同一个预览窗口内复用. 文件仍要经过带限额的读取和前后检查,
// 用实际内容区分同名,同长度,时间戳相同的替换或原地修改
const LIMIT: usize = 16 * 1024 * 1024;

// 与 Windows 缩放后的 BGRA 像素尺寸一致. 超出缓存预算时可直接从只读句柄解码
pub(super) fn fits_scaled_image((w, h): (u32, u32), edge: u32) -> bool {
    let major = w.max(h).max(1);
    let scaled = |d| (u64::from(d) * u64::from(edge.min(major)) / u64::from(major)).max(1);
    scaled(w) * scaled(h) <= (LIMIT / 4) as u64
}
// 当前图片及前后两张邻图仍共用原有字节预算.
const COUNT: usize = 3;
pub(super) const IMAGE_INPUT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(PartialEq, Eq)]
pub(super) struct Key {
    ext: String,
    edge: u32,
    digest: [u8; 32],
}
impl Key {
    fn new(ext: &str, edge: u32, bytes: &[u8]) -> Self {
        Self {
            ext: ext.into(),
            edge,
            digest: Sha256::digest(bytes).into(),
        }
    }
    pub fn image(local: bool, ext: &str, edge: u32, bytes: &[u8]) -> Option<Self> {
        (local && bytes.len() <= IMAGE_INPUT_LIMIT && ext != "gif")
            .then(|| Self::new(ext, edge, bytes))
    }
    pub fn document(local: bool, ext: &str, bytes: &[u8]) -> Option<Self> {
        (local && (bytes.len() >= 32 * 1024 || matches!(ext, "md" | "mdown" | "markdown")))
            .then(|| Self::new(ext, 0, bytes))
    }
}

#[derive(Clone)]
pub(super) enum Payload<I> {
    Image {
        frame: I,
        source: (u32, u32),
        bytes: usize,
    },
    Document(Document),
}
impl<I> Payload<I> {
    fn size(&self) -> usize {
        match self {
            Self::Image { bytes, .. } => *bytes,
            Self::Document(doc) => doc.retained_bytes(),
        }
    }
}

pub(super) struct Cache<I>(VecDeque<(Key, Payload<I>, bool)>);
impl<I> Cache<I> {
    pub fn new() -> Self {
        Self(VecDeque::new())
    }
    pub fn get(&mut self, key: Option<&Key>) -> Option<&Payload<I>> {
        let key = key?;
        let pos = self.0.iter().position(|(k, _, _)| k == key)?;
        // 三项缓存中直接交换首尾会颠倒另外两项的访问顺序.
        if pos != 0 {
            let hit = self.0.remove(pos)?;
            self.0.push_front(hit);
        }
        let hit = self.0.front_mut()?;
        hit.2 = false;
        Some(&hit.1)
    }
    pub fn insert(&mut self, key: Key, item: Payload<I>) {
        let size = item.size();
        if size > LIMIT {
            return;
        }
        self.0.retain(|(k, _, _)| k != &key);
        while self.0.len() >= COUNT
            || self.0.iter().map(|(_, v, _)| v.size()).sum::<usize>() > LIMIT - size
        {
            self.0.pop_back();
        }
        self.0.push_front((key, item, false));
    }

    pub fn prefetch(&mut self, key: Key, item: Payload<I>) {
        if item.size() <= LIMIT {
            self.insert(key, item);
            if let Some(entry) = self.0.front_mut() {
                entry.2 = true;
            }
        }
    }

    pub fn shrink(&mut self, all: bool) {
        self.0.retain(|(_, _, ahead)| !all && !ahead);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scaled_jpeg_uses_actual_pixel_budget() {
        assert!(fits_scaled_image((7680, 4320), 2048));
        assert!(fits_scaled_image((4096, 4096), 2048));
        assert!(fits_scaled_image((8192, 1024), 4096));
        assert!(!fits_scaled_image((4320, 7680), 3328));
        assert!(!fits_scaled_image((7680, 4320), 3328));
    }

    fn key(b: u8) -> Key {
        Key::image(true, "png", 1500, &[b]).unwrap()
    }
    fn frame(bytes: usize) -> Payload<()> {
        Payload::Image {
            frame: (),
            source: (1, 1),
            bytes,
        }
    }
    #[test]
    fn cache_is_content_and_resolution_specific() {
        let mut c = Cache::new();
        c.insert(key(1), frame(16));
        assert!(c.get(Some(&key(1))).is_some());
        assert!(c.get(Some(&key(2))).is_none());
        assert!(
            c.get(Key::image(true, "png", 3000, &[1]).as_ref())
                .is_none()
        );
        assert!(
            c.get(Key::image(true, "svg", 1500, &[1]).as_ref())
                .is_none()
        );
        assert!(Key::image(false, "png", 1500, &[1]).is_none());
        assert!(Key::document(false, "md", &[1]).is_none());
    }
    #[test]
    fn idle_trim_retains_only_used_frames_until_deep_trim() {
        let mut c = Cache::new();
        c.insert(key(1), frame(256));
        c.prefetch(key(2), frame(256));
        c.prefetch(key(3), frame(256));
        assert!(c.get(Some(&key(2))).is_some());
        c.shrink(false);
        assert_eq!(c.0.len(), 2);
        assert!(c.get(Some(&key(3))).is_none());
        c.shrink(true);
        assert!(c.0.is_empty());
    }
    #[test]
    fn reuse_evicts_least_recent_and_bounds_payload() {
        let mut c = Cache::new();
        c.insert(key(1), frame(1));
        c.insert(key(2), frame(1));
        c.insert(key(3), frame(1));
        assert_eq!(c.0.len(), 3);
        assert!(c.get(Some(&key(1))).is_some());
        c.insert(key(4), frame(1));
        assert!(c.get(Some(&key(2))).is_none());
        assert!(c.get(Some(&key(1))).is_some());
        assert!(c.get(Some(&key(3))).is_some());
        assert_eq!(c.0.len(), 3);
        c.insert(key(4), frame(LIMIT));
        assert_eq!(c.0.len(), 1);
        c.insert(key(5), frame(LIMIT + 1));
        assert!(c.get(Some(&key(4))).is_some());
        assert!(c.get(Some(&key(5))).is_none());
    }

    #[test]
    fn three_neighbors_share_one_sixteen_mib_budget() {
        let mut c = Cache::new();
        let mib = 1024 * 1024;
        c.insert(key(1), frame(5 * mib));
        c.insert(key(2), frame(6 * mib));
        c.insert(key(3), frame(5 * mib));
        assert_eq!(c.0.len(), 3);
        c.insert(key(3), frame(5 * mib + 1));
        assert_eq!(c.0.len(), 2);
        assert!(c.get(Some(&key(1))).is_none());
        assert!(c.get(Some(&key(2))).is_some());
        assert!(c.get(Some(&key(3))).is_some());
    }
}
