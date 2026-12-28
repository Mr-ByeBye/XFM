//! 限量解析本地字体并直接栅格化轮廓, 不注册字体, 不向系统字体缓存写入文件
use image::RgbaImage;
use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use std::{io, path::Path, sync::Arc};
use ttf_parser::{Face, GlyphId, OutlineBuilder, name_id};
use xfm_platform::{Platform, PreviewAccess};

pub(crate) const LIMIT: usize = 48 * 1024 * 1024;
pub const DEFAULT: &str = "春风又绿江南岸  XFM";
pub const SIZES: &[u16] = &[14, 18, 24, 32, 40, 48, 56, 64, 72, 96, 120];
pub struct Specimen {
    pub source: Arc<Vec<u8>>,
    pub family: String,
    pub style: String,
    pub version: String,
    pub glyphs: u16,
    pub weight: u16,
    pub index: u32,
    pub total: u32,
    pub missing: usize,
    pub pixels: RgbaImage,
}
pub fn supports(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        ["ttf", "otf", "ttc", "otc"]
            .iter()
            .any(|ext| ext.eq_ignore_ascii_case(s))
    })
}
pub fn read(
    platform: &dyn Platform,
    path: &Path,
    cancel: impl Fn() -> bool,
) -> io::Result<Arc<Vec<u8>>> {
    if platform.preview_summary_access(path) != PreviewAccess::Local {
        return Err(io::ErrorKind::Unsupported.into());
    }
    xfm_filesystem::preview::read_preview(platform, path, LIMIT, cancel).map(Arc::new)
}
pub(crate) fn read_open(
    file: &mut std::fs::File,
    len: u64,
    cancel: impl Fn() -> bool,
) -> Option<Arc<Vec<u8>>> {
    use std::io::Read;
    if len > LIMIT as u64 || cancel() {
        return None;
    }
    let mut bytes = vec![0; len as usize];
    for chunk in bytes.chunks_mut(65536) {
        if cancel() {
            return None;
        }
        file.read_exact(chunk).ok()?;
    }
    Some(Arc::new(bytes))
}
pub fn read_child(
    platform: &dyn Platform,
    album: &crate::album::Album,
    index: usize,
    cancel: impl Fn() -> bool,
) -> std::io::Result<Arc<Vec<u8>>> {
    if album.remote {
        return Err(io::ErrorKind::Unsupported.into());
    }
    album
        .read_child(platform, index, LIMIT as u64, &cancel, |f, stamp| {
            read_open(f, stamp.bytes, &cancel)
        })
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

// 只为可见格子描绘少数字形, 不安装字体, 不在缓存中保留源文件
pub(crate) fn thumbnail(data: &[u8], edge: u32, cancel: impl Fn() -> bool) -> Option<RgbaImage> {
    let face = Face::parse(data, 0).ok()?;
    let width = edge.clamp(192, 640);
    let mut image = Pixmap::new(width, width * 2 / 3)?;
    let w = width as f32;
    let mut paint = Paint::default();
    paint.set_color_rgba8(184, 124, 75, 255);
    let cjk = face.glyph_index('中').is_some();
    let mut visible = false;
    let lines = if cjk {
        ["Aa永", "中文字体 123"]
    } else {
        ["Aa", "Abc 0123"]
    };
    for (i, line) in lines.iter().enumerate() {
        let glyphs = line
            .chars()
            .filter_map(|c| face.glyph_index(c))
            .map(|g| {
                (
                    g,
                    f32::from(face.glyph_hor_advance(g).unwrap_or(face.units_per_em())),
                )
            })
            .collect::<Vec<_>>();
        let advance = glyphs.iter().map(|v| v.1).sum::<f32>();
        if advance <= 0. {
            continue;
        }
        let scale = (w * if i == 0 { 0.34 } else { 0.122 } / f32::from(face.units_per_em()))
            .min(w * 0.88 / advance);
        let mut x = (w - advance * scale) * 0.5;
        let y = w * if i == 0 { 0.37 } else { 0.592 };
        for (g, delta) in glyphs {
            if cancel() {
                return None;
            }
            let mut outline = Outline {
                path: PathBuilder::new(),
                left: 8192,
            };
            if face.outline_glyph(g, &mut outline).is_some()
                && outline.left > 0
                && let Some(path) = outline.path.finish()
            {
                image.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::from_row(scale, 0., 0., -scale, x, y),
                    None,
                );
                visible = true;
            }
            x += delta * scale;
        }
    }
    if !visible {
        return None;
    }
    RgbaImage::from_raw(image.width(), image.height(), image.take())
}

