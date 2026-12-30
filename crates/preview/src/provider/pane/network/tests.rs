use super::*;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::atomic::AtomicUsize,
};
use xfm_platform::{FileId, FileOps, FileStamp, InspectedFile, Place};

fn image_item() -> Entry {
    let mut file = crate::provider::tests::entry("png");
    file.path = if cfg!(windows) {
        r"Y:\photos\clip.png"
    } else {
        "/Volumes/Test/photos/clip.png"
    }
    .into();
    file.size = Some(1234);
    file
}

fn common() -> NetworkOptions {
    NetworkOptions {
        mode: NetworkMode::Common,
        limit_mib: 8,
        delay_ms: 0,
        prefetch: false,
    }
}

#[test]
fn window_plans_one_local_decode_and_preserves_network_policy() {
    for (ext, format) in [
        ("jpg", ImageFormat::Jpeg),
        ("png", ImageFormat::Png),
        ("bmp", ImageFormat::Bmp),
    ] {
        for local in [true, false] {
            let mut host = Share::new();
            if local {
                host.access = PreviewAccess::Local;
            }
            DynamicImage::new_rgb8(400, 200)
                .write_to(&mut File::create(&host.path).unwrap(), format)
                .unwrap();
            let host = Arc::new(host);
            let mut file = crate::provider::tests::entry(ext);
            file.path = host.path.clone();
            file.size = Some(fs::metadata(&host.path).unwrap().len());
            let provider = Provider::start(host.clone(), Arc::new).unwrap();
            let rx = provider.request_fitted_image(file, 100, move |source| {
                assert!(local);
                assert_eq!(source, (400, 200));
                320
            });
            let first = rx.recv_blocking().unwrap();
            if local {
                assert!(matches!(
                    first,
                    Output::ImageDraft {
                        image: None,
                        source: (400, 200),
                        edge: 320
                    }
                ));
            } else {
                assert!(matches!(first, Output::NetworkSource));
            }
            let Output::Frame { image, source, .. } = rx.recv_blocking().unwrap() else {
                panic!("expected {ext} frame");
            };
            assert_eq!(source, (400, 200));
            assert_eq!(
                image.dimensions(),
                if local { (320, 160) } else { (100, 50) }
            );
            assert!(rx.recv_blocking().is_err());
            assert_eq!(host.opened.load(Ordering::Relaxed), 1);
        }
    }
}

#[cfg(windows)]
#[test]
fn oversized_local_png_fits_from_checked_handle_after_regular_read_limit() {
    let mut host = Share::new();
    host.access = PreviewAccess::Local;
    host.local_handle = true;
    let len = 32 * 1024 * 1024 + 1;
    let mut output = File::create(&host.path).unwrap();
    DynamicImage::new_rgba8(400, 200)
        .write_to(&mut output, ImageFormat::Png)
        .unwrap();
    output.set_len(len).unwrap();
    drop(output);
    let mut file = image_item();
    file.path = host.path.clone();
    file.size = Some(len);
    let host = Arc::new(host);
    let provider = Provider::start(host.clone(), Arc::new).unwrap();
    let rx = provider.request_fitted_image(file, 100, |_| 320);
    assert!(matches!(
        rx.recv_blocking(),
        Ok(Output::ImageDraft {
            image: None,
            source: (400, 200),
            edge: 320
        })
    ));
    let Ok(Output::Frame { image, .. }) = rx.recv_blocking() else {
        panic!("expected PNG frame")
    };
    assert_eq!(image.dimensions(), (320, 160));
    assert_eq!(image.as_raw()[0], 42);
    assert!(rx.recv_blocking().is_err());
    // 普通读取只检查长度, 超限后从第二个受检句柄解析文件头和缩放
    assert_eq!(host.opened.load(Ordering::Relaxed), 2);
}

