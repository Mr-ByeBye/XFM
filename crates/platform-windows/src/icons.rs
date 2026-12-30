use std::{ffi::OsString, mem::size_of, os::windows::ffi::OsStrExt, ptr};

use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, SelectObject,
        },
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        UI::{
            Shell::{
                SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
            },
            WindowsAndMessaging::{DI_MASK, DI_NORMAL, DestroyIcon, DrawIconEx, HICON},
        },
    },
    core::PCWSTR,
};
use xfm_platform::{FileIcon, FileIconKind, PreviewAccess, PreviewImage};

pub(super) mod shortcut;

const SIZE: i32 = 16;

pub(super) fn file_icon(kind: &FileIconKind) -> Option<FileIcon> {
    let mut name = OsString::from("item");
    let attributes = match kind {
        FileIconKind::MenuExtension(handler) => {
            let path = crate::shell_menu::pinned::application(*handler)?;
            return shortcut::program(&path);
        }
        FileIconKind::MenuBranch(label) => {
            let path = crate::shell_menu::pinned::branch_application(label)?;
            return shortcut::program(&path);
        }
        FileIconKind::Program(path) => return shortcut::program(path),
        FileIconKind::Preview {
            path,
            pixels,
            image,
            ..
        } => return preview(path, *pixels, *image),
        FileIconKind::Folder => {
            // 借用进程持有的系统图标, 不可 DestroyIcon. 失败时回退至文件类型查询
            if let Some(icon) = super::window::small_system_folder_icon()
                && let Some(bgra) = unsafe { icon_pixels(icon, SIZE) }
            {
                return Some(FileIcon {
                    size: SIZE as u32,
                    bgra,
                });
            }
            FILE_ATTRIBUTE_DIRECTORY
        }
        FileIconKind::File(extension) => {
            if let Some(extension) = extension {
                name.push(".");
                name.push(extension);
            }
            FILE_ATTRIBUTE_NORMAL
        }
    };
    let name = name.encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let mut info = SHFILEINFOW::default();
    // USEFILEATTRIBUTES 查询文件类型的关联图标,不访问目录内容或执行文件.
    // Shell 使用调用期间有效的 UTF-16 与结构体,图标与 GDI 对象在当前线程释放.
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        if com.is_err() && com != RPC_E_CHANGED_MODE {
            return None;
        }
        let found = SHGetFileInfoW(
            PCWSTR(name.as_ptr()),
            attributes,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_SMALLICON,
        ) != 0
            && !info.hIcon.is_invalid();
        let pixels = if found {
            let pixels = icon_pixels(info.hIcon, SIZE);
            let _ = DestroyIcon(info.hIcon);
            pixels
        } else {
            None
        };
        if com.is_ok() {
            CoUninitialize();
        }
        pixels.map(|bgra| FileIcon {
            size: SIZE as u32,
            bgra,
        })
    }
}

/// 调用者在同一线程持有有效的图标句柄,直到本函数返回.
pub(super) unsafe fn icon_pixels(icon: HICON, size: i32) -> Option<Vec<u8>> {
    if !matches!(size, 16 | 32) {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let byte_count: usize = (size * size * 4) as usize;
    // DIB 自有像素缓冲区只在位图句柄有效时使用.销毁之前恢复 DC 原位图.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let mut pixels = ptr::null_mut();
        let result = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0)
            .ok()
            .and_then(|bitmap| {
                let old = SelectObject(dc, bitmap.into());
                let data = if old.is_invalid() || pixels.is_null() {
                    None
                } else {
                    ptr::write_bytes(pixels.cast::<u8>(), 0, byte_count);
                    let drawn = DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL).is_ok();
                    let flushed = GdiFlush().as_bool();
                    (drawn && flushed).then(|| {
                        let mut bgra =
                            std::slice::from_raw_parts(pixels.cast::<u8>(), byte_count).to_vec();
                        // 7-Zip 等旧式图标用单色 AND 遮罩表达透明度, 只有颜色位图缺少 alpha 时才额外读取
                        if bgra.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0)
                            && DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_MASK).is_ok()
                            && GdiFlush().as_bool()
                        {
                            let mask = std::slice::from_raw_parts(pixels.cast::<u8>(), byte_count);
                            apply_mask(&mut bgra, mask);
                        }
                        bgra
                    })
                };
                if !old.is_invalid() {
                    SelectObject(dc, old);
                }
                let _ = DeleteObject(bitmap.into());
                data
            });
        let _ = DeleteDC(dc);
        result.filter(|data| data.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0))
    }
}

fn apply_mask(bgra: &mut [u8], mask: &[u8]) {
    for (pixel, bit) in bgra
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(mask.as_chunks::<4>().0)
    {
        if bit[0] == 0 {
            pixel[3] = 255
        } else {
            *pixel = [0; 4]
        }
    }
}

