//! Public build: scan only an explicitly selected folder or an existing listing.
//! No disk-wide index, background service or persistent search state.
mod form;
use regex::{Regex, RegexBuilder};
use std::{
    io,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use xfm_core::{Directory, Entry, Kind};
use xfm_platform::Platform;

pub const LIMIT: usize = 10_000;
pub enum Source {
    List(Directory),
    Folder(PathBuf),
    Tree(PathBuf),
    Local,
}
pub type Tags = std::collections::BTreeMap<PathBuf, std::sync::Arc<[String]>>;
pub struct Request {
    pub tags: Option<Tags>,
    pub source: Source,
    pub text: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub exact: bool,
    pub hidden: bool,
}
pub fn special(q: &str) -> bool {
    q.starts_with("content:")
}
type ReadContent<'a> = dyn Fn(&Entry, &str, bool) -> Option<bool> + 'a;
pub fn run(
    platform: &dyn Platform,
    q: Request,
    stop: &AtomicBool,
    preview: impl FnMut(&[Entry]),
) -> io::Result<Directory> {
    scan(platform, q, stop, preview, None, None)
}
pub fn search_content(
    platform: &dyn Platform,
    q: Request,
    stop: &AtomicBool,
    preview: impl FnMut(&[Entry]),
    content: &ReadContent<'_>,
) -> io::Result<Directory> {
    search_filtered(platform, None, q, stop, preview, content)
}
pub fn search_filtered(
    platform: &dyn Platform,
    criteria: Option<&xfm_core::SearchCriteria>,
    mut q: Request,
    stop: &AtomicBool,
    preview: impl FnMut(&[Entry]),
    content: &ReadContent<'_>,
) -> io::Result<Directory> {
    if let Some(c) = criteria {
        q.text = c.name.clone();
        q.regex = c.regex;
        q.exact = c.exact && !c.name.is_empty();
        q.case_sensitive = c.sensitive;
        q.hidden = c.hidden;
    }
    scan(
        platform,
        q,
        stop,
        preview,
        criteria
            .is_none_or(|c| !c.content.is_empty())
            .then_some(content),
        criteria,
    )
}
fn matcher(q: &Request) -> io::Result<Regex> {
    let mut pattern = if q.regex {
        q.text.clone()
    } else {
        regex::escape(&q.text)
            .replace(r"\*", ".*")
            .replace(r"\?", ".")
    };
    if q.exact {
        pattern = format!("^(?:{pattern})$");
    }
    RegexBuilder::new(&pattern)
        .case_insensitive(!q.case_sensitive)
        .build()
        .map_err(io::Error::other)
}
fn scan(
    platform: &dyn Platform,
    q: Request,
    stop: &AtomicBool,
    mut preview: impl FnMut(&[Entry]),
    content: Option<&ReadContent<'_>>,
    criteria: Option<&xfm_core::SearchCriteria>,
) -> io::Result<Directory> {
    let names = matcher(&q)?;
    let filter = criteria.map(form::Filter::new).transpose()?;
    let label = q
        .text
        .trim()
        .strip_prefix("tag:")
        .map(|text| text.trim().trim_matches('"'));
    let query = q
        .text
        .strip_prefix("content:")
        .unwrap_or("")
        .trim_matches('"');
    let query = criteria.map_or(query, |c| &c.content);
    let recursive = matches!(q.source, Source::Tree(_));
    let mut pending = Vec::new();
    let mut listing = match q.source {
        Source::List(d) => Some(d),
        Source::Folder(dir) | Source::Tree(dir) => {
            pending.push(dir);
            None
        }
        Source::Local => return Err(io::Error::other(xfm_core::tr("当前构建仅支持目录搜索"))),
    };
    let mut hits = Vec::new();
    let mut skipped = 0;
    let mut seen = std::collections::HashSet::new();
    let boundaries = if recursive {
        platform.search_boundaries()?
    } else {
        Default::default()
    };
    'folders: loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let dir = if let Some(d) = listing.take() {
            d
        } else {
            let Some(p) = pending.pop() else { break };
            if !seen.insert(p.clone()) {
                continue;
            }
            if content.is_some() && platform.search_volume(&p).is_none() {
                return Err(io::Error::other(xfm_core::tr("内容搜索请先选择本地目录")));
            }
            match crate::read_directory(platform, &p, stop, |_| {}) {
                Ok(d) => d,
                Err(e) if seen.len() == 1 || e.kind() == io::ErrorKind::Interrupted => {
                    return Err(e);
                }
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            }
        };
        skipped += dir.skipped;
        for entry in dir.entries.iter() {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if !q.hidden && entry.hidden {
                continue;
            }
            if recursive
                && entry.kind == Kind::Directory
                && !entry.symlink
                && !boundaries.contains(&entry.path)
                && std::fs::symlink_metadata(&entry.path)
                    .is_ok_and(|m| m.is_dir() && !crate::blocked(&m))
            {
                pending.push(entry.path.clone())
            }
            if let Some(f) = &filter
                && (!names.is_match(&entry.name().to_string_lossy())
                    || !f.matches(entry, q.tags.as_ref()))
            {
                continue;
            }
            let matched = if filter.is_none()
                && let (Some(tags), Some(label)) = (&q.tags, label)
            {
                tags.get(&entry.path).is_some_and(|values| {
                    values.iter().any(|t| {
                        if q.case_sensitive {
                            t == label
                        } else {
                            t.eq_ignore_ascii_case(label)
                        }
                    })
                })
            } else if let Some(read) = content {
                entry.kind == Kind::File
                    && !entry.symlink
                    && platform.search_volume(&entry.path).is_some()
                    && !query.is_empty()
                    && read(entry, query, q.case_sensitive) == Some(true)
            } else {
                filter.is_some() || names.is_match(&entry.name().to_string_lossy())
            };
            if matched {
                hits.push(entry.clone());
                if matches!(hits.len(), 1 | 128 | 1024) {
                    preview(&hits)
                }
                if hits.len() >= LIMIT {
                    break 'folders;
                }
            }
        }
    }
    Ok(Directory {
        entries: hits.into(),
        skipped,
    })
}
