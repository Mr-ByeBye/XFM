//! EPUB 只读会话. 所有归档访问和正文解析均在后台完成
mod layout;
use crate::document::Document;
use crate::reading::*;
use std::{
    collections::HashMap,
    fs::File,
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use xfm_core::tr;
use xfmbook::{Epub, package::Package};

struct EpubSource {
    epub: Epub,
    file: File,
    stamp: (u64, Option<SystemTime>),
    cancel: Arc<AtomicBool>,
    resources: HashMap<String, usize>,
    spine: HashMap<String, usize>,
    cover: Option<usize>,
}
fn decoded(s: &str) -> Option<String> {
    if s.len() > 4096 {
        return None;
    }
    let path = percent_encoding::percent_decode_str(s).decode_utf8().ok()?;
    (!path.chars().any(char::is_control)).then(|| path.into_owned())
}
fn resolve(base: &str, href: &str) -> Option<(String, String)> {
    let (path, id) = href.split_once('#').unwrap_or((href, ""));
    let path = decoded(path)?;
    let path = if path.is_empty() {
        base.to_owned()
    } else {
        crate::package::internal(base, &path)?
    };
    Some((path, decoded(id)?))
}
fn stamp(file: &File) -> io::Result<(u64, Option<SystemTime>)> {
    let m = file.metadata()?;
    Ok((m.len(), m.modified().ok()))
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
pub(crate) fn open(
    file: File,
    path: &Path,
    root: Option<&Path>,
    stop: &dyn Fn() -> bool,
) -> io::Result<Opened> {
    let stamp = stamp(&file)?;
    let cancel = Arc::<AtomicBool>::default();
    let epub = Epub::from_source(Package::from_file(file.try_clone()?, cancel.clone())?)
        .map_err(|_| invalid())?;
    let count = epub.spine().len();
    if count == 0 || count > 20_000 || epub.manifest().len() > 20_000 || stop() {
        return Err(invalid());
    }
    let name = |s: &str| decoded(s.trim_start_matches('/'));
    let mut resources = HashMap::new();
    for e in epub.manifest().iter() {
        if let Some(path) = name(e.href().as_str()) {
            resources.insert(path, e.index());
        }
    }
    let mut spine = HashMap::new();
    let mut first = None;
    let mut fallback = Vec::new();
    for index in 0..count {
        let item = epub.spine().get(index).ok_or_else(invalid)?;
        let mut label = (index + 1).to_string();
        if let Some(e) = item.manifest_entry()
            && let Some(path) = name(e.href().as_str())
        {
            let leaf = path.rsplit('/').next().unwrap_or_default();
            label = format!(
                "{}  {}",
                index + 1,
                leaf.chars().take(120).collect::<String>()
            );
            let lower = leaf.to_ascii_lowercase();
            if item.is_linear()
                && !lower.contains("cover")
                && !matches!(
                    lower.as_str(),
                    "nav.xhtml" | "toc.xhtml" | "titlepage.xhtml"
                )
            {
                first.get_or_insert(index);
            }
            spine.entry(path).or_insert(index);
        }
        fallback.push(Item {
            label,
            depth: 0,
            target: Some(Target {
                index,
                ..Default::default()
            }),
        });
    }
    let mut toc = Vec::new();
    if let Some(nav) = epub.toc().contents() {
        for e in nav.flatten().filter(|e| !e.is_root()).take(20000) {
            let target = e.href().and_then(|h| {
                let (p, fragment) = resolve("", h.as_str())?;
                Some(Target {
                    index: *spine.get(&p)?,
                    fragment,
                })
            });
            toc.push(Item {
                depth: e.depth().saturating_sub(1),
                label: e.label().trim().chars().take(256).collect(),
                target,
            });
        }
    }
    if !toc.iter().any(|e| e.target.is_some()) {
        toc = fallback
    }
    let cover = epub.manifest().cover_image().map(|e| e.index());
    if cover.is_some() {
        toc.insert(
            0,
            Item {
                depth: 0,
                label: tr("封面").into(),
                target: Some(Target {
                    index: count,
                    ..Default::default()
                }),
            },
        );
    }
    let title = epub
        .metadata()
        .title()
        .map(|t| t.value().trim())
        .filter(|v| !v.is_empty())
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or_default()
        .chars()
        .take(256)
        .collect();
    let authors = epub
        .metadata()
        .creators()
        .take(3)
        .map(|a| a.value().chars().take(80).collect())
        .collect();
    let book = Publication {
        source: Box::new(EpubSource {
            epub,
            file,
            stamp,
            cancel,
            resources,
            spine,
            cover,
        }),
        index: Index {
            title,
            authors,
            toc,
            count,
            cover: cover.map(|_| count),
        },
        store: None,
    };
    book.open(path, root, stamp, first.unwrap_or(0), stop)
}
impl EpubSource {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn valid(&self) -> bool {
        !self.stopped() && stamp(&self.file).ok() == Some(self.stamp)
    }
}
impl Source<Document> for EpubSource {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed)
    }
    fn chapter(&self, index: usize, images: bool) -> Option<Chapter> {
        if !self.valid() {
            return None;
        }
        let result = self.layout(index, images)?;
        self.valid().then_some(result)
    }
}

#[cfg(test)]
mod tests;