#[test]
fn preparing_media_never_opens_a_share_without_a_click() {
    let share = Arc::new(Share::new());
    let provider = Provider::start(share.clone(), Arc::new).unwrap();
    for ext in ["mp3", "mp4"] {
        let mut entry = image_item();
        entry.extension = Some(ext.into());
        entry.path.set_extension(ext);
        entry.name = entry.path.file_name().unwrap().to_owned();
        let opts = PaneOptions {
            prepare_media: true,
            network: common(),
            ..Default::default()
        };
        let response = provider.request_pane_with(entry, 1024, opts);
        assert!(matches!(response.recv_blocking(), Ok(Output::Network(_))));
    }
    assert_eq!(share.queried.load(Ordering::Relaxed), 0);
    assert_eq!(share.playback.load(Ordering::Relaxed), 0);
}

#[cfg(windows)]
#[test]
fn loading_one_network_media_file_does_not_authorize_the_next_preview() {
    let share = Arc::new(Share::new());
    let provider = Provider::start(share.clone(), Arc::new).unwrap();
    for (i, path) in [
        r"Y:\photos\clip.mp4",
        r"\\host\share\photos\clip.mp4",
        r"Y:\photos\clip.flac",
        r"\\host\share\photos\clip.mp3",
    ]
    .into_iter()
    .enumerate()
    {
        let mut file = image_item();
        file.path = path.into();
        file.name = file.path.file_name().unwrap().to_owned();
        file.extension = file.path.extension().map(ToOwned::to_owned);
        let request = |manual| {
            provider.request_pane_with(
                file.clone(),
                1024,
                PaneOptions {
                    manual,
                    prepare_media: true,
                    ..pane(common())
                },
            )
        };
        assert!(matches!(
            request(false).recv_blocking(),
            Ok(Output::Network(_))
        ));
        assert_eq!(share.playback.load(Ordering::Relaxed), i);
        let approved = request(true);
        assert!(matches!(
            approved.recv_blocking(),
            Ok(Output::NetworkSource)
        ));
        // 替身拒绝解码, 但授权后恰好尝试打开这一个文件
        assert!(matches!(approved.recv_blocking(), Ok(Output::MediaFailed)));
        assert_eq!(share.playback.load(Ordering::Relaxed), i + 1);
        assert!(matches!(
            request(false).recv_blocking(),
            Ok(Output::Network(_))
        ));
        assert_eq!(share.playback.load(Ordering::Relaxed), i + 1);
    }
}

#[test]
fn type_size_and_manual_loading_are_independent() {
    let mut file = image_item();
    let all = NetworkOptions {
        mode: NetworkMode::All,
        ..common()
    };
    for ext in ["png", "jpg", "webp", "ico", "log", "md", "pdf"] {
        assert!(policy(&file, ext, common(), false).is_ok(), "{ext}");
    }
    for ext in ["zip", "rar", "7z", "xlsx", "docx", "pptx"] {
        assert!(matches!(
            policy(&file, ext, common(), false),
            Err(Hold::Manual(_))
        ));
        assert!(policy(&file, ext, all, false).is_ok());
    }
    for ext in ["exe", "mp4", "mp3", "unknown"] {
        assert!(matches!(policy(&file, ext, all, false), Err(Hold::Info(_))));
        assert!(matches!(policy(&file, ext, all, true), Err(Hold::Info(_))));
    }
    file.size = None;
    assert!(matches!(
        policy(&file, "png", all, false),
        Err(Hold::Manual(_))
    ));
    assert!(policy(&file, "png", all, true).is_ok());
    file.size = Some((8 * MIB) as u64);
    assert!(policy(&file, "png", common(), false).is_ok());
    file.size = Some((8 * MIB + 1) as u64);
    assert!(matches!(
        policy(&file, "png", common(), false),
        Err(Hold::Manual(_))
    ));
    assert!(policy(&file, "png", NetworkOptions::default(), true).is_ok());
    file.size = Some((32 * MIB + 1) as u64);
    assert!(matches!(
        policy(&file, "png", all, false),
        Err(Hold::Info(_))
    ));
    assert!(matches!(
        permitted_size(file.size.unwrap(), "png", usize::MAX),
        Err(Hold::Info(_))
    ));
    file.kind = Kind::Directory;
    assert!(matches!(
        policy(&file, "png", all, true),
        Err(Hold::Info(_))
    ));
}

