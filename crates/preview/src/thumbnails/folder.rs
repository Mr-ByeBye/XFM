use super::*;
use image::imageops::{self, FilterType};
use std::time::SystemTime;

impl Store {
    pub(super) fn folder(
        &self,
        path: &Path,
        edge: u32,
        modified: Option<SystemTime>,
    ) -> Option<RgbaImage> {
        let p = self.platform.as_ref();
        if p.preview_summary_access(path) != PreviewAccess::Local {
            return None;
        }
        let items = xfm_filesystem::preview::album::covers(p, path, |e| {
            crate::is_image(e) || album::video(e)
        })?;
        let stamp = p.file_ops()?.inspect(path).ok()?.stamp;
        if stamp.id != items.id || modified.is_some_and(|m| Some(m) != stamp.modified) {
            return None;
        }
        let generation = self.generation();
        let cancelled = || self.generation() != generation;
        let mut samples = Vec::new();
        for (i, e) in items.images.iter().enumerate().take(4) {
            if cancelled() {
                return None;
            }
            let ext = e.extension.as_deref()?.to_str()?.to_ascii_lowercase();
            let source = items.read_child(
                p,
                i,
                album::limit(&ext, false, 0),
                cancelled,
                |file, stamp| {
                    self.resolve(
                        file,
                        jobs::Input {
                            path: &e.path,
                            ext: &ext,
                            stamp,
                            remote: false,
                            edge,
                            quality: Quality::Final,
                        },
                        cancelled,
                    )
                },
            );
            if let Some(tile) = source {
                samples.push((tile.pixels, album::video(e)))
            }
            if samples.len() == 2 {
                break;
            }
        }
        if samples.is_empty() || cancelled() {
            return None;
        }
        // 用已有的文件夹底图保持目录辨识度, 最多拼两张裁切封面.
        let (mut folder, _) = crate::provider::svg(
            include_bytes!("../../../../assets/icons/color/folder.svg"),
            edge,
        )?;
        let gap = (edge / 40).max(1);
        let top = edge * 9 / 24;
        let h = edge * 10 / 24;
        let width = (edge * 20 / 24 - gap * (samples.len() as u32 - 1)) / samples.len() as u32;
        for (i, (pixels, video)) in samples.into_iter().enumerate() {
            let x = edge / 12 + i as u32 * (width + gap);
            let thumb = image::DynamicImage::ImageRgba8(pixels)
                .resize_to_fill(width, h, FilterType::Triangle)
                .into_rgba8();
            imageops::overlay(&mut folder, &thumb, x.into(), top.into());
            if video {
                let radius = h / 5;
                for dx in 0..radius * 2 {
                    let half = radius - dx / 2;
                    for y in h / 2 - half..=h / 2 + half {
                        folder.put_pixel(
                            x + width / 2 - radius + dx,
                            top + y,
                            image::Rgba([255; 4]),
                        );
                    }
                }
            }
        }
        Some(folder)
    }
}