fn name(face: &Face<'_>, id: u16) -> String {
    face.names()
        .into_iter()
        .take(512)
        .filter(|n| n.name_id == id && n.name.len() <= 512)
        .find_map(|n| n.to_string())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect()
}

struct Outline {
    path: PathBuilder,
    left: usize,
}
impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.left > 0 {
            self.left -= 1;
            self.path.move_to(x, y)
        }
    }
    fn line_to(&mut self, x: f32, y: f32) {
        if self.left > 0 {
            self.left -= 1;
            self.path.line_to(x, y)
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        if self.left > 0 {
            self.left -= 1;
            self.path.quad_to(x1, y1, x, y)
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        if self.left > 0 {
            self.left -= 1;
            self.path.cubic_to(x1, y1, x2, y2, x, y)
        }
    }
    fn close(&mut self) {
        if self.left > 0 {
            self.left -= 1;
            self.path.close()
        }
    }
}
pub fn draw(
    source: Arc<Vec<u8>>,
    index: u32,
    text: &str,
    size: u16,
    dark: bool,
    compact: bool,
    cancel: impl Fn() -> bool,
) -> Option<Specimen> {
    let face = Face::parse(&source, index).ok()?;
    let total = ttf_parser::fonts_in_collection(&source).unwrap_or(1);
    let size = size.clamp(14, 120) as f32;
    let mut pix = Pixmap::new(if compact { 680 } else { 1536 }, (size * 3. + 352.) as u32)?;
    let mut paint = Paint::default();
    // GPUI 使用预乘 BGRA
    if dark {
        paint.set_color_rgba8(249, 241, 235, 255)
    } else {
        paint.set_color_rgba8(54, 38, 21, 255)
    }
    let cjk = face.glyph_index('中').is_some();
    let text = if text.is_empty() {
        if cjk && compact {
            "春风又绿江南岸"
        } else if cjk {
            DEFAULT
        } else {
            "Aa  XFM  012345"
        }
    } else {
        text
    };
    let mut missing = usize::from(!cjk);
    let mut visible = false;
    let mut width = 0f32;
    let mut budget = 200_000;
    for (sample, pt, base) in [
        (text, size, size * 2.35 + 12.),
        (
            if compact && cjk {
                "天地玄黄  宇宙洪荒"
            } else if compact {
                "Aa Bb Cc Dd Ee Ff"
            } else if cjk {
                "天地玄黄  宇宙洪荒  中文字体预览"
            } else {
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
            },
            30.,
            size * 3. + 96.,
        ),
        (
            if compact {
                "The quick brown fox"
            } else {
                "Aa Bb Cc  The quick brown fox jumps over the lazy dog"
            },
            25.,
            size * 3. + 202.,
        ),
        (
            "0123456789   !? # $ % & ( ) + - / = @",
            24.,
            size * 3. + 302.,
        ),
    ] {
        let scale = 2. * pt / f32::from(face.units_per_em());
        let mut x = 18.;
        for c in sample.chars().take(128) {
            if cancel() {
                return None;
            }
            let glyph = face.glyph_index(c).unwrap_or_else(|| {
                missing += 1;
                GlyphId(0)
            });
            let advance =
                f32::from(face.glyph_hor_advance(glyph).unwrap_or(face.units_per_em())) * scale;
            if x + advance > pix.width() as f32 - 12. {
                break;
            }
            let mut outline = Outline {
                path: PathBuilder::new(),
                left: budget.min(8192),
            };
            let allowance = outline.left;
            let bounds = face.outline_glyph(glyph, &mut outline);
            budget -= allowance - outline.left;
            if outline.left == 0 {
                return None;
            }
            if bounds.is_some()
                && let Some(path) = outline.path.finish()
            {
                visible |= glyph.0 != 0;
                pix.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::from_row(scale, 0., 0., -scale, x, base),
                    None,
                );
            }
            x += advance;
        }
        width = width.max(x);
    }
    if !visible || width == 0. {
        return None;
    }
    Some(Specimen {
        family: name(&face, name_id::FAMILY),
        style: name(&face, name_id::SUBFAMILY),
        version: name(&face, name_id::VERSION),
        weight: face.weight().to_number(),
        glyphs: face.number_of_glyphs(),
        index,
        total,
        missing,
        pixels: RgbaImage::from_raw(pix.width(), pix.height(), pix.take())?,
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_extensions_and_invalid_data() {
        for ext in ["FoNt.TtF", "a.otf", "a.ttc", "A.OTC"] {
            assert!(supports(Path::new(ext)))
        }
        assert!(!supports(Path::new("web.woff2")));
        for b in [b"ttcf".as_slice(), b"OTTO", b""] {
            assert!(draw(Arc::new(b.to_vec()), 0, "Ab", 40, false, false, || false).is_none());
        }
    }
}
