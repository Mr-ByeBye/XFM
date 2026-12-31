use super::StationSource;
use super::document::{self, Document};
use crate::cache::{Cache, Key, Payload};
use async_channel::{Receiver, Sender};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    metadata::{LoopCount, Orientation},
};
use std::{
    io::Cursor,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use xfm_core::{Entry, Kind, NetworkOptions};
use xfm_platform::{Platform, PreviewAccess};

mod contact;
pub(crate) mod icon;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod mac;

#[cfg(all(test, target_os = "macos"))]
mod image_io_tests;
pub(crate) mod large;
mod pane;
mod prefetch;

type Bitmap = (RgbaImage, (u32, u32));
const READ_ERROR: &str = "读取失败或文件已变化, 请检查连接和读取权限";
const DECODE_ERROR: &str = "图片解码失败, 文件可能损坏或格式不受支持";
const PIXEL_LIMIT: &str = "图片预览上限为单边 32768 像素, 总计 1 亿像素";
const FULL_PIXELS: u64 = 16_777_216;
const FULL_BYTES: u64 = 64 * 1024 * 1024;
const FALLBACK_PIXELS: &str = "缩略图生成失败, 原图超过完整解码的 1678 万像素上限";
const FALLBACK_MEMORY: &str = "缩略图生成失败, 完整解码需要的像素内存超过 64 MiB";

// 普通预览,缩放回退和大图头部检查共用格式分派与解码预算
fn still_decoder(data: &[u8], format: ImageFormat) -> Result<impl ImageDecoder + '_, &'static str> {
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits());
    reader.into_decoder().map_err(decode_error)
}

fn decode_error(error: image::ImageError) -> &'static str {
    match error {
        image::ImageError::Limits(error) => match error.kind() {
            image::error::LimitErrorKind::DimensionError => PIXEL_LIMIT,
            _ => xfm_core::tr("图片解码超出内存限制"),
        },
        _ => DECODE_ERROR,
    }
}

pub(crate) fn oriented(
    image: xfm_platform::PreviewBitmap,
    orientation: Orientation,
) -> Option<Bitmap> {
    let mut pixels =
        DynamicImage::ImageRgba8(RgbaImage::from_raw(image.width, image.height, image.bgra)?);
    pixels.apply_orientation(orientation);
    let (w, h) = image.source;
    let source = match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (h, w),
        _ => (w, h),
    };
    Some((pixels.into_rgba8(), source))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfPage {
    pub index: u32,
    pub edge: u32,
    /// 顺时针旋转的直角数. 在后台处理, 原始页面尺寸始终按照文档方向返回.
    pub turns: u8,
}

pub enum Output<I> {
    /// 原图尚未解码完成. 草图不计入正式缓存, 不解除高清帧的超时检查
    ImageDraft {
        image: Option<I>,
        source: (u32, u32),
        edge: u32,
    },
    Summary(xfm_filesystem::preview::Summary),

    Album(
        Arc<crate::album::Album>,
        Option<xfm_filesystem::preview::Summary>,
    ),
    #[cfg(target_os = "macos")]
    NativePreview,
    Media(crate::media::Event),
    MediaFailed,
    Pdf(u32, Sender<PdfPage>),
    Page(PdfPage, Option<(I, (u32, u32))>),
    Archive(Box<super::archive::Archive>),
    Workbook(Arc<crate::table::Xlsx>),
    Delimited(Document, Arc<crate::table::Sheet>),
    Document(Document, Option<document::Cover<I>>),
    Text(document::stream::Slice, document::stream::Port),
    TextUpdate(u64, document::stream::Update),
    Icon {
        image: I,
        source: (u32, u32),
        sizes: Vec<u32>,
    },
    Frame {
        image: I,
        source: (u32, u32),
        delay: Duration,
    },
    /// 当前网络文件可以手动加载. 安全检查失败和格式本身不支持时不会发出此事件.
    Network(&'static str),
    /// 文件来源已确认为网络位置, 还没有实际内容, 不能解除首帧超时.
    NetworkSource,
    TextOffer(xfm_platform::FileStamp),
    Binary(xfm_platform::FileStamp),
    Info(Option<I>, &'static str),
}

#[derive(Default)]
pub struct PaneOptions {
    pub restore_album: bool,
    pub viewport: Option<(u32, u32)>,
    #[cfg(target_os = "macos")]
    pub native_view: bool,
    /// 仅交互预览允许准备暂停的播放器, 后台摘要与预取不打开媒体
    pub prepare_media: bool,
    pub station: Option<StationSource>,
    pub icon_size: u32,
    pub show_hidden: bool,
    pub network: NetworkOptions,
    /// 用户主动要求读取当前文件, 不改变后续文件的自动加载策略.
    pub manual: bool,
}

enum Target {
    LocalText(xfm_platform::FileStamp),
    Window(Option<StationSource>),
    FitImage(Box<dyn Fn((u32, u32)) -> u32 + Send + Sync>),
    Pane(PaneOptions),

    Album(PaneOptions, bool),

    Photo(Arc<crate::album::Album>, usize, Option<PaneOptions>),
}
impl Target {
    fn still_only(&self) -> bool {
        // 后台摘要和驿站缩略图只取首帧, 用户正在查看的窗格按原帧延时播放
        matches!(self, Self::Pane(opts) if !opts.prepare_media)
    }
}
struct Request<I> {
    render: fn(RgbaImage) -> I,
    file: Entry,
    target: Target,

    show_hidden: bool,
    icon_size: u32,
    edge: u32,
    out: Sender<Output<I>>,
}

// 一般只需一个线程. 当旧请求卡在不可取消的系统调用里, 允许另一个线程接手.
// 两者共用一个待办槽与一份缓存. 锁不会跨越文件读取, 解码或发送
struct Workers<I> {
    platform: Arc<dyn Platform>,
    busy: AtomicBool,
    cache: Mutex<Cache<I>>,
}
impl<I: Clone + Send + 'static> Workers<I> {
    fn start(self: &Arc<Self>, rx: Receiver<Request<I>>, primary: bool) -> std::io::Result<()> {
        let state = self.clone();
        std::thread::Builder::new()
            .name(
                if primary {
                    "xfm-preview"
                } else {
                    "xfm-preview-extra"
                }
                .into(),
            )
            .spawn(move || {
                while let Ok(req) = rx.recv_blocking() {
                    if primary {
                        state.busy.store(true, Ordering::Release);
                    }
                    if !req.out.is_closed() {
                        req.run(state.platform.as_ref(), &state.cache);
                    }
                    if primary {
                        state.busy.store(false, Ordering::Release);
                    }
                }
            })?;
        Ok(())
    }
}

/// 每个窗口独占一个 Provider. render 只在后台封装 BGRA 帧, 不操作窗口.
/// I 应为可共享的轻量句柄
pub struct Provider<I> {
    tx: Sender<Request<I>>,
    render: fn(RgbaImage) -> I,
    workers: Arc<Workers<I>>,
    rx: async_channel::WeakReceiver<Request<I>>,
    extra: AtomicBool,
    ahead: prefetch::Queue,
}

impl<I> Drop for Provider<I> {
    fn drop(&mut self) {
        self.ahead.cancel();
        self.tx.close();
        if let Ok(mut cache) = self.workers.cache.lock() {
            *cache = Cache::new();
        }
    }
}

impl<I: Clone + Send + 'static> Provider<I> {
    pub fn trim_idle(&self, all: bool) {
        self.ahead.cancel();
        if let Ok(mut cache) = self.workers.cache.try_lock() {
            cache.shrink(all);
        }
    }

