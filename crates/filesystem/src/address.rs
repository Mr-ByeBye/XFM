//! 地址补全只列举一层目录,不参与搜索,预加载或历史记录.
use super::*;
use std::ffi::{OsStr, OsString};

const LIMIT: usize = 128;

fn compare(a: &OsStr, b: &OsStr) -> std::cmp::Ordering {
    xfm_core::compare_names_naturally(a, b).then_with(|| a.cmp(b))
}

fn collect_name(names: &mut Vec<OsString>, name: OsString) {
    // 枚举顺序可能是字典序.先截断再排序会漏掉排在 100 后面的 2 到 9.
    names.push(name);
    if names.len() == LIMIT * 2 {
        names.select_nth_unstable_by(LIMIT, |a, b| compare(a, b));
        names.truncate(LIMIT);
    }
}

fn matches(name: &OsStr, prefix: &str) -> bool {
    // 路径要回填到文本框,无法无损表示的目录仍可从文件列表打开.
    let Some(text) = name.to_str() else {
        return false;
    };
    if prefix.is_ascii() {
        text.as_bytes()
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix.as_bytes()))
    } else {
        text.to_lowercase().starts_with(prefix)
    }
}

/// 在工作线程使用现有列表.只有输入指向其他本地目录时才需额外列举.
pub fn suggestions(
    platform: &dyn Platform,
    parent: &Path,
    prefix: &str,
    show_hidden: bool,
    listing: Option<&Directory>,
    cancel: &AtomicBool,
) -> io::Result<Vec<String>> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut names = Vec::new();
    let prefix = prefix.to_lowercase();
    if let Some(directory) = listing {
        for entry in directory.entries.iter() {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if entry.kind == Kind::Directory
                && (show_hidden || !entry.hidden)
                && entry.path.parent() == Some(parent)
                && matches(entry.name(), &prefix)
            {
                collect_name(&mut names, entry.name().to_owned());
            }
        }
    } else if may_read(platform, parent) && !cancel.load(Ordering::Relaxed) {
        for item in fs::read_dir(parent)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let Ok(item) = item else { continue };
            let name = item.file_name();
            if !matches(&name, &prefix) {
                continue;
            }
            let Ok(meta) = item.metadata() else { continue };
            if meta.is_dir()
                && !blocked(&meta)
                && (show_hidden || !platform.is_hidden(&item.path(), Some(&meta)))
                && !platform.is_application(&item.path())
            {
                collect_name(&mut names, name);
            }
        }
    }
    names.sort_unstable_by(|a, b| compare(a, b));
    names.truncate(LIMIT);
    Ok(names
        .into_iter()
        .filter_map(|s| s.into_string().ok())
        .collect())
}

/// 用户明确展开路径中的一级, 只枚举直接子目录, 保留原生文件名
pub fn child_folders(
    platform: &dyn Platform,
    parent: &Path,
    show_hidden: bool,
    listing: Option<&Directory>,
    cancel: &AtomicBool,
) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let check = || {
        if cancel.load(Ordering::Relaxed) {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        } else {
            Ok(())
        }
    };
    check()?;
    if let Some(dir) = listing {
        for e in dir.entries.iter() {
            check()?;
            if e.kind == Kind::Directory
                && (show_hidden || !e.hidden)
                && e.path.parent() == Some(parent)
            {
                paths.push(e.path.clone());
            }
        }
    } else {
        for item in fs::read_dir(parent)? {
            check()?;
            let item = item?;
            if !item.file_type()?.is_dir() {
                continue;
            }
            let meta = item.metadata()?;
            if !blocked(&meta)
                && (show_hidden || !platform.is_hidden(&item.path(), Some(&meta)))
                && !platform.is_application(&item.path())
            {
                paths.push(item.path());
            }
        }
    }
    check()?;
    paths.sort_unstable_by(|a, b| {
        compare(
            a.file_name().unwrap_or_default(),
            b.file_name().unwrap_or_default(),
        )
    });
    Ok(paths)
}

#[cfg(windows)]
fn may_read(platform: &dyn Platform, parent: &Path) -> bool {
    use std::path::{Component, Prefix};
    // 未经确认的输入不能意外触发 UNC,映射盘,重解析点或云占位目录 I/O.
    let mut parts = parent.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|c| matches!(c, Component::Normal(_)))
        && platform.preview_summary_access(parent) == xfm_platform::PreviewAccess::Local
}

#[cfg(not(windows))]
fn may_read(_: &dyn Platform, _: &Path) -> bool {
    // 未经平台确认本地性时,只用已经打开的列表.
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use xfm_platform_windows::Windows;

    #[test]
    fn expanded_menu_lists_all_immediate_children_and_obeys_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..135 {
            fs::create_dir(tmp.path().join(format!("dir{i}"))).unwrap();
        }
        fs::write(tmp.path().join("file"), []).unwrap();
        let stop = AtomicBool::new(false);
        let folders = child_folders(&Windows, tmp.path(), false, None, &stop).unwrap();
        assert_eq!(folders.len(), 135);
        assert!(folders[2].ends_with("dir2"));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            child_folders(&Windows, tmp.path(), false, None, &stop)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }
    #[test]
    fn bounded_candidates_retain_the_first_natural_names() {
        let mut names = Vec::new();
        for index in (1..=500).rev() {
            collect_name(&mut names, format!("chapter {index}").into());
            assert!(names.len() < LIMIT * 2);
        }
        names.sort_unstable_by(|a, b| compare(a, b));
        assert_eq!(names[9], "chapter 10");
        assert_eq!(names[LIMIT - 1], "chapter 128");
    }

    #[test]
    fn only_direct_visible_folders_match_in_an_open_tree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for folder in ["目录10", "目录2", "Config", "Config/目录3", "Été"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        fs::write(root.join("目录.txt"), []).unwrap();
        let cancel = AtomicBool::new(false);
        let mut rows = read_directory(&Windows, root, &cancel, |_| {})
            .unwrap()
            .entries
            .to_vec();
        rows.extend_from_slice(
            &read_directory(&Windows, &root.join("Config"), &cancel, |_| {})
                .unwrap()
                .entries,
        );
        for entry in &mut rows {
            entry.hidden = entry.name() == "目录2";
        }
        let listing = Directory {
            entries: rows.into(),
            skipped: 0,
        };
        let names = |prefix, hidden| {
            suggestions(&Windows, root, prefix, hidden, Some(&listing), &cancel).unwrap()
        };
        assert_eq!(names("目录", false), ["目录10"]);
        assert_eq!(names("目录", true), ["目录2", "目录10"]);
        assert_eq!(names("é", true), ["Été"]);
        assert_eq!(names("coN", false), ["Config"]);
        assert_eq!(
            suggestions(&Windows, root, "目录", false, None, &cancel).unwrap(),
            ["目录2", "目录10"]
        );
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            suggestions(&Windows, root, "", true, Some(&listing), &cancel)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn unconfirmed_paths_do_not_probe_shares_or_devices() {
        for path in [
            r"\\host\dir",
            r"\\?\UNC\host\dir",
            r"\\.\pipe",
            r"C:dir",
            r"C:\x\..",
            "leaf",
        ] {
            assert!(!may_read(&Windows, Path::new(path)));
        }
    }
}
