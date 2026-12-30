use std::{
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, Prefix},
};
use windows::{
    Win32::{
        Graphics::Imaging::*,
        Storage::FileSystem::*,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::SHCreateMemStream,
    },
    core::PCWSTR,
};
use xfm_platform::{PreviewAccess, PreviewBitmap};

fn location(path: &Path, drive_type: impl FnOnce(&Path) -> u32) -> PreviewAccess {
    use PreviewAccess::*;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Unavailable;
    };
    if !path.is_absolute() {
        return Unavailable;
    }
    match prefix.kind() {
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
            if host.is_empty()
                || share.is_empty()
                || host == "."
                || host == "?"
                || ["IPC$", "pipe", "mailslot"]
                    .iter()
                    .any(|s| share.eq_ignore_ascii_case(std::ffi::OsStr::new(s)))
            {
                return Unavailable;
            }
            Network
        }
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {
            let Some(root) = path.ancestors().last() else {
                return Unavailable;
            };
            match drive_type(root) {
                2 | 3 | 5 | 6 => Local,
                4 => Network,
                _ => Unavailable,
            }
        }
        _ => Unavailable,
    }
}
pub(super) fn drive_type(root: &Path) -> u32 {
    let name: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    // 根路径以 0 结尾且在同步查询期间保持有效
    unsafe { GetDriveTypeW(PCWSTR(name.as_ptr())) }
}
pub(super) fn blocked(attrs: u32) -> Option<PreviewAccess> {
    if attrs
        & (FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0)
        != 0
    {
        Some(PreviewAccess::Placeholder)
    } else if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        Some(PreviewAccess::Link)
    } else {
        None
    }
}

fn checked(path: &Path, scope: PreviewAccess) -> PreviewAccess {
    if !scope.readable() {
        return scope;
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) => blocked(meta.file_attributes()).unwrap_or(scope),
        Err(_) => PreviewAccess::Unavailable,
    }
}
// 只有显式预览可以读取共享上的普通文件. 浏览目录时的缩略图不探测远程元数据
pub(super) fn access(path: &Path) -> PreviewAccess {
    checked(path, location(path, drive_type))
}
pub(super) fn summary_access(path: &Path) -> PreviewAccess {
    let scope = location(path, drive_type);
    if scope != PreviewAccess::Local {
        return scope;
    }
    // 本地盘上的父目录也可能是指向共享或云端的重解析点, 从根目录起依次判断
    let mut current = std::path::PathBuf::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, Component::Normal(_)) {
            let access = checked(&current, scope);
            if access != scope {
                return access;
            }
        }
    }
    scope
}
pub(super) fn local_candidate(path: &Path) -> bool {
    location(path, drive_type) == PreviewAccess::Local
}
pub(super) fn local(path: &Path) -> bool {
    local_candidate(path) && checked(path, PreviewAccess::Local) == PreviewAccess::Local
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // 仅在成功初始化的同一线程上配对释放, 此前所有 COM 对象已销毁
        unsafe { CoUninitialize() }
    }
}
#[cfg(all(target_arch = "x86_64", target_env = "msvc"))]
mod turbo;

pub(super) fn decode(data: &[u8], edge: u32) -> Option<PreviewBitmap> {
    if data.is_empty() || data.len() > 32 * 1024 * 1024 || !(1..=4096).contains(&edge) {
        return None;
    }
    #[cfg(all(target_arch = "x86_64", target_env = "msvc"))]
    if let Some(image) = turbo::decode(data, edge) {
        return Some(image);
    }
    let codec = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(CLSID_WICPngDecoder2)
    } else if data.starts_with(b"BM") {
        Some(CLSID_WICBmpDecoder)
    } else {
        None
    };
    if let Some(codec) = codec
        && let Some(bitmap) = render(edge, |factory| {
            // 仅允许系统内置的只读解码器借用输入. 解码, 缩放和释放均在本线程同步完成,
            // 流和帧不逃逸 render, 原切片至少持有到所有 COM 对象释放
            unsafe {
                let decoder: IWICBitmapDecoder =
                    CoCreateInstance(&codec, None, CLSCTX_INPROC_SERVER).ok()?;
                let stream = factory.CreateStream().ok()?;
                stream.InitializeFromMemory(data).ok()?;
                decoder
                    .Initialize(&stream, WICDecodeMetadataCacheOnDemand)
                    .ok()?;
                Some(decoder)
            }
        })
    {
        return Some(bitmap);
    }
    render(edge, |factory| {
        // 输入复制到内存流, 由 WIC 解码器持有该流
        unsafe {
            let stream = SHCreateMemStream(Some(data))?;
            factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .ok()
        }
    })
}

