//! 共享阅读会话. 格式适配器提供章节, 界面不接触格式或归档
mod progress;
use crate::document::Document;
pub use progress::{Position, Progress};
use sha2::{Digest, Sha256};
use std::{io, path::Path, time::SystemTime};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::tr;
pub use xfmbook::reading::{Index, Item, Source, Target};
pub type Chapter = xfmbook::reading::Chapter<Document>;
pub struct Opened {
    pub book: Arc<Publication>,
    pub chapter: Chapter,
    pub progress: Progress,
}
pub struct Publication {
    pub index: Index,
    pub(crate) source: Box<dyn Source<Document>>,
    pub(crate) store: Option<PathBuf>,
}
impl Publication {
    pub(crate) fn open(
        mut self,
        path: &Path,
        root: Option<&Path>,
        stamp: (u64, Option<SystemTime>),
        first: usize,
        stop: &dyn Fn() -> bool,
    ) -> io::Result<Opened> {
        self.store = root.map(|r| {
            let mut hash = Sha256::new();
            hash.update(path.as_os_str().as_encoded_bytes());
            hash.update(format!("{stamp:?}"));
            r.join("reading").join(format!(
                "{}.json",
                hash.finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ))
        });
        let book = Arc::new(self);
        let progress = book.load(first);
        if stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let chapter = book.read(progress.at.index);
        Ok(Opened {
            book,
            chapter,
            progress,
        })
    }

    pub fn cancel(&self) {
        self.source.cancel()
    }
    pub fn read(&self, index: usize) -> Chapter {
        if let Some(c) = self.source.chapter(index, true) {
            return c;
        }
        let msg = tr("本章无法读取, 可跳到其他章节");
        Chapter {
            doc: Document::structured(msg.into(), String::new(), Default::default()),
            anchors: Default::default(),
            links: vec![],
            warning: Some(msg),
        }
    }
    pub fn search(&self, query: &str, stop: &AtomicBool) -> (Vec<(Position, String)>, usize) {
        let mut hits = vec![];
        let mut skipped = 0;
        let Ok(re) = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
        else {
            return (hits, skipped);
        };
        if query.is_empty() {
            return (hits, skipped);
        }
        for index in 0..self.index.count {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Some(chapter) = self.source.chapter(index, false) else {
                skipped += 1;
                continue;
            };
            let text = &chapter.doc.text(false).body;
            for m in re.find_iter(text) {
                let from = text.ceil_char_boundary(m.start().saturating_sub(32));
                let end = text.floor_char_boundary((m.end() + 70).min(text.len()));
                hits.push((
                    Position {
                        index,
                        offset: m.start(),
                    },
                    format!(
                        "{}  {}",
                        index + 1,
                        text[from..end].replace(['\n', '\t'], " ")
                    ),
                ));
                if hits.len() == 1000 {
                    return (hits, skipped);
                }
            }
        }
        (hits, skipped)
    }
}