// 使用临时普通文件替代远端句柄. 所有路径访问均经过这个探针, 不接触真实共享.
struct Share {
    _root: tempfile::TempDir,
    path: PathBuf,
    locations: AtomicUsize,
    queried: AtomicUsize,
    opened: AtomicUsize,
    playback: AtomicUsize,
    access: PreviewAccess,
    local_handle: bool,
    changed_after_inspect: bool,
}

impl Share {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sample.png");
        DynamicImage::new_rgba8(5, 6)
            .write_to(&mut File::create_new(&path).unwrap(), ImageFormat::Png)
            .unwrap();
        Self {
            _root: root,
            path,
            locations: AtomicUsize::new(0),
            queried: AtomicUsize::new(0),
            opened: AtomicUsize::new(0),
            playback: AtomicUsize::new(0),
            access: PreviewAccess::Network,
            local_handle: false,
            changed_after_inspect: false,
        }
    }
    fn inspected(metadata: fs::Metadata, changed: bool) -> InspectedFile {
        InspectedFile {
            stamp: FileStamp {
                id: FileId(4, if changed { 3 } else { 2 }),
                kind: ObjectKind::File,
                bytes: metadata.len(),
                modified: metadata.modified().ok(),
                changed: 2,
                attributes: 0,
            },
            metadata,
        }
    }
}

impl Platform for Share {
    fn places(&self) -> Vec<Place> {
        unreachable!()
    }
    fn open(&self, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
        unreachable!()
    }
    fn preview_summary_access(&self, _: &Path) -> PreviewAccess {
        self.locations.fetch_add(1, Ordering::Release);
        if self.local_handle {
            PreviewAccess::Local
        } else {
            PreviewAccess::Network
        }
    }
    fn decode_large_preview(
        &self,
        mut file: &File,
        kind: xfm_platform::LargeImageFormat,
        edge: u32,
    ) -> Option<xfm_platform::PreviewBitmap> {
        use std::io::Seek;
        assert!(self.local_handle && matches!(kind, xfm_platform::LargeImageFormat::Png));
        assert_eq!(file.stream_position().unwrap(), 0);
        assert_eq!(edge, 320);
        Some(xfm_platform::PreviewBitmap {
            source: (400, 200),
            width: 320,
            height: 160,
            bgra: vec![42; 320 * 160 * 4],
        })
    }
    fn open_media(
        &self,
        _: &Path,
        _: &str,
    ) -> io::Result<(xfm_platform::Track, Box<dyn xfm_platform::Playback>)> {
        self.playback.fetch_add(1, Ordering::Relaxed);
        Err(io::ErrorKind::Unsupported.into())
    }
    fn preview_access(&self, _: &Path) -> PreviewAccess {
        self.queried.fetch_add(1, Ordering::Relaxed);
        self.access
    }
    fn preview_attributes_allowed(&self, attrs: u32) -> bool {
        attrs == 0
    }
    fn file_ops(&self) -> Option<&dyn FileOps> {
        Some(self)
    }
}

impl FileOps for Share {
    fn inspect(&self, _: &Path) -> io::Result<InspectedFile> {
        Ok(Self::inspected(fs::metadata(&self.path)?, false))
    }
    fn inspect_open_file(&self, file: &File) -> io::Result<InspectedFile> {
        Ok(Self::inspected(
            file.metadata()?,
            self.changed_after_inspect,
        ))
    }
    fn open_source(&self, _: &Path) -> io::Result<File> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        File::open(&self.path)
    }
    fn rename_exclusive(&self, _: &Path, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn create_link(&self, _: &Path, _: &Path, _: xfm_platform::LinkKind) -> io::Result<()> {
        unreachable!()
    }
}

fn pane(network: NetworkOptions) -> PaneOptions {
    PaneOptions {
        network,
        ..Default::default()
    }
}

