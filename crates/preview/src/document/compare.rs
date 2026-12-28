//! 两份文本只保留一份行索引. 以完全相等的行重新对齐, 限制前瞻以免生成二次方矩阵
use std::{collections::HashMap, ops::Range};

pub const LIMIT: usize = 4 << 20;
const MAX_LINES: usize = 100_000;
struct Source {
    body: String,
    lines: Vec<Range<usize>>,
}

impl Source {
    fn new(data: Vec<u8>, stop: &impl Fn() -> bool) -> Option<Self> {
        if stop() || data.len() > LIMIT {
            return None;
        }
        let (body, _) = super::decode(data)?;
        let mut at = 0;
        let mut lines = Vec::new();
        for line in body.split('\n') {
            if lines.len() == MAX_LINES || (lines.len() % 256 == 0 && stop()) {
                return None;
            }
            lines.push(at..at + line.len());
            at += line.len() + 1;
        }
        Some(Self { body, lines })
    }
}

pub struct Diff {
    sources: [Source; 2],
    pub rows: Vec<[Option<usize>; 2]>,
    pub changes: Vec<usize>,
}

impl Diff {
    pub fn text(&self, side: usize) -> Option<&str> {
        Some(&self.sources.get(side)?.body)
    }
    pub fn line_start(&self, row: usize, side: usize) -> Option<usize> {
        let index = self.rows.get(row)?.get(side).copied().flatten()?;
        Some(self.sources.get(side)?.lines.get(index)?.start)
    }
    pub fn line(&self, row: usize, side: usize) -> Option<(usize, &str)> {
        let source = self.sources.get(side)?;
        let index = self.rows.get(row)?[side]?;
        Some((index + 1, &source.body[source.lines[index].clone()]))
    }
    // 未知扩展名复用单文件预览的探测, 探测与比较使用同一次受限读取的内容
    pub fn from_preview(left: Vec<u8>, right: Vec<u8>, known: [bool; 2]) -> Option<Self> {
        Self::from_preview_until(left, right, known, &|| false)
    }
    pub fn from_preview_until(
        left: Vec<u8>,
        right: Vec<u8>,
        known: [bool; 2],
        stop: &impl Fn() -> bool,
    ) -> Option<Self> {
        use super::stream::{Probe, probe};
        if stop() {
            return None;
        }
        for (bytes, known) in [left.as_slice(), right.as_slice()].into_iter().zip(known) {
            if !known
                && !bytes.is_empty()
                && !matches!(
                    probe(&mut std::io::Cursor::new(bytes), bytes.len() as u64).ok()?,
                    Probe::Text
                )
            {
                return None;
            }
        }
        Self::new_until(left, right, stop)
    }
    pub fn new(left: Vec<u8>, right: Vec<u8>) -> Option<Self> {
        Self::new_until(left, right, &|| false)
    }
    pub fn new_until(left: Vec<u8>, right: Vec<u8>, stop: &impl Fn() -> bool) -> Option<Self> {
        let sources = [Source::new(left, stop)?, Source::new(right, stop)?];
        let mut symbols = HashMap::new();
        let [a, b] = sources.each_ref().map(|src| {
            let mut ids = Vec::with_capacity(src.lines.len());
            for (i, r) in src.lines.iter().enumerate() {
                if i % 256 == 0 && stop() {
                    return None;
                }
                let id = symbols.len();
                ids.push(*symbols.entry(&src.body[r.clone()]).or_insert(id));
            }
            Some(ids)
        });
        let (a, b) = (a?, b?);
        let mut rows = Vec::new();
        let mut changes = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if rows.len() % 256 == 0 && stop() {
                return None;
            }
            if i < a.len() && a.get(i) == b.get(j) {
                rows.push([Some(i), Some(j)]);
                i += 1;
                j += 1;
                continue;
            }
            let mut pair = [(i < a.len()).then_some(i), (j < b.len()).then_some(j)];
            if let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
                let ahead = |lines: &[usize], key| {
                    lines.iter().take(128).position(|v| v == key).unwrap_or(129)
                };
                match ahead(&a[i..], y).cmp(&ahead(&b[j..], x)) {
                    std::cmp::Ordering::Less => pair[1] = None,
                    std::cmp::Ordering::Greater => pair[0] = None,
                    _ => {}
                }
            }
            changes.push(rows.len());
            rows.push(pair);
            i += usize::from(pair[0].is_some());
            j += usize::from(pair[1].is_some());
        }
        Some(Self {
            sources,
            rows,
            changes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_realign_in_both_directions_and_keep_final_newlines() {
        let a = "甲\r\n乙\r\n丙\r\n丁".as_bytes().to_vec();
        let b = "甲\n新增\n乙\n修改\n丁\n".as_bytes().to_vec();
        for (left, right, side) in [(a.clone(), b.clone(), 1), (b, a, 0)] {
            let diff = Diff::new(left, right).unwrap();
            assert_eq!(diff.changes, [1, 3, 5]);
            assert_eq!(diff.line(1, side), Some((2, "新增")));
            assert_eq!(diff.line(1, 1 - side), None);
            assert_eq!(diff.line(2, 1 - side), Some((2, "乙")));
            assert_eq!(diff.line(5, side), Some((6, "")));
        }
    }
    #[test]
    fn compares_unknown_source_and_extensionless_text_but_rejects_binary_headers() {
        let source = b"fn main() {}";
        let alt = b"fn main() { test(); }";
        assert!(Diff::from_preview(source.to_vec(), alt.to_vec(), [true, false]).is_some());
        assert!(Diff::from_preview(source.to_vec(), alt.to_vec(), [false, false]).is_some());
        assert!(Diff::from_preview(source.to_vec(), b"%PDF-1.7".to_vec(), [true, false]).is_none());
        assert!(Diff::from_preview(source.to_vec(), vec![1, 2, 0, 3], [false, false]).is_none());
    }
    #[test]
    fn stops_during_comparison() {
        let count = std::cell::Cell::new(0);
        let stop = || {
            count.set(count.get() + 1);
            count.get() > 6
        };
        assert!(Diff::new_until(vec![b'\n'; 255], vec![b'\n'; 255], &stop).is_none());
    }
    #[test]
    fn reject_binary_and_bound_lines() {
        assert!(Diff::new(vec![1, 2, 3], vec![]).is_none());
        assert!(Diff::new(vec![b'\n'; MAX_LINES], vec![]).is_none());
        assert!(Diff::new(vec![], vec![]).unwrap().changes.is_empty());
    }
}
