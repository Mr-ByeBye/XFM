//! 图片目录的扫描和单张缩略图解码都在预览工作线程执行. 扫描阶段不打开图像.
//! UI 只请求视口附近的条目, 丢弃请求时在读取与解码边界检查取消.
use crate::provider::{self, large};
use image::{ImageFormat, RgbaImage, metadata::Orientation};
use std::{
    fs::File,
    io::{Read, Seek},
};
use xfm_core::Entry;
pub use xfm_filesystem::preview::album::Album;
use xfm_platform::{FileId, Platform};

pub mod actions;
mod exif;
pub(crate) use exif::displayed;
mod photo;
pub use photo::{PhotoInfo, read_photo_info};

#[cfg(test)]
mod tests;

const MIB: usize = 1024 * 1024;
const BLOCK: usize = 64 * 1024;
const MAX_EDGE: u32 = 1024;
type Bitmap = (RgbaImage, (u32, u32));

pub fn local_media(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            crate::provider::supported(ext)
                || (cfg!(windows) && crate::media::is_video(&ext.to_ascii_lowercase()))
        })
        || crate::font::supports(path)
}

pub fn scan(
    platform: &dyn Platform,
    folder: &Entry,
    expected: Option<FileId>,
    show_hidden: bool,
    allow_network: bool,
    cancel: impl Fn() -> bool,
) -> Result<Album, &'static str> {
    xfm_filesystem::preview::album::scan(
        platform,
        folder,
        expected,
        show_hidden,
        allow_network,
        cancel,
        |item| {
            crate::is_image(item)
                || (!allow_network && (video(item) || crate::font::supports(&item.path)))
        },
    )
}

/// 单图阅读器重新打开文件时使用此身份校验, 防止两次打开之间换成同名文件.
pub fn child_id(
    platform: &dyn Platform,
    album: &Album,
    index: usize,
    cancel: impl Fn() -> bool,
) -> Option<FileId> {
    if !crate::is_image(album.images.get(index)?) {
        return None;
    }
    album.read_child(platform, index, u64::MAX, cancel, |_, stamp| Some(stamp.id))
}

pub(crate) fn limit(ext: &str, remote: bool, limit_mib: u32) -> u64 {
    if !remote
        && (xfm_core::office_family(ext).is_some()
            || crate::embedded::supports(ext)
            || crate::media::is_video(ext))
    {
        return u64::MAX;
    }
    let max = match ext {
        "svg" => 2,
        "jpg" | "jpeg" | "jpe" | "png" | "bmp" if !remote => 128,
        _ => 32,
    };
    u64::from(if remote { limit_mib.min(max) } else { max }) * MIB as u64
}

/// 返回 BGRA 缩略图和应用 EXIF 方向之后的原图尺寸. 网络自动读取上限和
/// 各格式硬上限取较小者, 在列表与实际句柄上分别检查.
pub fn thumbnail(
    platform: &dyn Platform,
    album: &Album,
    index: usize,
    edge: u32,
    limit_mib: u32,
    cancel: impl Fn() -> bool,
) -> Option<Bitmap> {
    if cancel() || edge == 0 {
        return None;
    }
    let item = album.images.get(index)?;
    if !crate::is_image(item) {
        return None;
    }
    let ext = item.extension()?.to_str()?.to_ascii_lowercase();
    let limit = limit(&ext, album.remote, limit_mib);
    let edge = edge.min(MAX_EDGE);
    album.read_child(platform, index, limit, &cancel, |file, stamp| {
        let len = usize::try_from(stamp.bytes).ok()?;
        decode(platform, file, len, &ext, edge, &cancel)
    })
}

