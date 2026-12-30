use super::*;

struct Preset {
    key: &'static str,
    label: &'static str,
    args: &'static [&'static str],
    default: bool,
}

const fn preset(
    key: &'static str,
    label: &'static str,
    args: &'static [&'static str],
    default: bool,
) -> Preset {
    Preset {
        key,
        label,
        args,
        default,
    }
}
const OPEN: Preset = preset("browse", "浏览压缩包", &["{file}"], true);
const TEST: Preset = preset("test", "测试压缩包", &["t", "{file}"], false);
const BANDI: &[Preset] = &[
    OPEN,
    preset("add", "添加到压缩包...", &["cd", "{files}"], true),
    preset("zip", "压缩为 ZIP", &["a", "{zip}", "{files}"], false),
    preset("here", "解压到此处", &["x", "-o:{dir}", "{file}"], false),
    preset(
        "folder",
        "解压到同名文件夹",
        &["x", "-o:{folder}", "{file}"],
        true,
    ),
    preset(
        "smart",
        "智能解压",
        &["bx", "-target:auto", "{files}"],
        false,
    ),
    preset(
        "extract",
        "打开解压设置...",
        &["bx", "-target:dlg", "{files}"],
        false,
    ),
    TEST,
];
const SEVEN: &[Preset] = &[
    preset(
        "add",
        "添加到压缩包...",
        &["a", "-ad", "{7z}", "{files}"],
        true,
    ),
    preset("7z", "压缩为 7Z", &["a", "-t7z", "{7z}", "{files}"], false),
    preset(
        "zip",
        "压缩为 ZIP",
        &["a", "-tzip", "{zip}", "{files}"],
        false,
    ),
    preset("here", "解压到此处", &["x", "-o{dir}", "{file}"], false),
    preset(
        "folder",
        "解压到同名文件夹",
        &["x", "-o{folder}", "{file}"],
        true,
    ),
    preset(
        "extract",
        "打开解压设置...",
        &["x", "-ad", "-o{folder}", "{file}"],
        false,
    ),
    TEST,
];
const RAR: &[Preset] = &[
    OPEN,
    preset(
        "rar",
        "压缩为 RAR",
        &["a", "-ep1", "-afrar", "{rar}", "{files}"],
        true,
    ),
    preset(
        "zip",
        "压缩为 ZIP",
        &["a", "-ep1", "-afzip", "{zip}", "{files}"],
        false,
    ),
    preset("here", "解压到此处", &["x", "{file}", "{dir}\\"], false),
    preset(
        "folder",
        "解压到同名文件夹",
        &["x", "{file}", "{folder}\\"],
        true,
    ),
    TEST,
];
fn definitions(path: &Path) -> (&'static str, &'static [Preset]) {
    let Some(name) = path.file_name() else {
        return ("", &[]);
    };
    if name.eq_ignore_ascii_case("Bandizip.exe") {
        ("Bandizip", BANDI)
    } else if name.eq_ignore_ascii_case("7zG.exe") {
        ("7-Zip", SEVEN)
    } else if name.eq_ignore_ascii_case("7zFM.exe") {
        ("7-Zip", &[OPEN])
    } else if name.eq_ignore_ascii_case("WinRAR.exe") {
        ("WinRAR", RAR)
    } else {
        ("", &[])
    }
}

