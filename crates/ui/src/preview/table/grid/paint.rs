//! 一次画布只绘制当前视口的标题,网格线和有内容的格子.
//! 不为密集表中新出现的每个空格创建元素或注册鼠标事件.
use super::*;
use gpui::{App, ContentMask, Edges, FontWeight, Hsla, Window, fill, quad, rgb};
use xfm_preview::table::{Align, Style, column};
mod rich;

fn font_size(style: Style, zoom: f32) -> Pixels {
    if style.half_points == 0 {
        theme::BODY_TEXT * zoom
    } else {
        px(style.half_points as f32 * 2. / 3.) * zoom
    }
}

pub(super) fn draw(
    f: Frame,
    l: &Layout,
    s: &Sheet,
    v: &View,
    p: theme::Palette,
    w: &mut Window,
    cx: &mut App,
) {
    if f.body.is_empty() {
        return;
    }
    let bounds = f.body;
    let cols = l.x.visible(f.x);
    let rows = l.y.visible(f.y);
    let mut range = super::super::selection(s, v);
    if !v.headers && v.anchor == v.cursor {
        range = s.merged(v.cursor).unwrap_or(range);
    }
    let paint = Paint {
        f,
        l,
        p,
        range,
        zoom: v.zoom,
    };
    w.with_content_mask(Some(ContentMask { bounds }), |w| {
        paint.cells(s, &rows, &cols, w, cx);
    });
    paint.headers(&rows, &cols, w, cx);
    paint.bars(w);
}

struct Paint<'a> {
    f: Frame,
    l: &'a Layout,
    p: theme::Palette,
    range: (Pos, Pos),
    zoom: f32,
}

fn clipped(w: &Window, b: Bounds<Pixels>) -> Bounds<Pixels> {
    // 极大的合并区域可能跨越整个工作表.裁剪时在屏幕外保留边线宽度.
    b.intersect(&w.content_mask().bounds.dilate(px(4.)))
}

fn line(w: &mut Window, b: Bounds<Pixels>, color: Hsla) {
    if !b.is_empty() {
        w.paint_quad(fill(b, color));
    }
}

fn color(value: u32) -> Hsla {
    rgb(value).into()
}

// 只给出一种颜色的工作表在切到深色主题时可能出现黑底黑字.
fn ink(style: Style, p: theme::Palette) -> Hsla {
    let bg = style.bg.map_or(p.canvas, color);
    let mut fg = style.fg.map_or(p.text, color);
    // 深色画布上保留红字一类的强调色, 避免暗红或深蓝直接被替换成白色.
    if style.bg.is_none() && bg.l < 0.3 && fg.s > 0.3 && fg.l < 0.52 {
        fg.l = 0.56;
    }
    if (style.fg.is_none() || style.bg.is_none()) && (fg.l - bg.l).abs() < 0.23 {
        if bg.l < 0.5 {
            theme::Palette::new(true).text
        } else {
            theme::Palette::new(false).text
        }
    } else {
        fg
    }
}

fn text_style(w: &Window, style: Style, fg: Hsla, family: Option<&str>) -> gpui::TextStyle {
    let mut run = w.text_style();
    run.color = fg;
    if style.bold {
        run.font_weight = FontWeight::BOLD;
    }
    if style.italic {
        run.font_style = gpui::FontStyle::Italic;
    }
    if style.underline {
        run.underline = Some(gpui::UnderlineStyle {
            thickness: px(1.),
            color: Some(fg),
            wavy: false,
        });
    }
    if style.strike {
        run.strikethrough = Some(gpui::StrikethroughStyle {
            thickness: px(1.),
            color: Some(fg),
        });
    }
    if let Some(name) = family {
        run.font_family = name.to_owned().into();
    }
    run
}

