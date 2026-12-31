use super::*;
use regex::{Regex, RegexBuilder};

enum Pattern {
    Regular(Regex),
    Wildcard(Vec<String>),
}
impl Pattern {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Regular(r) => r.is_match(name),
            Self::Wildcard(tokens) => {
                let name = name.to_lowercase();
                tokens.iter().any(|t| wildcard(&name, t))
            }
        }
    }
}
fn wildcard(mut text: &str, mut pattern: &str) -> bool {
    if !pattern.contains(['*', '?']) {
        return text.contains(pattern);
    }
    let mut star = None;
    while let Some(c) = text.chars().next() {
        if let Some(tail) = pattern.strip_prefix('*') {
            pattern = tail;
            star = Some((text, pattern));
        } else if let Some(rest) = pattern
            .strip_prefix('?')
            .or_else(|| pattern.strip_prefix(c))
        {
            text = &text[c.len_utf8()..];
            pattern = rest;
        } else if let Some((start, p)) = star
            && let Some(c) = start.chars().next()
        {
            text = &start[c.len_utf8()..];
            pattern = p;
            star = Some((text, p));
        } else {
            return false;
        }
    }
    pattern.trim_matches('*').is_empty()
}

pub struct FolderFilter {
    patterns: [Option<Pattern>; 4],
    attributes: [u16; 4],
}
impl FolderOptions {
    pub fn exclude_dirs(&self) -> &str {
        self.exclude_dirs.as_deref().unwrap_or(&self.exclude)
    }
    pub fn has_filters(&self) -> bool {
        [
            &self.include,
            &self.exclude,
            &self.include_dirs,
            self.exclude_dirs(),
        ]
        .iter()
        .any(|s| !s.trim().is_empty())
            || self.attributes.iter().any(|&m| m != 0)
    }
    // 每次目录排序只编译一次, 错误返回对应输入框的编号
    pub fn compile_filters(&self) -> Result<FolderFilter, usize> {
        let mut patterns = [None, None, None, None];
        for (i, s) in [
            &self.include,
            &self.exclude,
            &self.include_dirs,
            self.exclude_dirs(),
        ]
        .into_iter()
        .enumerate()
        {
            if s.trim().is_empty() {
                continue;
            }
            patterns[i] = Some(if self.regex[i] {
                Pattern::Regular(
                    RegexBuilder::new(s)
                        .size_limit(2 << 20)
                        .dfa_size_limit(1 << 20)
                        .build()
                        .map_err(|_| i)?,
                )
            } else {
                Pattern::Wildcard(
                    s.split([',', ';', '\n'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_lowercase)
                        .collect(),
                )
            });
        }
        Ok(FolderFilter {
            patterns,
            attributes: self.attributes,
        })
    }
    pub fn accepts(&self, e: &Entry) -> bool {
        self.compile_filters().is_ok_and(|f| f.accepts(e))
    }
}
impl FolderFilter {
    pub fn accepts(&self, e: &Entry) -> bool {
        let show = if e.kind == Kind::Directory { 2 } else { 0 };
        let name = e.name().to_string_lossy();
        let matches = |i: usize, empty: bool| {
            let mask = self.attributes[i];
            if mask == 0 && self.patterns[i].is_none() {
                return empty;
            }
            if mask != 0 {
                let a = e.details.attributes().unwrap_or_default();
                let flags = [
                    a.readonly,
                    a.hidden || e.hidden,
                    a.system,
                    a.archive,
                    a.compressed,
                    a.encrypted,
                    a.link || e.symlink,
                    a.offline,
                ];
                if !flags
                    .iter()
                    .enumerate()
                    .any(|(bit, &flag)| flag && mask & (1 << bit) != 0)
                {
                    return false;
                }
            }
            self.patterns[i].as_ref().is_none_or(|s| s.matches(&name))
        };
        matches(show, true) && !matches(show + 1, false)
    }
}
