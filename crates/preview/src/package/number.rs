//! Excel 数值格式的只读子集. 无法可靠解释的格式保留原始值
use super::{HashMap, Node, child};

#[derive(Default)]
pub(super) struct Styles {
    formats: HashMap<u32, String>,
    indexes: Vec<u32>,
}

impl Styles {
    #[cfg(test)]
    pub(super) fn parse(body: &str) -> Option<Self> {
        Some(Self::from_root(super::xml(body)?.root_element()))
    }

    pub(super) fn from_root(root: Node<'_, '_>) -> Self {
        let mut styles = Self::default();
        if let Some(formats) = child(root, "numFmts") {
            for n in formats
                .children()
                .filter(|n| n.tag_name().name() == "numFmt")
            {
                if let Some(id) = n.attribute("numFmtId").and_then(|s| s.parse::<u32>().ok())
                    && let Some(code) = n.attribute("formatCode")
                    && code.len() <= 512
                {
                    styles.formats.insert(id, code.to_owned());
                }
            }
        }
        if let Some(xfs) = child(root, "cellXfs") {
            styles.indexes = xfs
                .children()
                .filter(|n| n.tag_name().name() == "xf")
                .map(|n| {
                    if matches!(n.attribute("applyNumberFormat"), Some("0" | "false")) {
                        return 0;
                    }
                    n.attribute("numFmtId")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0)
                })
                .collect();
        }
        styles
    }

    pub(super) fn format(&self, style: usize, raw: &str, date1904: bool) -> Option<String> {
        let id = *self.indexes.get(style)?;
        let code = self
            .formats
            .get(&id)
            .map(String::as_str)
            .or_else(|| builtin(id))?;
        let raw = raw.trim();
        if raw.len() > 64 {
            return None;
        }
        let value = raw.parse::<f64>().ok()?;
        if !value.is_finite() {
            return None;
        }
        let mut sections = code.split(';');
        let positive = sections.next()?;
        let negative = sections.next();
        let zero = sections.next();
        let section = if value < 0. {
            negative.unwrap_or(positive)
        } else if value == 0. {
            zero.unwrap_or(positive)
        } else {
            positive
        };
        if section.is_empty() {
            return Some(String::new());
        }
        let pattern = pattern(section)?;
        if let Some((mantissa, exponent)) = pattern.split_once("e+") {
            return scientific(raw, value < 0., mantissa, exponent);
        }
        if pattern.contains(['y', 'd', 'h', 's', 'm']) {
            if pattern.contains(['#', '%'])
                || pattern
                    .chars()
                    .any(|c| c.is_ascii_alphabetic() && !"ydhmsap".contains(c))
            {
                return None;
            }
            return date_time(value, date1904, &pattern);
        }
        let mut result = decimal(raw, value < 0., &pattern)?;
        // 有些报价表用带引号的 "US$","HK$" 等区分币种, 不能只留下相同的 $.
        if let Some(at) = result.find('$')
            && let Some(code) = section.split('"').skip(1).step_by(2).find_map(|literal| {
                literal.strip_suffix('$').filter(|s| {
                    (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_uppercase())
                })
            })
        {
            result.insert_str(at, code);
        }
        Some(result)
    }
}

fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 | 6 => "$#,##0;($#,##0)",
        7 | 8 => "$#,##0.00;($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        14..=17 | 27..=31 | 36 | 50..=58 => "yyyy-mm-dd",
        18 => "h:mm am/pm",
        19 => "h:mm:ss am/pm",
        20 | 32 | 33 => "hh:mm",
        21 | 34 | 35 => "hh:mm:ss",
        22 => "yyyy-mm-dd hh:mm",
        37 | 38 => "#,##0;(#,##0)",
        39 | 40 => "#,##0.00;(#,##0.00)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        _ => return None,
    })
}

