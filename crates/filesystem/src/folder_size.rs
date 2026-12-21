//! 按目录项累加逻辑字节, 不打开文件内容, 不跨越挂载点
mod watch;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};
pub use watch::*;
use xfm_platform::Platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderSize {
    Complete(u64),
    Incomplete,
    Unavailable,
    Skipped,
}

impl FolderSize {
    pub fn bytes(self) -> Option<u64> {
        match self {
            Self::Complete(bytes) => Some(bytes),
            _ => None,
        }
    }
}

pub struct LocalFolders {
    parent: PathBuf,
    mounts: HashSet<PathBuf>,
}

impl LocalFolders {
    // 平台接口只用于识别本地卷和挂载边界, 不读取或生成搜索索引
    pub fn new(platform: &dyn Platform, parent: &Path) -> io::Result<Option<Self>> {
        if !parent.is_absolute() {
            return Ok(None);
        }
        #[cfg(windows)]
        {
            // 先识别盘符, 避免在 UNC 或映射盘上逐级查询属性
            let Some(root) = parent.ancestors().last() else {
                return Ok(None);
            };
            if platform.search_volume(root).is_none() {
                return Ok(None);
            }
            let mut current = root.to_owned();
            for part in parent.components().skip(2) {
                current.push(part);
                if crate::blocked(&fs::symlink_metadata(&current)?) {
                    return Ok(None);
                }
            }
        }
        #[cfg(not(windows))]
        if platform.search_volume(parent).is_none()
            || crate::blocked(&fs::symlink_metadata(parent)?)
        {
            return Ok(None);
        }
        Ok(Some(Self {
            parent: parent.to_owned(),
            mounts: platform.search_boundaries()?,
        }))
    }

