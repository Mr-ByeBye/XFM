//! 只接受由安装程序登记的本地 Git, 不从正在查看的仓库搜索可执行文件
use std::path::{Component, Path, PathBuf, Prefix};
use xfm_platform::PreviewAccess;

pub(super) fn registered() -> Option<PathBuf> {
    [
        windows_registry::LOCAL_MACHINE,
        windows_registry::CURRENT_USER,
    ]
    .into_iter()
    .find_map(|hive| {
        [
            r"SOFTWARE\GitForWindows",
            r"SOFTWARE\WOW6432Node\GitForWindows",
        ]
        .into_iter()
        .find_map(|key| {
            let root = hive.open(key).ok()?.get_string("InstallPath").ok()?;
            installed_at(Path::new(&root))
        })
    })
}

fn installed_at(root: &Path) -> Option<PathBuf> {
    let mut parts = root.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_))
        || parts.next() != Some(Component::RootDir)
        || parts.any(|p| !matches!(p, Component::Normal(s) if !s.to_string_lossy().contains(':')))
    {
        return None;
    }
    let path = root.join(r"cmd\git.exe");
    (crate::preview::summary_access(&path) == PreviewAccess::Local && path.is_file())
        .then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_use_a_local_installer_directory() {
        for dir in [
            r"Git",
            r"E:Git",
            r"\\server\share\git",
            r"C:\git\..\bin",
            r"C:\git:other",
        ] {
            assert!(installed_at(Path::new(dir)).is_none());
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Tools 测试").join("Git");
        std::fs::create_dir_all(root.join("cmd")).unwrap();
        std::fs::write(root.join("git.exe"), b"ignored").unwrap();
        assert!(installed_at(&root).is_none());
        let exe = root.join(r"cmd\git.exe");
        std::fs::write(&exe, b"fixture").unwrap();
        assert_eq!(installed_at(&root), Some(exe));
    }
}
