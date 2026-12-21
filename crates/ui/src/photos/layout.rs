use super::*;
use crate::commands::RowMotion;
use gpui::{Bounds, Pixels, point, px, size};
pub(crate) const BAND: f32 = 32.;
const GAP: f32 = 5.;

pub(crate) struct Group {
    pub top: f32,
    pub label: String,
    pub start: usize,
}
pub(crate) struct Wall {
    pub tiles: Vec<Bounds<Pixels>>,
    pub groups: Vec<Group>,
    pub bands: usize,
    pub rail: f32,
    pub cell: f32,
    pub width: f32,
    pub zoom: f32,
    max_height: f32,
}
fn group_label(key: u64) -> String {
    match key {
        0 => xfm_core::tr("未知日期").into(),
        1 => xfm_core::tr("文件夹和其他文件").into(),
        n if n < 10000 => format!("{n:04}"),
        n if n < 1000000 => format!("{:04}-{:02}", n / 100, n % 100),
        n => format!("{:04}-{:02}-{:02}", n / 10000, n / 100 % 100, n % 100),
    }
}
impl Wall {
    pub fn columns(space: f32, zoom: f32) -> usize {
        (space / (zoom + GAP)).round().clamp(1., 128.) as usize
    }
    pub fn column_count(&self, zoom: f32) -> usize {
        Self::columns((self.width - self.rail - 13. - GAP).max(20.), zoom)
    }
    pub(super) fn new(width: f32, zoom: f32, group: u8, order: &[usize], info: &[Info]) -> Self {
        let rail = if group != 3 && width >= 320. {
            if group == 1 { 51. } else { 72. }
        } else {
            0.
        };
        let space = (width - rail - 13. - GAP).max(20.);
        let cols = Self::columns(space, zoom);
        let cell = (space / cols as f32 - GAP).max(12.);
        let mut tiles = Vec::with_capacity(order.len());
        let mut groups = Vec::new();
        let mut bottom = vec![GAP; cols];
        let mut max_height = 0_f32;
        let mut end = GAP;
        let mut key = None;
        for (row, &index) in order.iter().enumerate() {
            let meta = info[index];
            if group != 3 {
                let value = if !meta.photo {
                    1
                } else {
                    meta.time
                        / match group {
                            1 => 10_000_000_000,
                            2 => 1_000_000,
                            _ => 100_000_000,
                        }
                };
                if key != Some(value) {
                    groups.push(Group {
                        top: end,
                        label: group_label(value),
                        start: row,
                    });
                    end += 28.;
                    bottom.fill(end);
                    key = Some(value);
                }
            }
            let col = (0..cols)
                .min_by(|&a, &b| bottom[a].total_cmp(&bottom[b]))
                .unwrap_or(0);
            let h = (cell * meta.ratio).clamp(48., cell.max(48.) * 3.);
            tiles.push(Bounds::new(
                point(px(GAP + (cell + GAP) * col as f32), px(bottom[col])),
                size(px(cell), px(h)),
            ));
            bottom[col] += h + GAP;
            end = end.max(bottom[col]);
            max_height = max_height.max(h);
        }
        Self {
            width,
            zoom,
            tiles,
            groups,
            cell,
            rail,
            max_height,
            bands: (end / BAND).ceil() as usize,
        }
    }
    pub fn range(&self, top: f32, end: f32) -> std::ops::Range<usize> {
        let first = self
            .tiles
            .partition_point(|t| t.top() < px(top - self.max_height));
        let last = self.tiles.partition_point(|t| t.top() < px(end));
        first.min(last)..last
    }
    pub fn hit(&self, x: Pixels, y: Pixels) -> usize {
        self.range(y.into(), f32::from(y) + 1.)
            .find(|&i| self.tiles[i].contains(&point(x, y)))
            .unwrap_or(usize::MAX)
    }
    pub fn anchor(&self, top: f32) -> usize {
        self.range(top, top + self.max_height + 32.)
            .find(|&i| self.tiles[i].bottom() > px(top))
            .unwrap_or(0)
    }
    pub fn band(&self, i: usize) -> usize {
        self.tiles
            .get(i)
            .map_or(0, |b| (f32::from(b.top()) / BAND) as usize)
    }
    pub fn next(&self, cur: usize, motion: RowMotion, page: f32) -> usize {
        let Some(b) = self.tiles.get(cur) else {
            return 0;
        };
        let last = self.tiles.len() - 1;
        let (down, distance) = match motion {
            RowMotion::First => return 0,
            RowMotion::Last => return last,
            RowMotion::Down => (true, 0.),
            RowMotion::Up => (false, 0.),
            RowMotion::PageUp => (false, page),
            RowMotion::PageDown => (true, page),
        };
        let target = f32::from(b.center().y) + if down { distance } else { -distance };
        let reach = self.max_height * 2. + 80.;
        let y = f32::from(b.center().y);
        self.range(y.min(target) - reach, y.max(target) + reach)
            .filter(|&i| self.tiles[i].left() == b.left() && if down { i > cur } else { i < cur })
            .min_by_key(|&i| (f32::from(self.tiles[i].center().y) - target).abs() as usize)
            .unwrap_or(if down {
                (cur + 1).min(last)
            } else {
                cur.saturating_sub(1)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chronological_groups_and_virtual_hits() {
        let info: Vec<_> = (0..10000)
            .map(|i| Info {
                time: if i < 5000 {
                    20241231000000
                } else {
                    20230101000000
                },
                ratio: 0.3 + (i % 13) as f32 * 0.24,
                photo: true,
            })
            .collect();
        let order: Vec<_> = (0..info.len()).collect();
        let wall = Wall::new(910., 160., 0, &order, &info);
        assert_eq!(wall.groups[0].label, "2024-12");
        assert_eq!(wall.groups[1].label, "2023-01");
        assert_eq!(wall.hit(px(6.), px(12.)), usize::MAX);
        for (i, b) in wall.tiles.iter().enumerate() {
            assert_eq!(wall.hit(b.center().x, b.center().y), i);
            assert!(
                wall.range(b.bottom().into(), f32::from(b.bottom()) + 640.)
                    .len()
                    < 200
            );
        }
        assert_eq!(wall.next(0, RowMotion::Down, 500.), 5);
        assert_eq!(wall.next(5, RowMotion::Up, 500.), 0);
    }
}