    pub fn start(platform: Arc<dyn Platform>, render: fn(RgbaImage) -> I) -> std::io::Result<Self> {
        let (tx, rx) = async_channel::bounded(1);
        let workers = Arc::new(Workers {
            platform,
            busy: AtomicBool::new(false),
            cache: Mutex::new(Cache::new()),
        });
        let weak = rx.downgrade();
        workers.start(rx, true)?;
        Ok(Self {
            tx,
            render,
            workers,
            rx: weak,
            extra: AtomicBool::new(false),
            ahead: prefetch::Queue::default(),
        })
    }
    pub fn request(
        &self,
        file: Entry,
        edge: u32,
        station: Option<StationSource>,
        show_hidden: bool,
    ) -> Receiver<Output<I>> {
        self.enqueue(file, edge, Target::Window(station), 0, show_hidden)
    }

    /// 独立窗口仅提供尺寸计算规则, 文件读取和草图解码仍在原有预览工作线程执行
    pub fn request_fitted_image(
        &self,
        file: Entry,
        edge: u32,
        fit: impl Fn((u32, u32)) -> u32 + Send + Sync + 'static,
    ) -> Receiver<Output<I>> {
        self.enqueue(file, edge, Target::FitImage(Box::new(fit)), 0, false)
    }

    /// 未指定策略的固定窗格仅在后台确认本地可读后才解析内容.
    /// 窗格与独立窗口应分别持有 Provider, 避免互相替换尚未开始的请求.
    pub fn request_pane(&self, file: Entry, edge: u32, show_hidden: bool) -> Receiver<Output<I>> {
        self.request_pane_with(
            file,
            edge,
            PaneOptions {
                show_hidden,
                ..Default::default()
            },
        )
    }

    pub fn request_pane_with(
        &self,
        file: Entry,
        edge: u32,
        options: PaneOptions,
    ) -> Receiver<Output<I>> {
        let icon_size = options.icon_size;

        let show_hidden = options.show_hidden;
        self.enqueue(file, edge, Target::Pane(options), icon_size, show_hidden)
    }

    /// 驿站停靠后仍保留来源. 盘上文件同时执行窗格访问限制和驿站身份核验,
    /// 剪贴板仅使用原始字节, 不把显示名当成文件路径.
    pub fn request_station_pane(
        &self,
        file: Entry,
        edge: u32,
        source: StationSource,
        size: u32,
        show_hidden: bool,
    ) -> Receiver<Output<I>> {
        self.request_pane_with(
            file,
            edge,
            PaneOptions {
                station: Some(source),
                icon_size: size,
                show_hidden,
                ..Default::default()
            },
        )
    }

    /// 切换到 ICO 内嵌的指定尺寸, 0 表示按有效分辨率选择最大图层.
    pub fn request_icon(
        &self,
        file: Entry,
        edge: u32,
        pane: bool,
        size: u32,
    ) -> Receiver<Output<I>> {
        if pane {
            return self.request_pane_with(
                file,
                edge,
                PaneOptions {
                    icon_size: size,
                    ..Default::default()
                },
            );
        }
        self.enqueue(file, edge, Target::Window(None), size, false)
    }

    /// 驿站图标切换尺寸也必须保留文件身份或剪贴板字节.
    pub fn request_station_icon(
        &self,
        file: Entry,
        edge: u32,
        source: StationSource,
        size: u32,
    ) -> Receiver<Output<I>> {
        self.enqueue(file, edge, Target::Window(Some(source)), size, false)
    }

    pub fn request_local_text(
        &self,
        file: Entry,
        stamp: xfm_platform::FileStamp,
    ) -> Receiver<Output<I>> {
        self.enqueue(file, 0, Target::LocalText(stamp), 0, false)
    }

