//! 一个工作区的文件列表,固定窗格和独立窗口共用缩略图. 先检查来源和句柄,
//! 再查缓存, 即使命中也不扩大访问许可. 缓存键不保存明文路径和 EXIF.
use crate::album::{self, Album};
use async_channel::{Receiver, Sender};
use image::{ImageDecoder, ImageEncoder, RgbaImage};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use xfm_core::ThumbnailSettings;
use xfm_filesystem::preview::thumbs::{self, Catalog, Key};
use xfm_platform::{FileIconKind, FileStamp, Platform, PreviewAccess, PreviewImage};

mod folder;
mod jobs;
pub use jobs::{Quality, Tile};
type Bitmap = (RgbaImage, (u32, u32));
const MIB: usize = 1024 * 1024;

fn key(path: &Path, stamp: FileStamp, remote: bool) -> Key {
    let mut hash = Sha256::new();
    hash.update(b"xfm-photo-1");
    hash.update([remote as u8]);
    hash.update(stamp.id.0.to_le_bytes());
    hash.update(stamp.id.1.to_le_bytes());
    hash.update(stamp.changed.to_le_bytes());
    hash.update(stamp.bytes.to_le_bytes());
    if let Some(t) = stamp
        .modified
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
    {
        hash.update(t.as_nanos().to_le_bytes());
    }
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.finalize().into()
}