fn label(
    w: &mut Window,
    cx: &mut App,
    b: Bounds<Pixels>,
    text: &str,
    style: Style,
    run: gpui::TextStyle,
    size: Pixels,
) {
    let margin = px(5.).min(b.size.width / 6.);
    let width = b.size.width - margin * 2.;
    if text.is_empty() || width < px(4.) || b.is_empty() {
        return;
    }
    let count = text.floor_char_boundary(text.len().min(1024));
    let mut text_line = text[..count].replace(['\r', '\t'], " ");
    if count < text.len() {
        text_line.push_str("...");
    }
    let shape = |s: String| {
        let style = run.to_run(s.len());
        w.text_system().shape_line(s.into(), size, &[style], None)
    };
    let mut glyphs = shape(text_line);
    if glyphs.width > width {
        let dots = shape("...".to_owned());
        let end = glyphs
            .index_for_x((width - dots.width).max(px(0.)))
            .unwrap_or(0);
        glyphs = if end == 0 {
            dots
        } else {
            let end = glyphs.text.floor_char_boundary(end);
            shape(format!("{}...", &glyphs.text[..end]))
        };
    }
    let x = match style.align {
        Align::Left => b.left() + margin,
        Align::Center => b.center().x - glyphs.width / 2.,
        Align::Right => b.right() - margin - glyphs.width,
    };
    let height = size * 1.4;
    let at = point(x.round(), baseline(b, style.vertical, height).round());
    if let Err(err) = w.with_content_mask(Some(ContentMask { bounds: b }), |w| {
        glyphs.paint(at, height, w, cx)
    }) {
        eprintln!("表格预览绘制失败: {err}");
    }
}