impl Command {
    pub fn presets(program: &Path, digest: &str) -> Vec<Self> {
        if program
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("peazip.exe"))
        {
            return PEA
                .iter()
                .map(|(flag, _)| {
                    let mut c = Self::pea(program.to_owned(), flag);
                    c.digest = digest.to_owned();
                    c.enabled = matches!(*flag, "-ext2browse" | "-add2archive" | "-ext2main");
                    c
                })
                .collect();
        }
        let (group, presets) = definitions(program);
        presets
            .iter()
            .map(|p| {
                let pack = matches!(p.key, "zip" | "7z" | "rar" | "add");
                Self {
                    template: true,
                    digest: digest.to_owned(),
                    group: group.into(),
                    title: p.key.into(),
                    args: p.args.iter().map(|s| (*s).into()).collect(),
                    extensions: if pack { String::new() } else { ARCHIVES.into() },
                    scope: if pack { Scope::Both } else { Scope::Files },
                    enabled: p.default,
                    pinned: false,
                    single: p.args.contains(&"{file}"),
                    ..Self::custom(program.to_owned())
                }
            })
            .collect()
    }

    pub fn app_name(&self) -> &str {
        let (name, _) = definitions(&self.program);
        if !name.is_empty() {
            return name;
        }
        if self.template {
            return "PeaZip";
        }
        self.program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    }
    pub fn archive_preset(&self) -> bool {
        definitions(&self.program)
            .1
            .iter()
            .any(|p| self.args == p.args)
    }
    pub(super) fn preset_label(&self) -> Option<&'static str> {
        definitions(&self.program)
            .1
            .iter()
            .find(|p| p.key == self.title && self.args == p.args)
            .map(|p| p.label)
    }
    // 快捷压缩和解压使用选中项的绝对路径, 不能依赖第三方进程的工作目录
    pub(super) fn archive_arg(&self, arg: &str, item: Target<'_>) -> Option<OsString> {
        let parent = item.path.parent()?;
        let stem = if item.folder {
            item.path.file_name()?
        } else {
            item.path.file_stem()?
        };
        // 点号文件可能生成 . 或 .., 不允许同名文件夹退化为上级目录
        if stem
            .to_string_lossy()
            .trim_end_matches([' ', '.'])
            .is_empty()
        {
            return None;
        }
        let mut folder = parent.join(stem);
        match arg {
            "{zip}" | "{7z}" | "{rar}" => {
                folder.as_mut_os_string().push(".");
                folder.as_mut_os_string().push(&arg[1..arg.len() - 1]);
                Some(folder.into())
            }
            "{dir}\\" | "{folder}\\" => {
                let mut path = if arg == "{dir}\\" {
                    parent.to_owned()
                } else {
                    folder
                };
                path.push("");
                Some(path.into())
            }
            "-o{dir}" | "-o:{dir}" | "-o{folder}" | "-o:{folder}" => {
                let mut out = OsString::from(if arg.starts_with("-o:") { "-o:" } else { "-o" });
                out.push(if arg.ends_with("{dir}") {
                    parent
                } else {
                    &folder
                });
                Some(out)
            }
            _ => None,
        }
    }
    pub fn new_archive(&self, args: &[OsString]) -> Option<PathBuf> {
        if !self.template {
            return None;
        }
        self.args
            .iter()
            .position(|a| matches!(a.as_str(), "{zip}" | "{7z}" | "{rar}"))
            .and_then(|i| args.get(i))
            .map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn templates_are_bound_to_their_executable_and_literal_paths() {
        let base = std::env::temp_dir().join("demo & 目录");
        let path = base.join("file name.zip");
        let item = Target {
            path: &path,
            folder: false,
        };
        for exe in [
            "Bandizip.exe",
            "7zG.exe",
            "7zFM.exe",
            "WinRAR.exe",
            "PeaZip.exe",
        ] {
            let presets = Command::presets(&base.join(exe), &"e".repeat(64));
            assert!(!presets.is_empty());
            for mut c in presets {
                assert!(c.valid(), "{exe} {}", c.title);
                c.enabled = true;
                let args = c.expand(&[item], false).unwrap();
                assert!(args.contains(&path.clone().into_os_string()));
                if c.single {
                    assert!(!c.matches(&[item, item], false))
                }
                c.args.push("extra".into());
                assert!(!c.valid());
            }
        }
    }
    #[test]
    fn extract_destination_never_escapes_or_uses_the_process_directory() {
        let base = std::env::temp_dir().join("local & files");
        let file = base.join("one two.zip");
        for exe in ["7zG.exe", "Bandizip.exe", "WinRAR.exe"] {
            let mut c = Command::presets(&base.join(exe), &"a".repeat(64))
                .into_iter()
                .find(|c| c.title == "folder")
                .unwrap();
            c.title = "custom label".into();
            assert!(c.valid());
            let item = Target {
                path: &file,
                folder: false,
            };
            let output = c.expand(&[item], false).unwrap();
            assert!(output.iter().any(|arg| {
                arg.to_string_lossy()
                    .contains(base.join("one two").to_string_lossy().as_ref())
                    && !arg.to_string_lossy().ends_with(".zip")
            }));
            let invalid = base.join("...zip");
            assert!(
                c.expand(
                    &[Target {
                        path: &invalid,
                        folder: false
                    }],
                    false
                )
                .is_none()
            );
        }
    }
    #[test]
    fn quick_pack_keeps_dotted_folder_names_and_rejects_mixed_parents() {
        let mut c = Command::presets(Path::new("7zg.EXE"), "")
            .into_iter()
            .find(|c| c.title == "zip")
            .unwrap();
        c.enabled = true;
        let a = Target {
            path: Path::new("x/1.2"),
            folder: true,
        };
        let b = Target {
            path: Path::new("y/file"),
            folder: false,
        };
        assert!(!c.matches(&[a, b], false));
        let args = c.expand(&[a], false).unwrap();
        assert_eq!(c.new_archive(&args).unwrap(), Path::new("x/1.2.zip"));
    }
}
