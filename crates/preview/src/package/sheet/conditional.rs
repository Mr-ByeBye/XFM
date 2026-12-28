//! 只用工作簿保存的数值和常数阈值着色, 不执行条件公式, 不展开空白区域
use super::{Node, Palette, arithmetic::number, child, enabled};
use crate::table::{Style, position};
use std::{cmp::Reverse, collections::BTreeSet};

const MAX_AREAS: usize = 4096;
const MAX_CHECKS: usize = 4_000_000;

#[derive(Clone, Copy, Default)]
pub(super) struct Colors {
    fg: Option<u32>,
    bg: Option<u32>,
}

pub(super) fn styles(root: Node<'_, '_>, palette: &Palette) -> Vec<Colors> {
    child(root, "dxfs")
        .into_iter()
        .flat_map(|n| n.children())
        .filter(|n| n.tag_name().name() == "dxf")
        .take(MAX_AREAS)
        .map(|dxf| {
            let fg = child(dxf, "font").and_then(|font| palette.color(child(font, "color")?));
            let bg = child(dxf, "fill").and_then(|fill| {
                let pattern = child(fill, "patternFill")?;
                // Excel 导出的条件底色常只有 bgColor, 部分写入器则使用 solid 和 fgColor
                let color = match pattern.attribute("patternType") {
                    None => child(pattern, "bgColor").or_else(|| child(pattern, "fgColor")),
                    Some("solid") => {
                        child(pattern, "fgColor").or_else(|| child(pattern, "bgColor"))
                    }
                    _ => None,
                };
                palette.color(color?)
            });
            Colors { fg, bg }
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Test {
    Equal(f64),
    NotEqual(f64),
    Less(f64),
    LessEqual(f64),
    Greater(f64),
    GreaterEqual(f64),
    Between(f64, f64, bool),
}

impl Test {
    fn parse(rule: Node<'_, '_>) -> Option<Self> {
        if rule.attribute("type") != Some("cellIs") {
            return None;
        }
        let mut values = rule.children().filter(Node::is_element).map(|node| {
            if node.tag_name().name() != "formula" || node.children().count() != 1 {
                return None;
            }
            number(node.text()?)
        });
        let a = values.next()??;
        let op = rule.attribute("operator")?;
        let test = match op {
            "equal" => Self::Equal(a),
            "notEqual" => Self::NotEqual(a),
            "lessThan" => Self::Less(a),
            "lessThanOrEqual" => Self::LessEqual(a),
            "greaterThan" => Self::Greater(a),
            "greaterThanOrEqual" => Self::GreaterEqual(a),
            "between" | "notBetween" => {
                let b = values.next()??;
                if b < a {
                    return None;
                }
                Self::Between(a, b, op == "between")
            }
            _ => return None,
        };
        values.next().is_none().then_some(test)
    }

    fn matches(self, n: f64) -> bool {
        match self {
            Self::Equal(a) => n == a,
            Self::NotEqual(a) => n != a,
            Self::Less(a) => n < a,
            Self::LessEqual(a) => n <= a,
            Self::Greater(a) => n > a,
            Self::GreaterEqual(a) => n >= a,
            Self::Between(a, b, inside) => (a..=b).contains(&n) == inside,
        }
    }
}

struct Rule {
    priority: u32,
    columns: std::ops::RangeInclusive<usize>,
    test: Option<Test>,
    stop: bool,
    colors: Colors,
}

#[derive(Default)]
pub(super) struct Rules {
    rules: Vec<Rule>,
    events: Vec<(usize, usize, bool)>,
    active: BTreeSet<(u32, usize)>,
    remaining: usize,
}

impl Rules {
    pub(super) fn parse(
        root: Node<'_, '_>,
        styles: &[Colors],
        partial: &mut bool,
        cancel: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let mut result = Self {
            remaining: MAX_CHECKS,
            ..Self::default()
        };
        let mut ranges = Vec::new();
        for group in root
            .children()
            .filter(|n| n.tag_name().name() == "conditionalFormatting")
        {
            if cancel() {
                return None;
            }
            let Some(refs) = group.attribute("sqref") else {
                continue;
            };
            if enabled(group.attribute("pivot")) {
                continue;
            }
            ranges.clear();
            for range in refs.split_ascii_whitespace() {
                let (a, b) = range.split_once(':').unwrap_or((range, range));
                if let (Some(a), Some(b)) = (position(a), position(b))
                    && a.0 <= b.0
                    && a.1 <= b.1
                {
                    if ranges.len() >= MAX_AREAS {
                        *partial = true;
                        return Some(Self::default());
                    }
                    ranges.push((a, b));
                }
            }
            for (i, rule) in group
                .children()
                .filter(|n| n.tag_name().name() == "cfRule")
                .enumerate()
            {
                if i != 0 && i.is_multiple_of(256) && cancel() {
                    return None;
                }
                let Some(priority) = rule
                    .attribute("priority")
                    .and_then(|p| p.parse::<u32>().ok())
                    .filter(|p| *p > 0)
                else {
                    continue;
                };
                let test = Test::parse(rule);
                let stop = enabled(rule.attribute("stopIfTrue"));
                let colors = rule
                    .attribute("dxfId")
                    .and_then(|id| styles.get(id.parse::<usize>().ok()?))
                    .copied();
                if !stop && (test.is_none() || colors.is_none()) {
                    continue;
                }
                // 限制规则与区域的组合数, 超限时保留原样式, 避免截断后颠倒优先级
                if result.rules.len() + ranges.len() > MAX_AREAS {
                    *partial = true;
                    return Some(Self::default());
                }
                for &(a, b) in &ranges {
                    let i = result.rules.len();
                    result.events.push((a.0, i, true));
                    result.events.push((b.0 + 1, i, false));
                    result.rules.push(Rule {
                        priority,
                        columns: a.1..=b.1,
                        test,
                        stop,
                        colors: colors.unwrap_or_default(),
                    });
                }
            }
        }
        result.events.sort_unstable_by_key(|e| Reverse(e.0));
        Some(result)
    }

    // 每个区域只进入和退出一次, 跳过隐藏行或稀疏间隔也无需逐行遍历
    pub(super) fn advance(&mut self, row: usize) {
        while let Some(&(start, i, enter)) = self.events.last() {
            if start > row {
                break;
            }
            self.events.pop();
            let key = (self.rules[i].priority, i);
            if enter {
                self.active.insert(key);
            } else {
                self.active.remove(&key);
            }
        }
    }

    pub(super) fn apply(
        &mut self,
        cell: Node<'_, '_>,
        col: usize,
        style: &mut Style,
        partial: &mut bool,
    ) {
        if self.active.is_empty() || !matches!(cell.attribute("t"), None | Some("n")) {
            return;
        }
        let Some(n) = child(cell, "v").and_then(|v| number(v.text()?)) else {
            return;
        };
        let Some(remaining) = self.remaining.checked_sub(self.active.len()) else {
            *self = Self::default();
            *partial = true;
            return;
        };
        self.remaining = remaining;
        let mut colors = Colors::default();
        for &(_, i) in &self.active {
            let rule = &self.rules[i];
            if !rule.columns.contains(&col) {
                continue;
            }
            // 无法判断带 stopIfTrue 的条件时, 不猜测后续规则会生效
            let Some(test) = rule.test else { break };
            if test.matches(n) {
                colors.bg = colors.bg.or(rule.colors.bg);
                colors.fg = colors.fg.or(rule.colors.fg);
                if rule.stop || (colors.bg.is_some() && colors.fg.is_some()) {
                    break;
                }
            }
        }
        style.bg = colors.bg.or(style.bg);
        style.fg = colors.fg.or(style.fg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_and_work_limit_leave_unprocessed_cells_unchanged() {
        let doc = roxmltree::Document::parse(
            r#"<worksheet><c><v>1</v></c>
            <conditionalFormatting sqref="A1:XFD1048576">
              <cfRule type="cellIs" priority="1" operator="equal" dxfId="0"><formula>1</formula></cfRule>
            </conditionalFormatting></worksheet>"#,
        ).unwrap();
        let root = doc.root_element();
        let styles = [Colors {
            fg: None,
            bg: Some(0xff0000),
        }];
        let mut partial = false;
        assert!(Rules::parse(root, &styles, &mut partial, &|| true).is_none());
        let mut rules = Rules::parse(root, &styles, &mut partial, &|| false).unwrap();
        rules.remaining = 1;
        rules.advance(1);
        let cell = child(root, "c").unwrap();
        let mut first = Style::default();
        rules.apply(cell, 1, &mut first, &mut partial);
        assert_eq!(first.bg, Some(0xff0000));
        assert!(!partial);
        let mut next = Style::default();
        rules.apply(cell, 2, &mut next, &mut partial);
        assert!(partial);
        assert_eq!(next, Style::default());
        assert!(rules.active.is_empty() && rules.events.is_empty());
    }
}