pub type PhotoHeader = (Option<String>, Option<(u32, u32)>);
/// 仅读取受限前缀中的尺寸和拍摄时间. 不为时间轴解码图片或生成全尺寸位图
pub fn photo_header(
    platform: &dyn Platform,
    album: &Album,
    index: usize,
    limit_mib: u32,
    cancel: impl Fn() -> bool,
) -> Option<PhotoHeader> {
    let item = album.images.get(index)?;
    if !crate::is_image(item) {
        return None;
    }
    let ext = item.extension()?.to_str()?.to_ascii_lowercase();
    album.read_child(
        platform,
        index,
        limit(&ext, album.remote, limit_mib),
        &cancel,
        |file, stamp| {
            let len = usize::try_from(stamp.bytes).ok()?;
            let mut data = Vec::new();
            read_to(file, &mut data, len.min(BLOCK), &cancel)?;
            let info = photo::from_prefix(file, len, &mut data, &cancel);
            let dims = image::ImageReader::new(std::io::Cursor::new(&data))
                .with_guessed_format()
                .ok()
                .and_then(|reader| reader.into_dimensions().ok())
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| {
                    if matches!(info.as_ref().and_then(|i| i.orientation), Some(5..=8)) {
                        (h, w)
                    } else {
                        (w, h)
                    }
                });
            Some((info.and_then(|i| i.taken), dims))
        },
    )
}

pub(crate) fn read_to(
    file: &mut impl Read,
    data: &mut Vec<u8>,
    len: usize,
    cancel: &impl Fn() -> bool,
) -> Option<()> {
    if len <= data.len() {
        return Some(());
    }
    data.try_reserve_exact(len - data.len()).ok()?;
    while data.len() < len {
        if cancel() {
            return None;
        }
        let old = data.len();
        data.resize(len.min(old + BLOCK), 0);
        file.read_exact(&mut data[old..]).ok()?;
    }
    Some(())
}

/// 从受检句柄的短前缀获取可用的 JPEG 内嵌预览. 草图仅供快速显示,
/// 需要发布到正式缩略图缓存时重新按目标分辨率调用 decode.
pub fn draft(file: &mut File, edge: u32, cancel: impl Fn() -> bool) -> Option<Bitmap> {
    if cancel() || edge == 0 {
        return None;
    }
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if len > 128 * MIB {
        return None;
    }
    file.rewind().ok()?;
    let mut prefix = Vec::new();
    let (_, source, orientation) = header(file, &mut prefix, len, "jpg", &cancel)?.ok()?;
    exif::thumbnail(
        &prefix,
        source,
        orientation,
        edge.min(MAX_EDGE),
        true,
        &cancel,
    )
}

type Header = (xfm_platform::LargeImageFormat, (u32, u32), Orientation);

/// 草图只供首帧过渡. 即使 EXIF 无缩略图, 也要用旋转后的原图尺寸规划高清解码
pub(crate) fn jpeg_draft(
    prefix: &[u8],
    source: (u32, u32),
    orientation: Orientation,
    cancel: &impl Fn() -> bool,
) -> Option<RgbaImage> {
    exif::thumbnail(prefix, source, orientation, 384, true, cancel).map(|(image, _)| image)
}

// 读取中断时立即失败. 只有完整读取前缀但解析不成功时才允许使用通用解码回退.
pub(crate) fn header(
    file: &mut File,
    data: &mut Vec<u8>,
    len: usize,
    ext: &str,
    cancel: &impl Fn() -> bool,
) -> Option<Result<Header, &'static str>> {
    read_to(file, data, len.min(BLOCK), cancel)?;
    let mut header = large::header(data, ext);
    if header.is_err() && len > BLOCK {
        read_to(file, data, len.min(MIB), cancel)?;
        header = large::header(data, ext);
    }
    (!cancel()).then_some(header)
}