fn check_picture(request: Receiver<Output<Arc<RgbaImage>>>) {
    assert!(matches!(request.recv_blocking(), Ok(Output::NetworkSource)));
    assert!(matches!(
        request.recv_blocking(),
        Ok(Output::Frame { source: (5, 6), .. })
    ));
}

#[test]
fn epub_previews_only_the_declared_cover_in_both_views() {
    for declared in [false, true] {
        let share = Arc::new(Share::new());
        let picture = fs::read(&share.path).unwrap();
        let property = if declared {
            r#" properties="cover-image""#
        } else {
            ""
        };
        let opf = format!(
            r#"<package><manifest><item href="art.png" media-type="image/png"{property}/></manifest></package>"#
        );
        let bytes = futures_lite::future::block_on(async {
            let mut zip = async_zip::base::write::ZipFileWriter::new(Vec::new());
            for (path, data) in [
                (
                    "META-INF/container.xml",
                    r#"<container><rootfile full-path="book.opf"/></container>"#.as_bytes(),
                ),
                ("book.opf", opf.as_bytes()),
                ("art.png", picture.as_slice()),
                ("chapter.xhtml", b"<p>chapter</p>".as_slice()),
            ] {
                let item =
                    async_zip::ZipEntryBuilder::new(path.into(), async_zip::Compression::Deflate);
                zip.write_entry_whole(item, data).await.unwrap();
            }
            zip.close().await.unwrap()
        });
        fs::write(&share.path, &bytes).unwrap();
        let mut entry = crate::provider::tests::entry("epub");
        entry.path = image_item().path.with_extension("epub");
        entry.size = Some(bytes.len() as u64);
        let provider = Provider::start(share.clone(), Arc::new).unwrap();
        for docked in [true, false] {
            let rx = if docked {
                provider.request_pane_with(entry.clone(), 1024, pane(common()))
            } else {
                provider.request(entry.clone(), 1024, None, false)
            };
            if declared {
                check_picture(rx);
            } else {
                assert!(matches!(rx.recv_blocking(), Ok(Output::NetworkSource)));
                assert!(
                    matches!(rx.recv_blocking(), Ok(Output::Info(None, msg)) if msg == tr("未找到可用的 EPUB 封面"))
                );
                assert!(rx.recv_blocking().is_err());
            }
        }
        assert_eq!(share.opened.load(Ordering::Relaxed), 2);
    }
}

#[test]
fn manual_load_and_automatic_load_share_the_same_read_checks() {
    let share = Arc::new(Share::new());
    let provider = Provider::start(share.clone(), Arc::new).unwrap();
    let mut entry = image_item();
    entry.size = Some(10 * MIB as u64);
    let response = provider.request_pane_with(entry.clone(), 1024, pane(common()));
    assert!(matches!(response.recv_blocking(), Ok(Output::Network(_))));
    assert_eq!(share.queried.load(Ordering::Relaxed), 0);
    let manual = PaneOptions {
        manual: true,
        ..Default::default()
    };
    check_picture(provider.request_pane_with(entry.clone(), 1024, manual));
    let response = provider.request_pane_with(entry.clone(), 1024, PaneOptions::default());
    assert!(matches!(response.recv_blocking(), Ok(Output::Network(_))));
    entry.path = if cfg!(windows) {
        r"\\host\share\photos\clip.png"
    } else {
        "/Volumes/Share/photos/clip.png"
    }
    .into();
    entry.size = Some(1234);
    check_picture(provider.request_pane_with(entry.clone(), 1024, pane(common())));
    check_picture(provider.request(entry.clone(), 1024, None, false));
    let station = PaneOptions {
        station: Some(StationSource::Path(FileId(9, 2))),
        ..pane(common())
    };
    let response = provider.request_pane_with(entry, 1024, station);
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::NetworkSource)
    ));
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::Info(None, _))
    ));
    assert_eq!(share.opened.load(Ordering::Relaxed), 3);
}

