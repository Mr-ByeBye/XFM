//! 仅记录尺寸发生变化的位置.连续隐藏区域是一段步长为 0 的区间.
//! 逻辑偏移用 f64,减去当前滚动量后才转屏幕像素,避免百万行处精度跳动.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
struct Run {
    first: usize,
    offset: f64,
    step: f64,
}

pub(super) struct Axis {
    runs: Vec<Run>,
    pub(super) end: f64,
    count: usize,
}

impl Axis {
    fn new(
        count: usize,
        step: f64,
        sizes: &BTreeMap<usize, f32>,
        hidden: &BTreeSet<usize>,
    ) -> Self {
        let mut runs = Vec::<Run>::new();
        let mut sizes = sizes.range(1..=count).peekable();
        let mut hidden = hidden.range(1..=count).copied().peekable();
        let mut first = 1;
        let mut offset = 0.;
        while first <= count {
            let changed = sizes.peek().map_or(count + 1, |entry| *entry.0);
            let masked = hidden.peek().copied().unwrap_or(count + 1);
            let next = changed.min(masked);
            let mut width = step;
            if changed == first
                && let Some((_, &w)) = sizes.next()
                && w.is_finite()
            {
                width = f64::from(w.round()).clamp(16., 640.);
            }
            if masked == first {
                hidden.next();
                width = 0.;
            }
            if runs.last().is_none_or(|r| r.step != width) {
                runs.push(Run {
                    first,
                    offset,
                    step: width,
                });
            }
            let to = next.max(first + 1);
            offset += width * (to - first) as f64;
            first = to;
        }
        Self {
            runs,
            end: offset,
            count,
        }
    }
    pub(super) fn start(&self, i: usize) -> f64 {
        if i > self.count {
            return self.end;
        }
        let n = self.runs.partition_point(|r| r.first <= i);
        if n == 0 {
            return 0.;
        }
        let r = &self.runs[n - 1];
        r.offset + (i - r.first) as f64 * r.step
    }
    pub(super) fn at(&self, pos: f64) -> Option<usize> {
        if self.end == 0. {
            return None;
        }
        // 边界外拖动吸附到首末可见单元格,不落到隐藏行列.
        let pos = pos.clamp(0., self.end - 0.0001);
        let run = &self.runs[self.runs.partition_point(|r| r.offset <= pos) - 1];
        Some(run.first + ((pos - run.offset) / run.step).floor() as usize)
    }
    pub(super) fn visible(&self, v: Viewport) -> Vec<usize> {
        let stop = (v.offset + f64::from(v.span) / v.scale).min(self.end);
        let mut here = v.offset;
        let mut out = Vec::new();
        while here < stop {
            let Some(i) = self.at(here) else { break };
            out.push(i);
            here = self.start(i + 1);
        }
        out
    }
}

pub(super) struct Layout {
    pub x: Axis,
    pub y: Axis,
}
impl Layout {
    pub fn new(sheet: &Sheet) -> Self {
        let (r, c) = sheet.size();
        // 只在加载工作表时计算一次, 让绘制, 点击和滚动使用同一套行高
        let mut heights = sheet.heights.clone();
        for (&pos, cell) in &sheet.cells {
            let row = pos.0;
            let lines = cell.text.split('\n').take(32).count();
            if lines > 1 {
                // 纵向合并的内容共用多行空间, 不能把全部换行高度都算给第一行.
                if let Ok(i) = sheet.merges.binary_search_by_key(&pos, |&(a, _)| a)
                    && sheet.merges[i].1.0 > row
                {
                    continue;
                }
                let h = heights.entry(row).or_insert(25.);
                *h = h.max(lines as f32 * 19. + 5.);
            }
        }
        Self {
            x: Axis::new(c, 119., &sheet.widths, &sheet.hidden_cols),
            y: Axis::new(r, 25., &heights, &sheet.hidden_rows),
        }
    }
}

pub(super) const TRACK: f32 = 12.;