    fn enqueue(
        &self,
        file: Entry,
        edge: u32,
        target: Target,
        icon_size: u32,
        show_hidden: bool,
    ) -> Receiver<Output<I>> {
        self.ahead.cancel();
        let (out, rx) = async_channel::bounded(1);
        if self.workers.busy.load(Ordering::Acquire)
            && !self.extra.swap(true, Ordering::AcqRel)
            && let Some(queue) = self.rx.upgrade()
            && let Err(e) = self.workers.start(queue, false)
        {
            // 仍保留主线程和替换排队项的行为
            eprintln!("无法启动备用预览线程: {e}");
        }
        let _ = self.tx.force_send(Request {
            render: self.render,
            file,
            edge,
            icon_size,
            out,
            target,

            show_hidden,
        });
        rx
    }
}
fn lookup<I: Clone>(cache: &Mutex<Cache<I>>, key: Option<&Key>) -> Option<Payload<I>> {
    let key = key?;
    cache.lock().ok()?.get(Some(key)).cloned()
}
fn bgra(mut pixels: RgbaImage) -> RgbaImage {
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    pixels
}
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits
}
fn is_split_archive(path: &std::path::Path, ext: &str) -> bool {
    matches!(ext.as_bytes(), [b'r', b'0'..=b'9', b'0'..=b'9'])
        || (ext.len() == 3
            && ext.bytes().all(|v| v.is_ascii_digit())
            && path
                .file_stem()
                .and_then(|stem| std::path::Path::new(stem).extension())
                .is_some_and(|v| v.eq_ignore_ascii_case(std::ffi::OsStr::new("7z"))))
}
pub(crate) fn supported(ext: &str) -> bool {
    crate::embedded::supports(ext)
        || [
            "png", "bmp", "gif", "webp", "ico", "jpg", "jpeg", "jpe", "tif", "tiff", "svg", "avif",
        ]
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// 仅按列表已有信息筛选, 滚轮查找下一张时不读磁盘或分配临时字符串.
pub fn is_image(entry: &Entry) -> bool {
    entry.kind == Kind::File
        && entry
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(supported)
}
// 不低于视口所需的物理像素, 给解码器的整数取整保留一档余量
fn pane_edge((w, h): (u32, u32), (width, height): (u32, u32), limit: u32) -> u32 {
    if w.max(h) <= limit || w.min(h) == 0 || width.min(height) == 0 {
        return limit;
    }
    let ratio = (width as f64 / w as f64).min(height as f64 / h as f64);
    let pixels = (w.max(h) as f64 * ratio).ceil() as u32;
    pixels
        .min(limit)
        .max(512)
        .saturating_add(2)
        .next_multiple_of(128)
        .min(limit)
}

#[test]
fn fitted_pane_keeps_physical_resolution_and_small_originals() {
    assert_eq!(pane_edge((155, 58), (440, 700), 1024), 1024);
    assert_eq!(pane_edge((4000, 3000), (440, 770), 1024), 640);
    assert!(pane_edge((3000, 4000), (880, 1540), 1600) >= 1174);
    // 4:3 图片在 16:9 区域内等比适配, 实际只需 1440 x 1080
    assert_eq!(pane_edge((4000, 3000), (1920, 1080), 1920), 1536);
    assert_eq!(pane_edge((4000, 2250), (1920, 1080), 1920), 1920);
}

fn pixels_ok(w: u32, h: u32, max: u64) -> bool {
    w > 0 && h > 0 && w.max(h) <= 32768 && u64::from(w) * u64::from(h) <= max
}
impl<I: Clone + Send + 'static> Request<I> {
    fn pdf(&self, platform: &dyn Platform) -> Option<()> {
        use futures_lite::future::{block_on, or};

        let pdf = platform.open_pdf(&self.file.path)?;
        if pdf.count() == 0 {
            return None;
        }
        let (tx, rx) = async_channel::bounded(1);
        self.out.send_blocking(Output::Pdf(pdf.count(), tx)).ok()?;
        // 由视口发起首个请求, 交接到另一窗口时不必先解码首页.
        while !self.out.is_closed() {
            // 切换选中项时可先关闭输出, UI 中的翻页按钮可能还握有旧发送端.
            let Some(request) = block_on(or(
                async {
                    self.out.closed().await;
                    None
                },
                async { rx.recv().await.ok() },
            )) else {
                break;
            };
            let frame = pdf.page(request.index, request.edge).and_then(|bitmap| {
                if self.out.is_closed() || bitmap.width.max(bitmap.height) > request.edge {
                    return None;
                }
                let source = bitmap.source;
                let orientation = match request.turns % 4 {
                    1 => Orientation::Rotate90,
                    2 => Orientation::Rotate180,
                    3 => Orientation::Rotate270,
                    _ => Orientation::NoTransforms,
                };
                let (pixels, _) = oriented(bitmap, orientation)?;
                Some(((self.render)(pixels), source))
            });
            // 个别页面损坏不妨碍继续阅读.
            if self
                .out
                .send_blocking(Output::Page(request, frame))
                .is_err()
            {
                break;
            }
        }
        Some(())
    }
    fn text_session(&self, platform: &dyn Platform, ext: Option<&str>) -> Result<(), &'static str> {
        use document::stream::{Action, Session, Update};
        use futures_lite::future::{block_on, or};
        let open = || {
            xfm_filesystem::preview::local_text(platform, &self.file.path).map_err(|_| READ_ERROR)
        };
        let (mut file, stamp) = open()?;
        if let Target::LocalText(expected) = self.target {
            if stamp != expected {
                return Err("文件已变化, 请重新加载");
            }
        } else if ext.is_none() {
            use document::stream::{Probe, probe};
            match probe(&mut file, stamp.bytes)? {
                Probe::Binary
                    if stamp.bytes > 0
                        || self
                            .file
                            .path
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("bin")) =>
                {
                    let _ = self.out.send_blocking(Output::Binary(stamp));
                    return Ok(());
                }
                Probe::Binary => return Err("文件信息"),
                Probe::Ambiguous => {
                    let _ = self.out.send_blocking(Output::TextOffer(stamp));
                    return Ok(());
                }
                Probe::Text => {}
            }
        }
        if self.out.is_closed() {
            return Ok(());
        }
        let verify = ext.is_none() || matches!(ext, Some("csv" | "tsv"));
        let ext = ext.unwrap_or("txt");
        let mut state = Session::start(&mut file, stamp, None)?;
        let head = state.request(&mut file, stamp, ext, Action::Around(0), || {
            self.out.is_closed()
        })?;
        if verify
            && platform
                .file_ops()
                .and_then(|ops| ops.inspect_open_file(&file).ok())
                .is_none_or(|after| after.stamp != stamp)
        {
            return Err("文件已变化, 请重新加载");
        }
        drop(file);
        let (tx, rx) = async_channel::bounded(1);
        let Update::Show(slice, _) = head else {
            return Err(READ_ERROR);
        };
        if self.out.send_blocking(Output::Text(slice, tx)).is_err() {
            return Ok(());
        }
        while let Some((serial, action)) = block_on(or(
            async {
                self.out.closed().await;
                None
            },
            async { rx.recv().await.ok() },
        )) {
            let cancel = || self.out.is_closed() || !rx.is_empty();
            let result = open().and_then(|(mut file, stamp)| {
                let value = state.request(&mut file, stamp, ext, action, cancel)?;
                // 写入者可以继续追加. 禁止把已截短或被替换文件的内容作为原选区返回.
                if !matches!(value, Update::Unchanged) {
                    let ops = platform.file_ops().ok_or(READ_ERROR)?;
                    let after = ops.inspect(&self.file.path).map_err(|_| READ_ERROR)?.stamp;
                    if after.id != stamp.id
                        || after.bytes < stamp.bytes
                        || (after.bytes == stamp.bytes && after.modified != stamp.modified)
                    {
                        return Err("文件已变化, 请重新加载");
                    }
                }
                Ok(value)
            });
            if !cancel()
                && self
                    .out
                    .send_blocking(Output::TextUpdate(
                        serial,
                        result.unwrap_or_else(Update::Note),
                    ))
                    .is_err()
            {
                break;
            }
        }
        Ok(())
    }

    fn run(&self, platform: &dyn Platform, cache: &Mutex<Cache<I>>) {
        let entry = &self.file;
        let ext = entry
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let mut child_id = None;

        let (station, options) = match &self.target {
            Target::LocalText(_) => {
                if let Err(reason) = self.text_session(platform, None) {
                    let _ = self
                        .out
                        .send_blocking(Output::Info(None, xfm_core::tr(reason)));
                }
                return;
            }
            Target::Window(source) => (source.as_ref(), None),
            Target::FitImage(_) => (None, None),
            Target::Pane(opts) => (opts.station.as_ref(), Some(opts)),

            Target::Album(opts, automatic) => return self.album(platform, opts, *automatic),

            Target::Photo(album, index, opts) => {
                if crate::media::is_video(&ext) && !album.remote {
                    let tile = album.read_child(
                        platform,
                        *index,
                        u64::MAX,
                        || self.out.is_closed(),
                        |_, stamp| crate::album::poster(platform, &entry.path, stamp, self.edge),
                    );
                    if let Some((pixels, source)) = tile {
                        self.frame(pixels, source, Duration::ZERO);
                    } else {
                        let _ = self
                            .out
                            .send_blocking(Output::Info(None, xfm_core::tr("视频封面不可用")));
                    }
                    return;
                }
                child_id = crate::album::child_id(platform, album, *index, || self.out.is_closed());
                if child_id.is_none() {
                    let _ = self.out.send_blocking(Output::Info(
                        None,
                        xfm_core::tr("图片来源已变化, 请重新加载"),
                    ));
                    return;
                }
                (None, opts.as_ref())
            }
        };
        let pane = options.is_some();
        // 驿站身份检查也会访问文件, 必须先通过访问策略.
        let plan = if let Some(opts) = options
            && !matches!(station, Some(StationSource::Clipboard(_)))
        {
            match pane::check(
                platform,
                entry,
                &ext,
                opts,
                || {
                    let _ = self.out.send_blocking(Output::NetworkSource);
                },
                || self.out.is_closed(),
            ) {
                Ok(plan) => Some(plan),
                Err(hold) => {
                    let output = match hold {
                        pane::Hold::Info(s) => Output::Info(None, s),

                        pane::Hold::Manual(s) => Output::Network(s),

                        pane::Hold::Cancelled => return,
                    };
                    let _ = self.out.send_blocking(output);
                    return;
                }
            }
        } else {
            None
        };
        if self.out.is_closed() {
            return;
        }
        // 驿站剪贴板的名称仅用于显示, 不可当作工作目录下的相对路径读取
        match station {
            Some(StationSource::Clipboard(bytes)) => {
                let reason = if ext == "txt" {
                    if bytes.len() <= 2 * 1024 * 1024
                        && let Ok(text) = std::str::from_utf8(bytes)
                    {
                        let doc =
                            Document::plain(text.to_owned(), xfm_core::tr("剪贴板 UTF-8").into());
                        let _ = self.out.send_blocking(Output::Document(doc, None));
                        return;
                    }
                    xfm_core::tr("无法读取文本或超过 2 MiB")
                } else {
                    if bytes.len() > 32 * 1024 * 1024 {
                        xfm_core::tr("剪贴板图片预览上限为 32 MiB")
                    } else {
                        match self.decode(platform, &ext, bytes, None) {
                            Ok(()) => return,
                            Err(reason) => reason,
                        }
                    }
                };
                let _ = self.out.send_blocking(Output::Info(None, reason));
                return;
            }
            // 在通用驿站路径检查之前区分网络位置, 本地摘要直接核对打开的句柄
            source
                if entry.kind == Kind::Directory || (entry.kind == Kind::File && ext == "exe") =>
            {
                let expected = match source {
                    Some(StationSource::Path(id)) => Some(*id),
                    _ => None,
                };
                let output = match xfm_filesystem::preview::summary(
                    platform,
                    entry,
                    expected,
                    self.show_hidden,
                    || self.out.is_closed(),
                ) {
                    Ok(xfm_filesystem::preview::Summary::Status(reason)) if pane => {
                        Output::Info(None, reason)
                    }
                    Ok(value) => Output::Summary(value),
                    Err(_) if self.out.is_closed() => return,
                    Err(error) => Output::Info(
                        None,
                        match error.kind() {
                            std::io::ErrorKind::PermissionDenied => xfm_core::tr("没有读取权限"),
                            std::io::ErrorKind::NotFound => xfm_core::tr("来源已移走或删除"),
                            _ => xfm_core::tr("无法读取预览, 请检查来源和读取权限"),
                        },
                    ),
                };
                let _ = self.out.send_blocking(output);
                return;
            }
            Some(StationSource::Path(id)) => {
                let actual = plan.as_ref().and_then(|p| p.source).or_else(|| {
                    let file = platform.file_ops()?.inspect(&entry.path).ok()?;
                    matches!(
                        file.stamp.kind,
                        xfm_platform::ObjectKind::File | xfm_platform::ObjectKind::Directory
                    )
                    .then_some(file.stamp.id)
                });
                if actual != Some(*id) {
                    let _ = self.out.send_blocking(Output::Info(
                        None,
                        xfm_core::tr("来源已变化或无法访问, 请重新核对"),
                    ));
                    return;
                }
            }
            _ => {}
        }
        let access = if let Some(plan) = &plan {
            plan.access
        } else if entry.symlink {
            PreviewAccess::Link
        } else {
            platform.preview_access(&entry.path)
        };
        if !pane
            && access == PreviewAccess::Network
            && self.out.send_blocking(Output::NetworkSource).is_err()
        {
            return;
        }
        if self.out.is_closed() {
            return;
        }
        let local = access == PreviewAccess::Local && station.is_none();
        let read_limit = plan.as_ref().map_or(usize::MAX, |p| p.limit);
        let expected = match station {
            Some(StationSource::Path(id)) => Some(*id),
            _ => child_id.or_else(|| plan.as_ref().and_then(|p| p.source)),
        };
        #[cfg(target_os = "macos")]
        if (entry.kind == Kind::File || xfm_core::is_iwork_package(entry))
            && options.is_some_and(|o| o.native_view)
            && (access == PreviewAccess::Local
                || (access == PreviewAccess::Network
                    && (ext == "pdf"
                        || (options.is_some_and(|o| o.manual)
                            && super::media::playback_mime(&ext).is_some()))))
        {
            let _ = self.out.send_blocking(Output::NativePreview);
            return;
        }
        if access.readable() && entry.kind == Kind::File && crate::embedded::supports(&ext) {
            let cancelled = || self.out.is_closed();
            let max = crate::album::limit(&ext, access == PreviewAccess::Network, 32);
            let result = xfm_filesystem::preview::with_checked_file(
                platform,
                &entry.path,
                expected,
                read_limit.min(max as usize),
                &cancelled,
                |file, len| {
                    Ok(crate::embedded::decode(
                        platform, file, len, &ext, self.edge, &cancelled,
                    ))
                },
            );
            if cancelled() {
                return;
            }
            if let Ok(Some((pixels, source))) = result {
                self.frame(pixels, source, Duration::ZERO);
                return;
            }
            let reason = if ext == "epub" {
                xfm_core::tr("未找到可用的 EPUB 封面")
            } else {
                xfm_core::tr("未找到可用的内嵌预览, 文件可能已损坏或超出限制")
            };
            let _ = self.out.send_blocking(Output::Info(None, reason));
            return;
        }
        let reason = if !access.readable() {
            match access {
                PreviewAccess::Placeholder => xfm_core::tr("云端占位文件, 未下载内容"),
                PreviewAccess::Link => xfm_core::tr("链接或重解析点, 未读取目标内容"),
                _ => xfm_core::tr("无法访问文件, 请检查连接和读取权限"),
            }
        } else if entry.kind == Kind::File && is_split_archive(&entry.path, &ext) {
            xfm_core::tr("暂不支持分卷压缩包预览")
        } else if entry.kind == Kind::File && matches!(ext.as_str(), "7z" | "rar") {
            use xfm_filesystem::preview::archive::{Failure, read_index_checked};
            let out = self.out.clone();
            match read_index_checked(platform, &entry.path, &ext, expected, move || {
                out.is_closed()
            }) {
                Ok(index) => {
                    if let Some(archive) =
                        super::archive::Archive::from_index(&ext, index, || self.out.is_closed())
                    {
                        let _ = self.out.send_blocking(Output::Archive(Box::new(archive)));
                        return;
                    }
                    xfm_core::tr("压缩包目录超出预览限制或路径无效")
                }
                Err(Failure::Cancelled) => return,
                Err(Failure::Encrypted) => xfm_core::tr("压缩包目录已加密, 无法预览"),
                Err(Failure::Volume) => xfm_core::tr("暂不支持分卷压缩包预览"),
                Err(Failure::Limit) => xfm_core::tr("压缩包目录超出预览限制"),
                Err(Failure::Access) => xfm_core::tr("无法读取压缩包, 请检查连接和读取权限"),
                Err(Failure::Changed) => xfm_core::tr("读取期间文件发生变化, 请重新预览"),
                Err(Failure::Invalid) => {
                    xfm_core::tr("无法读取压缩包目录, 文件可能已损坏或格式不受支持")
                }
            }
        } else if entry.kind == Kind::File && super::package::supports(&ext) {
            let listing = super::package::listing(&ext);
            if access == PreviewAccess::Local
                && matches!(xfm_core::office_family(&ext), Some("pptx" | "docx"))
                && platform.preview_summary_access(&entry.path) == PreviewAccess::Local
            {
                let cancel = || self.out.is_closed();
                if let Ok(Some(doc)) = xfm_filesystem::preview::with_checked_file(
                    platform,
                    &entry.path,
                    expected,
                    read_limit,
                    &cancel,
                    |file, _| Ok(super::package::parse_file(&ext, file, cancel)),
                ) {
                    if !cancel() {
                        let cover = doc.book().and_then(|b| b.cover(platform, self.render));
                        let _ = self.out.send_blocking(Output::Document(doc, cover));
                    }
                    return;
                }
                let _ = self.out.send_blocking(Output::Info(
                    None,
                    xfm_core::tr("无法读取目录或文档, 文件可能已加密, 损坏或超出预览限制"),
                ));
                return;
            }
            let result = if listing {
                xfm_filesystem::preview::zip_directory_checked(
                    platform,
                    &entry.path,
                    expected,
                    || self.out.is_closed(),
                )
            } else {
                xfm_filesystem::preview::read_checked(
                    platform,
                    &entry.path,
                    expected,
                    read_limit.min(32 * 1024 * 1024),
                    || self.out.is_closed(),
                )
            };
            if let Ok(bytes) = result
                && !self.out.is_closed()
                && let Some(output) = if listing {
                    super::package::directory(&ext, bytes, || self.out.is_closed())
                        .map(|a| Output::Archive(Box::new(a)))
                } else if xfm_core::office_family(&ext) == Some("xlsx") {
                    super::table::Xlsx::open(bytes, || self.out.is_closed())
                        .map(|book| Output::Workbook(Arc::new(book)))
                } else {
                    super::package::parse(&ext, bytes, || self.out.is_closed())
                        .map(|doc| Output::Document(doc, None))
                }
            {
                let _ = self.out.send_blocking(output);
                return;
            }
            xfm_core::tr("无法读取目录或文档, 文件可能已加密, 损坏或超出预览限制")
        } else if entry.kind == Kind::File && ext == "pdf" {
            if self.pdf(platform).is_some() {
                return;
            }
            xfm_core::tr("无法读取 PDF, 可能已加密, 损坏或超过 128 MiB")
        } else if entry.kind == Kind::File
            && let Some(mime) = super::media::playback_mime(&ext)
        {
            if super::media::run(platform, &entry.path, mime, &self.out).is_some() {
                return;
            }
            let _ = self.out.send_blocking(Output::MediaFailed);
            return;
        } else if local
            && entry.kind == Kind::File
            && document::supports(&ext)
            && (!matches!(ext.as_str(), "md" | "markdown" | "mdown")
                || entry.size.is_some_and(|n| n > 128 * 1024))
        {
            if let Err(reason) = self.text_session(platform, Some(&ext))
                && !self.out.is_closed()
            {
                let _ = self
                    .out
                    .send_blocking(Output::Info(None, xfm_core::tr(reason)));
            }
            return;
        } else if entry.kind == Kind::File && document::supports(&ext) {
            match xfm_filesystem::preview::read_checked(
                platform,
                &entry.path,
                expected,
                read_limit.min(2 * 1024 * 1024),
                || self.out.is_closed(),
            ) {
                Ok(bytes) if !self.out.is_closed() => {
                    if matches!(ext.as_str(), "csv" | "tsv") {
                        let output = Document::parse_owned(&ext, bytes)
                            .and_then(|doc| {
                                crate::table::parse(&ext, &doc.text(true).body, false, || {
                                    self.out.is_closed()
                                })
                                .map(|sheet| Output::Delimited(doc, Arc::new(sheet)))
                            })
                            .unwrap_or_else(|| {
                                Output::Info(
                                    None,
                                    xfm_core::tr("无法识别文本编码或文件含二进制内容"),
                                )
                            });
                        let _ = self.out.send_blocking(output);
                        return;
                    }
                    let key = Key::document(local, &ext, &bytes);
                    if let Some(Payload::Document(doc)) = lookup(cache, key.as_ref()) {
                        let _ = self.out.send_blocking(Output::Document(doc, None));
                        return;
                    }
                    if let Some(doc) = Document::parse_owned(&ext, bytes) {
                        if self.out.is_closed() {
                            return;
                        }
                        if let Some(key) = key
                            && let Ok(mut cache) = cache.lock()
                        {
                            cache.insert(key, Payload::Document(doc.clone()));
                        }
                        let _ = self.out.send_blocking(Output::Document(doc, None));
                        return;
                    }
                    xfm_core::tr("无法识别文本编码或文件含二进制内容")
                }
                _ => xfm_core::tr("无法读取或文本超过 2 MiB"),
            }
        } else if entry.kind == Kind::File
            && matches!(ext.as_str(), "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst")
        {
            xfm_core::tr("暂不支持此压缩格式, 可预览 7Z, RAR, ZIP, JAR, APK, EPUB 和 CBZ")
        } else if entry.kind != Kind::File || !supported(&ext) {
            if local
                && entry.kind == Kind::File
                && !entry.symlink
                && expected.is_none()
                && !entry
                    .details
                    .attributes()
                    .is_some_and(|a| a.offline || a.link)
                && self.text_session(platform, None).is_ok()
            {
                return;
            }
            xfm_core::tr("文件信息")
        } else {
            // 原文件或高清帧超过缓存预算时直接从同一只读句柄缩放
            // 读取失败时仍沿用原有受限回退, 不放宽网络, 驿站或链接策略
            if cfg!(any(windows, target_os = "macos"))
                && local
                && read_limit == usize::MAX
                && matches!(ext.as_str(), "jpg" | "jpeg" | "jpe")
                && entry.size.is_some_and(|n| {
                    (n > crate::cache::IMAGE_INPUT_LIMIT as u64
                        || (matches!(self.target, Target::FitImage(_)) && n > 1024 * 1024))
                        && n <= 32 * 1024 * 1024
                })
                && let Ok((pixels, source)) = large::decode(
                    platform,
                    &entry.path,
                    expected,
                    &ext,
                    |data, size, orientation| self.fitted_edge(data, size, orientation, true),
                    || self.out.is_closed(),
                )
            {
                if !self.out.is_closed() {
                    self.frame(pixels, source, Duration::ZERO);
                }
                return;
            }
            let limit = if ext == "svg" {
                2 * 1024 * 1024
            } else {
                32 * 1024 * 1024
            };
            match xfm_filesystem::preview::read_checked(
                platform,
                &entry.path,
                expected,
                read_limit.min(limit),
                || self.out.is_closed(),
            ) {
                Ok(data) if !self.out.is_closed() => {
                    // 网络缓存也仅用实际内容摘要命中. 路径和时间戳相同不代表内容相同.
                    let cacheable =
                        local || (station.is_none() && access == PreviewAccess::Network);
                    let edge = if local
                        && let Target::Pane(opts) = &self.target
                        && let Some(area) = opts.viewport
                        && large::supported(&ext)
                        && let Some((size, orientation)) = large::fit_header(&data, &ext)
                    {
                        let edge =
                            pane_edge(crate::album::displayed(size, orientation), area, self.edge);
                        if edge < self.edge {
                            let _ = self.out.send_blocking(Output::ImageDraft {
                                image: None,
                                source: size,
                                edge,
                            });
                        }
                        edge
                    } else if local
                        && matches!(self.target, Target::FitImage(_))
                        && let Some((size, orientation)) = large::fit_header(&data, &ext)
                    {
                        self.fitted_edge(&data, size, orientation, false)
                            .unwrap_or(self.edge)
                    } else {
                        self.edge
                    };
                    match self.decode_at(platform, &ext, &data, cacheable.then_some(cache), edge) {
                        Ok(()) => return,
                        Err(reason) => reason,
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                    if self.out.is_closed() {
                        return;
                    }

                    if access == PreviewAccess::Local && large::supported(&ext) {
                        match large::decode(
                            platform,
                            &entry.path,
                            expected,
                            &ext,
                            |data, size, orientation| {
                                self.fitted_edge(data, size, orientation, false)
                            },
                            || self.out.is_closed(),
                        ) {
                            Ok((pixels, source)) => {
                                let _ = self.frame(pixels, source, Duration::ZERO);
                                return;
                            }
                            Err(reason) => {
                                let _ = self.out.send_blocking(Output::Info(None, reason));
                                return;
                            }
                        }
                    }
                    if ext == "svg" {
                        xfm_core::tr("SVG 预览上限为 2 MiB")
                    } else if access == PreviewAccess::Network {
                        xfm_core::tr("网络图片预览上限为 32 MiB")
                    } else {
                        xfm_core::tr("此格式图片预览上限为 32 MiB")
                    }
                }
                _ => READ_ERROR,
            }
        };
        if self.out.is_closed() {
            return;
        }
        // 先交付错误说明, 可选的 Shell 图标读取即使阻塞也不会遮住错误
        if self.out.send_blocking(Output::Info(None, reason)).is_err() {
            return;
        }
        if !pane
            && local
            && !self.out.is_closed()
            && let Some(icon) = platform
                .file_icon(&xfm_platform::FileIconKind::Preview {
                    path: entry.path.clone(),
                    bytes: entry.size,
                    modified: entry.modified,
                    pixels: 64,
                    image: xfm_platform::PreviewImage::SystemIcon,
                })
                .and_then(|i| RgbaImage::from_raw(i.size, i.size, i.bgra))
                .map(self.render)
        {
            let _ = self.out.send_blocking(Output::Info(Some(icon), reason));
        }
    }
    fn frame(&self, pixels: RgbaImage, source: (u32, u32), delay: Duration) -> Option<()> {
        self.out
            .send_blocking(Output::Frame {
                image: (self.render)(pixels),
                source,
                delay,
            })
            .ok()
    }
    fn fitted_edge(
        &self,
        data: &[u8],
        size: (u32, u32),
        orientation: Orientation,
        try_stream: bool,
    ) -> Option<u32> {
        let Target::FitImage(fit) = &self.target else {
            return Some(self.edge);
        };
        let source = crate::album::displayed(size, orientation);
        let edge = fit(source).clamp(1, 4096);
        // 可缓存的帧保留按内容摘要命中的路径, 回退前不发送重复草图
        if try_stream
            && (size.0.max(size.1) <= edge
                || (self
                    .file
                    .size
                    .is_some_and(|n| n <= crate::cache::IMAGE_INPUT_LIMIT as u64)
                    && crate::cache::fits_scaled_image(size, edge)))
        {
            return None;
        }
        let draft = if data.starts_with(&[0xff, 0xd8, 0xff]) {
            crate::album::jpeg_draft(data, size, orientation, &|| self.out.is_closed())
        } else {
            None
        };
        if !self.out.is_closed() {
            let _ = self.out.send_blocking(Output::ImageDraft {
                image: draft.map(self.render),
                source,
                edge,
            });
        }
        Some(edge)
    }
    fn decode(
        &self,
        platform: &dyn Platform,
        ext: &str,
        data: &[u8],
        cache: Option<&Mutex<Cache<I>>>,
    ) -> Result<(), &'static str> {
        self.decode_at(platform, ext, data, cache, self.edge)
    }
    fn decode_at(
        &self,
        platform: &dyn Platform,
        ext: &str,
        data: &[u8],
        cache: Option<&Mutex<Cache<I>>>,
        edge: u32,
    ) -> Result<(), &'static str> {
        if self.out.is_closed() {
            return Err(READ_ERROR);
        }
        if ext == "ico" && data.starts_with(&[0, 0, 1, 0]) {
            return self.icon(data, cache);
        }
        let key = Key::image(cache.is_some(), ext, edge, data);
        if let Some(Payload::Image { frame, source, .. }) =
            cache.and_then(|c| lookup(c, key.as_ref()))
        {
            return self
                .out
                .send_blocking(Output::Frame {
                    image: frame,
                    source,
                    delay: Duration::ZERO,
                })
                .map_err(|_| READ_ERROR);
        }
        if self.out.is_closed() {
            return Err(DECODE_ERROR);
        }
        let (pixels, source) = if ext == "svg" {
            svg(data, edge).ok_or(xfm_core::tr("无法解析 SVG 图片"))?
        } else {
            let fmt = image::guess_format(data).map_err(decode_error)?;
            match fmt {
                ImageFormat::Gif => {
                    return self
                        .animate(|| image::codecs::gif::GifDecoder::new(Cursor::new(data)).ok());
                }
                ImageFormat::WebP
                    if image::codecs::webp::WebPDecoder::new(Cursor::new(data))
                        .map_err(decode_error)?
                        .has_animation() =>
                {
                    return self
                        .animate(|| image::codecs::webp::WebPDecoder::new(Cursor::new(data)).ok());
                }
                ImageFormat::Avif => platform
                    .decode_preview(data, edge)
                    .and_then(|bitmap| oriented(bitmap, Orientation::NoTransforms))
                    .ok_or(xfm_core::tr("无法解码 AVIF, 请检查图片或系统解码器"))?,
                ImageFormat::Jpeg
                | ImageFormat::Png
                | ImageFormat::WebP
                | ImageFormat::Ico
                | ImageFormat::Tiff
                | ImageFormat::Bmp => still(platform, data, fmt, edge, 100_000_000, || {
                    self.out.is_closed()
                })?,
                _ => return Err(DECODE_ERROR),
            }
        };
        if self.out.is_closed() {
            return Err(DECODE_ERROR);
        }
        let bytes = pixels.as_raw().capacity();
        let image = (self.render)(pixels);
        if let (Some(cache), Some(key)) = (cache, key)
            && let Ok(mut cache) = cache.lock()
        {
            cache.insert(
                key,
                Payload::Image {
                    frame: image.clone(),
                    source,
                    bytes,
                },
            );
        }
        self.out
            .send_blocking(Output::Frame {
                image,
                source,
                delay: Duration::ZERO,
            })
            .map_err(|_| READ_ERROR)
    }
}

