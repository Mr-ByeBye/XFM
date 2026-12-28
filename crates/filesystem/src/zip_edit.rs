//! ZIP 修改计划共享原包的变更监视或完整摘要. 保存时按成员流式写入同目录临时文件
use crate::zip_format::MAX_ENTRIES;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{self, ErrorKind::*, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
mod folders;
mod job;
mod recovery;
pub use job::{Phase, Progress, Snapshot};
pub use recovery::{Recovery, interrupted};
mod metadata;
mod replace;
mod stream;
#[cfg(test)]
mod tests64;
fn digest(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
#[derive(Clone)]
pub struct Item {
    pub name: String,
    pub size: u64,
    pub packed: Option<u64>,
    original: Option<usize>,
    source: Source,
}
/// 当前计划相对于最后一次成功保存的净变化, 重命名和替换都沿用原成员身份.
#[derive(Debug, PartialEq, Eq)]
pub enum Change<'a> {
    Added(&'a str),
    Renamed(&'a str, &'a str),
    Replaced(&'a str, &'a str),
    Removed(&'a str),
}
#[derive(Clone)]
enum Source {
    Folder(std::sync::Arc<folders::FolderSource>),
    Existing(usize),
    Local(PathBuf, stream::Signature),
}
#[derive(Clone)]
pub struct Plan {
    path: PathBuf,
    baseline: stream::Baseline,
    pub items: Vec<Item>,
    original_names: std::sync::Arc<[String]>,
}
fn valid(name: &str) -> io::Result<()> {
    if name.is_empty() || name.len() > 4096 || name.contains(['\\', ':', '\0']) {
        return Err(InvalidInput.into());
    }
    for part in name.strip_suffix('/').unwrap_or(name).split('/') {
        if part.is_empty() || matches!(part, "." | "..") {
            return Err(InvalidInput.into());
        }
        crate::validate_component(part.as_ref())?;
    }
    Ok(())
}
fn check(items: &[Item]) -> io::Result<()> {
    check_added(items, &[])
}
fn check_added(items: &[Item], added: &[Item]) -> io::Result<()> {
    if items.len() + added.len() > MAX_ENTRIES {
        return Err(FileTooLarge.into());
    }
    let mut names = HashSet::new();
    let mut files = HashSet::new();
    let mut total = 0u64;
    for it in items.iter().chain(added) {
        valid(&it.name)?;
        total = total.checked_add(it.size).ok_or(FileTooLarge)?;
        let name = it.name.to_lowercase();
        if !names.insert(name.trim_end_matches('/').to_owned()) {
            return Err(AlreadyExists.into());
        }
        if !name.ends_with('/') {
            files.insert(name);
        }
    }
    for name in &names {
        for (i, _) in name.match_indices('/') {
            if files.contains(&name[..i]) {
                return Err(AlreadyExists.into());
            }
        }
    }
    Ok(())
}
impl Plan {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        Self::open_checked(path, &Progress::default())
    }
    pub fn open_checked(path: PathBuf, progress: &Progress) -> io::Result<Self> {
        let stop = &progress.stop;
        if !path.is_absolute()
            || path
                .extension()
                .is_none_or(|v| !v.eq_ignore_ascii_case("zip"))
        {
            return Err(Unsupported.into());
        }
        let (archive, baseline) = stream::Baseline::open(&path, stop, progress)?;
        Self::from_archive(path, baseline, archive)
    }
    fn from_archive(
        path: PathBuf,
        baseline: stream::Baseline,
        archive: metadata::Archive,
    ) -> io::Result<Self> {
        let mut items = Vec::with_capacity(archive.entries.len());
        for (i, e) in archive.entries.into_iter().enumerate() {
            items.push(Item {
                name: e.record.label(true)?,
                size: e.record.size,
                packed: Some(e.record.packed),
                original: Some(i),
                source: Source::Existing(i),
            });
        }
        check(&items)?;
        Ok(Self {
            path,
            baseline,
            original_names: items.iter().map(|i| i.name.clone()).collect(),
            items,
        })
    }
    // 一次拖入作为一个编辑步骤, 整批校验成功后才替换计划
    pub fn add_files(&mut self, folder: &str, paths: Vec<PathBuf>) -> io::Result<()> {
        self.add_checked(folder, paths, &Progress::default())
    }
    pub fn add_checked(
        &mut self,
        folder: &str,
        paths: Vec<PathBuf>,
        progress: &Progress,
    ) -> io::Result<()> {
        if paths.is_empty() || (!folder.is_empty() && !folder.ends_with('/')) {
            return Err(InvalidInput.into());
        }
        if self.items.len() + paths.len() > MAX_ENTRIES {
            return Err(FileTooLarge.into());
        }
        let mut next = Vec::with_capacity(paths.len());
        for path in paths {
            let name = format!(
                "{folder}{}",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(InvalidInput)?
            );
            let (size, id) = stream::import(&path, progress, &self.baseline)?;
            next.push(Item {
                name,
                size,
                packed: None,
                original: None,
                source: Source::Local(path, id),
            });
        }
        check_added(&self.items, &next)?;
        self.items.extend(next);
        Ok(())
    }
    pub fn change(
        &mut self,
        index: Option<usize>,
        name: String,
        local: Option<PathBuf>,
    ) -> io::Result<()> {
        self.change_checked(index, name, local, &Progress::default())
    }
    pub fn change_checked(
        &mut self,
        index: Option<usize>,
        name: String,
        local: Option<PathBuf>,
        progress: &Progress,
    ) -> io::Result<()> {
        let items = &self.items;
        let mut item = if let Some(path) = local {
            let (size, id) = stream::import(&path, progress, &self.baseline)?;
            Item {
                name: String::new(),
                size,
                packed: None,
                original: index.and_then(|i| items.get(i)?.original),
                source: Source::Local(path, id),
            }
        } else {
            index
                .and_then(|i| items.get(i).cloned())
                .ok_or(InvalidInput)?
        };
        if name.ends_with('/') != item.name.ends_with('/')
            || index.is_some_and(|i| items.get(i).is_none_or(|old| old.name.ends_with('/')))
        {
            return Err(Unsupported.into());
        }
        item.name = name;
        if let Some(i) = index {
            let old = std::mem::replace(&mut self.items[i], item);
            if let Err(err) = check(&self.items) {
                self.items[i] = old;
                return Err(err);
            }
        } else {
            check_added(&self.items, std::slice::from_ref(&item))?;
            self.items.push(item);
        }
        Ok(())
    }
    pub fn remove(&mut self, indices: &[usize]) -> io::Result<()> {
        if indices.is_empty()
            || indices
                .iter()
                .any(|i| self.items.get(*i).is_none_or(|v| v.name.ends_with('/')))
        {
            return Err(InvalidInput.into());
        }
        let mut indices = indices.to_owned();
        indices.sort_unstable();
        indices.dedup();
        let mut removed = indices.into_iter().peekable();
        let mut i = 0;
        self.items.retain(|_| {
            let keep = removed.next_if_eq(&i).is_none();
            i += 1;
            keep
        });
        Ok(())
    }

    #[cfg(test)]
    fn member(&self, i: usize, stop: &AtomicBool) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.stream_member(i, stop, &mut out)?;
        Ok(out)
    }
    pub fn changes(&self) -> Vec<Change<'_>> {
        let mut changes = Vec::new();
        let mut kept = vec![false; self.original_names.len()];
        for item in &self.items {
            let Some(id) = item.original else {
                changes.push(Change::Added(&item.name));
                continue;
            };
            kept[id] = true;
            let old = &self.original_names[id];
            if matches!(item.source, Source::Local(..)) {
                changes.push(Change::Replaced(old, &item.name));
            } else if *old != item.name {
                changes.push(Change::Renamed(old, &item.name));
            }
        }
        for (i, name) in self.original_names.iter().enumerate() {
            if !kept[i] {
                changes.push(Change::Removed(name));
            }
        }
        changes
    }

    pub fn local_sources(&self) -> impl Iterator<Item = &Path> {
        self.items.iter().filter_map(|it| match &it.source {
            Source::Local(path, _) => Some(path.as_path()),
            Source::Existing(_) | Source::Folder(_) => None,
        })
    }

    // 只为撤销计入每份计划独有的元数据, 不缓存文件内容.
    pub fn history_bytes(&self) -> usize {
        self.items.capacity() * std::mem::size_of::<Item>()
            + self
                .items
                .iter()
                .map(|it| it.name.capacity())
                .sum::<usize>()
            + self
                .items
                .iter()
                .map(|i| match &i.source {
                    Source::Folder(dir) => dir.cost(),
                    Source::Local(p, _) => p.as_os_str().len(),
                    Source::Existing(_) => 0,
                })
                .sum::<usize>()
    }

    pub fn save(&self, dest: &Path, stop: &AtomicBool) -> io::Result<PathBuf> {
        if dest == self.path {
            return Err(AlreadyExists.into());
        }
        self.write_verified(dest, stop).map(|_| dest.to_owned())
    }

    pub fn commit(&self, stop: &AtomicBool) -> io::Result<Self> {
        self.write_verified(&self.path, stop)
    }

    fn write_verified(&self, dest: &Path, stop: &AtomicBool) -> io::Result<Self> {
        check(&self.items)?;
        stream::save(self, dest, stop, &Progress::default(), None)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use async_zip::{
        Compression, ZipEntryBuilder,
        base::{read::mem::ZipFileReader, write::ZipFileWriter},
    };
    use futures_lite::{future::block_on, io::AsyncReadExt};
    // 使用独立的读取器检查生成的普通 ZIP
    fn reader(data: Vec<u8>) -> async_zip::error::Result<ZipFileReader> {
        block_on(ZipFileReader::new(data))
    }
    fn extract(zip: &ZipFileReader, i: usize) -> io::Result<Vec<u8>> {
        block_on(async {
            let mut stream = zip.reader_with_entry(i).await.map_err(|_| InvalidData)?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await?;
            assert_eq!(stream.compute_hash(), zip.file().entries()[i].crc32());
            Ok(bytes)
        })
    }
    // 旧编码主名称 + Info-ZIP Unicode Path, NTFS 时间仅在中央目录中出现
    pub(super) fn legacy_zip(timestamp: bool) -> Vec<u8> {
        let mut zip = ZipFileWriter::new(Vec::new());
        let name = async_zip::ZipString::new_with_alternative(
            "测试.docx".into(),
            b"\xb2\xe2\xca\xd4.docx".to_vec(),
        );
        let entry = ZipEntryBuilder::new(name, Compression::Deflate);
        block_on(zip.write_entry_whole(entry, b"document")).unwrap();
        let mut raw = block_on(zip.close()).unwrap();
        if timestamp {
            let end = raw.len() - 22;
            let central = u32::from_le_bytes(raw[end + 16..end + 20].try_into().unwrap()) as usize;
            let mut ntfs = vec![10, 0, 32, 0, 0, 0, 0, 0, 1, 0, 24, 0];
            ntfs.extend(1..=24);
            let start = central + 46 + b"\xb2\xe2\xca\xd4.docx".len();
            raw[central + 30..central + 32]
                .copy_from_slice(&((end - start + ntfs.len()) as u16).to_le_bytes());
            raw[end + 12..end + 16]
                .copy_from_slice(&((end - central + ntfs.len()) as u32).to_le_bytes());
            raw.splice(start..start, ntfs);
        }
        raw
    }

    #[test]
    fn unicode_path_renames_clear_only_the_old_name_field() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.zip");
        let stop = AtomicBool::new(false);
        for timestamp in [false, true] {
            let raw = legacy_zip(timestamp);
            fs::write(&path, &raw).unwrap();
            let mut plan = Plan::open(path.clone()).unwrap();
            assert_eq!(plan.items[0].name, "测试.docx");
            let new = dir.path().join("added.txt");
            fs::write(&new, b"added").unwrap();
            plan.add_files("", vec![new]).unwrap();
            let mut saved = plan.commit(&stop).unwrap();
            let zip = reader(fs::read(&path).unwrap()).unwrap();
            let name = zip.file().entries()[0].filename();
            assert_eq!(name.alternative(), Some(&b"\xb2\xe2\xca\xd4.docx"[..]));
            assert_eq!(name.as_bytes(), "测试.docx".as_bytes());
            saved.change(Some(0), "改名.docx".into(), None).unwrap();
            saved.commit(&stop).unwrap();
            let zip = reader(fs::read(&path).unwrap()).unwrap();
            let changed = &zip.file().entries()[0];
            assert_eq!(changed.filename().as_bytes(), "改名.docx".as_bytes());
            assert!(changed.filename().is_utf8_without_alternative());
            assert_eq!(changed.extra_fields().len(), usize::from(timestamp));
            assert_eq!(extract(&zip, 0).unwrap(), b"document");
            if timestamp {
                let times: Vec<_> = (1..=24).collect();
                assert!(zip.data().windows(24).any(|w| w == times));
            }
        }
    }

    #[test]
    fn unicode_path_rejects_invalid_crc_or_disagreeing_headers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.zip");
        let raw = legacy_zip(true);
        let at: Vec<_> = raw
            .windows(2)
            .enumerate()
            .filter_map(|(i, b)| (b == b"up").then_some(i))
            .collect();
        assert_eq!(at.len(), 2);
        for pos in [at[0] + 5, at[1] + 5, at[0] + 9, at[1] + 9, 30] {
            let mut corrupt = raw.clone();
            corrupt[pos] ^= 1;
            fs::write(&path, &corrupt).unwrap();
            assert!(Plan::open(path.clone()).is_err());
            assert_eq!(fs::read(&path).unwrap(), corrupt);
        }
    }

    #[test]
    fn retains_time_and_comments_and_rejects_unsupported_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.zip");
        let mut zip = ZipFileWriter::new(Vec::new());
        zip.comment("archive".into());
        let entry = ZipEntryBuilder::new("a".into(), Compression::Stored).comment("item".into());
        block_on(zip.write_entry_whole(entry, b"abc")).unwrap();
        let mut raw = block_on(zip.close()).unwrap();
        let central = raw.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let fields = [0x55, 0x54, 5, 0, 1, 0, 42, 16, 0];
        let end = raw.len() - 22 - 7;
        let length = u32::from_le_bytes(raw[end + 12..end + 16].try_into().unwrap());
        raw[end + 12..end + 16].copy_from_slice(&(length + fields.len() as u32).to_le_bytes());
        raw[central + 30..central + 32].copy_from_slice(&(fields.len() as u16).to_le_bytes());
        raw.splice(central + 47..central + 47, fields);
        fs::write(&path, &raw).unwrap();
        let mut plan = Plan::open(path.clone()).unwrap();
        plan.change(Some(0), "renamed".into(), None).unwrap();
        let copy = dir.path().join("out.zip");
        plan.save(&copy, &AtomicBool::new(false)).unwrap();
        let out = reader(fs::read(copy).unwrap()).unwrap();
        assert_eq!(out.file().comment().as_bytes(), b"archive");
        assert_eq!(out.file().entries()[0].comment().as_bytes(), b"item");
        assert!(out.data().windows(fields.len()).any(|w| w == fields));
        raw[central + 47] = 0xfe;
        fs::write(&path, &raw).unwrap();
        assert!(Plan::open(path.clone()).is_err());
        raw[central + 47] = 0x55;
        *raw.last_mut().unwrap() = 0xff;
        fs::write(&path, &raw).unwrap();
        assert!(Plan::open(path).is_err());
    }
    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn edits_stage_without_io_to_original_and_save_rechecks_all_sources() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("测试.zip");
        let add = d.path().join("add.txt");
        let zip = ZipFileWriter::new(Vec::new());
        let original = block_on(zip.close()).unwrap();
        fs::write(&p, &original).unwrap();
        fs::write(&add, b"content").unwrap();
        let stop = AtomicBool::new(false);
        let mut plan = Plan::open(p.clone()).unwrap();
        plan.add_files("", vec![add.clone()]).unwrap();
        plan.change(Some(0), "新.txt".into(), None).unwrap();
        assert_eq!(plan.changes(), [Change::Added("新.txt")]);
        assert_eq!(fs::read(&p).unwrap(), original);
        fs::write(&add, b"changed").unwrap();
        assert!(plan.commit(&stop).is_err());
        assert_eq!(fs::read(&p).unwrap(), original);
        fs::write(&add, b"content").unwrap();
        let mut one = plan.commit(&stop).unwrap();
        assert!(one.changes().is_empty());
        assert_eq!(one.member(0, &stop).unwrap(), b"content");
        assert!(plan.commit(&stop).is_err());
        one.change(Some(0), "b.txt".into(), None).unwrap();
        assert_eq!(one.changes(), [Change::Renamed("新.txt", "b.txt")]);
        one.change(Some(0), "新.txt".into(), None).unwrap();
        assert!(one.changes().is_empty());
        let undo = one.clone();
        one.remove(&[0]).unwrap();
        assert_eq!(one.changes(), [Change::Removed("新.txt")]);
        assert_eq!(undo.member(0, &stop).unwrap(), b"content");
        assert_eq!(Plan::open(p.clone()).unwrap().items.len(), 1);
        assert!(one.commit(&stop).unwrap().items.is_empty());
        assert!(Plan::open(p.clone()).unwrap().items.is_empty());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
        fs::write(&p, b"external change").unwrap();
        assert!(undo.commit(&stop).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"external change");
    }

    #[test]
    fn edits_verify_and_never_overwrite_a_copy() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("test.zip");
        let add = d.path().join("new.txt");
        let mut z = ZipFileWriter::new(Vec::new());
        for n in ["a.txt", "b.txt"] {
            block_on(
                z.write_entry_whole(ZipEntryBuilder::new(n.into(), Compression::Deflate), b"abc"),
            )
            .unwrap()
        }
        let old = block_on(z.close()).unwrap();
        fs::write(&p, &old).unwrap();
        fs::write(&add, b"new").unwrap();
        let mut plan = Plan::open(p.clone()).unwrap();
        assert!(plan.change(Some(0), "b.txt".into(), None).is_err());
        assert!(plan.change(Some(0), "../oops".into(), None).is_err());
        plan.change(Some(0), "a.txt".into(), Some(add.clone()))
            .unwrap();
        assert!(plan.remove(&[1, 4]).is_err());
        assert_eq!(plan.items.len(), 2);
        plan.remove(&[1]).unwrap();
        assert!(plan.changes().contains(&Change::Removed("b.txt")));
        assert_eq!(plan.member(0, &AtomicBool::new(false)).unwrap(), b"new");
        plan.change(Some(0), "dir/新.txt".into(), None).unwrap();
        plan.change(None, "b.txt".into(), Some(add.clone()))
            .unwrap();
        assert!(plan.changes().contains(&Change::Added("b.txt")));
        assert!(
            plan.add_files("folder/", vec![add.clone(), add.clone()])
                .is_err()
        );
        assert_eq!(plan.items.len(), 2);
        plan.add_files("folder/", vec![add.clone()]).unwrap();
        assert_eq!(plan.items[2].name, "folder/new.txt");
        let copy_dir = d.path().join("other");
        fs::create_dir(&copy_dir).unwrap();
        let dest = copy_dir.join("copy.zip");
        let stop = AtomicBool::new(true);
        assert!(plan.save(&dest, &stop).is_err());
        assert!(!dest.exists());
        stop.store(false, Ordering::Relaxed);
        plan.save(&dest, &stop).unwrap();
        assert!(plan.save(&dest, &stop).is_err());
        assert_eq!(fs::read(&p).unwrap(), old);
        let out = reader(fs::read(&dest).unwrap()).unwrap();
        assert_eq!(extract(&out, 0).unwrap(), b"new");
        assert_eq!(extract(&out, 1).unwrap(), b"new");
        assert_eq!(extract(&out, 2).unwrap(), b"new");
        #[cfg(windows)]
        {
            assert!(plan.save(&p, &stop).is_err());
            plan.commit(&stop).unwrap();
            let folders = fs::read_dir(d.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.is_dir())
                .collect::<Vec<_>>();
            assert_eq!(folders, [copy_dir]);
            assert_eq!(Plan::open(p.clone()).unwrap().items[0].name, "dir/新.txt");
        }
        fs::write(&add, b"other").unwrap();
        assert!(plan.save(&d.path().join("second.zip"), &stop).is_err());
    }
}