/// 输入应为已经通过来源,大小和策略校验的句柄. 草图读取后可以复用同一句柄.
pub fn decode(
    platform: &dyn Platform,
    file: &mut File,
    len: usize,
    ext: &str,
    edge: u32,
    cancel: &impl Fn() -> bool,
) -> Option<Bitmap> {
    if cancel() || !(1..=4096).contains(&edge) || len as u64 > limit(ext, false, 0) {
        return None;
    }
    if xfm_core::office_family(ext).is_some() {
        let bytes = crate::package::thumbnail(file, cancel)?;
        return provider::still(
            platform,
            &bytes,
            image::guess_format(&bytes).ok()?,
            edge,
            4_000_000,
            cancel,
        )
        .ok();
    }
    if crate::embedded::supports(ext) {
        return crate::embedded::decode(platform, file, len, ext, edge, cancel);
    }
    file.rewind().ok()?;
    let mut data = Vec::new();
    if matches!(ext, "jpeg" | "jpg" | "jpe" | "bmp" | "png") {
        // 优先直接由 WIC 或 ImageIO 从已核验的句柄缩放. 先读短前缀判断尺寸与方向,
        // 只有超长元数据才重试 1 MiB 前缀, 不为每张大照片复制压缩数据.
        if let Ok((kind, source, orientation)) = header(file, &mut data, len, ext, cancel)? {
            if edge <= MAX_EDGE
                && matches!(kind, xfm_platform::LargeImageFormat::Jpeg)
                && let Some(image) =
                    exif::thumbnail(&data, source, orientation, edge, false, cancel)
            {
                return Some(image);
            }
            if cancel() {
                return None;
            }
            file.rewind().ok()?;
            if let Some(bitmap) = platform.decode_large_preview(file, kind, edge) {
                if bitmap.source != source || cancel() {
                    return None;
                }
                return provider::oriented(bitmap, orientation);
            }
            // 系统缩放不可用时保留已读前缀, 小文件可走有像素上限的原生解码回退.
            if data.len() < len {
                file.seek(std::io::SeekFrom::Start(data.len() as u64))
                    .ok()?;
            }
        }
    }
    if len > 32 * MIB || cancel() {
        return None;
    }
    read_to(file, &mut data, len, cancel)?;
    if cancel() {
        return None;
    }
    decode_bytes(platform, &data, ext, edge, cancel)
}

pub(crate) fn decode_bytes(
    platform: &dyn Platform,
    data: &[u8],
    ext: &str,
    edge: u32,
    cancel: &impl Fn() -> bool,
) -> Option<Bitmap> {
    if ext == "svg" {
        return provider::svg(data, edge);
    }
    let fmt = image::guess_format(data).ok()?;
    match fmt {
        ImageFormat::Avif => provider::oriented(
            platform.decode_preview(data, edge)?,
            Orientation::NoTransforms,
        ),
        ImageFormat::Gif => provider::still(platform, data, fmt, edge, 4_194_304, cancel).ok(),
        ImageFormat::Ico => provider::icon::thumbnail(data, edge, cancel),
        ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::Bmp
        | ImageFormat::Tiff
        | ImageFormat::WebP => provider::still(platform, data, fmt, edge, 100_000_000, cancel).ok(),
        _ => None,
    }
}

pub fn video(item: &Entry) -> bool {
    cfg!(windows)
        && item.kind == xfm_core::Kind::File
        && item
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| crate::media::is_video(&s.to_ascii_lowercase()))
}

// 视频只取本地静态封面, 不在滚动时启动播放器. 去除 Shell 为非方形缩略图添加的透明边.
pub(crate) fn poster(
    p: &dyn Platform,
    path: &std::path::Path,
    stamp: xfm_platform::FileStamp,
    edge: u32,
) -> Option<Bitmap> {
    if p.preview_summary_access(path) != xfm_platform::PreviewAccess::Local {
        return None;
    }
    let image = p.file_icon(&xfm_platform::FileIconKind::Preview {
        path: path.to_owned(),
        pixels: edge.clamp(32, 192),
        bytes: Some(stamp.bytes),
        modified: stamp.modified,
        image: xfm_platform::PreviewImage::ThumbnailOnly,
    })?;
    let size = image.size;
    let data = RgbaImage::from_raw(size, size, image.bgra)?;
    let (mut l, mut t, mut r, mut b) = (size, size, 0, 0);
    for (x, y, px) in data.enumerate_pixels() {
        if px[3] > 0 {
            l = l.min(x);
            t = t.min(y);
            r = r.max(x + 1);
            b = b.max(y + 1)
        }
    }
    if r <= l || b <= t {
        return None;
    }
    Some((
        image::imageops::crop_imm(&data, l, t, r - l, b - t).to_image(),
        (r - l, b - t),
    ))
}
