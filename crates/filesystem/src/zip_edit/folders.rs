//! 拖入目录时先生成完整候选列表, 任何冲突, 取消或读取失败都不改变原计划
use super::*;
use xfm_platform::{ObjectKind, Platform, PreviewAccess};
pub(super) struct FolderSource {
    path: PathBuf,
    id: xfm_platform::FileId,
    pub(super) modified: std::time::SystemTime,
    children: Vec<std::ffi::OsString>,
}
impl FolderSource {
    pub(super) fn cost(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.path.as_os_str().len()
            + self
                .children
                .iter()
                .map(|s| std::mem::size_of_val(s) + s.capacity())
                .sum::<usize>()
    }
    fn verify(&self, stop: &AtomicBool) -> io::Result<()> {
        let mismatch =
            || io::Error::new(InvalidData, xfm_core::tr("源目录已变化, 请重新添加文件夹"));
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            };
            options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0);
        }
        let file = options.open(&self.path)?;
        let meta = file.metadata()?;
        if !meta.is_dir()
            || crate::blocked(&meta)
            || meta.modified()? != self.modified
            || stream::identity(&file)? != ((u128::from(self.id.0) << 64) | u128::from(self.id.1))
        {
            return Err(mismatch());
        }
        let mut names = Vec::with_capacity(self.children.len());
        for entry in fs::read_dir(&self.path)? {
            if stop.load(Ordering::Relaxed) {
                return Err(Interrupted.into());
            }
            if names.len() >= self.children.len() {
                return Err(mismatch());
            }
            names.push(entry?.file_name());
        }
        names.sort_unstable();
        if names != self.children || file.metadata()?.modified()? != self.modified {
            return Err(mismatch());
        }
        Ok(())
    }
}
pub(super) fn verify_directories(items: &[Item], stop: &AtomicBool) -> io::Result<()> {
    for item in items.iter().rev() {
        if stop.load(Ordering::Relaxed) {
            return Err(Interrupted.into());
        }
        if let Source::Folder(dir) = &item.source {
            dir.verify(stop)?;
        }
    }
    Ok(())
}
impl Plan {
    pub fn import_local(
        &mut self,
        platform: &dyn Platform,
        folder: &str,
        paths: Vec<PathBuf>,
        progress: &Progress,
    ) -> io::Result<()> {
        const MAX_IMPORT: usize = 10_000;
        if paths.is_empty() || (!folder.is_empty() && !folder.ends_with('/')) {
            return Err(InvalidInput.into());
        }
        if paths.len() > MAX_IMPORT {
            return Err(FileTooLarge.into());
        }
        let ops = platform.file_ops().ok_or(Unsupported)?;
        let mut next = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = paths
            .into_iter()
            .rev()
            .map(|p| (p, folder.to_owned(), 0usize))
            .collect::<Vec<_>>();
        let archive = ops.inspect(&self.path)?.stamp;
        let mut name_bytes = 0usize;
        while let Some((path, prefix, depth)) = pending.pop() {
            if progress.snapshot().cancelled {
                return Err(Interrupted.into());
            }
            if depth > 128
                || self.items.len() + next.len() >= MAX_ENTRIES
                || next.len() >= MAX_IMPORT
            {
                return Err(FileTooLarge.into());
            }
            if !path.is_absolute() || platform.preview_summary_access(&path) != PreviewAccess::Local
            {
                return Err(Unsupported.into());
            }
            let item = ops.inspect(&path)?;
            let stamp = item.stamp;
            if !platform.preview_attributes_allowed(stamp.attributes) || stamp.id == archive.id {
                return Err(InvalidInput.into());
            }
            let mut name = format!(
                "{prefix}{}",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .ok_or(InvalidInput)?
            );
            valid(&name)?;
            name_bytes += name.len();
            if name_bytes > 16 * 1024 * 1024 {
                return Err(FileTooLarge.into());
            }
            let (size, source) = match stamp.kind {
                ObjectKind::Directory => {
                    if !seen.insert(stamp.id) {
                        return Err(InvalidInput.into());
                    }
                    name.push('/');
                    let mut children = Vec::new();
                    for child in fs::read_dir(&path)? {
                        if progress.snapshot().cancelled {
                            return Err(Interrupted.into());
                        }
                        if next.len() + pending.len() + children.len() + 1 >= MAX_IMPORT {
                            return Err(FileTooLarge.into());
                        }
                        children.push(child?.path());
                    }
                    children.sort();
                    let mut entries = children
                        .iter()
                        .map(|p| {
                            p.file_name()
                                .map(std::ffi::OsStr::to_owned)
                                .ok_or(InvalidInput)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    entries.sort_unstable();
                    pending.extend(
                        children
                            .into_iter()
                            .rev()
                            .map(|p| (p, name.clone(), depth + 1)),
                    );
                    (
                        0,
                        Source::Folder(std::sync::Arc::new(FolderSource {
                            path: path.clone(),
                            id: stamp.id,
                            modified: item.metadata.modified()?,
                            children: entries,
                        })),
                    )
                }
                ObjectKind::File => {
                    let (len, id) = stream::import(&path, progress, &self.baseline)?;
                    (len, Source::Local(path.clone(), id))
                }
                _ => return Err(Unsupported.into()),
            };
            if ops.inspect(&path)?.stamp != stamp {
                return Err(InvalidData.into());
            }
            next.push(Item {
                name,
                size,
                packed: None,
                original: None,
                source,
            });
        }
        check_added(&self.items, &next)?;
        verify_directories(&next, &progress.stop)?;
        self.items.extend(next);
        Ok(())
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use xfm_platform_windows::Windows;
    #[test]
    fn changed_folder_and_archive_as_replacement_never_publish() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("archive.zip");
        let mut empty = [0u8; 22];
        empty[..4].copy_from_slice(b"PK\x05\x06");
        fs::write(&path, empty).unwrap();
        let folder = tmp.path().join("tree");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"), "content").unwrap();
        let mut plan = Plan::open(path.clone()).unwrap();
        plan.import_local(&Windows, "", vec![folder.clone()], &Progress::default())
            .unwrap();
        let alias = tmp.path().join("alias");
        fs::hard_link(&path, &alias).unwrap();
        for p in [path.clone(), alias] {
            assert!(plan.change(Some(1), "tree/a".into(), Some(p)).is_err());
        }
        fs::write(folder.join("late.txt"), b"late").unwrap();
        let output = tmp.path().join("copy.zip");
        assert!(plan.save(&output, &AtomicBool::new(false)).is_err());
        assert!(!output.exists());
        assert_eq!(fs::read(path).unwrap(), empty);
        assert_eq!(fs::read(folder.join("late.txt")).unwrap(), b"late");
    }
    #[test]
    fn nested_folder_roundtrip_and_failure_keeps_previous_plan() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.zip");
        let mut empty = [0u8; 22];
        empty[..4].copy_from_slice(b"PK\x05\x06");
        fs::write(&path, empty).unwrap();
        let tree = temp.path().join("Tree");
        fs::create_dir_all(tree.join("empty")).unwrap();
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::write(tree.join("sub/file.txt"), b"text").unwrap();
        let mut plan = Plan::open(path.clone()).unwrap();
        let progress = Progress::default();
        plan.import_local(&Windows, "", vec![tree.clone()], &progress)
            .unwrap();
        assert_eq!(plan.items.len(), 4);
        assert_eq!(plan.member(3, &AtomicBool::new(false)).unwrap(), b"text");
        for root in [tree.clone(), path.clone(), temp.path().to_owned()] {
            assert!(
                plan.import_local(&Windows, "", vec![root], &progress)
                    .is_err()
            );
            assert_eq!(plan.items.len(), 4);
        }
        progress.cancel();
        assert!(
            plan.import_local(&Windows, "more/", vec![tree], &progress)
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), empty);
        let result = plan.commit(&AtomicBool::new(false)).unwrap();
        assert_eq!(result.items[1].name, "Tree/empty/");
        assert_eq!(result.member(3, &AtomicBool::new(false)).unwrap(), b"text");
    }
}
