//! 默认只预取本机图片. 预取不占用前台队列, 不等待 UI 消费帧.
use super::*;
use crate::cache::IMAGE_INPUT_LIMIT;
use std::sync::{OnceLock, atomic::AtomicU64};

const MAX_PIXELS: u64 = 4_194_304;

fn read_candidate(
    file: &mut std::fs::File,
    len: usize,
    ext: &str,
    stale: &impl Fn() -> bool,
) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    // 先读同一句柄的短前缀. 超过邻图像素预算时停止, 不读取剩余内容或计算摘要
    if len > 64 * 1024 {
        let (_, (w, h), _) = crate::album::header(file, &mut bytes, len, ext, stale)?.ok()?;
        if !pixels_ok(w, h, MAX_PIXELS) {
            return None;
        }
    }
    crate::album::read_to(file, &mut bytes, len, stale)?;
    Some(bytes)
}

struct Batch {
    revision: u64,
    files: Vec<Entry>,
    edge: u32,
    network: NetworkOptions,
    directory: Option<std::path::PathBuf>,
}

struct Worker {
    tx: Sender<Batch>,
    revision: Arc<AtomicU64>,
}

#[derive(Default)]
pub(super) struct Queue(OnceLock<Option<Worker>>);

impl Queue {
    pub(super) fn cancel(&self) {
        if let Some(Some(worker)) = self.0.get() {
            worker.revision.fetch_add(1, Ordering::AcqRel);
        }
    }
}

fn candidate(entry: &Entry) -> bool {
    entry.kind == Kind::File
        && !entry.symlink
        && !entry
            .details
            .attributes()
            .is_some_and(|a| a.offline || a.link)
        && matches!(entry.size, Some(n) if n > 0 && n <= IMAGE_INPUT_LIMIT as u64)
        && entry
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ["png", "jpg", "jpeg", "jpe", "bmp"]
                    .iter()
                    .any(|v| ext.eq_ignore_ascii_case(v))
            })
}

impl<I: Clone + Send + 'static> Provider<I> {
    /// 当前图片交付后预取至多两张邻图. 新请求取消排队和进行中的旧预读.
    /// 前台仍须重新核验内容摘要, 不用路径或时间戳代替内容.
    pub fn prefetch(&self, files: Vec<Entry>, edge: u32) {
        self.queue_neighbors(files, edge, NetworkOptions::default(), None);
    }

    /// 预读网络图片需要另外开启, 搜索列表中的相邻项目也只允许读同一目录.
    pub fn prefetch_with(
        &self,
        current: &Entry,
        files: Vec<Entry>,
        edge: u32,
        network: NetworkOptions,
    ) {
        let directory = if network.prefetch && is_image(current) {
            current.path.parent().map(ToOwned::to_owned)
        } else {
            None
        };
        self.queue_neighbors(files, edge, network, directory);
    }

    pub fn cancel_prefetch(&self) {
        self.ahead.cancel();
    }

    fn queue_neighbors(
        &self,
        files: Vec<Entry>,
        edge: u32,
        network: NetworkOptions,
        directory: Option<std::path::PathBuf>,
    ) {
        self.ahead.cancel();
        if !(1..=2048).contains(&edge) {
            return;
        }
        let mut files: Vec<_> = files.into_iter().take(2).filter(candidate).collect();
        files.dedup_by(|a, b| a.path == b.path);
        if files.is_empty() {
            return;
        }
        // 每个 Provider 首次符合条件时才启动一个线程. 主请求从不排在预读后面.
        let worker = self.ahead.0.get_or_init(|| {
            let state = self.workers.clone();
            let revision = Arc::new(AtomicU64::new(0));
            let latest = revision.clone();
            let render = self.render;
            let (tx, rx) = async_channel::bounded::<Batch>(1);
            let result = std::thread::Builder::new()
                .name("xfm-preview-ahead".into())
                .spawn(move || {
                    while let Ok(batch) = rx.recv_blocking() {
                        let stale = || latest.load(Ordering::Acquire) != batch.revision;
                        if state.platform.is_memory_low() {
                            continue;
                        }
                        for file in &batch.files {
                            if stale() {
                                break;
                            }
                            let network = if batch.directory.is_some()
                                && batch.directory.as_deref() == file.path.parent()
                            {
                                batch.network
                            } else {
                                NetworkOptions::default()
                            };
                            state.warm(file, batch.edge, network, render, stale);
                        }
                    }
                });
            if let Err(error) = result {
                eprintln!("无法启动邻图预读线程: {error}");
                return None;
            }
            Some(Worker { tx, revision })
        });
        if let Some(worker) = worker {
            let _ = worker.tx.force_send(Batch {
                revision: worker.revision.load(Ordering::Acquire),
                files,
                edge,
                network,
                directory,
            });
        }
    }
}