#[test]
fn stale_size_identity_or_parent_disallow_a_network_read() {
    for access in [
        PreviewAccess::Placeholder,
        PreviewAccess::Link,
        PreviewAccess::Local,
        PreviewAccess::Unavailable,
    ] {
        let mut share = Share::new();
        share.access = access;
        let share = Arc::new(share);
        let provider = Provider::start(share.clone(), Arc::new).unwrap();
        let response = provider.request_pane_with(
            image_item(),
            1024,
            PaneOptions {
                manual: true,
                ..pane(common())
            },
        );
        assert!(matches!(
            response.recv_blocking(),
            Ok(Output::NetworkSource)
        ));
        assert!(matches!(
            response.recv_blocking(),
            Ok(Output::Info(None, _))
        ));
        assert_eq!(share.opened.load(Ordering::Relaxed), 0);
    }
    let mut share = Share::new();
    share.changed_after_inspect = true;
    let share = Arc::new(share);
    let provider = Provider::start(share.clone(), Arc::new).unwrap();
    let response = provider.request_pane_with(image_item(), 1024, pane(common()));
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::NetworkSource)
    ));
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::Info(None, _))
    ));
    assert_eq!(share.opened.load(Ordering::Relaxed), 1);
    File::options()
        .write(true)
        .open(&share.path)
        .unwrap()
        .set_len(10 * MIB as u64)
        .unwrap();
    let response = provider.request_pane_with(image_item(), 1024, pane(common()));
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::NetworkSource)
    ));
    assert!(matches!(response.recv_blocking(), Ok(Output::Network(_))));
    assert_eq!(share.opened.load(Ordering::Relaxed), 1);
}

#[test]
fn changing_selection_during_delay_does_not_touch_the_share() {
    let share = Share::new();
    let mut options = common();
    options.delay_ms = 300;
    let stale = AtomicBool::new(false);
    let result = authorize(
        &share,
        &image_item(),
        "png",
        options,
        false,
        || stale.store(true, Ordering::Release),
        || stale.load(Ordering::Acquire),
    );
    assert!(matches!(result, Err(Hold::Cancelled)));
    assert_eq!(share.queried.load(Ordering::Relaxed), 0);
}

#[test]
fn only_enabled_neighbors_in_same_directory_are_warmed_and_content_is_rechecked() {
    let share = Arc::new(Share::new());
    let provider = Provider::start(share.clone(), Arc::new).unwrap();
    let mut current = image_item();
    current.path = if cfg!(windows) {
        r"Y:\photos\current.png"
    } else {
        "/Volumes/Test/photos/current.png"
    }
    .into();
    let mut other = image_item();
    other.path = if cfg!(windows) {
        r"Y:\other\clip.png"
    } else {
        "/Volumes/Test/other/clip.png"
    }
    .into();
    let prefetch = |network| {
        // 第二项是另一个目录的哨兵, 开始判断它时第一项的预读已经结束.
        let target = share.locations.load(Ordering::Acquire) + 2;
        provider.prefetch_with(&current, vec![image_item(), other.clone()], 1024, network);
        let deadline = Instant::now() + Duration::from_secs(3);
        while share.locations.load(Ordering::Acquire) < target {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    prefetch(common());
    prefetch(NetworkOptions {
        prefetch: true,
        ..Default::default()
    });
    assert_eq!(share.queried.load(Ordering::Relaxed), 0);
    prefetch(NetworkOptions {
        prefetch: true,
        ..common()
    });
    assert_eq!(share.opened.load(Ordering::Relaxed), 1);
    let bytes = fs::read(&share.path).unwrap();
    let key = Key::image(true, "png", 1024, &bytes);
    assert!(lookup(&provider.workers.cache, key.as_ref()).is_some());
    // 替换临时样本内容, 保持模拟路径,文件标识和列表属性不变.
    DynamicImage::new_rgba8(3, 4)
        .write_to(&mut File::create(&share.path).unwrap(), ImageFormat::Png)
        .unwrap();
    let response = provider.request_pane_with(image_item(), 1024, pane(common()));
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::NetworkSource)
    ));
    assert!(matches!(
        response.recv_blocking(),
        Ok(Output::Frame { source: (3, 4), .. })
    ));
    assert_eq!(share.opened.load(Ordering::Relaxed), 2);
}
