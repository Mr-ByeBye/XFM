//! 将下一张图片交给最短的一列. 只生成到视口附近的矩形, 且顶部坐标单调,
//! 可用二分查找定位可见范围. 真实尺寸到达后仅重排受影响的后缀.
use std::ops::Range;

pub(super) const GAP: f32 = 5.;
pub(super) const TRACK: f32 = 10.;
const WIDTHS: [f32; 11] = [
    60., 74., 90., 110., 136., 164., 202., 248., 308., 390., 500.,
];
const DEFAULT: usize = 5;
const TALL: f32 = 4.;

#[derive(Clone, Copy, Debug)]
pub(super) struct Tile {
    pub left: f32,
    pub top: f32,
    pub height: f32,
    column: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Anchor {
    pub index: usize,
    fraction: f32,
    at: f32,
}

pub(super) struct Layout {
    pub tiles: Vec<Tile>,
    pub zoom: usize,
    pub width: f32,
    pub height: f32,
    pub cell: f32,
    pub scroll: f32,
    pub max: f32,
    pub end: bool,
    columns: Vec<f32>,
    ratios: Vec<f32>,
    restore: Option<Anchor>,
    stable: Option<Anchor>,
}
fn columns(width: f32, zoom: usize, count: usize) -> usize {
    let n = ((width - TRACK - GAP) / (WIDTHS[zoom] + GAP)).round() as usize;
    n.clamp(1, count.clamp(1, 32))
}

impl Layout {
    pub fn new(count: usize, zoom: Option<usize>, restore: Option<Anchor>, end: bool) -> Self {
        Self {
            tiles: Vec::new(),
            width: 0.,
            height: 0.,
            cell: 1.,
            scroll: 0.,
            max: 0.,
            columns: Vec::new(),
            ratios: vec![0.84; count],
            zoom: zoom.unwrap_or(DEFAULT).min(WIDTHS.len() - 1),
            restore,
            stable: None,
            end,
        }
    }
    pub fn percent(&self) -> u32 {
        (100. * WIDTHS[self.zoom] / WIDTHS[DEFAULT]).round() as u32
    }

    fn fill(&mut self, through: usize, bottom: f32) {
        while self.tiles.len() < self.ratios.len() {
            let Some((column, &top)) = self
                .columns
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
            else {
                break;
            };
            if top > bottom && self.tiles.len() > through {
                break;
            }
            let height = (self.cell * self.ratios[self.tiles.len()]).round().max(1.);
            self.tiles.push(Tile {
                column,
                top,
                left: GAP + (self.cell + GAP) * column as f32,
                height,
            });
            self.columns[column] = top + height + GAP;
        }
        let rest = self.ratios.len() - self.tiles.len();
        let estimate = rest as f32 * (self.cell * 0.84 + GAP) / self.columns.len().max(1) as f32;
        self.max =
            (self.columns.iter().copied().fold(0., f32::max) + estimate - self.height).max(0.);
    }

    fn place(&mut self, anchor: Option<Anchor>) {
        let fallback = self.scroll + 2. * self.height;
        if self.end {
            self.fill(0, f32::INFINITY);
            self.scroll = self.max;
        } else {
            if let Some(a) = anchor {
                self.fill(a.index, 0.);
                if let Some(tile) = self.tiles.get(a.index) {
                    self.scroll = (tile.top + a.fraction * tile.height - a.at).max(0.);
                }
            }
            self.fill(0, fallback.max(self.scroll + 2. * self.height));
            self.scroll = self.scroll.min(self.max);
        }
    }
    fn rebuild(&mut self, anchor: Option<Anchor>) {
        self.stable = anchor;
        let n = columns(self.width, self.zoom, self.ratios.len());
        self.cell = (((self.width - TRACK - GAP) / n as f32).floor() - GAP).max(1.);
        self.columns = vec![GAP; n];
        self.tiles.clear();
        self.place(anchor);
    }

    pub fn resize(&mut self, width: f32, height: f32) {
        if width == self.width && height == self.height {
            return;
        }
        let pin = self.restore.take().or_else(|| self.anchor());
        self.width = width;
        self.height = height;
        self.rebuild(pin);
    }

