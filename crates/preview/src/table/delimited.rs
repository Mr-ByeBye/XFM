//! 输入为文档阅读器已解码,统一换行的 UTF-8 原文. 字段仅去除 CSV 引号,
//! 不解释数字,日期和公式, 也不修剪空白.
use super::{Cell, MAX_CELLS, MAX_COL, MAX_ROW, MAX_TEXT, Sheet};

#[cfg(test)]
mod tests;

const MAX_FIELD: usize = 128 * 1024;

struct Field<'a> {
    value: &'a str,
    escaped: bool,
    invalid: bool,
    end: Option<u8>,
}

// 嗅探分隔符和正式读取走同一条路径. 引号内换行不结束记录,
// 最后一个分隔符产生空字段, 最后一个换行则不多产生空行.
fn fields(body: &str, sep: u8) -> impl Iterator<Item = Field<'_>> {
    let mut rest = (!body.is_empty()).then_some(body);
    std::iter::from_fn(move || {
        let input = rest.take()?;
        let bytes = input.as_bytes();
        let mut quoted = input.starts_with('"');
        let mut i = usize::from(quoted);
        let mut close = None;
        let mut escaped = false;
        let mut invalid = false;
        while let Some(&b) = bytes.get(i) {
            if quoted {
                if b == b'"' {
                    if bytes.get(i + 1) == Some(&b'"') {
                        i += 1;
                        escaped = true;
                    } else {
                        quoted = false;
                        close = Some(i);
                    }
                }
            } else if b == sep || b == b'\n' {
                break;
            } else if close.is_some() || b == b'"' {
                invalid = true;
            }
            i += 1;
        }
        let end = bytes.get(i).copied();
        rest = input
            .get(i + 1..)
            .filter(|tail| !tail.is_empty() || end == Some(sep));
        invalid |= quoted;
        // 引号损坏时保留该字段的原貌, 避免把源数据误作转义.
        let value = match close {
            Some(stop) if !invalid => &input[1..stop],
            _ => &input[..i],
        };
        Some(Field {
            value,
            escaped: escaped && !invalid,
            invalid,
            end,
        })
    })
}

// 只观察首批逻辑行, 优先选择列数稳定的分隔符, 避免受小数逗号和引号内标点干扰.
fn score(sample: &str, sep: u8) -> (usize, usize, usize) {
    let mut widths = [0; 32];
    let mut used = 0;
    let mut width = 1;
    let mut valid = true;
    for f in fields(sample, sep) {
        valid &= !f.invalid;
        if f.end == Some(sep) {
            width += 1;
            continue;
        }
        if width > 1 && valid {
            widths[used] = width;
            used += 1;
            if used == widths.len() {
                break;
            }
        }
        valid = true;
        width = 1;
    }
    let widths = &widths[..used];
    widths
        .iter()
        .map(|w| (widths.iter().filter(|v| *v == w).count(), used, *w))
        .max()
        .unwrap_or_default()
}

fn dialect<'a>(ext: &str, body: &'a str) -> (u8, &'a str) {
    // Excel 的 sep= 声明只在占满第一行时有效, 原文视图仍保留声明.
    if let Some(first) = body.as_bytes().get(..6)
        && first[..4].eq_ignore_ascii_case(b"sep=")
        && first[5] == b'\n'
        && (first[4] == b'\t' || first[4].is_ascii_punctuation() && first[4] != b'"')
    {
        return (first[4], &body[6..]);
    }
    if ext.eq_ignore_ascii_case("tsv") {
        return (b'\t', body);
    }
    let sample = &body[..body.floor_char_boundary(body.len().min(32 * 1024))];
    let sep = b";\t,"
        .iter()
        .copied()
        .max_by_key(|&b| score(sample, b))
        .unwrap_or(b',');
    (sep, body)
}

fn width(text: &str) -> f32 {
    let mut px = 18.0_f32;
    for c in text.chars() {
        px += match c {
            '\t' => 28.0,
            _ if c.len_utf8() >= 3 => 14.0,
            _ => 8.0,
        };
        if px >= 320.0 {
            return 320.0;
        }
    }
    px.max(80.0)
}

pub(crate) fn parse(
    ext: &str,
    body: &str,
    truncated: bool,
    cancel: impl Fn() -> bool,
) -> Option<Sheet> {
    if cancel() {
        return None;
    }
    let (sep, body) = dialect(ext, body);
    let mut sheet = Sheet {
        partial: truncated,
        ..Sheet::default()
    };
    let mut budget = MAX_TEXT;
    // 仅暂存非空单元格, 整行提交. 达到读取或内容上限时不能把半条记录显示成完整数据.
    let mut record = Vec::new();
    let mut col = 0;
    for (i, field) in fields(body, sep).enumerate() {
        if i % 1024 == 0 && cancel() {
            return None;
        }
        if sheet.rows == MAX_ROW {
            sheet.partial = true;
            break;
        }
        col += 1;
        sheet.partial |= field.invalid || col > MAX_COL;
        if col <= MAX_COL && !field.value.is_empty() {
            if sheet.cells.len() + record.len() >= MAX_CELLS || field.value.len() > MAX_FIELD * 2 {
                sheet.partial = true;
                break;
            }
            let text = if field.escaped {
                field.value.replace("\"\"", "\"")
            } else {
                field.value.to_owned()
            };
            if text.len() > MAX_FIELD || text.len() > budget {
                sheet.partial = true;
                break;
            }
            budget -= text.len();
            record.push((col, text));
        }
        if field.end == Some(sep) {
            continue;
        }
        if truncated && field.end.is_none() {
            break;
        }
        sheet.rows += 1;
        sheet.cols = sheet.cols.max(col.min(MAX_COL));
        col = 0;
        for (column, text) in record.drain(..) {
            let w = sheet.widths.entry(column).or_default();
            *w = w.max(width(&text));
            sheet.cells.insert(
                (sheet.rows, column),
                Cell {
                    text,
                    ..Cell::default()
                },
            );
        }
    }
    (!cancel()).then_some(sheet)
}
