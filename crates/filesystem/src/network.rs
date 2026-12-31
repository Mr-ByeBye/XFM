//! NAS 清单只保存用户明确添加的位置. 读回的结构不含可执行的文件路径
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use xfm_core::{Directory, Kind};
const LIMIT: u64 = 2 * 1024 * 1024;
const ROWS: usize = 4096;

pub type Row = (String, bool, Option<u64>, Option<SystemTime>);
pub struct Snapshot {
    pub saved: SystemTime,
    pub total: usize,
    pub rows: Vec<Row>,
}

fn file(root: &Path, path: &Path, create: bool) -> io::Result<PathBuf> {
    let dir = root.join("network");
    if create {
        match fs::create_dir(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || crate::blocked(&meta) || meta.is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // 与位置列表里的 Path 比较保持一致, 不访问远端来规范化路径
    let key_path: PathBuf = path.components().collect();
    let hash = Sha256::digest(key_path.as_os_str().as_encoded_bytes());
    let key = u128::from_le_bytes(
        hash[..16]
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidData)?,
    );
    Ok(dir.join(format!("{key:032x}.json")))
}

pub fn save(root: &Path, path: &Path, directory: &Directory) -> io::Result<()> {
    if directory.skipped != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let file = file(root, path, true)?;
    let mut rows = Vec::new();
    let mut total = 0;
    for e in directory
        .entries
        .iter()
        .filter(|e| e.path.parent() == Some(path) && !e.hidden)
    {
        total += 1;
        if rows.len() < ROWS {
            rows.push((
                e.name().to_string_lossy().into_owned(),
                e.kind == Kind::Directory,
                e.size,
                e.modified,
            ));
        }
    }
    let saved = SystemTime::now();
    let bytes = loop {
        let data = serde_json::to_vec(&(saved, total, &rows))?;
        if data.len() <= LIMIT as usize {
            break data;
        }
        rows.truncate(rows.len() / 2);
    };
    let mut temp =
        tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    temp.write_all(&bytes)?;
    temp.persist(&file).map_err(|e| e.error)?;
    Ok(())
}

pub fn load(root: &Path, path: &Path) -> io::Result<Snapshot> {
    let file = file(root, path, false)?;
    let meta = fs::symlink_metadata(&file)?;
    if !meta.is_file() || crate::blocked(&meta) || meta.is_symlink() || meta.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    let (saved, total, rows): (SystemTime, usize, Vec<Row>) = serde_json::from_slice(&bytes)?;
    if bytes.len() > LIMIT as usize || rows.len() > ROWS || rows.len() > total {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Snapshot { saved, total, rows })
}

pub fn forget(root: &Path, path: &Path) -> io::Result<()> {
    match file(root, path, false).and_then(fs::remove_file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_spelling_does_not_split_the_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = Path::new("share/资料");
        let other = Path::new("share/./资料/");
        assert_eq!(path, other);
        assert_eq!(
            file(root, path, true).unwrap(),
            file(root, other, false).unwrap()
        );
    }
    #[test]
    fn snapshots_are_separate_bounded_and_only_contain_visible_direct_children() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("资料");
        let mut entries = Vec::new();
        for i in 0..ROWS + 3 {
            let name = format!("文档 {i}.txt");
            entries.push(xfm_core::Entry {
                path: path.join(&name),
                kind: Kind::File,
                size: Some(42),
                modified: None,
                label: xfm_core::EntryLabel::custom(name.into(), None),
                hidden: i == 0,
                symlink: false,
                details: Default::default(),
            });
        }
        entries[1].path = path.join("nested").join(entries[1].name());
        let mut list = Directory {
            entries: entries.into(),
            skipped: 0,
        };
        save(root, &path, &list).unwrap();
        list.skipped = 1;
        assert!(save(root, &path, &list).is_err());
        let snapshot = load(root, &path).unwrap();
        assert_eq!((snapshot.rows.len(), snapshot.total), (ROWS, ROWS + 1));
        assert_eq!(snapshot.rows[0].0, "文档 2.txt");
        assert!(load(root, &path.join("other")).is_err());
        forget(root, &path).unwrap();
        assert!(load(root, &path).is_err());
    }
}
