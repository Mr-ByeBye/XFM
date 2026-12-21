//! 两个预览容器共用同一份只读数据, 内部坐标也是从 1 开始的 Excel 坐标
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
pub type Pos = (usize, usize);
pub const MAX_COL: usize = 16_384;
pub const MAX_ROW: usize = 1_048_576;
pub const MAX_CELLS: usize = 200_000;
pub const MAX_TEXT: usize = 12 * 1024 * 1024;
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub wrap: bool,
    /// 以半磅保存, 0 沿用界面默认字号
    pub half_points: u8,
    /// 工作表字体表的 1 基索引, 0 采用系统默认字体
    pub font: u8,
    /// -1 顶部, 0 居中, 1 底部
    pub vertical: i8,
    pub fg: Option<u32>,
    pub bg: Option<u32>, // RRGGBB
    pub align: Align,
    pub border: u8, // 1 上 2 右 4 下 8 左
}
#[derive(Default, Debug, Clone)]
pub struct Cell {
    pub text: String,
    pub style: Style,
}
#[derive(Debug)]
pub struct TextSpan {
    /// 正文中的 UTF-8 结束偏移, 不含注音, 从上一段结尾开始
    pub end: usize,
    pub style: Option<Style>,
}
#[derive(Default, Debug)]
pub struct Sheet {
    pub families: Vec<String>,
    pub spans: BTreeMap<Pos, Arc<[TextSpan]>>,
    pub formulas: BTreeMap<Pos, String>,
    pub cells: BTreeMap<Pos, Cell>,
    pub rows: usize,
    pub cols: usize, // 末行末列, 包含稀疏空白, 空表可为 0
    pub hidden_rows: BTreeSet<usize>,
    pub hidden_cols: BTreeSet<usize>,
    pub widths: BTreeMap<usize, f32>,
    pub heights: BTreeMap<usize, f32>, // px at 100%
    pub merges: Vec<(Pos, Pos)>,       // inclusive
    pub partial: bool,
}

mod delimited;

pub use crate::package::Xlsx;
pub(crate) use delimited::parse;
#[cfg(test)]
mod tests;

pub fn column(mut n: usize) -> String {
    let mut col = String::new();
    while n > 0 {
        n -= 1;
        col.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    col
}

pub fn address((r, c): Pos) -> String {
    format!("{}{r}", column(c))
}

pub fn position(input: &str) -> Option<Pos> {
    let s = input.trim().strip_prefix('$').unwrap_or(input.trim());
    let split = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&split) {
        return None;
    }
    let col = s[..split].bytes().fold(0, |n, c| {
        n * 26 + usize::from(c.to_ascii_uppercase() - b'A' + 1)
    });
    let suffix = s[split..].strip_prefix('$').unwrap_or(&s[split..]);
    let row = suffix.parse::<usize>().ok()?;
    (suffix.bytes().all(|b| b.is_ascii_digit()) && (1..=MAX_ROW).contains(&row) && col <= MAX_COL)
        .then_some((row, col))
}

pub fn ordered(a: Pos, b: Pos) -> (Pos, Pos) {
    ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
}

impl Sheet {
    pub fn family(&self, style: Style) -> Option<&str> {
        self.families
            .get(usize::from(style.font.checked_sub(1)?))
            .map(String::as_str)
    }
    pub fn size(&self) -> Pos {
        (self.rows.max(1), self.cols.max(1))
    }
    pub fn visible(&self, (r, c): Pos) -> bool {
        let (rows, cols) = self.size();
        (1..=rows).contains(&r)
            && (1..=cols).contains(&c)
            && !self.hidden_rows.contains(&r)
            && !self.hidden_cols.contains(&c)
    }
    pub fn merged(&self, (r, c): Pos) -> Option<(Pos, Pos)> {
        self.merges
            .iter()
            .copied()
            .find(|&(a, b)| (a.0..=b.0).contains(&r) && (a.1..=b.1).contains(&c))
    }
    pub fn anchor(&self, pos: Pos) -> Pos {
        self.merged(pos)
            .map_or(pos, |(a, _)| if self.visible(a) { a } else { pos })
    }

    // 空白跨度可能很大. 仅查找实际存有内容的单元格, 不创建行列的笛卡尔积
    pub fn matches(&self, query: &str, stop: impl Fn() -> bool) -> Vec<Pos> {
        let query = query.to_lowercase();
        if query.is_empty() {
            return vec![];
        }
        self.cells
            .iter()
            .take_while(|_| !stop())
            .filter_map(|(&pos, cell)| {
                (self.visible(pos) && cell.text.to_lowercase().contains(&query)).then_some(pos)
            })
            .collect()
    }

    /// 复制可见矩形, 完整构造成功后才交给系统剪贴板
    pub fn tsv(&self, a: Pos, b: Pos) -> Option<Selection> {
        const LIMIT: usize = 8 * 1024 * 1024;
        let ((r1, c1), (r2, c2)) = ordered(a, b);
        if r1 == 0 || c1 == 0 || r2 > self.size().0 || c2 > self.size().1 {
            return None;
        }
        let rows = r2 - r1 + 1 - self.hidden_rows.range(r1..=r2).count();
        let cols = c2 - c1 + 1 - self.hidden_cols.range(c1..=c2).count();
        if rows == 0 || cols == 0 || rows.checked_mul(cols)? > MAX_CELLS {
            return None;
        }
        let columns: Vec<_> = (c1..=c2)
            .filter(|c| !self.hidden_cols.contains(c))
            .collect();
        let mut text = String::new();
        let mut protected = false;
        for (i, r) in (r1..=r2)
            .filter(|r| !self.hidden_rows.contains(r))
            .enumerate()
        {
            if i > 0 {
                text.push_str("\r\n");
            }
            for (j, &c) in columns.iter().enumerate() {
                if j > 0 {
                    text.push('\t');
                }
                let Some(value) = self.cells.get(&(r, c)).map(|cell| cell.text.as_str()) else {
                    continue;
                };
                let quoted = value.contains(['\t', '\n', '\r', '"']);
                if quoted {
                    text.push('"');
                }
                // 阻止将来自不受信任表格的文本粘贴为可执行公式. 保留普通有符号数
                let trim = value.trim_start_matches(|c: char| {
                    c.is_whitespace() || c.is_control() || c == '\u{feff}'
                });
                if trim.starts_with(['=', '@', '＝', '＋', '－', '＠'])
                    || (trim.starts_with(['+', '-'])
                        && !trim.parse::<f64>().is_ok_and(f64::is_finite))
                {
                    text.push('\'');
                    protected = true;
                }
                if quoted {
                    text.push_str(&value.replace('"', "\"\""));
                    text.push('"');
                } else {
                    text.push_str(value);
                }
                if text.len() > LIMIT {
                    return None;
                }
            }
        }
        (text.len() <= LIMIT).then_some(Selection { text, protected })
    }
}
pub struct Selection {
    pub text: String,
    pub protected: bool,
}
