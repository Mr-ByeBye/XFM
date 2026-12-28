//! 同一行拆成不同字号的字形段, 各段以共同基线绘制
use gpui::{App, Bounds, FontStyle, FontWeight, Pixels, ShapedLine, TextRun, Window, point, px};
use unicode_segmentation::UnicodeSegmentation;
use xfm_preview::{
    document::{Shape, SlideRun},
    table::Align,
};

#[derive(Default)]
struct Row {
    pieces: Vec<(f32, ShapedLine)>,
    width: f32,
    size: f32,
    baseline: f32,
    height: f32,
    top: f32,
    align: Align,
    distribute: bool,
}

fn shape(text: &str, style: &SlideRun, scale: f32, window: &Window) -> ShapedLine {
    let mut font = gpui::font(
        style
            .font
            .as_deref()
            .unwrap_or(crate::theme::FONT)
            .to_owned(),
    );
    if style.bold {
        font.weight = FontWeight::BOLD;
    }
    if style.italic {
        font.style = FontStyle::Italic;
    }
    window.text_system().shape_line(
        text.to_owned().into(),
        px((style.font_size * scale).clamp(2., 380.)),
        &[TextRun {
            len: text.len(),
            font,
            color: gpui::rgb(style.color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    )
}

fn distance(value: f32, size: f32, scale: f32) -> f32 {
    if value < 0. {
        -value * size * 1.2
    } else {
        value * scale
    }
}

fn layout(item: &Shape, width: f32, scale: f32, window: &Window) -> (Vec<Row>, f32) {
    let mut rows = Vec::new();
    let mut height = 0.;
    let mut pieces = 0;
    for para in &item.paragraphs {
        let size = para.runs.first().map_or(16., |s| s.font_size) * scale;
        height += distance(para.before, size, scale);
        let mut finish = |row: &mut Row| {
            row.align = para.align;
            row.top = height;
            row.distribute = para.distributed;
            row.height = distance(
                para.spacing,
                if row.size > 0. { row.size } else { size },
                scale,
            )
            .max(1.);
            height += row.height;
            rows.push(std::mem::take(row));
        };
        let mut row = Row::default();
        for style in &para.runs {
            let mut text = &item.text[style.range.clone()];
            let tracked = (para.distributed || style.tracking != 0.) && text.len() <= 512;
            while !text.is_empty() {
                // 限制单个异常文本框占用的排版时间, 超长内容仍可从阅读模式查找
                if pieces >= 768 {
                    break;
                }
                if let Some(rest) = text.strip_prefix('\n') {
                    finish(&mut row);
                    text = rest;
                    pieces += 1;
                    continue;
                }
                let stop = text.floor_char_boundary(text.len().min(512));
                let mut part = text[..stop].split('\n').next().unwrap_or_default();
                if tracked {
                    part = part.graphemes(true).next().unwrap_or(part);
                }
                let mut line = shape(part, style, scale, window);
                let available = width - row.width;
                let wraps = !item.nowrap && f32::from(line.width) > available + 0.5;
                if wraps {
                    let mut n = line
                        .index_for_x(px(available.max(0.)))
                        .unwrap_or(part.len());
                    n = part.floor_char_boundary(n.min(part.len()));
                    if n == 0 {
                        if !row.pieces.is_empty() {
                            finish(&mut row);
                            continue;
                        }
                        n = part.graphemes(true).next().map_or(part.len(), str::len);
                    }
                    if n < part.len() {
                        if part.as_bytes()[n - 1].is_ascii_alphanumeric()
                            && part.as_bytes()[n].is_ascii_alphanumeric()
                            && let Some(index) = part[..n].rfind(' ')
                        {
                            n = index + 1;
                        }
                        part = &part[..n];
                        line = shape(part, style, scale, window);
                    }
                }
                let advance = f32::from(line.width);
                row.baseline = row.baseline.max(f32::from(line.ascent - line.descent));
                row.size = row.size.max(style.font_size * scale);
                row.pieces.push((row.width, line));
                row.width += if tracked {
                    (advance + style.tracking * scale).max(0.)
                } else {
                    advance
                };
                pieces += 1;
                text = &text[part.len()..];
                if wraps && !text.is_empty() && !text.starts_with('\n') {
                    finish(&mut row);
                }
            }
        }
        finish(&mut row);
        height += distance(para.after, size, scale);
        if rows.len() >= 256 || pieces >= 768 {
            break;
        }
    }
    (rows, height)
}

pub(super) fn paint(
    item: &Shape,
    b: Bounds<Pixels>,
    scale: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let [left, top, right, bottom] = item.insets.map(|v| v * scale);
    let width = (f32::from(b.size.width) - left - right).max(1.);
    let (rows, height) = layout(item, width, scale, window);
    let gap = f32::from(b.size.height) - top - bottom - height;
    let offset = if item.middle {
        gap / 2.
    } else if item.bottom {
        gap
    } else {
        0.
    };
    for row in rows {
        let extra = width - row.width;
        let x = left
            + match row.align {
                Align::Center => extra / 2.,
                Align::Right => extra,
                _ => 0.,
            };
        let spacing = if row.distribute && row.pieces.len() > 1 {
            extra.max(0.) / (row.pieces.len() - 1) as f32
        } else {
            0.
        };
        for (i, (dx, part)) in row.pieces.iter().enumerate() {
            let dy = (row.baseline - f32::from(part.ascent - part.descent)) / 2.;
            let start = point(
                (b.left() + px(x + dx + i as f32 * spacing)).round(),
                (b.top() + px(top + offset + row.top + dy)).round(),
            );
            if let Err(error) = part.paint(start, px(row.height), window, cx) {
                eprintln!("幻灯片文字绘制失败: {error}");
            }
        }
    }
}