pub(crate) fn still(
    platform: &dyn Platform,
    data: &[u8],
    fmt: ImageFormat,
    edge: u32,
    pixel_limit: u64,
    cancel: impl Fn() -> bool,
) -> Result<Bitmap, &'static str> {
    if cancel() {
        return Err(READ_ERROR);
    }
    // JPEG 解码器会复制输入.Mac 缩放时先用短前缀读取尺寸与 EXIF,
    // 碰到长元数据再用完整输入, 不将部分 JPEG 传给像素解码器.
    let prefix = (cfg!(target_os = "macos") && fmt == ImageFormat::Jpeg && data.len() > 128 * 1024)
        .then(|| still_decoder(&data[..128 * 1024], fmt).ok())
        .flatten();
    let partial = prefix.is_some();
    let mut decoder = match prefix {
        Some(d) => d,
        None => still_decoder(data, fmt)?,
    };
    let (w, h) = decoder.dimensions();
    if !pixels_ok(w, h, pixel_limit) {
        return Err(PIXEL_LIMIT);
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let fallback_error = if !pixels_ok(w, h, FULL_PIXELS) {
        Some(FALLBACK_PIXELS)
    } else if decoder.total_bytes() > FULL_BYTES {
        Some(FALLBACK_MEMORY)
    } else {
        None
    };
    let scale = w.max(h) > edge || fallback_error.is_some();
    if scale || partial {
        drop(decoder);
        if cancel() {
            return Err(READ_ERROR);
        }
        if scale
            && let Some(image) = platform.decode_preview(data, edge)
            && image.source == (w, h)
            && image.width > 0
            && image.height > 0
            && image.width.max(image.height) <= edge
        {
            if cancel() {
                return Err(READ_ERROR);
            }
            if let Some(bitmap) = oriented(image, orientation) {
                return Ok(bitmap);
            }
        }
        if let Some(reason) = fallback_error {
            return Err(reason);
        }
        if cancel() {
            return Err(READ_ERROR);
        }
        decoder = still_decoder(data, fmt)?;
    }
    if cancel() {
        return Err(READ_ERROR);
    }
    let mut img = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    if cancel() {
        return Err(DECODE_ERROR);
    }
    img.apply_orientation(orientation);
    let source = (img.width(), img.height());
    if w.max(h) > edge {
        img = img.resize(edge, edge, image::imageops::FilterType::Triangle);
    }
    Ok((bgra(img.into_rgba8()), source))
}