#[derive(Clone, Copy)]
pub(super) struct Viewport {
    pub origin: f32,
    pub span: f32,
    pub scale: f64,
    pub offset: f64,
    max: f64,
}
impl Viewport {
    fn new(origin: f32, span: f32, scale: f64, end: f64, offset: f64) -> Self {
        let span = span.max(0.);
        let max = (end - f64::from(span) / scale).max(0.);
        Self {
            origin,
            span,
            scale,
            offset: offset.clamp(0., max),
            max,
        }
    }
    pub fn logical(self, screen: f32) -> f64 {
        self.offset + f64::from((screen - self.origin).clamp(0., self.span)) / self.scale
    }
    pub fn screen(self, logical: f64) -> f32 {
        self.origin + ((logical - self.offset) * self.scale) as f32
    }
    pub fn pan(self, delta: f32) -> f64 {
        (self.offset + f64::from(delta) / self.scale).clamp(0., self.max)
    }
    pub fn reveal(self, start: f64, end: f64) -> f64 {
        let view = f64::from(self.span) / self.scale;
        self.offset
            .min(start)
            .max((end - view).min(start))
            .clamp(0., self.max)
    }
    pub fn thumb(self) -> Option<(f32, f32)> {
        if self.max == 0. || self.span <= 18. {
            return None;
        }
        let total = self.max * self.scale + f64::from(self.span);
        let size = (self.span * self.span / total as f32).clamp(16., self.span - 1.);
        Some((
            self.origin + (self.span - size) * (self.offset / self.max) as f32,
            size,
        ))
    }
    pub fn seek(self, at: f32) -> f64 {
        let Some((_, size)) = self.thumb() else {
            return self.offset;
        };
        (f64::from((at - self.origin) / (self.span - size)) * self.max).clamp(0., self.max)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub x: Viewport,
    pub y: Viewport,
    pub area: Bounds<Pixels>,
    pub body: Bounds<Pixels>,
}
impl Frame {
    pub fn new(area: Bounds<Pixels>, layout: &Layout, state: &View) -> Self {
        let digits = layout.y.count.ilog10() + 1;
        let title = state.zoom.clamp(0.85, 1.35);
        let left = ((digits as f32 * 7.5 + 15.).max(40.) * title).ceil();
        let top = (24. * title).ceil();
        let mut width = (f32::from(area.size.width) - left).max(0.);
        let mut height = (f32::from(area.size.height) - top).max(0.);
        let scale = f64::from(state.zoom);
        let overflow_x = layout.x.end * scale > f64::from(width);
        if layout.y.end * scale > f64::from(height - if overflow_x { TRACK } else { 0. }) {
            width = (width - TRACK).max(0.);
        }
        if layout.x.end * scale > f64::from(width) {
            height = (height - TRACK).max(0.);
        }
        let body = Bounds::new(
            area.origin + point(px(left), px(top)),
            size(px(width), px(height)),
        );
        Self {
            x: Viewport::new(body.left().into(), width, scale, layout.x.end, state.x),
            y: Viewport::new(body.top().into(), height, scale, layout.y.end, state.y),
            area,
            body,
        }
    }

    pub fn rect(self, l: &Layout, first: Pos, last: Pos) -> Bounds<Pixels> {
        let x1 = self.x.screen(l.x.start(first.1)).round();
        let y1 = self.y.screen(l.y.start(first.0)).round();
        let x2 = self.x.screen(l.x.start(last.1 + 1)).round();
        let y2 = self.y.screen(l.y.start(last.0 + 1)).round();
        Bounds::new(point(px(x1), px(y1)), size(px(x2 - x1), px(y2 - y1)))
    }
    pub fn cell(self, l: &Layout, mouse: Point<Pixels>) -> Option<Pos> {
        let row = l.y.at(self.y.logical(mouse.y.into()))?;
        let col = l.x.at(self.x.logical(mouse.x.into()))?;
        Some((row, col))
    }
}
