//! 仅在数值公式缺少缓存时补算同表四则运算.不调用公式引擎,函数,外部链接或宏.
use super::{Book, Node, Sheet, child};
use crate::table::{Pos, position};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Arithmetic {
    numbers: HashMap<Pos, f64>,
    missing: Vec<(Pos, usize)>,
}

pub(super) fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() || text.len() > 64 || !text.is_ascii() {
        return None;
    }
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

impl Arithmetic {
    pub(super) fn new(data: Node<'_, '_>) -> Option<Self> {
        // 无公式表避免二次遍历所有 XML 节点.带前缀的 <x:f> 也必须进入结构检查.
        let xml = data.document().input_text();
        if !xml.contains("</f") && !xml.contains(":f") {
            return None;
        }
        data.descendants()
            .any(|n| {
                n.has_tag_name("c")
                    && child(n, "f").is_some()
                    && child(n, "v").and_then(|v| v.text()).is_none()
            })
            .then(Self::default)
    }

    pub(super) fn record(&mut self, pos: Pos, cell: Node<'_, '_>, style: usize, text: &str) {
        let value = match cell.attribute("t").unwrap_or("n") {
            "n" => {
                if let Some(raw) = child(cell, "v").and_then(|v| v.text()) {
                    raw
                } else {
                    if child(cell, "f")
                        .is_some_and(|f| matches!(f.attribute("t"), None | Some("normal")))
                    {
                        self.missing.push((pos, style));
                    }
                    return;
                }
            }
            "s" | "inlineStr" | "str" => text,
            _ => return,
        };
        if let Some(n) = number(value) {
            self.numbers.insert(pos, n);
        }
    }

    pub(super) fn fill(
        mut self,
        sheet: &mut Sheet,
        book: &Book,
        remaining: &mut usize,
        cancel: &dyn Fn() -> bool,
    ) -> Option<()> {
        // 多轮只处理尚未解析的前向引用.循环引用,缺失项和超限表达式保留无缓存提示.
        let mut budget = 4 * 1024 * 1024usize;
        for _ in 0..16 {
            let before = self.missing.len();
            let mut pending = 0;
            for i in 0..before {
                if i % 256 == 0 && cancel() {
                    return None;
                }
                let (pos, style) = self.missing[i];
                let Some(expr) = sheet
                    .formulas
                    .get(&pos)
                    .and_then(|f| f.strip_prefix('='))
                    .filter(|s| s.len() <= 512)
                else {
                    continue;
                };
                let Some(left) = budget.checked_sub(expr.len() + 8) else {
                    return Some(());
                };
                budget = left;
                let mut parser = Parser {
                    rest: expr,
                    numbers: &self.numbers,
                };
                let Some(n) = parser
                    .expression(0, 0)
                    .filter(|_| parser.rest.trim().is_empty())
                else {
                    self.missing[pending] = (pos, style);
                    pending += 1;
                    continue;
                };
                let Some(cell) = sheet.cells.get_mut(&pos) else {
                    continue;
                };
                // 取 15 位有效数字用于显示,后续引用仍使用未格式化的数值.
                let raw = if n == 0. {
                    "0".into()
                } else {
                    let rounded = format!("{n:.14e}");
                    if (1e-9..1e15).contains(&n.abs()) {
                        number(&rounded)?.to_string()
                    } else {
                        rounded
                    }
                };
                let text = book
                    .styles
                    .format(style, &raw, book.date1904)
                    .unwrap_or(raw);
                let Some(space) = (*remaining + cell.text.len()).checked_sub(text.len()) else {
                    sheet.partial = true;
                    continue;
                };
                *remaining = space;
                cell.text = text;
                self.numbers.insert(pos, n);
            }
            if pending == 0 || pending == before {
                break;
            }
            self.missing.truncate(pending);
        }
        Some(())
    }
}

struct Parser<'a> {
    rest: &'a str,
    numbers: &'a HashMap<Pos, f64>,
}

impl Parser<'_> {
    fn expression(&mut self, min: u8, depth: usize) -> Option<f64> {
        if depth >= 24 {
            return None;
        }
        self.rest = self.rest.trim_start();
        let mut lhs = match self.rest.as_bytes().first()? {
            b'(' => {
                self.rest = &self.rest[1..];
                let n = self.expression(0, depth + 1)?;
                self.rest = self.rest.trim_start().strip_prefix(')')?;
                n
            }
            b'+' | b'-' => {
                let sign = if self.rest.starts_with('-') { -1. } else { 1. };
                self.rest = &self.rest[1..];
                sign * self.expression(3, depth + 1)?
            }
            c if c.is_ascii_alphabetic() || *c == b'$' => {
                let end = self
                    .rest
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'$')
                    .count();
                let pos = position(&self.rest[..end])?;
                self.rest = &self.rest[end..];
                *self.numbers.get(&pos)?
            }
            _ => {
                let end = self
                    .rest
                    .bytes()
                    .take_while(|b| b.is_ascii_digit() || *b == b'.')
                    .count();
                let n = number(&self.rest[..end])?;
                self.rest = &self.rest[end..];
                n
            }
        };
        loop {
            self.rest = self.rest.trim_start();
            let op = self.rest.as_bytes().first().copied();
            let precedence = match op {
                Some(b'+' | b'-') => 1,
                Some(b'*' | b'/') => 2,
                Some(b'%') => 4,
                _ => break,
            };
            if precedence < min {
                break;
            }
            self.rest = &self.rest[1..];
            if op == Some(b'%') {
                lhs /= 100.;
                continue;
            }
            let rhs = self.expression(precedence + 1, depth + 1)?;
            lhs = match op {
                Some(b'+') => lhs + rhs,
                Some(b'-') => lhs - rhs,
                Some(b'*') => lhs * rhs,
                Some(b'/') if rhs != 0. => lhs / rhs,
                _ => return None,
            };
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }
}