impl<I: Clone + Send + 'static> Request<I> {
    fn animate<'a, D: AnimationDecoder<'a> + ImageDecoder + 'a>(
        &self,
        make: impl Fn() -> Option<D>,
    ) -> Result<(), &'static str> {
        let mut rounds = 0;
        loop {
            let mut decoder = make().ok_or(DECODE_ERROR)?;
            decoder.set_limits(limits()).map_err(decode_error)?;
            let (w, h) = decoder.dimensions();
            if !pixels_ok(w, h, 4_194_304) {
                return Err(xfm_core::tr("动画画布预览上限为 4194304 像素"));
            }
            let repeat = decoder.loop_count();
            let mut count = 0;
            for frame in decoder.into_frames() {
                if self.out.is_closed() {
                    return Ok(());
                }
                let frame = frame.map_err(decode_error)?;
                if self.target.still_only() {
                    let _ = self.frame(bgra(frame.into_buffer()), (w, h), Duration::ZERO);
                    return Ok(());
                }
                let (num, den) = frame.delay().numer_denom_ms();
                let ms = (num / den.max(1)).clamp(16, 60000);
                // 接收端在帧解码期间关闭同样属于正常取消
                if self
                    .frame(
                        bgra(frame.into_buffer()),
                        (w, h),
                        Duration::from_millis(ms.into()),
                    )
                    .is_none()
                {
                    return Ok(());
                }
                count += 1;
            }
            rounds += 1;
            if count < 2 || matches!(repeat,LoopCount::Finite(n) if rounds>=n.get()) {
                return (count > 0).then_some(()).ok_or(DECODE_ERROR);
            }
        }
    }
}

