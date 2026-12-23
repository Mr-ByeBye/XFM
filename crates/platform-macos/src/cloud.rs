//! 在后台只读取 File Provider 根目录的第一级, 不打开占位文件或触发下载.
use super::{NSFileManager, autoreleasepool, search, url_path};
use std::{fs, io, os::unix::fs::MetadataExt, path::Path};
use xfm_platform::CloudRoot;

const LIMIT: usize = 128;

pub(super) fn identity(path: &Path) -> io::Result<String> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    // 同名目录重新创建时, 不继承原目录的手动入口.
    let created = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Ok(format!("mac:{:x}:{:x}:{created:x}", m.dev(), m.ino()))
}

fn provider(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    [
        ("googledrive", "Google Drive"),
        ("google drive", "Google Drive"),
        ("onedrive", "OneDrive"),
        ("dropbox", "Dropbox"),
        ("box", "Box"),
        ("baidunetdisk", "百度网盘"),
        ("baiduyun", "百度网盘"),
        ("百度网盘", "百度网盘"),
        ("aliyundrive", "阿里云盘"),
        ("alipan", "阿里云盘"),
        ("阿里云盘", "阿里云盘"),
        ("夸克网盘", "夸克网盘"),
        ("quarkdrive", "夸克网盘"),
        ("腾讯微云", "腾讯微云"),
        ("weiyun", "腾讯微云"),
        ("天翼云盘", "天翼云盘"),
        ("坚果云", "坚果云"),
        ("nutstore", "坚果云"),
        ("115网盘", "115网盘"),
        ("115drive", "115网盘"),
        ("123云盘", "123云盘"),
        ("pcloud drive", "pCloud"),
        ("pclouddrive", "pCloud"),
    ]
    .into_iter()
    .find_map(|(prefix, display)| {
        name.strip_prefix(prefix)
            .filter(|s| s.is_empty() || s.starts_with(['-', ' ', '(']))
            .map(|_| display)
    })
}

fn discover(library: &Path, icloud: bool) -> io::Result<Vec<CloudRoot>> {
    let mut out = Vec::new();
    if icloud {
        let path = library.join("Mobile Documents/com~apple~CloudDocs");
        if let Ok(registration) = identity(&path) {
            out.push(CloudRoot {
                path,
                provider: "iCloud Drive".into(),
                registration,
            });
        }
    }
    let dir = library.join("CloudStorage");
    match dir.symlink_metadata() {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Ok(out),
        Err(e) if e.kind() == io::ErrorKind::NotFound || !out.is_empty() => return Ok(out),
        Err(e) => return Err(e),
    }
    for entry in fs::read_dir(dir)?.take(LIMIT).flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().filter(|s| !s.starts_with('.')) else {
            continue;
        };
        let path = entry.path();
        let Ok(registration) = identity(&path) else {
            continue;
        };
        if !out.iter().any(|r| r.registration == registration) {
            let provider =
                provider(name).unwrap_or_else(|| name.split(['-', '@']).next().unwrap_or_default());
            out.push(CloudRoot {
                path,
                provider: provider.to_owned(),
                registration,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.truncate(LIMIT);
    Ok(out)
}

pub(super) fn roots() -> io::Result<Vec<CloudRoot>> {
    let (home, icloud) = autoreleasepool(|_| {
        let manager = NSFileManager::defaultManager();
        (
            url_path(&manager.homeDirectoryForCurrentUser()),
            manager.ubiquityIdentityToken().is_some(),
        )
    });
    let mut out = discover(&home.join("Library"), icloud)?;
    // 旧客户端可能只挂载卷. 只用内核的 NOWAIT 挂载表, 不逐个探测网络盘.
    for (path, _) in search::mounts()? {
        if out.len() >= LIMIT {
            break;
        }
        if path.parent() != Some(Path::new("/Volumes")) || out.iter().any(|r| r.path == path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(label) = provider(name) {
            out.push(CloudRoot {
                registration: format!("mount:{name}"),
                path,
                provider: label.into(),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_roots_skip_links_and_distinguish_accounts() {
        let base = std::env::temp_dir().join(format!(
            "xfm-cloud-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&base).unwrap();
        let root = base.join("CloudStorage");
        fs::create_dir(&root).unwrap();
        for dir in [
            "GoogleDrive-a@example.test",
            "GoogleDrive-b@example.test",
            "百度网盘",
            "OneDrive-Personal",
            ".hidden",
        ] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        fs::create_dir_all(base.join("Mobile Documents/com~apple~CloudDocs")).unwrap();
        std::os::unix::fs::symlink(&base, root.join("loop")).unwrap();
        fs::write(root.join("file"), "").unwrap();
        let rows = discover(&base, false).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows.iter().filter(|r| r.provider == "Google Drive").count(),
            2
        );
        assert!(!rows.iter().any(|r| r.provider.contains('@')));
        assert_ne!(rows[0].registration, rows[1].registration);
        assert_eq!(discover(&base, true).unwrap().len(), 5);
        assert!(identity(&root.join("loop")).is_err());
        assert!(provider("DropboxBackup").is_none());
        for i in 0..150 {
            fs::create_dir(root.join(i.to_string())).unwrap();
        }
        assert!(discover(&base, true).unwrap().len() <= LIMIT);
        fs::remove_dir_all(&base).unwrap();
    }
}