pub(super) fn decode_large(
    file: &std::fs::File,
    format: xfm_platform::LargeImageFormat,
    edge: u32,
) -> Option<PreviewBitmap> {
    use std::os::windows::io::AsRawHandle;
    use xfm_platform::LargeImageFormat;
    let len = file.metadata().ok()?.len();
    if len > xfm_platform::LARGE_IMAGE_BYTES as u64 || !(1..=4096).contains(&edge) {
        return None;
    }
    #[cfg(all(target_arch = "x86_64", target_env = "msvc"))]
    if matches!(format, LargeImageFormat::Jpeg) {
        use std::io::Seek;
        // 使用通过身份校验的同一文件句柄, 回退时从头交给 WIC
        let mut reader = file;
        reader.rewind().ok()?;
        if let Some(image) = turbo::file(file, len, edge) {
            return Some(image);
        }
        reader.rewind().ok()?;
    }
    let expected = match format {
        LargeImageFormat::Jpeg => GUID_ContainerFormatJpeg,
        LargeImageFormat::Png => GUID_ContainerFormatPng,
        LargeImageFormat::Bmp => GUID_ContainerFormatBmp,
    };
    // 调用方持有核验后的只读文件直到 render 返回. 解码器及其帧不离开当前线程,
    // 也不把路径交给 WIC 重新打开. 在像素转换前复查格式和帧数
    render(edge, |factory| unsafe {
        let decoder = factory
            .CreateDecoderFromFileHandle(
                file.as_raw_handle() as usize,
                std::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        (decoder.GetContainerFormat().ok()? == expected && decoder.GetFrameCount().ok()? == 1)
            .then_some(decoder)
    })
}

fn render(
    edge: u32,
    open: impl FnOnce(&IWICImagingFactory) -> Option<IWICBitmapDecoder>,
) -> Option<PreviewBitmap> {
    if !(1..=4096).contains(&edge) {
        return None;
    }
    // COM 的初始化,像素转换与资源释放均在预览后台线程内完成
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apt = Apartment;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = open(&factory)?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w.max(h) > 32768 || u64::from(w) * u64::from(h) > 100_000_000 {
            return None;
        }
        let major = w.max(h);
        let scaled = |d: u32| (d * edge.min(major) / major).max(1);
        let (width, height) = (scaled(w), scaled(h));
        let convert = factory.CreateFormatConverter().ok()?;
        let source: &IWICBitmapSource = &frame;
        let scaler;
        let source = if major > edge {
            scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(source, width, height, WICBitmapInterpolationModeFant)
                .ok()?;
            &*scaler
        } else {
            source
        };
        convert
            .Initialize(
                source,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        // 输出尺寸已限制, stride 与缓冲区长度严格按 BGRA8 分配
        let mut bgra = vec![0; (width * height * 4) as usize];
        convert
            .CopyPixels(std::ptr::null(), width * 4, &mut bgra)
            .ok()?;
        Some(PreviewBitmap {
            source: (w, h),
            width,
            height,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbImage, imageops::FilterType};
    #[test]
    fn unc_and_mapped_paths_are_distinct_from_placeholders_and_devices() {
        use PreviewAccess::*;
        for p in [
            r"\\nas\照片\005.jpg",
            r"\\?\UNC\server\share\a.gif",
            r"Z:\照片\005.jpg",
            r"\\?\Y:\foo.png",
        ] {
            assert_eq!(location(Path::new(p), |_| 4), Network);
        }
        for p in [
            r"\\.\PhysicalDrive0",
            r"\\nas\PIPE\foo",
            r"\\?\UNC\server\IPC$\test",
            r"Z:foo",
        ] {
            assert_eq!(location(Path::new(p), |_| 4), Unavailable);
        }
        assert_eq!(location(Path::new(r"D:\images\a.jpg"), |_| 3), Local);
        for flag in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert_eq!(
                blocked(flag.0 | FILE_ATTRIBUTE_REPARSE_POINT.0),
                Some(Placeholder)
            );
        }
        assert_eq!(blocked(FILE_ATTRIBUTE_REPARSE_POINT.0), Some(Link));
        assert!(blocked(FILE_ATTRIBUTE_ARCHIVE.0).is_none());
    }

    fn sample(w: u32, h: u32, format: ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([x as u8, y as u8, ((x * y) % 251) as u8])
        })
        .write_to(&mut out, format)
        .unwrap();
        out.into_inner()
    }
    #[test]
    #[cfg(all(target_arch = "x86_64", target_env = "msvc"))]
    fn scaled_jpeg_uses_turbo_for_both_orientations_and_odd_dimensions() {
        use std::io::Write;
        for (w, h) in [(801, 401), (401, 801), (511, 383), (17, 9)] {
            let bytes = sample(w, h, ImageFormat::Jpeg);
            for edge in [1, 64, 128, 200, 400, 512] {
                if edge >= w.max(h) {
                    continue;
                }
                let img = turbo::decode(&bytes, edge).expect("direct TurboJPEG path");
                let scale = |d: u32| (d * edge / w.max(h)).max(1);
                assert_eq!(img.source, (w, h));
                assert_eq!((img.width, img.height), (scale(w), scale(h)));
                assert_eq!(img.bgra.len(), (img.width * img.height * 4) as usize);
                assert!(img.bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
                let mut file = tempfile::tempfile().unwrap();
                file.write_all(&bytes).unwrap();
                let disk = decode_large(&file, xfm_platform::LargeImageFormat::Jpeg, edge).unwrap();
                assert_eq!(img.bgra, disk.bgra);
            }
        }
    }

    #[test]
    #[cfg(all(target_arch = "x86_64", target_env = "msvc"))]
    fn jpeg_rejects_incomplete_or_unscaled_fast_path_and_keeps_wic_fallback() {
        use std::io::Write;
        let bytes = sample(87, 43, ImageFormat::Jpeg);
        for input in [
            &bytes[..3],
            &bytes[..bytes.len() / 2],
            &[][..],
            &sample(40, 20, ImageFormat::Png),
        ] {
            assert!(turbo::decode(input, 32).is_none());
        }
        for edge in [0, 87, 128, 4097] {
            assert!(turbo::decode(&bytes, edge).is_none());
        }
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        let plain = decode(&bytes, 128).unwrap();
        assert_eq!(plain.source, (87, 43));
        assert_eq!(
            plain.bgra,
            decode_large(&file, xfm_platform::LargeImageFormat::Jpeg, 128)
                .unwrap()
                .bgra
        );
    }

    #[test]
    fn large_preview_scales_from_the_open_handle_without_taking_ownership() {
        use std::io::{Seek, Write};
        use xfm_platform::LargeImageFormat;
        for (format, kind) in [
            (ImageFormat::Png, LargeImageFormat::Png),
            (ImageFormat::Jpeg, LargeImageFormat::Jpeg),
        ] {
            let mut input = tempfile::tempfile().unwrap();
            input.write_all(&sample(40, 20, format)).unwrap();
            input.set_len(33 * 1024 * 1024).unwrap();
            input.rewind().unwrap();
            let result = decode_large(&input, kind, 20).unwrap();
            assert_eq!(result.source, (40, 20));
            assert_eq!(
                (result.width, result.height, result.bgra.len()),
                (20, 10, 800)
            );
            input.rewind().unwrap();
            assert!(decode_large(&input, LargeImageFormat::Bmp, 20).is_none());
            assert!(input.metadata().is_ok());
        }
    }

    #[test]
    fn scaled_pixels_and_invalid_input() {
        assert!(decode(&[1, 2, 3], 128).is_none());
        let small = decode(&sample(40, 20, ImageFormat::Png), 20).unwrap();
        assert_eq!((small.width, small.height, small.bgra.len()), (20, 10, 800));
        let orig = decode(&sample(40, 20, ImageFormat::Png), 2048).unwrap();
        assert_eq!(&orig.bgra[4..8], &[0, 0, 1, 255]);
    }
    #[test]
    #[ignore = "Release only, generated in-memory image comparison"]
    fn compare_decoders() {
        if cfg!(debug_assertions) {
            panic!("use --release");
        }
        for (format, w, h) in [
            (ImageFormat::Jpeg, 4000, 3000),
            (ImageFormat::Png, 1920, 1080),
            (ImageFormat::Jpeg, 800, 600),
        ] {
            let data = sample(w, h, format);
            for trial in 0..6 {
                for i in 0..2 {
                    let wic = (trial + i) % 2 == 0;
                    let start = std::time::Instant::now();
                    let bytes = if wic {
                        decode(&data, 1600).unwrap().bgra
                    } else {
                        let img = image::load_from_memory_with_format(&data, format).unwrap();
                        let img: DynamicImage = if w > 1600 {
                            img.resize(1600, 1600, FilterType::Triangle)
                        } else {
                            img
                        };
                        let mut bytes = img.into_rgba8().into_raw();
                        for p in bytes.as_chunks_mut::<4>().0 {
                            p.swap(0, 2);
                        }
                        bytes
                    };
                    let elapsed = start.elapsed().as_secs_f64() * 1000.;
                    assert_eq!(
                        bytes.len(),
                        (w.min(1600) * (h * w.min(1600) / w) * 4) as usize
                    );
                    std::hint::black_box(bytes);
                    println!("DECODER,{format:?},{w},{trial},{wic},{elapsed:.3}");
                }
            }
        }
    }
}
