//! ImageIO 只生成目标尺寸的静态缩略图.EXIF 旋转由共享预览层统一应用.
use std::{ffi::c_void, fs::File, os::fd::AsRawFd, ptr::NonNull};

use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGDataProviderDirectCallbacks,
    CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_image_io::{
    CGImageSource, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize,
};
use xfm_platform::{LARGE_IMAGE_BYTES, LargeImageFormat, PreviewBitmap};

pub(super) fn bytes(data: &[u8], edge: u32) -> Option<PreviewBitmap> {
    if data.is_empty() || data.len() > 32 * 1024 * 1024 {
        return None;
    }
    autoreleasepool(|_| {
        // CFData 持有压缩字节副本, 系统解码器无需借用临时切片.
        let input = unsafe { CFData::new(None, data.as_ptr(), data.len() as isize) }?;
        let provider = CGDataProvider::with_cf_data(Some(&input))?;
        scaled(&provider, None, edge)
    })
}

// 只复制已核验的打开句柄.不按路径重新打开, 不映射会被其他程序截短的文件.
struct Source {
    file: File,
    len: i64,
}

unsafe extern "C-unwind" fn read_at(
    info: *mut c_void,
    output: NonNull<c_void>,
    offset: i64,
    size: usize,
) -> usize {
    // provider 持有不可变 Source 至最后一次回调结束.pread 允许多线程并发, 不修改游标.
    let input = unsafe { &*info.cast::<Source>() };
    if offset < 0 || offset >= input.len {
        return 0;
    }
    let count = size.min((input.len - offset) as usize);
    // CoreGraphics 保证输出区至少有 size 字节, 短读和失败交由 ImageIO 处理.
    let n = unsafe { libc::pread(input.file.as_raw_fd(), output.as_ptr(), count, offset) };
    n.max(0) as usize
}

unsafe extern "C-unwind" fn release(info: *mut c_void) {
    // new_direct 成功时所有权转交给 provider, 仅由其最后一次释放回调收回.
    drop(unsafe { Box::from_raw(info.cast::<Source>()) });
}

const CALLBACKS: CGDataProviderDirectCallbacks = CGDataProviderDirectCallbacks {
    version: 0,
    getBytePointer: None,
    releaseBytePointer: None,
    getBytesAtPosition: Some(read_at),
    releaseInfo: Some(release),
};

pub(super) fn file(file: &File, kind: LargeImageFormat, edge: u32) -> Option<PreviewBitmap> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !(1..=LARGE_IMAGE_BYTES as u64).contains(&meta.len()) {
        return None;
    }
    let len = meta.len() as i64;
    let info = Box::into_raw(Box::new(Source {
        file: file.try_clone().ok()?,
        len,
    }))
    .cast();
    // 回调表为静态常量, 失败未接管 info 时在此收回.
    let Some(provider) = (unsafe { CGDataProvider::new_direct(info, len, &CALLBACKS) }) else {
        unsafe { release(info) };
        return None;
    };
    autoreleasepool(|_| scaled(&provider, Some(kind), edge))
}

fn scaled(
    provider: &CGDataProvider,
    kind: Option<LargeImageFormat>,
    edge: u32,
) -> Option<PreviewBitmap> {
    if !(1..=4096).contains(&edge) {
        return None;
    }
    // ImageIO 常量具有进程生命周期.只向系统传递相应类型的只读选项.
    let cache = unsafe { kCGImageSourceShouldCache };
    let options = CFDictionary::<CFString, CFType>::from_slices(&[cache], &[CFBoolean::new(false)]);
    let source = unsafe { CGImageSource::with_data_provider(provider, Some(options.as_opaque())) }?;
    // 先查像素尺寸与真实类型, 对过大的输入禁止发起解码.
    let (uti, properties) = unsafe {
        (
            source.r#type()?,
            source.properties_at_index(0, Some(options.as_opaque()))?,
        )
    };
    if let Some(kind) = kind {
        let expected = match kind {
            LargeImageFormat::Jpeg => "public.jpeg",
            LargeImageFormat::Png => "public.png",
            LargeImageFormat::Bmp => "com.microsoft.bmp",
        };
        if uti.to_string() != expected {
            return None;
        }
    }
    // ImageIO 的属性字典键为 CFString, 值取出后再动态核对 CFNumber.
    let props = unsafe { properties.cast_unchecked::<CFString, CFType>() };
    let dim = |key: &CFString| {
        props
            .get(key)?
            .downcast_ref::<CFNumber>()?
            .as_i32()
            .and_then(|v| u32::try_from(v).ok())
    };
    let (w, h) = unsafe {
        (
            dim(kCGImagePropertyPixelWidth)?,
            dim(kCGImagePropertyPixelHeight)?,
        )
    };
    if w == 0 || h == 0 || w.max(h) > 32768 || u64::from(w) * u64::from(h) > 100_000_000 {
        return None;
    }
    let max = CFNumber::new_i32(edge.min(w.max(h)) as i32);
    let image = unsafe {
        let opts = CFDictionary::<CFString, CFType>::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceThumbnailMaxPixelSize,
                kCGImageSourceCreateThumbnailWithTransform,
                cache,
            ],
            &[
                CFBoolean::new(true),
                &max,
                CFBoolean::new(false),
                CFBoolean::new(false),
            ],
        );
        source.thumbnail_at_index(0, Some(opts.as_opaque()))?
    };
    raster(image, edge, (w, h))
}

fn raster(image: CFRetained<CGImage>, edge: u32, source: (u32, u32)) -> Option<PreviewBitmap> {
    let width = CGImage::width(Some(&image));
    let height = CGImage::height(Some(&image));
    if width == 0 || height == 0 || width.max(height) > edge as usize {
        return None;
    }
    let stride = width * 4;
    let mut bgra = vec![0u8; stride * height];
    // 目标边长最多 4096, 一次分配至多 64 MiB.上下文释放之前 Vec 不移动或扩容.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let format = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    let context = unsafe {
        CGBitmapContextCreate(
            bgra.as_mut_ptr().cast(),
            width,
            height,
            8,
            stride,
            Some(&space),
            format,
        )
    }?;
    let rect = CGRect::new(
        CGPoint::new(0., 0.),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&context), rect, Some(&image));
    drop(context);
    // XFM 期望非预乘 BGRA.相机 JPEG 不透明, 无需再扫一遍整张图.
    if !matches!(
        CGImage::alpha_info(Some(&image)),
        CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipFirst | CGImageAlphaInfo::NoneSkipLast
    ) {
        for p in bgra.as_chunks_mut::<4>().0 {
            let a = u16::from(p[3]);
            if (1..255).contains(&a) {
                for c in &mut p[..3] {
                    *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
    Some(PreviewBitmap {
        source,
        width: width as u32,
        height: height as u32,
        bgra,
    })
}