fn pattern(code: &str) -> Option<String> {
    let mut result = String::new();
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for quoted in chars.by_ref().take_while(|&q| q != '"') {
                    if "$¥￥€£₹₩".contains(quoted) {
                        result.push(quoted);
                    }
                }
            }
            '_' | '*' => {
                chars.next()?;
            }
            '\\' => {
                let escaped = chars.next()?;
                if "$¥￥€£₹₩()-".contains(escaped) {
                    result.push(escaped);
                }
            }
            '[' => {
                let inner: String = chars.by_ref().take_while(|&q| q != ']').collect();
                if let Some(locale) = inner.strip_prefix('$') {
                    let symbol = locale.split('-').next()?;
                    if !symbol.chars().all(|c| "$¥￥€£₹₩".contains(c)) {
                        return None;
                    }
                    result.push_str(symbol);
                } else if inner.eq_ignore_ascii_case("h") || inner.eq_ignore_ascii_case("hh") {
                    result.push_str("[h]");
                } else if inner.contains(['<', '>', '=']) {
                    return None;
                }
            }
            _ => result.push(c.to_ascii_lowercase()),
        }
    }
    Some(result)
}

fn parts(raw: &str) -> Option<(&str, &str, i32)> {
    let raw = raw.strip_prefix(['+', '-']).unwrap_or(raw);
    let (base, exponent) = match raw.split_once(['e', 'E']) {
        Some((base, e)) => (base, e.parse::<i16>().ok()?),
        None => (raw, 0),
    };
    let (left, right) = base.split_once('.').unwrap_or((base, ""));
    Some((left, right, left.len() as i32 + i32::from(exponent)))
}

fn scientific(raw: &str, negative: bool, mantissa: &str, exponent: &str) -> Option<String> {
    let fraction = if mantissa == "0" {
        ""
    } else {
        mantissa.strip_prefix("0.")?
    };
    if fraction.len() > 15
        || !(1..=4).contains(&exponent.len())
        || !fraction.bytes().chain(exponent.bytes()).all(|c| c == b'0')
    {
        return None;
    }
    let (left, right, point) = parts(raw)?;
    let digits = format!("{left}{right}");
    let significant = digits.trim_start_matches('0');
    let (mut number, mut power) = if significant.is_empty() {
        (rounded("0", fraction.len(), false)?, 0)
    } else {
        let offset = (digits.len() - significant.len()) as i32;
        let (first, rest) = significant.split_at(1);
        (
            rounded(&format!("{first}.{rest}"), fraction.len(), false)?,
            point - offset - 1,
        )
    };
    if number.starts_with("10") {
        // 9.995 在 0.00E+00 下进位到 1.00E+01
        number.remove(1);
        power += 1;
    }
    let sign = if negative { "-" } else { "" };
    let width = exponent.len() + 1;
    Some(format!("{sign}{number}E{power:+0width$}"))
}

// 用原始十进制数字舍入. 先转为二进制浮点再按精度格式化会把 1.005 舍入为 1.00
fn rounded(raw: &str, digits: usize, percent: bool) -> Option<String> {
    let (left, right, point) = parts(raw)?;
    let digits_before = point + if percent { 2 } else { 0 };
    if digits_before > 32 {
        return None;
    }
    let cut = digits_before + digits as i32;
    let mut number = left.bytes().chain(right.bytes());
    let mut rounded = Vec::with_capacity(50);
    for _ in 0..cut {
        rounded.push(number.next().unwrap_or(b'0'));
    }
    if cut >= 0 && number.next().is_some_and(|d| d >= b'5') {
        let mut i = rounded.len();
        while i > 0 && rounded[i - 1] == b'9' {
            rounded[i - 1] = b'0';
            i -= 1;
        }
        if i == 0 {
            rounded.insert(0, b'1');
        } else {
            rounded[i - 1] += 1;
        }
    }
    while rounded.len() <= digits {
        rounded.insert(0, b'0');
    }
    if digits > 0 {
        rounded.insert(rounded.len() - digits, b'.');
    }
    String::from_utf8(rounded).ok()
}

