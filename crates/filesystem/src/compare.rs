//! 比较不修改目录, 深度比较按需进入双方都有的真实子目录.
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use xfm_core::{Entry, Kind};
use xfm_platform::Platform;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Diff {
    Only,
    Newer,
    Older,
    Size,
    Type,
    Case,
    Content,
    Unknown,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Quick,
    Recursive,
    Hash,
}
type Marks = HashMap<PathBuf, Diff>;
struct Scan<'a> {
    platform: &'a dyn Platform,
    mode: Mode,
    cancel: &'a AtomicBool,
}
fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}
fn digest(e: &Entry, cancel: &AtomicBool) -> io::Result<[u8; 32]> {
    let before = fs::symlink_metadata(&e.path)?;
    if super::blocked(&before)
        || !before.is_file()
        || Some(before.len()) != e.size
        || before.modified().ok() != e.modified
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut f = fs::File::open(&e.path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    let mut size = 0;
    loop {
        check(cancel)?;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        size += n as u64
    }
    let after = f.metadata()?;
    if size != before.len() || after.modified()? != before.modified()? || after.len() != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(hash.finalize().into())
}
fn index<'a>(
    entries: &'a [Entry],
    cancel: &AtomicBool,
) -> io::Result<BTreeMap<String, Vec<&'a Entry>>> {
    let mut result = BTreeMap::<String, Vec<&Entry>>::new();
    for e in entries {
        check(cancel)?;
        result
            .entry(e.name().to_string_lossy().to_lowercase())
            .or_default()
            .push(e)
    }
    Ok(result)
}
impl Scan<'_> {
    fn pair(&self, a: &Entry, b: &Entry, depth: usize) -> io::Result<Option<Diff>> {
        if [a, b].iter().any(|e| {
            e.symlink
                || e.details.attributes().is_some_and(|v| v.link || v.offline)
                || matches!(e.kind, Kind::Other | Kind::Unknown)
        }) {
            return Ok(Some(Diff::Unknown));
        }
        if a.kind != b.kind {
            return Ok(Some(Diff::Type));
        }
        if a.kind == Kind::Directory {
            if self.mode != Mode::Quick {
                if depth >= 64 {
                    return Ok(Some(Diff::Unknown));
                }
                let open = |path: &Path| -> io::Result<_> {
                    if super::blocked(&fs::symlink_metadata(path)?) {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                    super::read_directory(self.platform, path, self.cancel, |_| {})
                };
                let l = open(&a.path)?;
                let r = open(&b.path)?;
                if l.skipped + r.skipped > 0 {
                    return Ok(Some(Diff::Unknown));
                }
                let diff = self.scan(&l.entries, &r.entries, depth + 1)?;
                if diff.values().any(|v| *v == Diff::Unknown) {
                    return Ok(Some(Diff::Unknown));
                }
                if !diff.is_empty() {
                    return Ok(Some(Diff::Content));
                }
            }
        } else {
            if a.size.is_none() || b.size.is_none() {
                return Ok(Some(Diff::Unknown));
            }
            if a.size != b.size {
                return Ok(Some(Diff::Size));
            }
            if self.mode == Mode::Hash {
                if digest(a, self.cancel)? != digest(b, self.cancel)? {
                    return Ok(Some(Diff::Content));
                }
            } else if let (Some(x), Some(y)) = (a.modified, b.modified) {
                if x.duration_since(y)
                    .or_else(|_| y.duration_since(x))
                    .is_ok_and(|d| d > std::time::Duration::from_secs(2))
                {
                    return Ok(Some(if x > y { Diff::Newer } else { Diff::Older }));
                }
            } else {
                return Ok(Some(Diff::Unknown));
            }
        }
        Ok((a.name() != b.name()).then_some(Diff::Case))
    }
    fn scan(&self, l: &[Entry], r: &[Entry], depth: usize) -> io::Result<Marks> {
        let mut marks = Marks::new();
        let left = index(l, self.cancel)?;
        let mut right = index(r, self.cancel)?;
        for (key, group) in left {
            check(self.cancel)?;
            let other = right.remove(&key).unwrap_or_default();
            if let ([a], [b]) = (group.as_slice(), other.as_slice()) {
                if let Some(kind) = self.pair(a, b, depth).unwrap_or(Some(Diff::Unknown)) {
                    marks.insert(a.path.clone(), kind);
                    marks.insert(
                        b.path.clone(),
                        match kind {
                            Diff::Newer => Diff::Older,
                            Diff::Older => Diff::Newer,
                            k => k,
                        },
                    );
                }
            } else {
                let why = if other.is_empty() {
                    Diff::Only
                } else {
                    Diff::Unknown
                };
                for e in group.into_iter().chain(other) {
                    marks.insert(e.path.clone(), why);
                }
            }
        }
        for e in right.into_values().flatten() {
            marks.insert(e.path.clone(), Diff::Only);
        }
        check(self.cancel)?;
        Ok(marks)
    }
}
pub fn compare(
    platform: &dyn Platform,
    l: &[Entry],
    r: &[Entry],
    mode: Mode,
    cancel: &AtomicBool,
) -> io::Result<Marks> {
    Scan {
        platform,
        mode,
        cancel,
    }
    .scan(l, r, 0)
}
