//! 仅比较普通本地文件的主数据流, 不跟随链接. 每个文件标识只保留一个路径
use crate::preview::local_text;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use xfm_platform::{FileStamp, ObjectKind, Platform, PreviewAccess};

const LIMIT: usize = 250_000;
#[derive(Debug, Default)]
pub struct Results {
    pub groups: Vec<Group>,
    pub files: usize,
    pub skipped: usize,
    pub limited: bool,
}
#[derive(Debug)]
pub struct Group {
    pub bytes: u64,
    pub paths: Vec<(PathBuf, bool)>,
}
impl Group {
    pub fn repeated(&self) -> u64 {
        self.bytes
            .saturating_mul(self.paths.len().saturating_sub(1) as u64)
    }
}
struct Item {
    hidden: bool,
    path: PathBuf,
    stamp: FileStamp,
}
struct Scan<'a> {
    platform: &'a dyn Platform,
    stop: &'a AtomicBool,
}
impl Scan<'_> {
    fn running(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }
    fn open(&self, item: &Item) -> io::Result<File> {
        let (f, stamp) = local_text(self.platform, &item.path)?;
        if stamp != item.stamp {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(f)
    }
    fn valid(&self, f: &File, item: &Item) -> io::Result<()> {
        let ops = self.platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
        if ops.inspect_open_file(f)?.stamp != item.stamp
            || ops.inspect(&item.path)?.stamp != item.stamp
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
    fn digest(&self, item: &Item, buf: &mut [u8]) -> io::Result<[u8; 32]> {
        let mut f = self.open(item)?;
        let mut hash = blake3::Hasher::new();
        let mut left = item.stamp.bytes;
        while left > 0 {
            self.running()?;
            let n = left.min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..n])?;
            hash.update(&buf[..n]);
            left -= n as u64;
        }
        self.valid(&f, item)?;
        Ok(*hash.finalize().as_bytes())
    }
    fn equal(&self, a: &Item, b: &Item, buf: &mut [u8]) -> io::Result<bool> {
        let mut fa = self.open(a)?;
        let mut fb = self.open(b)?;
        let (l, r) = buf.split_at_mut(buf.len() / 2);
        let mut left = a.stamp.bytes;
        while left > 0 {
            self.running()?;
            let n = left.min(l.len() as u64) as usize;
            fa.read_exact(&mut l[..n])?;
            fb.read_exact(&mut r[..n])?;
            if l[..n] != r[..n] {
                return Ok(false);
            }
            left -= n as u64;
        }
        self.valid(&fa, a)?;
        self.valid(&fb, b)?;
        Ok(true)
    }
}
pub fn search(
    platform: &dyn Platform,
    roots: &[PathBuf],
    stop: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> io::Result<Results> {
    let scan = Scan { platform, stop };
    let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    let mut results = Results::default();
    let mut seen = HashSet::new();
    let mut stack = roots.iter().cloned().map(|p| (p, true)).collect::<Vec<_>>();
    let mut sizes = BTreeMap::<u64, Vec<Item>>::new();
    let mut visited = 0usize;
    while let Some((path, root)) = stack.pop() {
        scan.running()?;
        visited += 1;
        if visited.is_multiple_of(256) {
            progress(results.files, 0);
        }
        if visited > LIMIT {
            results.limited = true;
            break;
        }
        if !path.is_absolute() || (root && !safe_root(platform, &path)) {
            results.skipped += 1;
            continue;
        }
        let Ok(file) = ops.inspect(&path) else {
            results.skipped += 1;
            continue;
        };
        let stamp = file.stamp;
        if !platform.preview_attributes_allowed(stamp.attributes) || !seen.insert(stamp.id) {
            results.skipped += 1;
            continue;
        }
        match stamp.kind {
            ObjectKind::Directory
                if platform.preview_summary_access(&path) == PreviewAccess::Local =>
            {
                let Ok(dir) = std::fs::read_dir(&path) else {
                    results.skipped += 1;
                    continue;
                };
                for row in dir {
                    scan.running()?;
                    if visited + stack.len() >= LIMIT {
                        results.limited = true;
                        break;
                    }
                    match row {
                        Ok(entry) => stack.push((entry.path(), false)),
                        Err(_) => results.skipped += 1,
                    }
                }
            }
            ObjectKind::File if !root => {
                sizes.entry(stamp.bytes).or_default().push(Item {
                    hidden: platform.is_hidden(&path, Some(&file.metadata)),
                    path,
                    stamp,
                });
                results.files += 1;
            }
            _ => results.skipped += 1,
        }
    }
    let mut buf = vec![0; 256 * 1024];
    let mut checked = 0;
    for (bytes, items) in sizes.into_iter().filter(|(_, v)| v.len() > 1) {
        let mut hashes = BTreeMap::<[u8; 32], Vec<Item>>::new();
        for item in items {
            scan.running()?;
            checked += 1;
            progress(results.files, checked);
            match scan.digest(&item, &mut buf) {
                Ok(key) => hashes.entry(key).or_default().push(item),
                Err(_) => results.skipped += 1,
            }
        }
        for group in hashes.into_values().filter(|v| v.len() > 1) {
            let mut paths = Vec::new();
            let first = &group[0];
            for item in &group[1..] {
                scan.running()?;
                match scan.equal(first, item, &mut buf) {
                    Ok(true) => paths.push((item.path.clone(), item.hidden)),
                    _ => results.skipped += 1,
                }
            }
            if !paths.is_empty() {
                paths.push((first.path.clone(), first.hidden));
                paths.sort();
                results.groups.push(Group { bytes, paths });
            }
        }
    }
    scan.running()?;
    results
        .groups
        .sort_by_key(|g| std::cmp::Reverse(g.repeated()));
    Ok(results)
}
fn safe_root(platform: &dyn Platform, path: &Path) -> bool {
    !path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        && platform.preview_summary_access(path) == PreviewAccess::Local
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn nested_roots_content_hardlinks_and_cancellation() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("two");
        fs::create_dir(&nested).unwrap();
        let file = root.path().join("a.txt");
        fs::write(&file, "abcd").unwrap();
        fs::write(nested.join("other.bin"), "abcd").unwrap();
        fs::write(root.path().join("diff.txt"), "abce").unwrap();
        fs::hard_link(&file, root.path().join("hard.txt")).unwrap();
        let roots = [root.path().to_owned(), nested];
        let stop = AtomicBool::new(false);
        let results = search(&xfm_platform_windows::Windows, &roots, &stop, |_, _| {}).unwrap();
        assert_eq!(results.groups.len(), 1);
        assert_eq!(results.files, 3);
        assert_eq!(results.groups[0].repeated(), 4);
        assert_eq!(results.groups[0].paths.len(), 2);
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            search(&xfm_platform_windows::Windows, &roots, &stop, |_, _| {})
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }
}