fn preview(path: &std::path::Path, size: u32, image: PreviewImage) -> Option<FileIcon> {
    // 即使仅取大图标, Shell 也会解析真实路径. 网络盘,占位文件和重解析点由列表绘制内置图标
    if super::preview::summary_access(path) != PreviewAccess::Local {
        return None;
    }
    use windows::Win32::{
        Foundation::SIZE as Dimensions,
        UI::Shell::{
            IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
            SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
        },
    };
    let name = path
        .as_os_str()
        .encode_wide()
        .map(|c| if c == 47 { 92 } else { c })
        .chain(Some(0))
        .collect::<Vec<_>>();
    // 在后台线程使用 Shell 缩略图缓存.工厂与位图只在当前 COM 单元存活.
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        if com.is_err() && com != RPC_E_CHANGED_MODE {
            return None;
        }
        let image = (|| {
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(std::ffi::OsStr::new("lnk")))
            {
                return shortcut::load(path, size);
            }
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
            let side = size.clamp(16, 192) as i32;
            let bitmap = factory
                .GetImage(
                    Dimensions { cx: side, cy: side },
                    match image {
                        PreviewImage::SystemIcon => SIIGBF_ICONONLY,
                        PreviewImage::ThumbnailOnly => SIIGBF_THUMBNAILONLY,
                        PreviewImage::ThumbnailOrSystemIcon => SIIGBF_RESIZETOFIT,
                    },
                )
                .ok()?;
            let pixels = read_bitmap(bitmap);
            let _ = DeleteObject(bitmap.into());
            pixels
        })();
        if com.is_ok() {
            CoUninitialize();
        }
        image
    }
}

fn read_bitmap(bitmap: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<FileIcon> {
    use windows::Win32::Graphics::Gdi::{BITMAP, GetDIBits, GetObjectW};
    let mut desc = BITMAP::default();
    // 检查 Shell 返回的实际尺寸.读取顶向下 BGRA,非正方形图像居中补透明边.
    unsafe {
        if GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut desc as *mut BITMAP).cast()),
        ) == 0
        {
            return None;
        }
        let (w, h) = (desc.bmWidth as usize, desc.bmHeight as usize);
        let side = w.max(h);
        if w == 0 || h == 0 || side > 256 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; w * h * 4];
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(data.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        if rows != h as i32 {
            return None;
        }
        if data.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            for p in data.as_chunks_mut::<4>().0 {
                p[3] = 255
            }
        }
        let mut bgra = vec![0; side * side * 4];
        for (y, row) in data.chunks_exact(w * 4).enumerate() {
            let i = ((y + (side - h) / 2) * side + (side - w) / 2) * 4;
            bgra[i..i + w * 4].copy_from_slice(row);
        }
        Some(FileIcon {
            size: side as u32,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_icon_keeps_black_and_white_and_clears_masked_pixels() {
        let mut bgra = [0, 0, 0, 0, 255, 255, 255, 0, 36, 22, 90, 0];
        apply_mask(&mut bgra, &[0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 0]);
        assert_eq!(bgra, [0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn network_items_use_builtin_icons_in_all_preview_modes() {
        for path in [
            r"\\example.invalid\share\a.exe",
            r"\\?\UNC\example.invalid\share\a.jpg",
        ] {
            for image in [
                PreviewImage::SystemIcon,
                PreviewImage::ThumbnailOnly,
                PreviewImage::ThumbnailOrSystemIcon,
            ] {
                assert!(preview(std::path::Path::new(path), 64, image).is_none());
            }
        }
    }

    #[test]
    fn reads_shell_preview() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/icons/xfm.png")
            .canonicalize()
            .unwrap();
        let path = std::path::Path::new(path.to_str().unwrap().trim_start_matches(r"\\?\"));
        assert!(preview(path, 64, PreviewImage::SystemIcon).is_some());
        let img = preview(path, 128, PreviewImage::ThumbnailOrSystemIcon).expect("Shell PNG");
        assert_eq!(img.bgra.len(), (img.size * img.size * 4) as usize);
        assert!(img.bgra.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn reads_windows_folder_and_type_icons() {
        let folder = file_icon(&FileIconKind::Folder).expect("Windows 文件夹图标");
        let text =
            file_icon(&FileIconKind::File(Some("txt".into()))).expect("Windows 文本文档图标");
        assert_eq!(folder.bgra.len(), (SIZE * SIZE * 4) as usize);
        assert_eq!(text.bgra.len(), folder.bgra.len());
        assert_ne!(folder.bgra, text.bgra);
    }
}
