//! 同一单元格内按片段排版, 共享基线.仅为视口内的多行和富文本单元格创建行.
use super::*;
use xfm_preview::table::{Cell, TextSpan};

#[derive(Default)]
struct Line {
    glyphs: Vec<gpui::ShapedLine>,
    width: Pixels,
    height: Pixels,
    above: Pixels,
    below: Pixels,
}

impl Line {
    fn push(&mut self, glyphs: gpui::ShapedLine) {
        self.width += glyphs.width;
        self.above = self.above.max(glyphs.ascent);
        self.below = self.below.max(glyphs.descent);
        self.height = self
            .height
            .max(glyphs.font_size * 1.35)
            .max(self.above + self.below);
        self.glyphs.push(glyphs);
    }
}

impl Paint<'_> {
    pub(super) fn paragraph(
        &self,
        b: Bounds<Pixels>,
        sheet: &Sheet,
        pos: Pos,
        cell: &Cell,
        w: &mut Window,
        cx: &mut App,
    ) {
        let margin = px(4.).min(b.size.width / 6.);
        let width = b.size.width - margin * 2.;
        if b.is_empty() || width < px(4.) || cell.text.is_empty() {
            return;
        }
        let base = cell.style;
        let text = &cell.text[..cell.text.floor_char_boundary(cell.text.len().min(4096))];
        let plain = [TextSpan {
            end: text.len(),
            style: None,
        }];
        let spans = sheet
            .spans
            .get(&pos)
            .map_or(plain.as_slice(), |s| s.as_ref());
        let mut start = 0;
        let mut lines = Vec::new();
        let mut line = Line::default();
        'spans: for span in spans {
            let end = span.end.min(text.len());
            let Some(part) = text.get(start..end) else {
                break;
            };
            start = end;
            let mut style = span.style.unwrap_or(base);
            if style.font == 0 {
                style.font = base.font
            }
            if style.half_points == 0 {
                style.half_points = base.half_points
            }
            style.fg = style.fg.or(base.fg);
            style.bg = base.bg;
            let size = font_size(style, self.zoom);
            let run = text_style(w, style, ink(style, self.p), sheet.family(style));
            let shape = |s: &str| {
                w.text_system().shape_line(
                    s.replace(['\r', '\t'], " ").into(),
                    size,
                    &[run.to_run(s.len())],
                    None,
                )
            };
            for (i, segment) in part.split('\n').enumerate() {
                if i > 0 {
                    if line.glyphs.is_empty() {
                        line.height = size * 1.35;
                    }
                    lines.push(std::mem::take(&mut line));
                    if lines.len() == 32 {
                        break 'spans;
                    }
                }
                if segment.is_empty() {
                    continue;
                }
                let shaped = shape(segment);
                if !base.wrap || line.width + shaped.width <= width {
                    line.push(shaped);
                    continue;
                }
                // 只测量一次长文本的换行位置, 再按可见行分别塑形.
                let mut offset = 0;
                while offset < segment.len() {
                    let x = shaped.x_for_index(offset);
                    let next = shaped
                        .index_for_x(x + width - line.width)
                        .unwrap_or(segment.len());
                    let mut next = segment.floor_char_boundary(next.min(segment.len()));
                    if next <= offset && line.glyphs.is_empty() {
                        next = offset + segment[offset..].chars().next().map_or(1, char::len_utf8);
                    }
                    if next > offset {
                        line.push(shape(&segment[offset..next]));
                        offset = next;
                    }
                    if offset < segment.len() {
                        lines.push(std::mem::take(&mut line));
                        if lines.len() == 32 {
                            break 'spans;
                        }
                    }
                }
            }
            if end == text.len() {
                break;
            }
        }
        if !line.glyphs.is_empty() {
            lines.push(line);
        }
        let height = lines.iter().fold(px(0.), |h, line| h + line.height);
        let mut y = baseline(b, base.vertical, height).max(b.top());
        w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
            for line in lines {
                if y >= b.bottom() {
                    break;
                }
                let mut x = match base.align {
                    Align::Left => b.left() + margin,
                    Align::Center => b.center().x - line.width / 2.,
                    Align::Right => b.right() - margin - line.width,
                }
                .max(b.left());
                for glyphs in line.glyphs {
                    let dy = (line.above - line.below - glyphs.ascent + glyphs.descent) / 2.;
                    if let Err(err) =
                        glyphs.paint(point(x.round(), (y + dy).round()), line.height, w, cx)
                    {
                        eprintln!("表格预览绘制失败: {err}");
                    }
                    x += glyphs.width;
                }
                y += line.height;
            }
        });
    }
}
