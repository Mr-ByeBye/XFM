//! 静态单元格样式与共享调色板, 不加载主题外链或嵌入字体
use super::{Node, child, enabled, xml};
use crate::table::{Align, Style};

const INDEXED: [u32; 64] = [
    0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x000000,
    0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000, 0x008000,
    0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366, 0xffffcc,
    0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x000080, 0xff00ff, 0xffff00, 0x00ffff,
    0x800080, 0x800000, 0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99, 0x99ccff,
    0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900, 0xff6600,
    0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
    0x333333,
];

fn rgb(s: &str) -> Option<u32> {
    if !matches!(s.len(), 6 | 8) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(u32::from_str_radix(s, 16).ok()? & 0xffffff)
}

// 只改变 HSL 中的亮度. 三个分量相对于亮度按同比例缩放, 不需要往返转换色相
fn tint(rgb: u32, t: f64) -> u32 {
    if t == 0.0 || !(-1.0..=1.0).contains(&t) {
        return rgb;
    }
    let channels = [16, 8, 0].map(|n| f64::from((rgb >> n) & 255u32));
    let low = channels.into_iter().fold(255.0, f64::min);
    let high = channels.into_iter().fold(0.0, f64::max);
    let l = (low + high) / 2.0;
    let next = if t > 0.0 {
        l + (255.0 - l) * t
    } else {
        l * (1.0 + t)
    };
    let scale = if high == low {
        0.0
    } else {
        next.min(255.0 - next) / l.min(255.0 - l)
    };
    channels.into_iter().fold(0, |acc, channel| {
        (acc << 8) | ((next + (channel - l) * scale).round().clamp(0.0, 255.0) as u32)
    })
}

#[derive(Default)]
pub(super) struct Palette {
    theme: [Option<u32>; 12],
    indexed: Vec<Option<u32>>,
}

impl Palette {
    pub(super) fn parse(body: &str) -> Option<Self> {
        let doc = xml(body)?;
        let scheme = child(child(doc.root_element(), "themeElements")?, "clrScheme")?;
        let theme = [
            "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6", "hlink", "folHlink",
        ]
        .map(|slot| {
            let color = child(scheme, slot)?;
            let s = child(color, "srgbClr")
                .and_then(|n| n.attribute("val"))
                .or_else(|| child(color, "sysClr")?.attribute("lastClr"))?;
            rgb(s)
        });
        Some(Self {
            theme,
            ..Self::default()
        })
    }

    pub(super) fn color(&self, node: Node<'_, '_>) -> Option<u32> {
        let base = if let Some(s) = node.attribute("rgb") {
            rgb(s)?
        } else if let Some(i) = index(node, "indexed") {
            self.indexed
                .get(i)
                .copied()
                .unwrap_or_else(|| INDEXED.get(i).copied())?
        } else {
            self.theme.get(index(node, "theme")?).copied().flatten()?
        };
        Some(tint(
            base,
            node.attribute("tint")
                .and_then(|s| s.parse().ok())
                .unwrap_or_default(),
        ))
    }
}

fn index(node: Node<'_, '_>, attr: &str) -> Option<usize> {
    node.attribute(attr)?.parse().ok()
}
fn border(node: Node<'_, '_>) -> u8 {
    ["top", "right", "bottom", "left"]
        .into_iter()
        .enumerate()
        .fold(0, |mask, (i, name)| {
            let drawn = child(node, name)
                .and_then(|side| side.attribute("style"))
                .is_some_and(|s| !matches!(s, "" | "none"));
            mask | (u8::from(drawn) << i)
        })
}

#[derive(Clone, Copy, Default)]
pub(super) struct Appearance {
    base: Style,
    automatic: bool,
}