impl<I: Clone + Send + 'static> Workers<I> {
    fn warm(
        &self,
        file: &Entry,
        edge: u32,
        network: NetworkOptions,
        render: fn(RgbaImage) -> I,
        stale: impl Fn() -> bool,
    ) {
        let Some(ext) = file.extension().and_then(|v| v.to_str()) else {
            return;
        };
        let ext = ext.to_ascii_lowercase();
        let platform = self.platform.as_ref();
        let Ok(plan) = pane::check(
            platform,
            file,
            &ext,
            &super::PaneOptions {
                network,
                ..Default::default()
            },
            || {},
            &stale,
        ) else {
            return;
        };
        // 无论列表报告什么大小, 都在打开的只读句柄上复核限制.
        let Ok(Some(data)) = xfm_filesystem::preview::with_checked_file(
            platform,
            &file.path,
            plan.source,
            IMAGE_INPUT_LIMIT.min(plan.limit),
            &stale,
            |input, len| Ok(read_candidate(input, len, &ext, &stale)),
        ) else {
            return;
        };
        self.warm_bytes(&ext, &data, edge, render, stale);
    }

    fn warm_bytes(
        &self,
        ext: &str,
        data: &[u8],
        edge: u32,
        render: fn(RgbaImage) -> I,
        stale: impl Fn() -> bool,
    ) {
        let Ok(fmt) = image::guess_format(data) else {
            return;
        };
        if !matches!(
            (ext, fmt),
            ("png", ImageFormat::Png)
                | ("bmp", ImageFormat::Bmp)
                | ("jpg" | "jpeg" | "jpe", ImageFormat::Jpeg)
        ) {
            return;
        }
        let Some(key) = Key::image(true, ext, edge, data) else {
            return;
        };
        if stale() || lookup(&self.cache, Some(&key)).is_some() {
            return;
        }
        // 预取比普通图片使用更严格的像素预算, 不读动图,矢量图和大图.
        let Ok((pixels, source)) =
            still(self.platform.as_ref(), data, fmt, edge, MAX_PIXELS, &stale)
        else {
            return;
        };
        if stale() {
            return;
        }
        let bytes = pixels.as_raw().capacity();
        let frame = render(pixels);
        if let Ok(mut cache) = self.cache.lock()
            && !stale()
            && cache.get(Some(&key)).is_none()
        {
            cache.prefetch(
                key,
                Payload::Image {
                    frame,
                    source,
                    bytes,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{MemoryOnly, entry};
    use super::*;

    #[test]
    fn neighbor_budget_stops_at_header_and_reuses_prefix_for_small_images() {
        use std::io::{Seek, Write};
        let mut input = tempfile::tempfile().unwrap();
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(64, 32)
            .write_to(&mut bytes, ImageFormat::Bmp)
            .unwrap();
        let mut bytes = bytes.into_inner();
        bytes.resize(512 * 1024, 23);
        input.write_all(&bytes).unwrap();
        input.rewind().unwrap();
        assert_eq!(
            read_candidate(&mut input, bytes.len(), "bmp", &|| false),
            Some(bytes.clone())
        );
        input.rewind().unwrap();
        assert!(read_candidate(&mut input, bytes.len(), "bmp", &|| true).is_none());
        assert_eq!(input.stream_position().unwrap(), 0);
        bytes[18..22].copy_from_slice(&4096u32.to_le_bytes());
        bytes[22..26].copy_from_slice(&3072u32.to_le_bytes());
        input.write_all(&bytes).unwrap();
        input.rewind().unwrap();
        assert!(read_candidate(&mut input, bytes.len(), "bmp", &|| false).is_none());
        assert_eq!(input.stream_position().unwrap(), 64 * 1024);
    }

    #[test]
    fn wheel_candidates_do_not_imply_automatic_reads() {
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        for ext in ["pdf", "svg", "gif", "docx", "ico", "webp", "avif", "tiff"] {
            let mut file = entry(ext);
            file.size = Some(1024);
            provider.prefetch(vec![file], 1024);
        }
        assert!(provider.ahead.0.get().is_none());
        for ext in [
            "ICO", "WEBP", "avif", "GIF", "TIFF", "SVG", "png", "Bmp", "JpEg",
        ] {
            let mut file = entry(ext);
            assert!(is_image(&file));
            assert!(!candidate(&file));
            file.size = Some(1024);
            assert_eq!(candidate(&file), matches!(ext, "png" | "Bmp" | "JpEg"));
            file.size = Some(IMAGE_INPUT_LIMIT as u64 + 1);
            assert!(!candidate(&file));
            file.kind = Kind::Directory;
            assert!(!is_image(&file));
        }
        assert!(!is_image(&entry("pdf")));
    }

    #[test]
    fn cancelled_or_mislabeled_prefetch_is_not_published_and_valid_hit_skips_decode() {
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(4, 5)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let data = png.into_inner();
        let workers = &provider.workers;
        workers.warm_bytes("png", &data, 1024, |_| panic!("stale"), || true);
        workers.warm_bytes(
            "jpg",
            &data,
            1024,
            |_| panic!("mismatched signature"),
            || false,
        );
        workers.warm_bytes("png", &data, 1024, Arc::new, || false);
        workers.warm_bytes("png", &data, 1024, |_| panic!("duplicate"), || false);
        let (out, rx) = async_channel::bounded(1);
        let req = Request {
            file: entry("png"),
            edge: 1024,
            icon_size: 0,
            target: Target::Window(None),

            show_hidden: false,
            render: |_| panic!("foreground frame was already decoded"),
            out,
        };
        req.decode(&MemoryOnly, "png", &data, Some(&workers.cache))
            .unwrap();
        assert!(matches!(
            rx.recv_blocking(),
            Ok(Output::Frame { source: (4, 5), .. })
        ));
        assert!(
            lookup(
                &workers.cache,
                Key::image(true, "png", 2048, &data).as_ref()
            )
            .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn stalled_locality_check_does_not_block_foreground_or_open_a_network_file() {
        use std::{path::Path, sync::mpsc};
        struct Slow(mpsc::Sender<()>, async_channel::Receiver<()>);
        impl Platform for Slow {
            fn places(&self) -> Vec<xfm_platform::Place> {
                unreachable!()
            }
            fn open(&self, _: &Path) -> std::io::Result<()> {
                unreachable!()
            }
            fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
                unreachable!()
            }
            fn preview_summary_access(&self, _: &Path) -> PreviewAccess {
                self.0.send(()).unwrap();
                let _ = self.1.recv_blocking();
                PreviewAccess::Network
            }
            fn preview_access(&self, _: &Path) -> PreviewAccess {
                panic!("network preview read")
            }
        }
        let (ready, started) = mpsc::channel();
        let (done, wait) = async_channel::bounded(1);
        let provider = Provider::start(Arc::new(Slow(ready, wait)), Arc::new).unwrap();
        let mut file = entry("png");
        file.path = r"Z:\QA\picture.png".into();
        file.size = Some(500);
        provider.prefetch(vec![file], 1024);
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let visible = provider.request(
            entry("txt"),
            1024,
            Some(StationSource::Clipboard(Arc::from(&b"ok"[..]))),
            false,
        );
        let (seen, result) = mpsc::channel();
        let read = std::thread::spawn(move || {
            let _ = seen.send(matches!(
                visible.recv_blocking(),
                Ok(Output::Document(_, None))
            ));
        });
        let arrived = result.recv_timeout(Duration::from_secs(2));
        done.send_blocking(()).unwrap();
        read.join().unwrap();
        assert_eq!(arrived, Ok(true));
    }
}
