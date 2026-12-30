use block2::RcBlock;
use objc2::{
    AnyThread, msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage,
    NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::ptr;
use std::{path::Path, sync::mpsc, time::Duration};
use xfm_platform::{FileIcon, FileIconKind, PreviewImage};

pub(super) fn file_icon(kind: &FileIconKind) -> Option<FileIcon> {
    let (path, pixels, image) = match kind {
        FileIconKind::Path(path) => (path, 32, PreviewImage::SystemIcon),
        FileIconKind::Preview {
            path,
            pixels,
            image,
            ..
        } => (path, (*pixels).clamp(16, 256) as usize, *image),
        _ => return None,
    };
    autoreleasepool(|_| {
        if image != PreviewImage::SystemIcon
            && path.is_file()
            && let Some(icon) = quick_look(path, pixels)
        {
            return Some(icon);
        }
        if image == PreviewImage::ThumbnailOnly {
            return None;
        }
        let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path.to_str()?));
        bitmap_icon(&icon, pixels)
    })
}

#[link(name = "QuickLookThumbnailing", kind = "framework")]
unsafe extern "C" {}

// 仅在已有图标后台任务中等待.回调保留发送端, 不把 AppKit 对象发送到其他线程
fn quick_look(path: &Path, pixels: usize) -> Option<FileIcon> {
    let url = super::file_url(path, false).ok()?;
    let request_class = AnyClass::get(c"QLThumbnailGenerationRequest")?;
    let generator_class = AnyClass::get(c"QLThumbnailGenerator")?;
    let side = pixels as f64;
    // QuickLookThumbnailing 的公开初始化器, size 为 CGSize, scale 为 CGFloat,
    // representationTypes 是 NSUInteger, 只请求 Thumbnail (1 << 2)
    let (generator, request) = unsafe {
        let generator: Retained<AnyObject> = msg_send![generator_class, sharedGenerator];
        let alloc: Allocated<AnyObject> = msg_send![request_class, alloc];
        let request: Option<Retained<AnyObject>> = msg_send![alloc, initWithFileAtURL:&*url, size:NSSize::new(side,side), scale:1.0f64, representationTypes:4usize];
        (generator, request?)
    };
    let (send, recv) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |rep: *mut AnyObject, _error: *mut AnyObject| {
        let value = autoreleasepool(|_| {
            // 回调期间非空的 representation 由 Quick Look 持有, 在本线程内完成像素复制
            let rep = unsafe { rep.as_ref() }?;
            let image: Option<Retained<NSImage>> = unsafe { msg_send![rep, NSImage] };
            bitmap_icon(image.as_deref()?, pixels)
        });
        let _ = send.try_send(value);
    });
    // 系统复制异步 block, 捕获的通道在请求超时后也可以安全释放
    unsafe {
        let _: () = msg_send![&*generator, generateBestRepresentationForRequest:&*request, completionHandler:&*completion];
    }
    match recv.recv_timeout(Duration::from_millis(750)) {
        Ok(icon) => icon,
        Err(_) => {
            unsafe {
                let _: () = msg_send![&*generator,cancelRequest:&*request];
            }
            None
        }
    }
}

pub(super) fn menu_bitmap(path: &Path) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path.to_str()?));
        Some(bitmap_rep(&icon, 32)?.TIFFRepresentation()?.to_vec())
    })
}
fn bitmap_rep(icon: &NSImage, size: usize) -> Option<Retained<NSBitmapImageRep>> {
    let row = size * 4;
    let source = icon.size();
    if source.width <= 0. || source.height <= 0. {
        return None;
    }
    let scale = size as f64 / source.width.max(source.height);
    let width = source.width * scale;
    let height = source.height * scale;
    // NSBitmapImageRep 分配并拥有本线程的 RGBA 缓冲区;在表示销毁前复制像素.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), ptr::null_mut(), size as isize, size as isize,
            8, 4, true, false, NSDeviceRGBColorSpace, NSBitmapFormat::empty(),
                row as isize, 32,
            )
    }?;
    let pixels = bitmap.bitmapData();
    if pixels.is_null() || bitmap.bytesPerRow() != row as isize {
        return None;
    }
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    unsafe { ptr::write_bytes(pixels, 0, row * size) };
    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&context));
    icon.drawInRect(NSRect::new(
        NSPoint::new((size as f64 - width) / 2., (size as f64 - height) / 2.),
        NSSize::new(width, height),
    ));
    NSGraphicsContext::setCurrentContext(previous.as_deref());
    Some(bitmap)
}

fn bitmap_icon(icon: &NSImage, size: usize) -> Option<FileIcon> {
    let bitmap = bitmap_rep(icon, size)?;
    // bitmap_rep 已验证指针和每行字节数, 复制完成前持有位图
    let mut bgra =
        unsafe { std::slice::from_raw_parts(bitmap.bitmapData(), size * size * 4) }.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        let alpha = u16::from(pixel[3]);
        // AppKit 位图使用预乘 alpha,GPUI 的图像缓冲区使用直通道.
        if alpha > 0 && alpha < 255 {
            for component in &mut pixel[..3] {
                *component = ((u16::from(*component) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(FileIcon {
        size: size as u32,
        bgra,
    })
}