pub(crate) fn svg(data: &[u8], edge: u32) -> Option<(RgbaImage, (u32, u32))> {
    use resvg::{tiny_skia, usvg};
    // 只解析明文 SVG, 禁止解析器沿文件路径或内嵌 URI 加载其他资源
    let mut opts = usvg::Options::default();
    opts.image_href_resolver.resolve_string = Box::new(|_, _| None);
    opts.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
    let tree = usvg::Tree::from_str(std::str::from_utf8(data).ok()?, &opts).ok()?;
    let size = tree.size();
    let scale = edge.min(2048) as f32 / size.width().max(size.height());
    let (w, h) = (
        (size.width() * scale).round().max(1.) as u32,
        (size.height() * scale).round().max(1.) as u32,
    );
    let mut map = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut map.as_mut(),
    );
    let mut bytes = map.take();
    for p in bytes.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        let a = u16::from(p[3]);
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = (u16::from(*c) * 255 / a).min(255) as u8;
            }
        }
    }
    Some((
        RgbaImage::from_raw(w, h, bytes)?,
        (
            size.width().round().max(1.) as u32,
            size.height().round().max(1.) as u32,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) struct MemoryOnly;
    impl Platform for MemoryOnly {
        fn places(&self) -> Vec<xfm_platform::Place> {
            unreachable!()
        }
        fn open(&self, _: &std::path::Path) -> std::io::Result<()> {
            unreachable!()
        }
        fn is_hidden(&self, _: &std::path::Path, _: Option<&std::fs::Metadata>) -> bool {
            unreachable!()
        }
        fn preview_access(&self, _: &std::path::Path) -> PreviewAccess {
            panic!("clipboard preview attempted file access")
        }

        fn preview_summary_access(&self, _: &std::path::Path) -> PreviewAccess {
            PreviewAccess::Network
        }
    }

    #[test]
    fn small_slide_cover_preserves_its_transform_and_skips_later_pages() {
        use crate::document::{Book, Shape, Slide};
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[80; 24], 4, 2, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut book = Book::default();
        book.pictures.push(bytes);
        let slide = Slide {
            image: None,
            crop: [0.; 4],
            size: [1600., 900.],
            background: 0xffffff,
            shapes: vec![Shape {
                picture: Some(0),
                rect: [0., 0., 1., 1.],
                flip: [true, false],
                ..Default::default()
            }],
        };
        book.layouts.push((0, slide));
        let load = |b: &Book| b.cover(&MemoryOnly, |frame| frame.dimensions());
        let cover = load(&book).unwrap();
        assert_eq!(
            (cover.index, cover.flip, cover.frame),
            (0, [true, false], (4, 2))
        );
        book.layouts[0].0 = 22;
        assert!(load(&book).is_none());
        book.layouts[0].0 = 0;
        book.layouts[0].1.shapes[0].rect[2] = 0.1;
        assert!(load(&book).is_none());
        book.layouts[0].1.image = Some(0);
        assert_eq!(load(&book).unwrap().flip, [false; 2]);
        book.pictures[0].resize(512 * 1024 + 1, 0);
        assert!(load(&book).is_none());
    }

    #[test]
    fn compressed_size_is_not_the_full_decode_budget() {
        // 只改测试 BMP 的尺寸字段, 必须在尝试分配完整像素之前拒绝.
        let mut data = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(2, 2)
            .write_to(&mut data, ImageFormat::Bmp)
            .unwrap();
        let mut data = data.into_inner();
        data[18..22].copy_from_slice(&6000u32.to_le_bytes());
        data[22..26].copy_from_slice(&4000u32.to_le_bytes());
        let decode = |cancel| {
            still(
                &MemoryOnly,
                &data,
                ImageFormat::Bmp,
                2048,
                100_000_000,
                || cancel,
            )
        };
        assert_eq!(
            decode(false).unwrap_err(),
            "缩略图生成失败, 原图超过完整解码的 1678 万像素上限"
        );
        assert_ne!(decode(true).unwrap_err(), PIXEL_LIMIT);
    }

    #[test]
    fn network_station_summaries_do_not_attempt_source_or_shell_reads() {
        use xfm_filesystem::preview::Summary;
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        for kind in [Kind::File, Kind::Directory] {
            let entry = Entry {
                kind,
                path: std::env::temp_dir().join("clip.EXE"),
                label: Default::default(),
                symlink: false,
                hidden: false,
                size: None,
                modified: None,
                details: Default::default(),
            };
            let source = Some(StationSource::Path(xfm_platform::FileId(1, 2)));
            let output = provider
                .request(entry, 64, source, false)
                .recv_blocking()
                .unwrap();
            assert!(matches!(
                output,
                Output::Summary(Summary::Status("网络位置, 仅显示已有属性"))
            ));
        }
    }

    pub(super) fn entry(ext: &str) -> Entry {
        Entry {
            path: format!("clip.{ext}").into(),
            // 共享测试会用临时路径承载多种格式, 保留请求定义的名称和扩展名
            label: xfm_core::EntryLabel::custom(format!("clip.{ext}").into(), Some(ext.into())),
            kind: Kind::File,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        }
    }

    #[test]
    fn station_clipboard_previews_stay_in_memory_and_paths_require_identity() {
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(2, 3)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        for pane in [false, true] {
            let request = |ext, bytes| {
                let source = StationSource::Clipboard(bytes);
                let output = if pane {
                    provider.request_station_pane(entry(ext), 64, source, 0, false)
                } else {
                    provider.request(entry(ext), 64, Some(source), false)
                };
                output.recv_blocking().unwrap()
            };
            assert!(matches!(
                request("txt", Arc::from("中文".as_bytes())),
                Output::Document(_, None)
            ));
            assert!(matches!(
                request("png", Arc::from(png.get_ref().as_slice())),
                Output::Frame { source: (2, 3), .. }
            ));
        }
        for ext in ["txt", "pdf", "mp4"] {
            let invalid = provider.request(
                entry(ext),
                64,
                Some(StationSource::Path(xfm_platform::FileId(1, 2))),
                false,
            );
            assert!(matches!(
                invalid.recv_blocking().unwrap(),
                Output::Info(None, "来源已变化或无法访问, 请重新核对")
            ));
        }
    }

    #[test]
    fn avif_detection_is_independent_of_optional_encoders() {
        use ImageFormat::*;
        assert!(supported("avif"));
        assert_eq!(image::guess_format(b"\0\0\0\x20ftypavif").unwrap(), Avif);
        for format in [Avif, OpenExr, Qoi, Hdr, Pnm, Farbfeld, Tga] {
            assert!(!format.writing_enabled(), "{format:?}");
        }
    }

    #[test]
    fn common_formats_decode_and_convert_to_clipboard_png() {
        use ImageFormat::*;
        let source = DynamicImage::ImageRgba8(RgbaImage::from_fn(8, 8, |x, y| {
            image::Rgba([x as u8 * 30, y as u8 * 30, 80, 255])
        }));
        for format in [Jpeg, Png, Gif, WebP, Bmp, Ico, Tiff] {
            let mut data = Cursor::new(Vec::new());
            source.write_to(&mut data, format).unwrap();
            assert_eq!(image::guess_format(data.get_ref()).unwrap(), format);
            let decoded = image::load_from_memory_with_format(data.get_ref(), format).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (8, 8));
            // 与 GPUI 的剪贴板转换相同, 不接触真实剪贴板. JPEG 从解码后的像素开始比较
            let mut png = Cursor::new(Vec::new());
            decoded.write_to(&mut png, Png).unwrap();
            let copy = image::load_from_memory_with_format(png.get_ref(), Png).unwrap();
            assert_eq!(copy.to_rgba8(), decoded.to_rgba8(), "{format:?}");
        }
    }

    #[test]
    fn svg_is_scaled_and_cannot_fetch_linked_resources() {
        let data = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect width="20" height="20" fill="red"/>
            <image x="20" width="20" height="20" href="data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='20'%20height='20'%3E%3Crect%20width='20'%20height='20'/%3E%3C/svg%3E"/>
        </svg>"#;
        let (pixels, source) = svg(data, 80).unwrap();
        assert_eq!(source, (40, 20));
        assert_eq!(pixels.dimensions(), (80, 40));
        assert_eq!(pixels.get_pixel(10, 10).0, [0, 0, 255, 255]); // BGRA
        assert_eq!(pixels.get_pixel(60, 10).0, [0; 4]);
        assert!(svg(b"not svg", 80).is_none());
        assert!(!pixels_ok(32768, 32768, 100_000_000));
    }

    #[test]
    fn gif_streams_frames_in_order_and_stops_on_close() {
        check_animation(Target::Window(None));
        check_animation(Target::Pane(PaneOptions {
            prepare_media: true,
            ..Default::default()
        }));
    }
    fn check_animation(interactive: Target) {
        use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
        let mut data = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut data);
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                encoder
                    .encode_frame(image::Frame::new(RgbaImage::from_pixel(
                        2,
                        2,
                        image::Rgba(color),
                    )))
                    .unwrap();
            }
        }
        let provider = Provider::start(Arc::new(MemoryOnly), Arc::new).unwrap();
        let docked = provider.request_station_pane(
            entry("gif"),
            64,
            StationSource::Clipboard(Arc::from(data.as_slice())),
            0,
            false,
        );
        assert!(matches!(
            docked.recv_blocking(),
            Ok(Output::Frame {
                delay: Duration::ZERO,
                ..
            })
        ));
        assert!(docked.recv_blocking().is_err(), "docked animation played");
        let (out, rx) = async_channel::bounded(1);
        let mut request = Request {
            render: Arc::new,
            target: Target::Pane(PaneOptions::default()),
            icon_size: 0,

            show_hidden: false,
            file: Entry {
                path: "test.gif".into(),
                label: Default::default(),
                kind: Kind::File,
                symlink: false,
                hidden: false,
                size: None,
                modified: None,
                details: Default::default(),
            },
            edge: 64,
            out,
        };
        let worker = std::thread::spawn(move || {
            request.animate(|| GifDecoder::new(Cursor::new(&data)).ok())?;
            request.target = interactive;
            request.animate(|| GifDecoder::new(Cursor::new(&data)).ok())
        });
        assert!(matches!(
            rx.recv_blocking(),
            Ok(Output::Frame {
                delay: Duration::ZERO,
                ..
            })
        ));
        for expected in [[0, 0, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255]] {
            let Output::Frame { image, source, .. } = rx.recv_blocking().unwrap() else {
                panic!("expected frame")
            };
            assert_eq!(source, (2, 2));
            assert_eq!(&image.as_raw()[..4], &expected);
        }
        drop(rx);
        worker.join().unwrap().unwrap();
    }
}