type Shared = Arc<Bitmap>;
fn long(image: &Bitmap) -> u32 {
    image.0.width().max(image.0.height())
}
fn fits(img: &Bitmap, edge: u32) -> bool {
    long(img) >= edge.min(img.1.0.max(img.1.1))
}
fn scaled(img: &Bitmap, edge: u32) -> Bitmap {
    if long(img) <= edge {
        return img.clone();
    }
    let ratio = f64::from(edge) / f64::from(long(img));
    let dim = |n: u32| ((f64::from(n) * ratio).round() as u32).max(1);
    (
        image::imageops::resize(
            &img.0,
            dim(img.0.width()),
            dim(img.0.height()),
            image::imageops::FilterType::Triangle,
        ),
        img.1,
    )
}
#[derive(Default)]
struct Ram {
    files: HashMap<Key, (u64, Shared)>,
    bytes: usize,
    clock: u64,
}
impl Ram {
    fn get(&mut self, key: &Key) -> Option<Shared> {
        let (t, b) = self.files.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        *t = self.clock;
        Some(b.clone())
    }
    fn insert(&mut self, k: Key, img: Shared, cap: usize) {
        let size = img.0.len();
        if size > cap
            || self
                .files
                .get(&k)
                .is_some_and(|(_, prev)| long(prev) >= long(&img))
        {
            return;
        }
        if let Some((_, old)) = self.files.remove(&k) {
            self.bytes -= old.0.len();
        }
        while self.bytes + size > cap || self.files.len() >= 4096 {
            let Some(k) = self.files.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| *k) else {
                break;
            };
            if let Some((_, b)) = self.files.remove(&k) {
                self.bytes -= b.0.len();
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.files.insert(k, (self.clock, img));
        self.bytes += size;
    }
}

fn encode(img: &Bitmap) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut data = Vec::new();
    data.extend(img.1.0.to_le_bytes());
    data.extend(img.1.1.to_le_bytes());
    // 缓存内部保留 BGRA 字节顺序, 读取端原样还原.
    PngEncoder::new_with_quality(&mut data, CompressionType::Fast, FilterType::Sub)
        .write_image(
            img.0.as_raw(),
            img.0.width(),
            img.0.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(data)
}
fn decode(data: &[u8]) -> Option<Bitmap> {
    let (meta, png) = data.split_at_checked(8)?;
    let w = u32::from_le_bytes(meta[..4].try_into().ok()?);
    let h = u32::from_le_bytes(meta[4..].try_into().ok()?);
    let decoder = image::codecs::png::PngDecoder::new(Cursor::new(png)).ok()?;
    let (x, y) = decoder.dimensions();
    if w == 0
        || h == 0
        || x == 0
        || y == 0
        || x.max(y) > 1024
        || decoder.color_type() != image::ColorType::Rgba8
    {
        return None;
    }
    let mut pixels = RgbaImage::new(x, y);
    decoder.read_image(&mut pixels).ok()?;
    Some((pixels, (w, h)))
}

enum Write {
    Save(Key, Shared, u64, u64),
    Trim(u64, Option<Sender<bool>>),
}

pub struct Store {
    platform: Arc<dyn Platform>,
    root: Option<PathBuf>,
    options: Mutex<ThumbnailSettings>,
    generation: Arc<AtomicU64>,
    ram: Mutex<Ram>,
    failed: Arc<AtomicBool>,
    clearing: AtomicBool,
    writer: OnceLock<Option<Sender<Write>>>,
    queues: jobs::Queues,
}
impl Store {
    pub fn new(
        platform: Arc<dyn Platform>,
        root: Option<PathBuf>,
        settings: ThumbnailSettings,
    ) -> Arc<Self> {
        let store = Arc::new(Self {
            platform,
            root,
            options: Mutex::new(settings.bounded()),
            generation: Default::default(),
            ram: Default::default(),
            failed: Default::default(),
            clearing: Default::default(),
            writer: Default::default(),
            queues: Default::default(),
        });
        store.trim(settings.bounded());
        store
    }
    pub fn disk_error(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    pub fn configure(&self, settings: ThumbnailSettings) {
        let settings = settings.bounded();
        let trim = {
            let Ok(mut prev) = self.options.lock() else {
                return;
            };
            if *prev == settings {
                return;
            }
            let trim = settings.disk && (!prev.disk || prev.disk_mib != settings.disk_mib);
            *prev = settings;
            self.invalidate();
            trim
        };
        if trim {
            self.trim(settings);
        } else if !settings.disk {
            self.failed.store(false, Ordering::Release);
        }
    }
    fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut ram) = self.ram.lock() {
            *ram = Default::default();
        }
    }
    fn trim(&self, settings: ThumbnailSettings) {
        if settings.disk
            && self.writer().is_none_or(|tx| {
                tx.try_send(Write::Trim(u64::from(settings.disk_mib) << 20, None))
                    .is_err()
            })
        {
            self.failed.store(true, Ordering::Release);
        }
    }
    pub async fn clear(&self) -> bool {
        // 清理期间允许解码供当前窗口显示, 但不让后台读取和写回重新填充缓存.
        struct Guard<'a>(&'a AtomicBool);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self.clearing.swap(true, Ordering::AcqRel) {
            return false;
        }
        let _guard = Guard(&self.clearing);
        self.invalidate();
        let Some(tx) = self.writer() else {
            return false;
        };
        let (done, rx) = async_channel::bounded(1);
        tx.send(Write::Trim(0, Some(done))).await.is_ok() && rx.recv().await.unwrap_or(false)
    }
    fn writer(&self) -> Option<&Sender<Write>> {
        self.writer
            .get_or_init(|| {
                let root = self.root.clone()?;
                let platform = self.platform.clone();
                let failed = self.failed.clone();
                let token = self.generation.clone();
                let (tx, rx) = async_channel::bounded(10);
                std::thread::Builder::new()
                    .name("xfm-thumb-writer".into())
                    .spawn(move || {
                        let mut catalog = Catalog::default();
                        while let Ok(job) = rx.recv_blocking() {
                            let local =
                                platform.preview_summary_access(&root) == PreviewAccess::Local;
                            let ok = match job {
                                Write::Save(k, img, generation, cap) => {
                                    if token.load(Ordering::Acquire) != generation {
                                        continue;
                                    }
                                    local
                                        && encode(&img).is_some_and(|body| {
                                            catalog.write(&root, &k, &body, cap).is_ok()
                                        })
                                }
                                Write::Trim(cap, reply) => {
                                    let ok = local && catalog.trim(&root, cap).is_ok();
                                    if let Some(reply) = reply {
                                        let _ = reply.try_send(ok);
                                    }
                                    ok
                                }
                            };
                            failed.store(!ok, Ordering::Release);
                        }
                    })
                    .ok()?;
                Some(tx)
            })
            .as_ref()
    }
    fn find(&self, k: &Key, settings: ThumbnailSettings, token: u64) -> Option<Shared> {
        if let Some(v) = self.ram.lock().ok()?.get(k) {
            return Some(v);
        }
        if !settings.disk {
            return None;
        }
        let root = self.root.as_ref()?;
        if self.platform.preview_summary_access(root) != PreviewAccess::Local {
            return None;
        }
        let img = Arc::new(decode(&thumbs::read(root, k)?)?);
        self.remember(*k, img.clone(), settings, token, false);
        Some(img)
    }
    fn remember(&self, k: Key, img: Shared, settings: ThumbnailSettings, token: u64, save: bool) {
        if self.clearing.load(Ordering::Acquire) {
            return;
        }
        if settings.memory_mib > 0
            && let Ok(mut cache) = self.ram.lock()
            && self.generation() == token
        {
            cache.insert(k, img.clone(), settings.memory_mib as usize * MIB);
        }
        // 丢弃写入队列积压的图, 禁止把磁盘压缩延迟传给浏览线程.
        if save
            && settings.disk
            && self.generation() == token
            && let Some(tx) = self.writer()
            && tx.len() < 7
        {
            let _ = tx.try_send(Write::Save(
                k,
                img,
                token,
                u64::from(settings.disk_mib) << 20,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(edge: u32) -> Shared {
        Arc::new((
            RgbaImage::from_pixel(edge, edge / 2, image::Rgba([23, 147, 81, 109])),
            (5000, 2500),
        ))
    }
    #[test]
    fn lossless_roundtrip_keeps_transparency_ratio_and_original_size() {
        let input = frame(256);
        let raw = encode(&input).unwrap();
        let full = decode(&raw).unwrap();
        assert_eq!(full, *input);
        assert!(decode(&raw[..14]).is_none());
        let small = scaled(&full, 96);
        assert_eq!(small.0.dimensions(), (96, 48));
        assert_eq!(small.1, (5000, 2500));
        assert!(fits(&full, 192));
        assert!(!fits(&full, 512));
    }
    #[test]
    fn lru_has_byte_limit_and_never_replaces_larger_with_smaller() {
        let mut ram = Ram::default();
        let cap = 128 * 128 * 4;
        ram.insert([0; 32], frame(128), 0);
        assert!(ram.files.is_empty());
        for i in 1..=2 {
            ram.insert([i; 32], frame(128), cap);
        }
        ram.insert([1; 32], frame(64), cap);
        assert_eq!(long(&ram.get(&[1; 32]).unwrap()), 128);
        ram.insert([3; 32], frame(128), cap);
        assert_eq!(ram.bytes, cap);
        assert!(ram.get(&[2; 32]).is_none());
    }
    #[test]
    fn version_identity_and_access_scope_are_in_cache_key() {
        let path = Path::new("demo.jpg");
        let stamp = FileStamp {
            id: xfm_platform::FileId(1, 2),
            kind: xfm_platform::ObjectKind::File,
            bytes: 12000,
            modified: None,
            changed: 9,
            attributes: 0,
        };
        let original = key(path, stamp, false);
        assert_ne!(
            original,
            key(
                path,
                FileStamp {
                    changed: 10,
                    ..stamp
                },
                false
            )
        );
        assert_ne!(
            original,
            key(
                path,
                FileStamp {
                    id: xfm_platform::FileId(1, 3),
                    ..stamp
                },
                false
            )
        );
        assert_ne!(original, key(path, stamp, true));
    }
}