pub(super) fn font_style(
    font: Node<'_, '_>,
    colors: &Palette,
    families: &mut Vec<String>,
) -> Style {
    let family = child(font, "rFont")
        .or_else(|| child(font, "name"))
        .and_then(|n| n.attribute("val"))
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    // 限制不受信任的文档可触发的系统字体查找数.不加载内嵌字体.
    let id = family.and_then(|name| {
        if let Some(i) = families.iter().position(|s| s == name) {
            return Some((i + 1) as u8);
        }
        if families.len() >= 64 {
            return None;
        }
        families.push(name.to_owned());
        Some(families.len() as u8)
    });
    let flag = |name| {
        child(font, name).is_some_and(|b| b.attribute("val").is_none_or(|v| enabled(Some(v))))
    };
    Style {
        font: id.unwrap_or_default(),
        bold: flag("b"),
        italic: flag("i"),
        strike: flag("strike"),
        underline: child(font, "u")
            .is_some_and(|u| !matches!(u.attribute("val"), Some("none" | "0" | "false"))),
        half_points: child(font, "sz")
            .and_then(|s| s.attribute("val")?.parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.)
            .map(|v| (2. * v).round().clamp(10., 144.) as u8)
            .unwrap_or_default(),
        fg: child(font, "color").and_then(|c| colors.color(c)),
        ..Default::default()
    }
}

impl Appearance {
    pub(super) fn parse(
        root: Node<'_, '_>,
        colors: &mut Palette,
        families: &mut Vec<String>,
    ) -> Vec<Self> {
        if let Some(entries) = child(root, "colors").and_then(|n| child(n, "indexedColors")) {
            colors.indexed = entries
                .children()
                .filter(|n| n.tag_name().name() == "rgbColor")
                .take(64)
                .map(|n| rgb(n.attribute("rgb")?))
                .collect();
        }
        let all = |name, kind| {
            child(root, name)
                .into_iter()
                .flat_map(|n| n.children())
                .filter(move |n| n.tag_name().name() == kind)
        };
        let fonts: Vec<_> = all("fonts", "font")
            .map(|font| font_style(font, colors, families))
            .collect();
        let fills: Vec<_> = all("fills", "fill")
            .map(|fill| {
                let pattern = child(fill, "patternFill")?;
                if pattern.attribute("patternType")? != "solid" {
                    return None;
                }
                colors.color(child(pattern, "fgColor")?)
            })
            .collect();
        let borders: Vec<_> = all("borders", "border").map(border).collect();
        all("cellXfs", "xf")
            .map(|xf| {
                let applies = |key| xf.attribute(key).is_none_or(|s| enabled(Some(s)));
                let id = |key, flag| {
                    if applies(flag) {
                        index(xf, key).unwrap_or_default()
                    } else {
                        0
                    }
                };
                let font = fonts
                    .get(id("fontId", "applyFont"))
                    .copied()
                    .unwrap_or_default();
                let bg = fills.get(id("fillId", "applyFill")).copied().flatten();
                let border = borders
                    .get(id("borderId", "applyBorder"))
                    .copied()
                    .unwrap_or_default();
                let alignment = child(xf, "alignment").filter(|_| applies("applyAlignment"));
                let align = match alignment.and_then(|n| n.attribute("horizontal")) {
                    Some("center" | "centerContinuous") => Some(Align::Center),
                    Some("right") => Some(Align::Right),
                    Some("left") => Some(Align::Left),
                    _ => None,
                };
                Self {
                    base: Style {
                        vertical: match alignment.and_then(|n| n.attribute("vertical")) {
                            Some("top") => -1,
                            Some("bottom") => 1,
                            _ => 0,
                        },
                        wrap: enabled(alignment.and_then(|n| n.attribute("wrapText"))),
                        bg,
                        align: align.unwrap_or_default(),
                        border,
                        ..font
                    },
                    automatic: align.is_none(),
                }
            })
            .collect()
    }

    pub(super) fn get(style: Option<&Self>, kind: &str) -> Style {
        let mut result = style.map(|s| s.base).unwrap_or_default();
        if style.is_none_or(|s| s.automatic) {
            result.align = match kind {
                "b" | "e" => Align::Center,
                "n" | "d" => Align::Right,
                _ => Align::Left,
            };
        }
        result
    }
}
