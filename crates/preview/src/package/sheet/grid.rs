use super::{Appearance, Book, Node, Sheet, child, enabled};
use crate::table::{Cell, MAX_CELLS, MAX_COL, MAX_ROW, MAX_TEXT, Pos, position};

const MAX_CELL_BYTES: usize = 128 * 1024;
const MAX_MERGES: usize = 8192;

fn index(node: Node<'_, '_>, key: &str) -> Option<usize> {
    node.attribute(key)?.parse().ok()
}

fn size(node: Node<'_, '_>, key: &str) -> Option<f32> {
    node.attribute(key)?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn columns(root: Node<'_, '_>, sheet: &mut Sheet, digit_width: f32) -> Option<Vec<usize>> {
    let digit_width = if (2.0..=96.0).contains(&digit_width) {
        digit_width
    } else {
        7.
    };
    let mut styles = Vec::new();
    let mut work = 1_000_000usize;
    for node in root
        .children()
        .filter(|n| n.tag_name().name() == "cols")
        .flat_map(|n| n.children())
        .filter(|n| n.tag_name().name() == "col")
    {
        let first = index(node, "min")?;
        let last = index(node, "max")?.min(MAX_COL);
        if first == 0 || first > last {
            return None;
        }
        // 拒绝伪造的大量整列重叠声明, 避免 O(列数 * 定义数) 扩展
        work = work.checked_sub(last - first + 1)?;
        let width = size(node, "width");
        let hidden = enabled(node.attribute("hidden")) || width == Some(0.0);
        if let Some(id) = index(node, "style") {
            if styles.len() <= last {
                styles.resize(last + 1, 0);
            }
            styles[first..=last].fill(id);
        }
        if hidden {
            sheet.hidden_cols.extend(first..=last);
        } else if let Some(width) = width {
            // 以默认字体的最大数字宽度计量, 为内边距和网格线保留空间
            let px = (width * digit_width + 5.0).round().clamp(24.0, 640.0);
            sheet.widths.extend((first..=last).map(|col| (col, px)));
        }
    }
    Some(styles)
}

fn merged_ranges(root: Node<'_, '_>) -> Option<Vec<(Pos, Pos)>> {
    let mut ranges = Vec::new();
    let mut work = 1_000_000usize;
    for node in root
        .children()
        .filter(|n| n.tag_name().name() == "mergeCells")
        .flat_map(|n| n.children())
        .filter(|n| n.tag_name().name() == "mergeCell")
    {
        let reference = node.attribute("ref")?;
        if !reference.contains(':') && position(reference).is_some() {
            continue;
        }
        let (first, last) = reference.split_once(':')?;
        let (a, b) = (position(first)?, position(last)?);
        if a.0 > b.0 || a.1 > b.1 || ranges.len() >= MAX_MERGES {
            return None;
        }
        work = work.checked_sub(b.1 - a.1 + 1)?;
        ranges.push((a, b));
    }
    ranges.sort_unstable();
    Some(ranges)
}

// 按行前进, 每列最多存储一个合并区. 即使合并整张表也不会展开空行或空单元格
#[derive(Default)]
struct Merges {
    next: usize,
    active: Vec<Option<(Pos, Pos)>>,
}

impl Merges {
    fn advance(&mut self, ranges: &[(Pos, Pos)], row: usize) -> Option<()> {
        while let Some(&(start, end)) = ranges.get(self.next) {
            if start.0 > row {
                break;
            }
            self.next += 1;
            if self.active.len() <= end.1 {
                self.active.resize(end.1 + 1, None);
            }
            let cols = &mut self.active[start.1..=end.1];
            if cols.iter().flatten().any(|&(_, stop)| stop.0 >= start.0) {
                return None;
            }
            cols.fill(Some((start, end)));
        }
        Some(())
    }

    fn covered(&self, (row, col): Pos, border: u8, sheet: &mut Sheet) -> bool {
        let Some(&Some((start, end))) = self.active.get(col) else {
            return false;
        };
        if (row, col) == start || row > end.0 {
            return false;
        }
        // Excel 常把合并区的右/下边框留在最后一格. 仅向锚点合并外框, 不泄露被覆盖值
        if border != 0
            && let Some(anchor) = sheet.cells.get_mut(&start)
        {
            let edges = u8::from(row == start.0)
                | (u8::from(col == end.1) << 1)
                | (u8::from(row == end.0) << 2)
                | (u8::from(col == start.1) << 3);
            anchor.style.border |= border & edges;
        }
        true
    }
}

pub(super) fn parse(
    root: Node<'_, '_>,
    book: &Book,
    digit_width: f32,
    cancel: &dyn Fn() -> bool,
) -> Option<Sheet> {
    if cancel() {
        return None;
    }
    let data = match root.tag_name().name() {
        "worksheet" => child(root, "sheetData")?,
        "sheet" if book.legacy => root,
        _ => return None,
    };
    let mut sheet = Sheet {
        families: book.families.clone(),
        partial: book.partial,
        merges: merged_ranges(root)?,
        ..Sheet::default()
    };
    let columns = columns(root, &mut sheet, digit_width)?;
    let default_hidden =
        enabled(child(root, "sheetFormatPr").and_then(|n| n.attribute("zeroHeight")));
    let mut merges = Merges::default();
    let mut arithmetic = super::arithmetic::Arithmetic::new(data);
    let mut conditions =
        super::conditional::Rules::parse(root, &book.differential, &mut sheet.partial, cancel)?;
    let mut remaining = MAX_TEXT;
    let mut row = 0;
    'rows: for node in data.children().filter(|n| n.tag_name().name() == "row") {
        if cancel() {
            return None;
        }
        let r = match node.attribute("r") {
            Some(value) => value.parse().ok()?,
            None => child(node, "c")
                .and_then(|cell| position(cell.attribute("r")?))
                .map_or(row + 1, |pos| pos.0),
        };
        if r <= row || r > MAX_ROW {
            return None;
        }
        row = r;
        let height = size(node, "ht");
        if enabled(node.attribute("hidden"))
            || height == Some(0.0)
            || (default_hidden && height.is_none() && node.attribute("hidden").is_none())
        {
            sheet.hidden_rows.insert(row);
            continue;
        }
        if let Some(height) = height {
            sheet
                .heights
                .insert(row, (height * 4.0 / 3.0).round().clamp(16.0, 320.0));
        }
        merges.advance(&sheet.merges, row)?;
        conditions.advance(row);
        let row_style = index(node, "s");
        let mut col = 0usize;
        let mut last = 0;
        for cell in node.children().filter(|n| n.tag_name().name() == "c") {
            if col.is_multiple_of(256) && cancel() {
                return None;
            }
            if let Some(addr) = cell.attribute("r") {
                let Some((r, c)) = position(addr) else {
                    sheet.partial = true;
                    continue;
                };
                if row != r {
                    sheet.partial = true;
                    continue;
                }
                col = c;
            } else {
                col += 1;
            }
            if col > MAX_COL {
                sheet.partial = true;
                break;
            }
            if sheet.hidden_cols.contains(&col) {
                continue;
            }
            let pos = (row, col);
            // 某些导出器会将同一行的单元格打乱写入. 以显式地址归位, 不让重复项覆盖先前的值
            if col <= last && sheet.cells.contains_key(&pos) {
                sheet.partial = true;
                continue;
            }
            last = last.max(col);
            let id = index(cell, "s")
                .or(row_style)
                .or_else(|| columns.get(col).copied())
                .unwrap_or_default();
            let mut style =
                Appearance::get(book.appearance.get(id), cell.attribute("t").unwrap_or("n"));
            if merges.covered(pos, style.border, &mut sheet) {
                continue;
            }
            conditions.apply(cell, col, &mut style, &mut sheet.partial);
            sheet.partial |= id != 0 && id >= book.appearance.len();
            // 公式栏始终保留原文, 与单元格结果共用内存上限
            if let Some(expr) = child(cell, "f")
                .and_then(|n| n.text())
                .filter(|t| !t.is_empty())
            {
                if expr.len() < remaining.min(MAX_CELL_BYTES) && sheet.formulas.len() < MAX_CELLS {
                    remaining -= expr.len();
                    sheet.formulas.insert(pos, format!("={expr}"));
                } else {
                    sheet.partial = true
                }
            }
            let value = book.cell(cell, id, &mut sheet, pos).unwrap_or_default();
            if let Some(arithmetic) = &mut arithmetic
                && !value.is_empty()
            {
                arithmetic.record(pos, cell, id, &value);
            }
            if value.is_empty() && style.bg.is_none() && style.border == 0 {
                continue;
            }
            if sheet.cells.len() >= MAX_CELLS || remaining == 0 {
                sheet.partial = true;
                break 'rows;
            }
            let limit = remaining.min(MAX_CELL_BYTES);
            let text = if value.len() > limit {
                sheet.partial = true;
                value[..value.floor_char_boundary(limit)].to_owned()
            } else {
                value.into_owned()
            };
            let text = if text.contains('\r') {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                text
            };
            remaining -= text.len();
            sheet.cells.insert(pos, Cell { text, style });
            sheet.rows = sheet.rows.max(row);
            sheet.cols = sheet.cols.max(col);
        }
    }
    merges.advance(&sheet.merges, MAX_ROW)?;
    if let Some(arithmetic) = arithmetic {
        arithmetic.fill(&mut sheet, book, &mut remaining, cancel)?;
    }
    for &(_, end) in &sheet.merges {
        sheet.rows = sheet.rows.max(end.0);
        sheet.cols = sheet.cols.max(end.1);
    }
    (!cancel()).then_some(sheet)
}