fn baseline(b: Bounds<Pixels>, vertical: i8, height: Pixels) -> Pixels {
    match vertical {
        -1 => b.top(),
        1 => b.bottom() - height,
        _ => b.center().y - height / 2.,
    }
}
impl Paint<'_> {
    fn cells(&self, s: &Sheet, rows: &[usize], cols: &[usize], w: &mut Window, cx: &mut App) {
        let (Some(&start), Some(&end), Some(&top), Some(&bottom)) =
            (cols.first(), cols.last(), rows.first(), rows.last())
        else {
            return;
        };
        let grid = self
            .f
            .rect(self.l, (top, start), (bottom, end))
            .intersect(&self.f.body);
        let p = self.p;
        let rule = p.line.blend(p.border.opacity(0.45));
        for &c in cols {
            let x = self.f.x.screen(self.l.x.start(c + 1)).round();
            line(
                w,
                Bounds::new(
                    point(px(x - 1.), grid.top()),
                    size(px(1.), grid.size.height),
                ),
                rule,
            );
        }
        for &r in rows {
            let y = self.f.y.screen(self.l.y.start(r + 1)).round();
            line(
                w,
                Bounds::new(
                    point(grid.left(), px(y - 1.)),
                    size(grid.size.width, px(1.)),
                ),
                rule,
            );
            for (&pos, cell) in s.cells.range((r, start)..=(r, end)) {
                if !s.hidden_cols.contains(&pos.1)
                    && s.merges.binary_search_by_key(&pos, |&(a, _)| a).is_err()
                {
                    self.cell(
                        self.f.rect(self.l, pos, pos),
                        s,
                        (pos, Some(cell)),
                        false,
                        w,
                        cx,
                    );
                }
            }
        }
        // 锚点即使已在屏幕外,合并区域的可见部分仍然覆盖内部网格线.
        for &(a, b) in &s.merges {
            if a.0 <= bottom && b.0 >= top && a.1 <= end && b.1 >= start && s.visible(a) {
                self.cell(
                    self.f.rect(self.l, a, b),
                    s,
                    (a, s.cells.get(&a)),
                    true,
                    w,
                    cx,
                );
            }
        }
        let (a, b) = self.range;
        let area = clipped(w, self.f.rect(self.l, a, b));
        if !area.is_empty() {
            w.paint_quad(quad(
                area,
                0.,
                p.accent.opacity(if a == b { 0.055 } else { 0.13 }),
                2.,
                p.accent,
                Default::default(),
            ));
        }
    }

    fn cell(
        &self,
        rect: Bounds<Pixels>,
        sheet: &Sheet,
        (pos, cell): (Pos, Option<&xfm_preview::table::Cell>),
        merged: bool,
        w: &mut Window,
        cx: &mut App,
    ) {
        let b = clipped(w, rect);
        if b.is_empty() {
            return;
        }
        let style = cell.map_or_else(Style::default, |c| c.style);
        if merged || style.bg.is_some() {
            let mut inner = b;
            inner.size.width -= px(1.);
            inner.size.height -= px(1.);
            let mut bg = style.bg.map_or(self.p.canvas, color);
            // 深色主题下白字配亮色填充时压低底色亮度, 保留原色相.
            if style.bg.is_some()
                && self.p.canvas.l < 0.3
                && ink(style, self.p).l > 0.8
                && bg.s > 0.2
                && bg.l > 0.44
            {
                bg.l = 0.39;
            }
            line(w, inner, bg);
        }
        if style.border != 0 {
            let edge = |bit| {
                if style.border & bit != 0 {
                    px(1.)
                } else {
                    px(0.)
                }
            };
            w.paint_quad(quad(
                b,
                0.,
                gpui::transparent_black(),
                Edges {
                    top: edge(1),
                    right: edge(2),
                    bottom: edge(4),
                    left: edge(8),
                },
                self.p.muted,
                Default::default(),
            ));
        }
        if let Some(c) = cell {
            // 窄窗可能只看得见横跨多列标题的一小段,合并区域的文字在可见范围内对齐.
            let label_bounds = if merged
                && (rect.size.width > self.f.body.size.width
                    || rect.size.height > self.f.body.size.height)
            {
                rect.intersect(&self.f.body)
            } else {
                rect
            };
            if style.wrap || sheet.spans.contains_key(&pos) || c.text.contains('\n') {
                self.paragraph(label_bounds, sheet, pos, c, w, cx);
            } else {
                label(
                    w,
                    cx,
                    label_bounds,
                    &c.text,
                    style,
                    text_style(w, style, ink(style, self.p), sheet.family(style)),
                    font_size(style, self.zoom),
                );
            }
        }
    }

    fn headers(&self, rows: &[usize], cols: &[usize], w: &mut Window, cx: &mut App) {
        let Frame { body, area, .. } = self.f;
        let width = body.left() - area.left();
        let height = body.top() - area.top();
        let p = self.p;
        let (a, b) = self.range;
        let bounds = Bounds::new(
            point(body.left(), area.top()),
            size(body.size.width, height),
        );
        w.with_content_mask(Some(ContentMask { bounds }), |w| {
            for &c in cols {
                let mut h = self.f.rect(self.l, (1, c), (1, c));
                h.origin.y = area.top();
                h.size.height = height;
                self.header(h, &column(c), (a.1..=b.1).contains(&c), w, cx);
            }
        });
        let bounds = Bounds::new(
            point(area.left(), body.top()),
            size(width, body.size.height),
        );
        w.with_content_mask(Some(ContentMask { bounds }), |w| {
            for &r in rows {
                let mut h = self.f.rect(self.l, (r, 1), (r, 1));
                h.origin.x = area.left();
                h.size.width = width;
                self.header(h, &r.to_string(), (a.0..=b.0).contains(&r), w, cx);
            }
        });
        let corner = Bounds::new(area.origin, size(width, height));
        self.header(corner, "", false, w, cx);
        // 全选角标.避免在每个标题插入带独立点击处理的元素.
        for i in 0..7 {
            let d = px(i as f32);
            line(
                w,
                Bounds::new(
                    point(corner.right() - px(7.) - d, corner.bottom() - px(7.)),
                    size(px(1.), px(1.) + d),
                ),
                p.muted.opacity(0.6),
            );
        }
    }

    fn header(&self, b: Bounds<Pixels>, text: &str, selected: bool, w: &mut Window, cx: &mut App) {
        let p = self.p;
        let edge = Edges {
            right: px(1.),
            bottom: px(1.),
            ..Default::default()
        };
        w.paint_quad(quad(
            b,
            0.,
            if selected { p.selected } else { p.header },
            edge,
            p.border,
            Default::default(),
        ));
        let style = Style {
            bold: selected,
            align: Align::Center,
            ..Default::default()
        };
        label(
            w,
            cx,
            b,
            text,
            style,
            text_style(w, style, if selected { p.accent } else { p.muted }, None),
            px(12.) * self.zoom.clamp(0.85, 1.35),
        );
    }

    fn bars(&self, w: &mut Window) {
        let Frame { body, area, x, y } = self.f;
        let horizontal =
            Bounds::from_corners(point(area.left(), body.bottom()), area.bottom_right());
        let vertical = Bounds::from_corners(point(body.right(), area.top()), area.bottom_right());
        line(w, horizontal, self.p.header);
        line(w, vertical, self.p.header);
        let thumb = self.p.muted.opacity(0.65);
        if let Some((at, len)) = x.thumb() {
            let b = Bounds::new(point(px(at), body.bottom() + px(3.)), size(px(len), px(6.)));
            w.paint_quad(fill(b, thumb).corner_radii(px(3.)));
        }
        if let Some((at, len)) = y.thumb() {
            let b = Bounds::new(point(body.right() + px(3.), px(at)), size(px(6.), px(len)));
            w.paint_quad(fill(b, thumb).corner_radii(px(3.)));
        }
    }
}
