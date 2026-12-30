//! 限量解析本地字体并直接栅格化轮廓, 不注册字体, 不向系统字体缓存写入文件
use image::RgbaImage;
use resvg::tiny_skia::{FillRule, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
use std::{io, path::Path, sync::Arc};
use ttf_parser::{Face, GlyphId, OutlineBuilder, name_id};
use xfm_platform::{Platform, PreviewAccess};

pub(crate) const LIMIT: usize = 48 * 1024 * 1024;
pub const DEFAULT: &str = "方寸之间 万象可寻";
const SECOND: &str = "指尖之中 数字乾坤";
const ENGLISH: [&str; 2] = [
    "Within a small space, all things can be found.",
    "At your fingertips, a digital universe.",
];
const SYMBOLS: &str = "0123456789   !? # $ % & ( ) + - / = @";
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Plain,
    Bold,
    Italic,
}

// 图像按两倍分辨率绘制. 保持数字和符号的基线不变, 两句英文按较长的一句适配窄栏
fn samples(
    text: &str,
    size: f32,
    compact: bool,
    cjk: bool,
    fits: impl Fn(&str) -> f32,
) -> [(&str, f32, f32, Style); 6] {
    let (first, second) = if cjk {
        (DEFAULT, SECOND)
    } else if compact {
        ("Aa  XFM  012345", "Aa Bb Cc Dd Ee Ff")
    } else {
        ("Aa  XFM  012345", "ABCDEFGHIJKLMNOPQRSTUVWXYZ")
    };
    let heading = if text.is_empty() {
        (first, size.min(fits(first)), Style::Bold)
    } else {
        // 手动试字忠实保留所选字形和字号
        (text, size, Style::Plain)
    };
    let english = 25f32.min(fits(ENGLISH[0])).min(fits(ENGLISH[1]));
    let y = size * 3.;
    [
        (heading.0, heading.1, size * 2.35 + 12., heading.2),
        (second, 30f32.min(fits(second)), y + 64., Style::Plain),
        (ENGLISH[0], english, y + 134., Style::Italic),
        (ENGLISH[1], english, y + 198., Style::Italic),
        ("X File Manager", english * 0.72, y + 246., Style::Plain),
        (SYMBOLS, 24f32.min(fits(SYMBOLS)), y + 302., Style::Plain),
    ]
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
    let em = f32::from(face.units_per_em());
    let advance = |glyph| f32::from(face.glyph_hor_advance(glyph).unwrap_or(face.units_per_em()));
    let available = (pix.width() as f32 - 36.) / 2.;
    let lines = samples(text, size, compact, cjk, |sample| {
        let width = sample
            .chars()
            .map(|c| advance(face.glyph_index(c).unwrap_or(GlyphId(0))))
            .sum::<f32>();
        // 额外预留右倾字形的外伸空间
        available / (width / em + 0.25)
    });
    let bold = Stroke {
        width: em * 0.028,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    let mut missing = usize::from(!cjk);
    let mut visible = false;
    let mut width = 0f32;
    let mut budget = 200_000;
    for (sample, pt, base, style) in lines {
        let scale = 2. * pt / em;
        let slant = if style == Style::Italic && !face.is_italic() && !face.is_oblique() {
            scale * 0.20
        } else {
            0.
        };
        let mut x = 18.;
        for c in sample.chars().take(128) {
            if cancel() {
                return None;
            }
            let glyph = face.glyph_index(c).unwrap_or_else(|| {
                missing += 1;
                GlyphId(0)
            });
            let delta = advance(glyph) * scale;
            if x + delta > pix.width() as f32 - 12. {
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
                // 只处理预览文件自身的轮廓, 不引入系统替代字体或切换字体集合中的字面
                let transform = Transform::from_row(scale, 0., slant, -scale, x, base);
                pix.fill_path(&path, &paint, FillRule::Winding, transform, None);
                if style == Style::Bold && !face.is_bold() {
                    pix.stroke_path(&path, &paint, &bold, transform, None);
                }
            }
            x += delta;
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
    fn default_specimen_keeps_the_two_languages_and_number_row() {
        let lines = samples("", 48., false, true, |_| 120.);
        assert_eq!(
            lines.map(|(text, _, _, _)| text),
            [
                "方寸之间 万象可寻",
                "指尖之中 数字乾坤",
                "Within a small space, all things can be found.",
                "At your fingertips, a digital universe.",
                "X File Manager",
                "0123456789   !? # $ % & ( ) + - / = @"
            ]
        );
        assert_eq!(
            lines.map(|(_, _, _, style)| style),
            [
                Style::Bold,
                Style::Plain,
                Style::Italic,
                Style::Italic,
                Style::Plain,
                Style::Plain
            ]
        );
        assert!(lines[4].1 < lines[3].1);
        assert_eq!((lines[5].1, lines[5].2), (24., 48. * 3. + 302.));
    }

    #[test]
    fn narrow_specimens_fit_complete_lines_and_leave_user_text_unstyled() {
        let fits = |text: &str| 322. / (text.chars().count() as f32 * 0.65 + 0.25);
        for cjk in [true, false] {
            let lines = samples("", 120., true, cjk, fits);
            assert!(lines.iter().all(|(text, pt, _, _)| *pt <= fits(text)));
            assert!(lines.windows(2).all(|pair| pair[0].2 < pair[1].2));
            assert_eq!(lines[2].1, lines[3].1);
            assert_eq!(lines[0].0 == DEFAULT, cjk);
            let trial = samples("My sample", 96., true, cjk, fits);
            assert_eq!(trial[0].0, "My sample");
            assert_eq!(trial[0].1, 96.);
            assert_eq!(trial[0].3, Style::Plain);
        }
    }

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
