use super::*;
use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

pub(super) const KNOWN: [(&str, &str); 6] = [
    ("Bandizip", "Bandizip.exe"),
    ("7-Zip", "7zG.exe"),
    ("WinRAR", "WinRAR.exe"),
    ("PeaZip", "peazip.exe"),
    ("Notepad++", "notepad++.exe"),
    ("Notepad3", "Notepad3.exe"),
];

pub(crate) fn candidate(path: &Path) -> bool {
    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if blocked(name)
        || !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("exe"))
        || ["unins", "setup", "install", "update", "helper", "launcher"]
            .iter()
            .any(|s| lower.starts_with(s))
    {
        return false;
    }
    local_file(path)
}

pub(crate) fn local_file(path: &Path) -> bool {
    // 注册路径来自其他软件, 在访问任何文件之前拒绝 UNC 和映射盘, 不穿过重解析目录
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    if !path.is_absolute()
        || !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || crate::preview::drive_type(root) != 3
    {
        return false;
    }
    let mut current = root.to_owned();
    for component in path.components().skip(2) {
        current.push(component);
        if local(&current).is_err() {
            return false;
        }
    }
    path.is_file()
}
fn entry(s: &str) -> PathBuf {
    PathBuf::from(s.trim().trim_matches('"'))
}

// 只在用户打开添加界面时运行. 不遍历磁盘, 不执行注册表命令或加载扩展
// App Paths 也会列出后台服务和诊断工具. 只有明确支持打开文件的程序才补入普通打开方式
fn file_opener(path: &Path) -> Option<PathBuf> {
    let exe = path.file_name()?.to_str()?;
    if exe.eq_ignore_ascii_case("7zG.exe") {
        let manager = path.with_file_name("7zFM.exe");
        return candidate(&manager).then_some(manager);
    }
    if KNOWN.iter().any(|(_, name)| name.eq_ignore_ascii_case(exe)) {
        return Some(path.to_owned());
    }
    let key = windows_registry::CLASSES_ROOT
        .open(format!(r"Applications\{exe}"))
        .ok()?;
    if key.get_type("NoOpenWith").is_ok() || key.open(r"shell\open\command").is_err() {
        return None;
    }
    Some(path.to_owned())
}

pub(crate) fn installed(open_with: bool) -> Vec<PathBuf> {
    let mut found = Vec::<PathBuf>::new();
    let mut extras = Vec::new();
    let mut add = |path: PathBuf| {
        if !found
            .iter()
            .any(|old| old.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            && candidate(&path)
        {
            found.push(path);
        }
    };
    for base in [
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        std::env::var_os("LOCALAPPDATA").map(|s| PathBuf::from(s).join("Programs")),
    ]
    .into_iter()
    .flatten()
    {
        for (dir, exe) in KNOWN {
            add(base.join(dir).join(exe));
        }
    }
    for hive in [LOCAL_MACHINE, CURRENT_USER] {
        for branch in [r"SOFTWARE", r"SOFTWARE\WOW6432Node"] {
            let base = format!(r"{branch}\Microsoft\Windows\CurrentVersion");
            for (dir, exe) in KNOWN {
                for key in [
                    format!(r"{branch}\{dir}"),
                    format!(r"{base}\Uninstall\{dir}"),
                    format!(r"{base}\Uninstall\{dir}_is1"),
                ] {
                    if let Ok(k) = hive.open(key) {
                        for field in ["InstallLocation", "Path", "InstallPath", ""] {
                            if let Ok(s) = k.get_string(field) {
                                add(entry(&s).join(exe))
                            }
                        }
                    }
                }
            }
            if let Ok(root) = hive.open(format!(r"{base}\App Paths"))
                && let Ok(names) = root.keys()
            {
                for name in names.take(512) {
                    if let Ok(k) = root.open(&name)
                        && let Ok(s) = k.get_string("")
                    {
                        let path = entry(&s);
                        let Some(file) = path.file_name() else {
                            continue;
                        };
                        if !file.eq_ignore_ascii_case(&name) {
                            continue;
                        }
                        if file.eq_ignore_ascii_case("7zFM.exe")
                            || file.eq_ignore_ascii_case("7z.exe")
                        {
                            add(path.with_file_name("7zG.exe"));
                        } else if KNOWN.iter().any(|(_, exe)| file.eq_ignore_ascii_case(exe)) {
                            add(path);
                        } else if extras.len() < 256 {
                            extras.push(path)
                        }
                    }
                }
            }
        }
    }
    extras.sort_by_key(|p| p.file_name().unwrap_or_default().to_ascii_lowercase());
    for path in extras {
        add(path);
    }
    if open_with {
        found = found.iter().filter_map(|p| file_opener(p)).collect()
    }
    found.truncate(64);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_commands_and_remote_targets_are_never_probed() {
        for s in [
            r"\\server\share\app.exe",
            r"app.exe",
            r"C:\app.exe /q",
            r"C:\app.exe,0",
            r"C:\Windows\System32\cmd.exe",
        ] {
            assert!(!candidate(&entry(s)));
        }
        assert_eq!(
            entry(r#""D:\Program Files\7-Zip\7zFM.exe""#),
            Path::new(r"D:\Program Files\7-Zip\7zFM.exe")
        );
    }
}
