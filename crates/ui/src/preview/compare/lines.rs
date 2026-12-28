//! 分行在后台完成. 两侧使用同一行高和共同的行索引, 续行不重复行号
use super::*;
use gpui_component::scroll::ScrollbarHandle;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) const ADVANCE: f32 = if cfg!(windows) { 7.2 } else { 7.9 };
#[derive(Default)]
pub(super) struct Lines {
    pub rows: Vec<Visual>,
    pub first: Vec<usize>,
    pub widths: [usize; 2],
    offsets: std::collections::HashMap<(usize, usize), Vec<(usize, usize)>>,
}
pub(super) struct Visual {
    pub logical: usize,
    pub parts: [Range<usize>; 2],
}

fn split(
    text: &str,
    columns: usize,
    out: &mut Vec<Range<usize>>,
    stop: &impl Fn() -> bool,
) -> Option<usize> {
    out.clear();
    let (mut start, mut used) = (0, 0);
    for (n, (i, g)) in text.grapheme_indices(true).enumerate() {
        if n > 0 && n % 4096 == 0 && stop() {
            return None;
        }
        let width = if g == "\t" { 4 } else { g.width().max(1) };
        if used > 0 && used + width > columns {
            out.push(start..i);
            start = i;
            used = 0;
        }
        used += width;
    }
    out.push(start..text.len());
    Some(used)
}
impl Lines {
    // 不换行时为超长行保留稀疏的字节位置, 横向拖动只排版可见片段及两侧余量
    pub fn piece<'a>(
        &self,
        row: &Visual,
        side: usize,
        diff: &'a Diff,
        x: Pixels,
        width: Pixels,
    ) -> (&'a str, Pixels, usize) {
        let text = diff.line(row.logical, side).unwrap_or_default().1;
        let Some(points) = self.offsets.get(&(row.logical, side)) else {
            let range = row.parts[side].clone();
            let start = if range.is_empty() {
                text.len()
            } else {
                range.start
            };
            return (&text[range], px(0.), start);
        };
        let left = (-f32::from(x) / ADVANCE).max(0.) as usize;
        let visible = (f32::from(width).max(800.) / (ADVANCE * 0.78)) as usize;
        let lo = points
            .partition_point(|&(col, _)| col <= left)
            .saturating_sub(2);
        let hi = points.partition_point(|&(col, _)| col < left + visible + 256);
        let (col, start) = points[lo];
        let end = points.get(hi).map_or(text.len(), |p| p.1);
        (&text[start..end], px(col as f32 * ADVANCE), start)
    }
    fn build(diff: &Diff, columns: usize, stop: impl Fn() -> bool) -> Option<Self> {
        let mut parts = [vec![], vec![]];
        let mut out = Self::default();
        for logical in 0..diff.rows.len() {
            if logical % 256 == 0 && stop() {
                return None;
            }
            out.first.push(out.rows.len());
            for (i, part) in parts.iter_mut().enumerate() {
                let text = diff.line(logical, i).unwrap_or_default().1;
                if columns == usize::MAX && text.len() > 4096 {
                    let mut points = vec![];
                    let mut used = 0;
                    for (n, (byte, g)) in text.grapheme_indices(true).enumerate() {
                        if n % 4096 == 0 && stop() {
                            return None;
                        }
                        if points.last().is_none_or(|&(col, _)| used >= col + 256) {
                            points.push((used, byte));
                        }
                        used += if g == "\t" { 4 } else { g.width().max(1) };
                    }
                    out.offsets.insert((logical, i), points);
                    out.widths[i] = out.widths[i].max(used);
                    part.clear();
                    part.push(0..text.len());
                } else {
                    out.widths[i] = out.widths[i].max(split(text, columns, part, &stop)?);
                }
            }
            for j in 0..parts[0].len().max(parts[1].len()) {
                if j > 0 && j % 4096 == 0 && stop() {
                    return None;
                }
                out.rows.push(Visual {
                    logical,
                    parts: parts
                        .each_ref()
                        .map(|s| s.get(j).cloned().unwrap_or_default()),
                });
            }
        }
        Some(out)
    }
}
impl Pair {
    pub(super) fn layout_lines(&mut self, width: f32, cx: &mut Context<Self>) {
        let Some(diff) = self.diff.clone() else {
            return;
        };
        let columns = if self.wrap {
            ((width * 0.5 - 92.) / 8.2).max(8.) as usize
        } else {
            usize::MAX
        };
        if self.columns == columns {
            return;
        }
        self.columns = columns;
        let ticket = Arc::downgrade(self.ticket.insert(Arc::new(())));
        let wait = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(45));
        self.reflow = Some(cx.spawn(async move |weak, cx| {
            wait.await;
            let Some(lines) = cx
                .background_spawn(async move {
                    Lines::build(&diff, columns, || ticket.strong_count() == 0)
                })
                .await
            else {
                return;
            };
            let _ = weak.update(cx, |v, cx| {
                if columns != v.columns {
                    return;
                }
                let top = (-f32::from(v.scroll.offset().y) / 24.).max(0.) as usize;
                let anchor = v.lines.rows.get(top).map(|r| r.logical);
                v.lines = lines;
                v.horizontal = Default::default();
                if let Some(logical) = anchor {
                    v.scroll
                        .scroll_to_item_strict(v.lines.first[logical], ScrollStrategy::Top);
                } else {
                    v.reveal();
                }
                cx.notify();
            });
        }));
    }
    pub(super) fn reveal(&self) {
        if let Some(change) = self
            .position
            .and_then(|i| self.diff.as_ref()?.changes.get(i))
            && let Some(&first) = self.lines.first.get(*change)
        {
            self.scroll.scroll_to_item(first, ScrollStrategy::Center);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_lines_keep_both_sides_and_graphemes() {
        let s = "汉\te\u{301}".repeat(3400);
        let diff = Diff::new(format!("{s}\nend").into_bytes(), b"short\nend".to_vec()).unwrap();
        let layout = Lines::build(&diff, 7, || false).unwrap();
        assert_eq!(layout.first[1], 3400);
        assert_eq!(layout.rows[1].parts[1], 0..0);
        for row in &layout.rows {
            for side in 0..2 {
                let text = diff.line(row.logical, side).unwrap_or_default().1;
                let (piece, _, _) = layout.piece(row, side, &diff, px(0.), px(300.));
                assert_eq!(piece, &text[row.parts[side].clone()]);
            }
        }
        let restored = layout.rows[..3400]
            .iter()
            .map(|r| &s[r.parts[0].clone()])
            .collect::<String>();
        assert_eq!(restored, s);
        let plain = Lines::build(&diff, usize::MAX, || false).unwrap();
        assert_eq!(plain.rows.len(), 2);
        assert_eq!(plain.widths[0], 23800);
        let (last, _, _) = plain.piece(&plain.rows[0], 0, &diff, px(-23500. * ADVANCE), px(300.));
        assert!(s.ends_with(last) && !last.is_empty() && last.len() < s.len());
        assert!(Lines::build(&diff, 40, || true).is_none());
    }
}
