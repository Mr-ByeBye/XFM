//! GPUI 的单个 StyledText 只支持一种字号. 混排段落共享测量,绘制和鼠标命中的行数据.
use gpui::{AnyElement, ObjectFit, Styled, StyledImage, img};
use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Point, ShapedLine, Size, TextLayout, TextRun, Window, point, px,
    size,
};
use std::sync::Arc;
use std::{cell::RefCell, rc::Rc};
use xfm_preview::{document::FigureSize, table::Align};

pub(super) type Picture = (usize, FigureSize, Arc<gpui::Image>);
enum Piece {
    Text(Box<ShapedLine>),
    Picture { index: usize, size: Size<Pixels> },
}
impl Piece {
    fn width(&self) -> Pixels {
        match self {
            Self::Text(g) => g.width,
            Self::Picture { size, .. } => size.width,
        }
    }
}

#[derive(Default)]
pub(super) struct Lines {
    bounds: Bounds<Pixels>,
    width: Option<Pixels>,
    measured: Size<Pixels>,
    rows: Vec<Row>,
}
#[derive(Default)]
struct Row {
    x: Pixels,
    y: Pixels,
    width: Pixels,
    height: Pixels,
    ascent: Pixels,
    descent: Pixels,
    pieces: Vec<(usize, Piece)>,
}
pub(super) enum Hit {
    Plain(TextLayout),
    Mixed(Rc<RefCell<Lines>>),
}
impl Hit {
    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::Plain(l) => l.bounds(),
            Self::Mixed(l) => l.borrow().bounds,
        }
    }
    pub(super) fn character(&self, at: Point<Pixels>) -> Option<usize> {
        if !self.bounds().contains(&at) {
            return None;
        }
        match self {
            Self::Plain(text) => text.index_for_position(at).ok(),
            Self::Mixed(lines) => {
                let lines = lines.borrow();
                let p = at - lines.bounds.origin;
                let row = lines
                    .rows
                    .iter()
                    .find(|r| p.y >= r.y && p.y < r.y + r.height)?;
                let mut x = p.x - row.x;
                if x < px(0.) {
                    return None;
                }
                for (start, piece) in &row.pieces {
                    if x < piece.width() {
                        return match piece {
                            Piece::Text(g) => g.index_for_x(x).map(|i| start + i),
                            Piece::Picture { .. } => Some(*start),
                        };
                    }
                    x -= piece.width()
                }
                None
            }
        }
    }
    pub(super) fn index(&self, at: Point<Pixels>) -> usize {
        let Self::Mixed(l) = self else {
            let Self::Plain(t) = self else { return 0 };
            return t.index_for_position(at).unwrap_or_else(|i| i);
        };
        let l = l.borrow();
        let p = at - l.bounds.origin;
        let Some(row) = l
            .rows
            .iter()
            .find(|r| p.y < r.y + r.height)
            .or_else(|| l.rows.last())
        else {
            return 0;
        };
        let mut x = p.x - row.x;
        let mut end = 0;
        for (i, g) in &row.pieces {
            if x <= px(0.) {
                return *i;
            }
            if x < g.width() {
                return match g {
                    Piece::Text(g) => i + g.closest_index_for_x(x),
                    Piece::Picture { .. } => *i,
                };
            }
            x -= g.width();
            end = i + match g {
                Piece::Text(g) => g.text.len(),
                Piece::Picture { .. } => '\u{fffc}'.len_utf8(),
            };
        }
        end
    }
}
pub(super) struct Paragraph {
    pub pictures: Vec<Picture>,
    pub text: String,
    pub runs: Vec<(TextRun, f32)>,
    pub align: Align,
    pub indent: Pixels,
    pub spacing: Option<f32>,
    pub scale: f32,
    pub layout: Rc<RefCell<Lines>>,
}
impl Paragraph {
    fn measure(&self, width: Pixels, w: &mut Window) -> Size<Pixels> {
        let mut l = self.layout.borrow_mut();
        if l.width == Some(width) {
            return l.measured;
        }
        l.rows.clear();
        l.width = Some(width);
        let mut row = Row {
            x: self.indent.min(width * 0.8),
            ..Default::default()
        };
        let mut start = 0;
        for (style, font_size) in &self.runs {
            let end = start + style.len;
            if let Ok(index) = self.pictures.binary_search_by_key(&start, |p| p.0) {
                let fig = self.pictures[index].1;
                let [x, y] = fig.fit(f32::from(width), self.scale);
                let size = size(px(x), px(y));
                if !row.pieces.is_empty() && (!fig.inline || row.x + row.width + size.width > width)
                {
                    l.rows.push(std::mem::take(&mut row));
                }
                if !fig.inline {
                    row.x = (width - size.width).max(px(0.)) / 2.;
                }
                row.pieces.push((start, Piece::Picture { index, size }));
                row.width += size.width;
                row.height = row.height.max(size.height);
                if !fig.inline {
                    l.rows.push(std::mem::take(&mut row));
                }
                start = end;
                continue;
            }
            let size = px(*font_size * self.scale);
            while start < end {
                // 每次只对有限的字符做宽度探测, 避免在窄窗中反复塑形整段剩余正文.
                let stop = self.text.floor_char_boundary((start + 512).min(end));
                let part = &self.text[start..stop];
                let shape = |s: &str| {
                    w.text_system().shape_line(
                        s.to_owned().into(),
                        size,
                        &[TextRun {
                            len: s.len(),
                            ..style.clone()
                        }],
                        None,
                    )
                };
                let shaped = shape(part);
                let available = width - row.x - row.width;
                let mut n = if shaped.width <= available {
                    part.len()
                } else {
                    part.floor_char_boundary(
                        shaped
                            .index_for_x(available.max(px(0.)))
                            .unwrap_or(part.len()),
                    )
                };
                if n == 0 && row.pieces.is_empty() {
                    n = part.chars().next().map_or(1, char::len_utf8);
                }
                if n > 0 {
                    if n < part.len()
                        && part.as_bytes()[n - 1].is_ascii_alphanumeric()
                        && part.as_bytes()[n].is_ascii_alphanumeric()
                        && let Some(k) = part[..n].rfind(char::is_whitespace)
                    {
                        n = part[..n].ceil_char_boundary(k + 1);
                    }
                    let glyphs = if n == part.len() {
                        shaped
                    } else {
                        shape(&part[..n])
                    };
                    row.width += glyphs.width;
                    row.ascent = row.ascent.max(glyphs.ascent);
                    row.descent = row.descent.max(glyphs.descent);
                    let line = match self.spacing {
                        Some(x) if x < 0. => size * (-1.25 * x),
                        Some(x) => px(x * self.scale),
                        None => size * 1.45,
                    };
                    row.height = row.height.max(line).max(row.ascent + row.descent);
                    row.pieces.push((start, Piece::Text(Box::new(glyphs))));
                    start += n;
                }
                if n < part.len() {
                    l.rows.push(std::mem::take(&mut row));
                }
            }
        }
        if !row.pieces.is_empty() {
            l.rows.push(row);
        }
        let mut y = px(0.);
        let mut used = px(0.);
        for row in &mut l.rows {
            row.y = y;
            y += row.height;
            used = used.max(row.width + row.x);
            let gap = (width - row.x - row.width).max(px(0.));
            row.x += match self.align {
                Align::Center => gap / 2.,
                Align::Right => gap,
                Align::Left => px(0.),
            };
        }
        l.measured = size(used.min(width), y);
        l.measured
    }
}
impl IntoElement for Paragraph {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Paragraph {
    type RequestLayoutState = Rc<Paragraph>;
    type PrepaintState = Vec<AnyElement>;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let spec = Rc::new(Paragraph {
            pictures: std::mem::take(&mut self.pictures),
            text: std::mem::take(&mut self.text),
            runs: std::mem::take(&mut self.runs),
            align: self.align,
            indent: self.indent,
            spacing: self.spacing,
            scale: self.scale,
            layout: self.layout.clone(),
        });
        let m = spec.clone();
        let id = window.request_measured_layout(Default::default(), move |known, space, w, _| {
            let width = known.width.unwrap_or_else(|| match space.width {
                AvailableSpace::Definite(v) => v,
                _ => px(1000000.),
            });
            m.measure(width.max(px(1.)), w)
        });
        (id, spec)
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        spec: &mut Self::RequestLayoutState,
        w: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        spec.measure(bounds.size.width.max(px(1.)), w);
        self.layout.borrow_mut().bounds = bounds;
        let mut images = Vec::new();
        if spec.pictures.is_empty() {
            return images;
        }
        for row in &self.layout.borrow().rows {
            let mut x = bounds.left() + row.x;
            for (_offset, piece) in &row.pieces {
                if let Piece::Picture { index, size: sz } = piece {
                    let (_, fig, pic) = &spec.pictures[*index];
                    let y = bounds.top()
                        + row.y
                        + if fig.superscript {
                            px(0.)
                        } else {
                            (row.height - sz.height) / 2.
                        };
                    let mut element = img(pic.clone())
                        .w(sz.width)
                        .h(sz.height)
                        .object_fit(ObjectFit::Contain)
                        .into_any_element();
                    element.layout_as_root(
                        size(
                            AvailableSpace::Definite(sz.width),
                            AvailableSpace::Definite(sz.height),
                        ),
                        w,
                        cx,
                    );
                    element.prepaint_at(point(x, y), w, cx);
                    #[cfg(feature = "perf-probe")]
                    if std::env::var_os("XFM_BOOK_PROBE").is_some() {
                        let hit = Hit::Mixed(self.layout.clone())
                            .index(point(x + sz.width / 2., y + sz.height / 2.));
                        eprintln!(
                            "XFM_FIGURE size={sz:?} row={:?} pieces={} hit={}",
                            row.height,
                            row.pieces.len(),
                            hit == *_offset
                        );
                    }
                    images.push(element);
                }
                x += piece.width();
            }
        }
        images
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        b: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        images: &mut Self::PrepaintState,
        w: &mut Window,
        cx: &mut App,
    ) {
        for el in images {
            el.paint(w, cx);
        }
        let mask = w.content_mask().bounds;
        for row in &self.layout.borrow().rows {
            let y = b.top() + row.y;
            if y + row.height < mask.top() || y > mask.bottom() {
                continue;
            }
            let mut x = b.left() + row.x;
            for (_, piece) in &row.pieces {
                let Piece::Text(g) = piece else {
                    x += piece.width();
                    continue;
                };
                let dy = (row.ascent - row.descent - g.ascent + g.descent) / 2.;
                let origin = point(x.round(), (y + dy).round());
                if let Err(err) = g
                    .paint_background(origin, row.height, w, cx)
                    .and_then(|()| g.paint(origin, row.height, w, cx))
                {
                    eprintln!("文档预览绘制失败: {err}");
                }
                x += g.width;
            }
        }
    }
}
