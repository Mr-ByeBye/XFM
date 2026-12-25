use chrono::{DateTime, Local};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::time::SystemTime;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub title: String,
    pub rule: Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    Numbered,
    Replace,
    Template,
    Text,
    List,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Case {
    Keep,
    Upper,
    Lower,
    Words,
    Extension,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub mode: Mode,
    pub find: String,
    pub replacement: String,
    pub regex: bool,
    pub sensitive: bool,
    pub all: bool,
    pub protect: bool,
    pub template: String,
    pub start: u32,
    pub step: u32,
    pub prefix: String,
    pub include_parent: bool,
    pub number_width: u8,
    pub suffix: String,
    pub cut_start: u32,
    pub cut_end: u32,
    pub trim: bool,
    pub collapse: bool,
    pub case: Case,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            mode: Mode::Replace,
            find: String::new(),
            replacement: String::new(),
            regex: false,
            sensitive: false,
            all: true,
            protect: true,
            template: "{name}_{n:3}".into(),
            start: 1,
            step: 1,
            prefix: String::new(),
            include_parent: false,
            number_width: 0,
            suffix: String::new(),
            cut_start: 0,
            cut_end: 0,
            trim: false,
            collapse: false,
            case: Case::Keep,
        }
    }
}
pub fn builtins() -> Vec<Preset> {
    let mut result = Vec::new();
    let mut add = |name: &str, rule| {
        result.push(Preset {
            title: name.into(),
            rule,
        })
    };
    for (title, find, replacement) in [
        (crate::tr("下划线转空格"), "_", " "),
        (crate::tr("空格转下划线"), " ", "_"),
    ] {
        add(
            title,
            Rule {
                find: find.into(),
                replacement: replacement.into(),
                ..Rule::default()
            },
        );
    }
    add(
        crate::tr("清理多余空格"),
        Rule {
            mode: Mode::Text,
            trim: true,
            collapse: true,
            ..Rule::default()
        },
    );
    for (title, case) in [
        (crate::tr("全部大写"), Case::Upper),
        (crate::tr("全部小写"), Case::Lower),
        (crate::tr("扩展名转小写"), Case::Extension),
    ] {
        add(
            title,
            Rule {
                mode: Mode::Text,
                case,
                ..Rule::default()
            },
        );
    }
    for (title, template) in [
        (crate::tr("连续编号"), "{n:3}"),
        (crate::tr("父目录加编号"), "{parent}_{n:3}"),
        (crate::tr("日期加编号"), "{date}_{n:3}"),
    ] {
        add(
            title,
            Rule {
                mode: Mode::Template,
                template: template.into(),
                ..Rule::default()
            },
        );
    }
    result
}
pub struct Source<'a> {
    pub name: &'a str,
    pub directory: bool,
    pub parent: Option<&'a str>,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}
