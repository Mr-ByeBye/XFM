//! 预览文件保留原始路径. 只有明确请求像素时才编码图片.
use gpui::{App, Window};
use std::{io, path::Path};
use xfm_platform::Platform;
#[cfg(windows)]
pub(super) type Owner = std::num::NonZeroIsize;
#[cfg(not(windows))]
#[derive(Clone, Copy)]
pub(super) struct Owner;
#[cfg(windows)]
pub(super) type Bitmap = Box<dyn xfm_platform::PreparedBitmap>;
#[cfg(not(windows))]
pub(super) type Bitmap = gpui::Image;
pub(super) fn owner(_win: &Window) -> Option<Owner> {
    #[cfg(windows)]
    {
        crate::title_bar::native_handle(_win)
    }
    #[cfg(not(windows))]
    {
        Some(Owner)
    }
}
pub(super) fn sequence(p: &dyn Platform) -> Option<u32> {
    #[cfg(windows)]
    {
        p.clipboard_sequence()
    }
    #[cfg(target_os = "macos")]
    {
        p.mac_clipboard_sequence()
    }
}
pub(super) fn files(p: &dyn Platform, _owner: Owner, path: &Path) -> io::Result<u32> {
    let paths = [path.to_owned()];
    #[cfg(windows)]
    {
        p.set_clipboard_files(_owner, &paths, false, None)
    }
    #[cfg(target_os = "macos")]
    {
        p.mac_copy_files(&paths)?;
        sequence(p).ok_or(io::ErrorKind::Other.into())
    }
}
pub(super) fn path(_p: &dyn Platform, _owner: Owner, path: &Path, _cx: &mut App) -> io::Result<()> {
    #[cfg(windows)]
    {
        _p.set_clipboard_path(_owner, path)
    }
    #[cfg(target_os = "macos")]
    {
        _cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            path.to_string_lossy().into_owned(),
        ));
        Ok(())
    }
}
pub(super) fn prepare(_p: &dyn Platform, w: u32, h: u32, data: &[u8]) -> io::Result<Bitmap> {
    #[cfg(windows)]
    {
        _p.prepare_clipboard_bitmap(w, h, data)
    }
    #[cfg(target_os = "macos")]
    {
        let mut image =
            image::RgbaImage::from_raw(w, h, data.to_vec()).ok_or(io::ErrorKind::InvalidData)?;
        for px in image.pixels_mut() {
            px.0.swap(0, 2);
        }
        let mut encoded = io::Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, image::ImageFormat::Png)
            .map_err(io::Error::other)?;
        Ok(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            encoded.into_inner(),
        ))
    }
}
pub(super) fn publish(image: Bitmap, _owner: Owner, _cx: &mut App) -> io::Result<()> {
    #[cfg(windows)]
    {
        image.publish(_owner)
    }
    #[cfg(target_os = "macos")]
    {
        _cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
        Ok(())
    }
}
