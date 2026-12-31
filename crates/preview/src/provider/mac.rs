//! 使用已有的目录条目决定首选渲染方式.磁盘和来源检查仍在后台执行.
use super::*;
use xfm_core::MacPreviewEngine;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MacRenderer {
    Builtin,
    Embedded,
    External,
}

pub fn mac_renderer(file: &Entry, engine: MacPreviewEngine, standalone: bool) -> MacRenderer {
    use MacPreviewEngine::{Smart, System, Xfm};
    use MacRenderer::{Builtin, Embedded, External};
    if (file.kind != Kind::File && !xfm_core::is_iwork_package(file))
        || file.symlink
        || file
            .details
            .attributes()
            .is_some_and(|a| a.link || a.offline)
    {
        return Builtin;
    }
    let extension = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let lower;
    let ext = if extension.bytes().any(|b| b.is_ascii_uppercase()) {
        lower = extension.to_ascii_lowercase();
        &lower[..]
    } else {
        extension
    };
    if is_split_archive(&file.path, ext) {
        return Builtin;
    }
    let native = if standalone { External } else { Embedded };
    if engine == System {
        return native;
    }
    if crate::media::playback_mime(ext).is_some() {
        // 系统只负责播放, 保留 XFM 的导航和 MediaInfo.
        return Embedded;
    }
    if engine == Smart && xfm_core::office_family(ext).is_some() {
        return native;
    }
    if supported(ext)
        || crate::document::supports(ext)
        || crate::package::supports(ext)
        || matches!(ext, "7z" | "rar")
    {
        return Builtin;
    }
    // macOS 没有独立的内置 PDF 后端.不支持的格式仍可借用系统渲染器.
    if engine == Xfm { Embedded } else { native }
}

#[cfg(test)]
mod tests {
    use super::super::tests::entry;
    use super::*;
    use MacPreviewEngine::*;
    use MacRenderer::*;

    #[test]
    fn system_session_handles_mixed_smart_formats_but_skips_links() {
        for ext in ["docx", "jpeg", "mp4", "docx"] {
            let mut file = entry(ext);
            assert_eq!(mac_renderer(&file, System, true), External);
            file.symlink = true;
            assert_eq!(mac_renderer(&file, System, true), Builtin);
        }
    }

    #[test]
    fn smart_routes_by_capability_and_keeps_native_playback_in_xfm() {
        for ext in [
            "JPEG", "svg", "dng", "webp", "txt", "md", "rs", "zip", "7z", "rar", "csv", "epub",
        ] {
            assert_eq!(mac_renderer(&entry(ext), Smart, true), Builtin, "{ext}");
            assert_eq!(mac_renderer(&entry(ext), System, true), External);
            assert_eq!(mac_renderer(&entry(ext), System, false), Embedded);
        }
        for ext in ["docx", "PPTX", "xlsx"] {
            assert_eq!(mac_renderer(&entry(ext), Smart, true), External);
            assert_eq!(mac_renderer(&entry(ext), Smart, false), Embedded);
            assert_eq!(mac_renderer(&entry(ext), Xfm, true), Builtin);
        }
        for ext in ["mkv", "mp4", "mov", "mp3", "flac", "aiff"] {
            assert_eq!(mac_renderer(&entry(ext), Smart, true), Embedded);
            assert_eq!(mac_renderer(&entry(ext), Xfm, true), Embedded);
            assert_eq!(mac_renderer(&entry(ext), System, true), External);
        }
        for ext in [
            "PDF", "doc", "xls", "ppt", "pages", "key", "numbers", "other", "",
        ] {
            assert_eq!(mac_renderer(&entry(ext), Smart, true), External);
            assert_eq!(mac_renderer(&entry(ext), Xfm, true), Embedded);
        }
    }

    #[test]
    fn local_iwork_bundles_are_documents_even_without_a_list_extension() {
        let mut item = entry("PAGES");
        item.kind = Kind::Directory;
        item.label = xfm_core::EntryLabel::custom(item.name().to_owned(), None);
        assert_eq!(mac_renderer(&item, Smart, true), External);
        assert_eq!(mac_renderer(&item, Smart, false), Embedded);
        item.details.set_attributes(Some(xfm_core::Attributes {
            offline: true,
            ..Default::default()
        }));
        assert_eq!(mac_renderer(&item, Smart, true), Builtin);
    }

    #[test]
    fn links_and_folders_never_launch_quick_look() {
        let mut item = entry("mp4");
        item.symlink = true;
        assert_eq!(mac_renderer(&item, System, true), Builtin);
        item.symlink = false;
        item.kind = Kind::Directory;
        assert_eq!(mac_renderer(&item, System, true), Builtin);
    }
}