fn parts(name: &str, directory: bool) -> (&str, &str) {
    if !directory
        && let Some((stem, _)) = name.rsplit_once('.')
        && !stem.is_empty()
    {
        let stem = match stem.rsplit_once('.') {
            Some((base, ext))
                if !base.is_empty()
                    && ext.eq_ignore_ascii_case("tar")
                    && matches!(
                        name[stem.len() + 1..].to_ascii_lowercase().as_str(),
                        "bz2" | "gz" | "xz" | "zst" | "lz" | "lzma"
                    ) =>
            {
                base
            }
            _ => stem,
        };
        return (stem, &name[stem.len()..]);
    }
    (name, "")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberWidth {
    Auto,
    Fixed(usize),
}

impl NumberWidth {
    fn parse(var: &str) -> Option<Self> {
        match var {
            "n" => Some(Self::Fixed(1)),
            "n:auto" => Some(Self::Auto),
            _ => var
                .strip_prefix("n:")?
                .parse()
                .ok()
                .filter(|v| (1..=12).contains(v))
                .map(Self::Fixed),
        }
    }
    pub fn token(self) -> String {
        match self {
            Self::Auto => "{n:auto}".into(),
            Self::Fixed(1) => "{n}".into(),
            Self::Fixed(n) => format!("{{n:{n}}}"),
        }
    }
    pub fn first(template: &str) -> Option<Self> {
        template
            .split('{')
            .skip(1)
            .find_map(|s| Self::parse(s.split_once('}')?.0))
    }
    // 位数直接写回模板, 让旧预设和手写模板始终只有一个数据来源
    pub fn rewrite(self, template: &str) -> String {
        let token = self.token();
        let mut output = String::new();
        let mut rest = template;
        while let Some((head, tail)) = rest.split_once('{') {
            output.push_str(head);
            if let Some((var, next)) = tail.split_once('}')
                && Self::parse(var).is_some()
            {
                output.push_str(&token);
                rest = next;
            } else {
                output.push('{');
                rest = tail;
            }
        }
        output.push_str(rest);
        output
    }
    fn digits(self, rule: &Rule, count: usize) -> usize {
        match self {
            Self::Auto => rule.number(count.saturating_sub(1)).to_string().len(),
            Self::Fixed(n) => n.clamp(1, 12),
        }
    }
    pub fn sample(self, rule: &Rule, count: usize) -> String {
        let width = self.digits(rule, count);
        (0..count.min(3))
            .map(|i| format!("{:0width$}", rule.number(i)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

enum Token<'a> {
    Literal(&'a str),
    Number(usize),
    Field(&'a str),
}
pub struct Generator<'a> {
    rule: &'a Rule,
    pattern: Option<Regex>,
    tokens: Vec<Token<'a>>,
    lines: Vec<&'a str>,
    now: DateTime<Local>,
}
impl Rule {
    fn number(&self, index: usize) -> u64 {
        u64::from(self.start).saturating_add((index as u64).saturating_mul(u64::from(self.step)))
    }
    pub fn compile<'a>(
        &'a self,
        list: &'a str,
        count: usize,
        now: SystemTime,
    ) -> Result<Generator<'a>, String> {
        let mut tokens = vec![];
        let mut pattern = None;
        let mut lines = vec![];
        match self.mode {
            Mode::Numbered => {
                if !self.include_parent && self.prefix.trim().is_empty() {
                    return Err(crate::tr("名称不能为空").into());
                }
                if self.prefix.len() > 4096 {
                    return Err(crate::tr("名称过长").into());
                }
                if self.step == 0 {
                    return Err(crate::tr("步长不能为 0").into());
                }
            }
            Mode::Replace if !self.find.is_empty() => {
                let expr = if self.regex {
                    self.find.clone()
                } else {
                    regex::escape(&self.find)
                };
                pattern = Some(
                    RegexBuilder::new(&expr)
                        .case_insensitive(!self.sensitive)
                        .build()
                        .map_err(|e| {
                            crate::i18n::render(
                                "正则表达式错误: {}",
                                &[e.to_string().lines().last().unwrap_or_default().to_string()],
                            )
                        })?,
                );
            }
            Mode::Template => {
                if self.step == 0 {
                    return Err(crate::tr("步长不能为 0").into());
                }
                let mut rest = self.template.as_str();
                while let Some((before, after)) = rest.split_once('{') {
                    tokens.push(Token::Literal(before));
                    let (var, tail) = after.split_once('}').ok_or(crate::tr("模板缺少 }"))?;
                    tokens.push(match var {
                        "n" => Token::Number(1),
                        "ext" if self.protect => return Err("使用 {ext} 时请取消保留扩展名".into()),
                        "name" | "ext" | "parent" | "date" | "time" | "created" | "modified" => {
                            Token::Field(var)
                        }
                        _ if var.starts_with("n:") => Token::Number(
                            NumberWidth::parse(var)
                                .ok_or(crate::tr("序号位数应为 1 到 12 或 auto"))?
                                .digits(self, count),
                        ),
                        _ => return Err(format!("未知变量 {{{var}}}")),
                    });
                    rest = tail;
                }
                tokens.push(Token::Literal(rest));
            }
            Mode::List => {
                lines = list.lines().collect();
                if lines.len() != count {
                    return Err(crate::i18n::render(
                        "已勾选 {count} 项, 请提供相同数量的新名称 (当前 {} 行)",
                        &[format!("{}", count), format!("{}", lines.len())],
                    ));
                }
            }
            _ => {}
        }
        Ok(Generator {
            rule: self,
            pattern,
            tokens,
            lines,
            now: now.into(),
        })
    }
}
impl Generator<'_> {
    pub fn generate(&self, source: Source<'_>, index: usize) -> Result<String, String> {
        let r = self.rule;
        let (stem, ext) = parts(source.name, source.directory);
        let protect = r.protect || (r.mode == Mode::Text && r.case == Case::Extension);
        let base = if protect { stem } else { source.name };
        let mut name = String::new();
        match r.mode {
            // 快速编号的输入是文件名, 花括号和美元符号不参与模板或正则展开
            Mode::Numbered => {
                let parent = if r.include_parent {
                    source.parent.ok_or(crate::tr("无法获取父目录名"))?
                } else {
                    ""
                };
                let sep = if !parent.is_empty() && !r.prefix.is_empty() {
                    "_"
                } else {
                    ""
                };
                name = if r.number_width == 0 {
                    format!("{parent}{sep}{} ({})", r.prefix, r.number(index))
                } else {
                    let width = usize::from(r.number_width.min(12));
                    format!("{parent}{sep}{}_{:0width$}", r.prefix, r.number(index))
                }
            }
            Mode::Replace => {
                if let Some(re) = &self.pattern {
                    let mut last = 0;
                    for capture in re.captures_iter(base) {
                        let Some(m) = capture.get(0) else { continue };
                        name.push_str(&base[last..m.start()]);
                        if r.regex {
                            capture.expand(&r.replacement, &mut name)
                        } else {
                            name.push_str(&r.replacement)
                        }
                        if name.len() > 4096 {
                            return Err(crate::tr("名称过长").into());
                        }
                        last = m.end();
                        if !r.all {
                            break;
                        }
                    }
                    name.push_str(&base[last..]);
                } else {
                    name.push_str(base)
                }
            }
            Mode::Template => {
                let number = r.number(index);
                for token in &self.tokens {
                    match token {
                        Token::Literal(s) => name.push_str(s),
                        Token::Number(width) => name.push_str(&format!("{number:0width$}")),
                        Token::Field("name") => name.push_str(stem),
                        Token::Field("ext") => {
                            name.push_str(ext.strip_prefix('.').unwrap_or_default())
                        }
                        Token::Field("parent") => {
                            name.push_str(source.parent.ok_or(crate::tr("无法获取父目录名"))?)
                        }
                        Token::Field("date") => {
                            name.push_str(&self.now.format("%Y%m%d").to_string())
                        }
                        Token::Field("time") => {
                            name.push_str(&self.now.format("%H%M%S").to_string())
                        }
                        Token::Field(field) => {
                            let time = if *field == "created" {
                                source.created
                            } else {
                                source.modified
                            };
                            name.push_str(
                                &DateTime::<Local>::from(
                                    time.ok_or(crate::tr("没有对应的文件时间"))?,
                                )
                                .format("%Y%m%d")
                                .to_string(),
                            );
                        }
                    }
                    if name.len() > 4096 {
                        return Err(crate::tr("名称过长").into());
                    }
                }
            }
            Mode::Text => {
                let mut chars = base.graphemes(true);
                for _ in 0..r.cut_start {
                    if chars.next().is_none() {
                        break;
                    }
                }
                for _ in 0..r.cut_end {
                    if chars.next_back().is_none() {
                        break;
                    }
                }
                let text = chars.as_str();
                let text = if r.trim { text.trim() } else { text };
                let mut space = false;
                let mut first = true;
                name.push_str(&r.prefix);
                for ch in text.chars() {
                    if r.collapse && ch == ' ' && space {
                        continue;
                    }
                    match r.case {
                        Case::Upper => name.extend(ch.to_uppercase()),
                        Case::Words if first => name.extend(ch.to_uppercase()),
                        Case::Lower | Case::Words => name.extend(ch.to_lowercase()),
                        _ => name.push(ch),
                    }
                    space = ch == ' ';
                    first = ch.is_whitespace();
                }
                name.push_str(&r.suffix);
            }
            Mode::List => name.push_str(self.lines.get(index).ok_or(crate::tr("缺少新名称"))?),
        }
        if name.trim().is_empty() {
            return Err(crate::tr("名称不能为空").into());
        }
        if protect {
            if r.mode == Mode::Text && r.case == Case::Extension {
                name.push_str(&ext.to_lowercase())
            } else {
                name.push_str(ext)
            }
        }
        Ok(name)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn apply(rule: Rule, name: &str, dir: bool) -> String {
        rule.compile("", 1, SystemTime::now())
            .unwrap()
            .generate(
                Source {
                    name,
                    directory: dir,
                    parent: Some("旅行"),
                    created: None,
                    modified: None,
                },
                1,
            )
            .unwrap()
    }
    #[test]
    fn numbered_names_are_literal_and_keep_the_real_extension() {
        let r = Rule {
            mode: Mode::Numbered,
            prefix: "{name}$".into(),
            ..Default::default()
        };
        assert_eq!(apply(r.clone(), "test.JPG", false), "{name}$ (2).JPG");
        assert_eq!(apply(r.clone(), "folder.v1", true), "{name}$ (2)");
        assert_eq!(apply(r.clone(), ".env", false), "{name}$ (2)");
        let empty = Rule {
            prefix: " ".into(),
            ..r
        };
        assert!(empty.compile("", 2, SystemTime::now()).is_err());
    }
    #[test]
    fn width_control_and_template_share_the_same_sequence() {
        let r = Rule {
            mode: Mode::Template,
            start: 8,
            step: 3,
            template: NumberWidth::Auto.rewrite("{name}_{n:3}"),
            ..Default::default()
        };
        assert_eq!(r.template, "{name}_{n:auto}");
        assert_eq!(NumberWidth::first(&r.template), Some(NumberWidth::Auto));
        assert_eq!(NumberWidth::Auto.sample(&r, 1), "8");
        assert_eq!(NumberWidth::Auto.sample(&r, 33), "008, 011, 014");
        let g = r.compile("", 33, SystemTime::now()).unwrap();
        let source = || Source {
            name: "测试.txt",
            directory: false,
            parent: None,
            created: None,
            modified: None,
        };
        assert_eq!(g.generate(source(), 0).unwrap(), "测试_008.txt");
        assert_eq!(g.generate(source(), 32).unwrap(), "测试_104.txt");
        assert_eq!(
            NumberWidth::Fixed(2).rewrite("{n}{name}-{n:auto}"),
            "{n:2}{name}-{n:2}"
        );
        assert_eq!(
            NumberWidth::Fixed(1).rewrite("x{n:4}{parent}"),
            "x{n}{parent}"
        );
    }
    #[test]
    fn template_handles_archives_hidden_names_and_directories() {
        let r = Rule {
            mode: Mode::Template,
            template: "{parent}_{name}_{n:3}".into(),
            start: 5,
            step: 2,
            ..Default::default()
        };
        assert_eq!(apply(r.clone(), "x.tar.gz", false), "旅行_x_007.tar.gz");
        assert_eq!(apply(r.clone(), ".env", false), "旅行_.env_007");
        assert_eq!(apply(r, "v1.0", true), "旅行_v1.0_007");
    }
    #[test]
    fn replacement_is_literal_unless_regex_enabled() {
        let mut r = Rule {
            find: "a.".into(),
            replacement: "$1".into(),
            ..Default::default()
        };
        assert_eq!(apply(r.clone(), "A.x.AX.png", false), "$1x.AX.png");
        r.regex = true;
        r.find = r"img_(\d+)".into();
        r.replacement = "照片_$1".into();
        assert_eq!(apply(r, "IMG_001.jpg", false), "照片_001.jpg");
    }
    #[test]
    fn cut_respects_graphemes() {
        assert_eq!(
            apply(
                Rule {
                    mode: Mode::Text,
                    cut_start: 1,
                    cut_end: 1,
                    ..Default::default()
                },
                "e\u{301}文末.txt",
                false
            ),
            "文.txt"
        );
    }
    #[test]
    fn invalid_rules_block_preview() {
        for mode in [Mode::Template, Mode::Replace, Mode::List] {
            assert!(
                Rule {
                    mode,
                    template: "{n:999999}".into(),
                    regex: true,
                    find: "(".into(),
                    ..Default::default()
                }
                .compile("a\nb", 1, SystemTime::now())
                .is_err()
            )
        }
    }
}