    pub(crate) fn excludes(&self, path: &Path) -> bool {
        self.mounts.contains(path)
            || (cfg!(target_os = "macos")
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("icloud")))
    }

    pub fn measure(&self, root: &Path, cancel: &AtomicBool) -> Option<FolderSize> {
        self.measure_with_cache(root, cancel, |_, _| None)
    }

    pub fn measure_with_cache(
        &self,
        root: &Path,
        cancel: &AtomicBool,
        cached: impl FnMut(&Path, SystemTime) -> Option<u64>,
    ) -> Option<FolderSize> {
        self.measure_branches(root, cancel, cached, |_, _, _| {})
    }

    /// 在同一次深度优先遍历中记录每个直接子目录的完整小计.
    pub fn measure_branches(
        &self,
        root: &Path,
        cancel: &AtomicBool,
        cached: impl FnMut(&Path, SystemTime) -> Option<u64>,
        complete: impl FnMut(&Path, SystemTime, u64),
    ) -> Option<FolderSize> {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if root.file_name().is_none()
            || root.parent() != Some(&self.parent)
            || self.mounts.contains(root)
        {
            return Some(FolderSize::Skipped);
        }
        let Ok(meta) = fs::symlink_metadata(root) else {
            return Some(FolderSize::Unavailable);
        };
        if crate::blocked(&meta) || !meta.is_dir() {
            return Some(FolderSize::Skipped);
        }
        self.scan(root, cancel, cached, Some(complete))
    }

    /// 只核对当前层, 不依赖界面的筛选,隐藏项或排序. 缺一项就暂不发布合计.
    pub fn cached_total(
        &self,
        cancel: &AtomicBool,
        cached: impl FnMut(&Path, SystemTime) -> Option<u64>,
    ) -> Option<(SystemTime, u64)> {
        let root = &self.parent;
        if cancel.load(Ordering::Relaxed)
            || root.file_name().is_none()
            || self.mounts.contains(root)
        {
            return None;
        }
        let meta = fs::symlink_metadata(root).ok()?;
        if crate::blocked(&meta) || !meta.is_dir() {
            return None;
        }
        let modified = meta.modified().ok()?;
        let bytes = self
            .scan(root, cancel, cached, None::<fn(&Path, SystemTime, u64)>)?
            .bytes()?;
        Some((modified, bytes))
    }

    fn scan(
        &self,
        root: &Path,
        cancel: &AtomicBool,
        mut cached: impl FnMut(&Path, SystemTime) -> Option<u64>,
        mut complete: Option<impl FnMut(&Path, SystemTime, u64)>,
    ) -> Option<FolderSize> {
        let Ok(entries) = fs::read_dir(root) else {
            return Some(FolderSize::Unavailable);
        };
        // 迭代深度优先, 内存和未关闭的目录句柄只随深度增长
        let mut stack = vec![entries];
        let mut bytes = 0u64;
        let mut branch: Option<(PathBuf, SystemTime, u64)> = None;
        while let Some(dir) = stack.last_mut() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let Some(item) = dir.next() else {
                stack.pop();
                if stack.len() == 1
                    && let Some((path, modified, start)) = branch.take()
                    && let Some(save) = &mut complete
                {
                    save(&path, modified, bytes - start);
                }
                continue;
            };
            let Ok(item) = item else {
                return Some(FolderSize::Incomplete);
            };
            #[cfg(target_os = "macos")]
            {
                let path = item.path();
                if self.mounts.contains(&path)
                    || path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case(std::ffi::OsStr::new("icloud")))
                {
                    return Some(FolderSize::Incomplete);
                }
            }
            let Ok(meta) = item.metadata() else {
                return Some(FolderSize::Incomplete);
            };
            if meta.is_symlink() {
                continue;
            }
            if crate::blocked(&meta) {
                return Some(FolderSize::Incomplete);
            }
            let size = if meta.is_file() {
                meta.len()
            } else if meta.is_dir() {
                let path = item.path();
                if stack.len() >= 128 || self.mounts.contains(&path) {
                    return Some(FolderSize::Incomplete);
                }
                // 只查直接子目录. 更深的冷扫描不为每个目录支付加锁成本.
                if stack.len() == 1
                    && let Ok(modified) = meta.modified()
                    && let Some(size) = cached(&path, modified)
                {
                    size
                } else if complete.is_some() {
                    let Ok(children) = fs::read_dir(&path) else {
                        return Some(FolderSize::Incomplete);
                    };
                    if stack.len() == 1
                        && let Ok(modified) = meta.modified()
                    {
                        branch = Some((path, modified, bytes));
                    }
                    stack.push(children);
                    continue;
                } else {
                    return None;
                }
            } else {
                continue;
            };
            let Some(sum) = bytes.checked_add(size) else {
                return Some(FolderSize::Incomplete);
            };
            bytes = sum;
        }
        Some(FolderSize::Complete(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn one_walk_collects_only_immediate_subtotals_and_reuses_unchanged_branches() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("work");
        let src = root.join("src");
        let out = root.join("out");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(src.join("nested/data"), [0; 100]).unwrap();
        fs::write(root.join("config"), [0; 2]).unwrap();
        let scanner = LocalFolders {
            parent: temp.path().into(),
            mounts: HashSet::new(),
        };
        let cancel = AtomicBool::new(false);
        let mut parts = std::collections::HashMap::new();
        assert_eq!(
            scanner.measure_branches(
                &root,
                &cancel,
                |_, _| None,
                |p, m, b| {
                    parts.insert(p.to_owned(), (m, b));
                }
            ),
            Some(FolderSize::Complete(102))
        );
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[&src].1, 100);
        assert_eq!(parts[&out].1, 0);
        fs::write(out.join("new"), [0; 7]).unwrap();
        parts.remove(&out);
        let mut rescanned = Vec::new();
        // 这里验证遍历器遵守缓存提供方的命中结果. Windows 在刚建完子目录时
        // 两次枚举得到的修改时间可能不同, 时间戳校验放到缓存层单独测试.
        assert_eq!(
            scanner.measure_branches(
                &root,
                &cancel,
                |p, _| parts.get(p).map(|t| t.1),
                |p, _, b| rescanned.push((p.to_owned(), b))
            ),
            Some(FolderSize::Complete(109))
        );
        assert_eq!(rescanned, [(out, 7)]);
    }

    #[test]
    fn rollup_requires_every_subtree_and_includes_direct_files() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("项目");
        let sub = root.join("src");
        let hidden = root.join(".hidden");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir(&hidden).unwrap();
        fs::write(root.join("README"), [0; 13]).unwrap();
        fs::write(hidden.join("data"), [0; 7]).unwrap();
        let mut inside = LocalFolders {
            parent: root.clone(),
            mounts: HashSet::new(),
        };
        let stop = AtomicBool::new(false);
        let modified = fs::metadata(&sub).unwrap().modified().unwrap();
        let cached = |p: &Path, time| (p == sub && time == modified).then_some(101);
        assert_eq!(inside.cached_total(&stop, cached), None);
        // 已有的子树使用传入的值, 缺失的隐藏目录按需补扫.
        let outside = LocalFolders {
            parent: temp.path().into(),
            mounts: HashSet::new(),
        };
        assert_eq!(
            outside.measure_with_cache(&root, &stop, cached),
            Some(FolderSize::Complete(121))
        );
        let complete = |p: &Path, time| cached(p, time).or_else(|| (p == hidden).then_some(7));
        let stamp = fs::metadata(&root).unwrap().modified().unwrap();
        assert_eq!(inside.cached_total(&stop, complete), Some((stamp, 121)));
        assert_eq!(inside.cached_total(&stop, |_, _| Some(u64::MAX)), None);
        inside.mounts.insert(sub.clone());
        assert_eq!(inside.cached_total(&stop, complete), None);
        inside.mounts.clear();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(inside.cached_total(&stop, complete), None);
    }

    #[test]
    fn rollup_distinguishes_empty_subtrees_from_missing_values() {
        let temp = tempdir().unwrap();
        let folder = LocalFolders {
            parent: temp.path().into(),
            mounts: HashSet::new(),
        };
        let stop = AtomicBool::new(false);
        fs::create_dir(temp.path().join("empty")).unwrap();
        assert!(folder.cached_total(&stop, |_, _| None).is_none());
        assert_eq!(folder.cached_total(&stop, |_, _| Some(0)).unwrap().1, 0);
    }

    #[test]
    fn nested_hidden_empty_missing_and_mounted() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("资料 A");
        let child = root.join("子目录");
        fs::create_dir_all(&child).unwrap();
        let mut folders = LocalFolders {
            parent: temp.path().to_owned(),
            mounts: HashSet::new(),
        };
        let stop = AtomicBool::new(false);
        assert_eq!(folders.measure(&root, &stop), Some(FolderSize::Complete(0)));
        fs::write(root.join(".hidden"), [1; 13]).unwrap();
        fs::write(child.join("文档"), [0; 1024]).unwrap();
        assert_eq!(
            folders.measure(&root, &stop),
            Some(FolderSize::Complete(1037))
        );
        fs::write(child.join("文档"), [0; 1]).unwrap();
        assert_eq!(
            folders.measure(&root, &stop),
            Some(FolderSize::Complete(14))
        );
        folders.mounts.insert(child.clone());
        assert_eq!(folders.measure(&root, &stop), Some(FolderSize::Incomplete));
        assert_eq!(folders.measure(&child, &stop), Some(FolderSize::Skipped));
        assert_eq!(
            folders.measure(&temp.path().join("missing"), &stop),
            Some(FolderSize::Unavailable)
        );
        stop.store(true, Ordering::Relaxed);
        assert_eq!(folders.measure(&root, &stop), None);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycle_and_outside_file_are_not_followed() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("in");
        fs::create_dir(&root).unwrap();
        fs::write(temp.path().join("out"), [1; 50]).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("out"), root.join("file")).unwrap();
        let folders = LocalFolders {
            parent: temp.path().to_owned(),
            mounts: HashSet::new(),
        };
        assert_eq!(
            folders.measure(&root, &AtomicBool::new(false)),
            Some(FolderSize::Complete(0))
        );
    }
}