fn decimal(raw: &str, negative: bool, pattern: &str) -> Option<String> {
    if !pattern.contains(['0', '#'])
        || pattern.contains(['/', '?', '@'])
        || pattern.chars().any(|c| c.is_ascii_alphabetic())
        || pattern.trim_end().ends_with(',')
    {
        return None;
    }
    let percent = pattern.contains('%');
    let (whole, fraction) = pattern.split_once('.').unwrap_or((pattern, ""));
    let width = whole.matches('0').count();
    let digits = fraction.matches(['0', '#']).count();
    let optional = fraction.matches('#').count();
    if width > 32 || digits > 15 {
        return None;
    }
    let mut text = rounded(raw, digits, percent)?;
    for _ in 0..optional {
        if !text.ends_with('0') {
            break;
        }
        text.pop();
    }
    let (integer, decimal) = text.split_once('.').unwrap_or((&text, ""));
    let integer = integer.trim_start_matches('0');
    let width = width.max(1);
    let integer = format!("{integer:0>width$}");
    let mut result = String::new();
    let parentheses = negative && pattern.contains('(') && pattern.contains(')');
    if negative {
        result.push(if parentheses { '(' } else { '-' });
    }
    let symbol = pattern
        .char_indices()
        .find(|(_, c)| "$¥￥€£₹₩".contains(*c));
    let first = pattern.find(['#', '0'])?;
    if let Some((_, c)) = symbol.filter(|(i, _)| *i < first) {
        result.push(c);
    }
    let grouped = whole.contains(',');
    for (i, c) in integer.char_indices() {
        if grouped && i > 0 && (integer.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    if !decimal.is_empty() {
        result.push('.');
        result.push_str(decimal);
    }
    if percent {
        result.push('%');
    }
    if let Some((_, c)) = symbol.filter(|(i, _)| *i > first) {
        result.push(c);
    }
    if parentheses {
        result.push(')');
    }
    Some(result)
}

fn days_before(year: u32) -> u32 {
    let y = year - 1;
    y * 365 + y / 4 - y / 100 + y / 400
}

fn calendar(serial: u32, date1904: bool) -> Option<String> {
    if !date1904 && serial == 60 {
        // Excel 兼容早期表格软件的虚构闰日, 此后的日期需要减一天
        return Some("1900-02-29".to_owned());
    }
    let mut year = if date1904 { 1904 } else { 1900 };
    let days = days_before(year) + serial
        - if date1904 {
            0
        } else {
            1 + u32::from(serial > 60)
        };
    if days >= days_before(10_000) {
        return None;
    }
    let mut high = 10_000;
    if days < days_before(year) {
        year -= 1;
    }
    while high - year > 1 {
        let mid = year + (high - year) / 2;
        if days_before(mid) > days {
            high = mid;
        } else {
            year = mid;
        }
    }
    let mut day = days - days_before(year) + 1;
    let feb = days_before(year + 1) - days_before(year) - 337;
    for (i, len) in [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        .into_iter()
        .enumerate()
    {
        if day <= len {
            return Some(format!("{year:04}-{:02}-{day:02}", i + 1));
        }
        day -= len;
    }
    None
}

fn date_time(value: f64, date1904: bool, code: &str) -> Option<String> {
    if !(0.0..3_000_000.).contains(&value) {
        return None;
    }
    let with_time = code.contains(['h', 's']);
    let with_date = code.contains(['y', 'd']) || !with_time;
    let seconds = (value * 86400.).round() as u64;
    let mut result = if with_date {
        let serial = if with_time {
            (seconds / 86400) as u32
        } else {
            value.floor() as u32
        };
        calendar(serial, date1904)?
    } else {
        String::new()
    };
    if with_time {
        if with_date {
            result.push(' ');
        }
        let total_hours = seconds / 3600;
        let am_pm = code.contains("am/pm");
        if code.contains('h') {
            let hours = if code.contains("[h]") {
                total_hours
            } else if am_pm {
                (total_hours + 11) % 12 + 1
            } else {
                total_hours % 24
            };
            result.push_str(&format!("{hours:02}:"));
        }
        result.push_str(&format!("{:02}", seconds / 60 % 60));
        if code.contains('s') {
            result.push_str(&format!(":{:02}", seconds % 60));
        }
        if am_pm {
            result.push_str(if total_hours % 24 < 12 { " AM" } else { " PM" });
        }
    }
    Some(result)
}