    pub fn range(&self, margin: f32) -> Range<usize> {
        let y = self.scroll - margin - self.cell * TALL - 1.;
        let bottom = self.scroll + self.height + margin;
        let start = self.tiles.partition_point(|r| r.top < y);
        let stop = self.tiles.partition_point(|r| r.top < bottom);
        start..stop
    }
    fn pin(&self, x: f32, y: f32) -> Option<Anchor> {
        let at = self.scroll + y;
        self.range(0.).find_map(|index| {
            let t = self.tiles[index];
            (t.left - GAP <= x
                && x < t.left + self.cell
                && t.top - GAP <= at
                && at < t.top + t.height)
                .then_some(Anchor {
                    index,
                    fraction: ((at - t.top) / t.height).max(0.),
                    at: y,
                })
        })
    }
    pub fn anchor(&self) -> Option<Anchor> {
        // 每次用户定位只确定一次锚点. 多张图片乱序到达时, 不随列的变化反复选取新锚点.
        if let Some(pin) = self.stable {
            return Some(pin);
        }
        if self.scroll <= GAP {
            return None;
        }
        self.pin(GAP, GAP).or_else(|| {
            self.range(0.).find_map(|index| {
                let t = self.tiles[index];
                (t.top >= self.scroll).then_some(Anchor {
                    index,
                    fraction: 0.,
                    at: t.top - self.scroll,
                })
            })
        })
    }
    pub fn adjust(&mut self, dir: i32, x: f32, y: f32) {
        let original = self.zoom;
        if dir == 0 {
            self.zoom = DEFAULT;
        } else {
            // 窄窗内相邻档位可能有相同列数, 一次滚动至少跨到下一种有效大小.
            let mut next = self.zoom;
            while let Some(n) = next
                .checked_add_signed(dir as isize)
                .filter(|n| *n < WIDTHS.len())
            {
                next = n;
                if columns(self.width, next, self.ratios.len()) != self.columns.len() {
                    self.zoom = next;
                    break;
                }
            }
        }
        if self.zoom != original {
            let anchor = self.pin(x, y).or_else(|| self.anchor());
            self.rebuild(anchor);
        }
    }
    pub fn dimension(&mut self, index: usize, (w, h): (u32, u32)) {
        if w == 0 || h == 0 {
            return;
        }
        let Some(ratio) = self.ratios.get_mut(index) else {
            return;
        };
        let new = (h as f32 / w as f32).clamp(0.24, TALL);
        if *ratio == new {
            return;
        }
        *ratio = new;
        if index >= self.tiles.len() {
            return;
        }
        let pin = self.anchor();
        // 逆序撤回放置操作, 恢复该图片放置之前的列底.
        for tile in self.tiles.drain(index..).rev() {
            self.columns[tile.column] = tile.top;
        }
        self.place(pin);
    }
    pub fn scroll_to(&mut self, top: f32) {
        self.end = top >= self.max && self.max > 0.;
        self.scroll = top.clamp(0., self.max);
        self.place(None);
        self.stable = None;
        if !self.end {
            self.stable = self.anchor();
        }
    }
    pub fn slider(&self) -> Option<(f32, f32)> {
        if self.max <= 0. || self.height <= 32. {
            return None;
        }
        let h = (self.height * self.height / (self.height + self.max)).clamp(26., self.height - 1.);
        Some(((self.height - h) * self.scroll / self.max, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lazy_shortest_column_layout_and_zoom_anchor() {
        let mut g = Layout::new(50_000, None, None, false);
        g.resize(700., 500.);
        assert!(g.tiles.len() < 80);
        assert_eq!(g.columns.len(), 4);
        g.dimension(0, (400, 900));
        g.dimension(1, (800, 200));
        assert_eq!(g.tiles[4].column, 1);
        assert!(g.tiles.windows(2).all(|t| t[0].top <= t[1].top));
        g.scroll_to(2500.);
        let pin = g.pin(120., 120.).unwrap();
        g.adjust(1, 120., 120.);
        assert_eq!(g.columns.len(), 3);
        assert!(g.range(0.).contains(&pin.index));
        let tile = g.tiles[pin.index];
        assert!((tile.top + pin.fraction * tile.height - g.scroll - 120.).abs() < 1.);
        let previous = g.anchor().unwrap();
        g.resize(360., 700.);
        let tile = g.tiles[previous.index];
        assert!((tile.top + previous.fraction * tile.height - g.scroll - previous.at).abs() < 1.);
        assert!(g.tiles.len() < 200);
    }
    #[test]
    fn out_of_order_headers_keep_the_same_visible_photo() {
        let mut layout = Layout::new(500, None, None, false);
        layout.resize(700., 500.);
        layout.scroll_to(1240.);
        let pin = layout.anchor().unwrap();
        for i in [31, 29, 24, 28, 30, 25, 26, 27] {
            layout.dimension(i, (100, 260));
            let t = layout.tiles[pin.index];
            assert!((t.top + pin.fraction * t.height - layout.scroll - pin.at).abs() < 1.);
        }
    }
    #[test]
    fn reaching_the_end_survives_reflow_and_releases_the_pin_on_scroll_up() {
        let mut g = Layout::new(300, None, None, false);
        g.resize(360., 640.);
        g.scroll_to(g.max);
        assert_eq!(g.tiles.len(), 300);
        g.dimension(299, (40, 700));
        assert_eq!(g.scroll, g.max);
        g.scroll_to(g.max - 100.);
        assert!(!g.end);
        let mut ends = vec![0.; g.columns.len()];
        for t in &g.tiles {
            assert!(t.top >= ends[t.column]);
            ends[t.column] = t.top + t.height + GAP;
        }
        assert_eq!(ends, g.columns);
    }
}
