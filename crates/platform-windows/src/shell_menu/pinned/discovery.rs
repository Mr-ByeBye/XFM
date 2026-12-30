//! 只根据系统在当前选区上登记的处理器生成候选, 不把标题当成注册表路径或可执行命令
//! 核对候选后仍必须由隔离宿主取得同名, 可用且唯一的原生子菜单
use super::*;
use std::os::windows::fs::MetadataExt;

// 同一父目录中的普通文件或目录才走快速路径. 云端占位符, 重解析点, 混选交还 Shell
pub(super) enum Selection {
    Files(Option<String>),
    Folders,
}

impl Selection {
    pub(super) fn inspect(paths: &[PathBuf]) -> Option<Self> {
        if paths.len() > 64
            || !same_parent(paths)
            || paths[0].parent().is_none()
            || crate::preview::drive_type(paths[0].ancestors().last()?) != 3
        {
            return None;
        }
        let mut directory = None;
        let mut extension = paths[0].extension();
        for path in paths {
            if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
                if matches!(p.kind(), std::path::Prefix::Disk(_)))
            {
                return None;
            }
            let metadata = path.symlink_metadata().ok()?;
            if metadata.file_attributes() & (0x400 | 0x1000) != 0
                || !(metadata.is_dir() || metadata.is_file())
                || directory
                    .replace(metadata.is_dir())
                    .is_some_and(|d| d != metadata.is_dir())
            {
                return None;
            }
            extension = extension.filter(|e| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(e))
            });
        }
        if directory? {
            Some(Self::Folders)
        } else {
            let ext = extension.and_then(|s| s.to_str()).filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.chars().all(|c| c.is_alphanumeric() || "-_+".contains(c))
            });
            Some(Self::Files(ext.map(|s| format!(".{s}"))))
        }
    }

    pub(super) fn accepts(&self, item_type: &str) -> bool {
        match self {
            Self::Files(ext) => {
                item_type == "*"
                    || ext
                        .as_ref()
                        .is_some_and(|e| e.eq_ignore_ascii_case(item_type))
            }
            Self::Folders => item_type.eq_ignore_ascii_case("Directory"),
        }
    }

    pub(super) fn classes(&self) -> Vec<String> {
        let mut classes = match self {
            Self::Files(_) => vec!["*".to_owned()],
            Self::Folders => vec!["Directory".to_owned(), "Folder".to_owned()],
        };
        if let Self::Files(Some(ext)) = self {
            classes.extend([ext.clone(), format!(r"SystemFileAssociations\{ext}")]);
        }
        classes.push("AllFilesystemObjects".into());
        classes
    }
}

// 识别注册表中常见的实现后缀. 不做模糊词匹配, 也不把文件名中的一段文字当作来源
pub(super) fn alias(value: &str, label: &str) -> bool {
    if value.len() > 256 || value.is_empty() || value.starts_with('@') {
        return false;
    }
    if value.eq_ignore_ascii_case(label) {
        return true;
    }
    let normalized = |s: &str| {
        s.chars()
            .filter(|c| !matches!(c, ' ' | '-' | '_'))
            .collect::<String>()
            .to_lowercase()
    };
    let name = normalized(label);
    if name.is_empty() {
        return false;
    }
    let value = normalized(value);
    let base = value.strip_suffix("class").unwrap_or(&value);
    let base = base.strip_suffix("handler").unwrap_or(base);
    base == name
        || [
            "contextmenu",
            "shellextension",
            "shellext",
            "shellmenu",
            "shell",
        ]
        .iter()
        .any(|tail| base.strip_suffix(tail) == Some(name.as_str()))
}

pub(super) struct Classic {
    pub class: GUID,
    pub key: Key,
    pub(super) dll: PathBuf,
}

// 部分软件把 CLSID 放在子键名, 禁用时仅在默认值前加减号. 此时不能回退到键名激活
// 非空值的语义不明或两个身份不一致也交由 Shell 决定
fn registered_id(handler: &str, value: &str) -> Option<u128> {
    let key = filter::id(handler);
    if handler.trim_start().starts_with('-') {
        return None;
    }
    if value.is_empty() {
        return key;
    }
    let id = filter::id(value)?;
    key.is_none_or(|k| k == id).then_some(id)
}

pub(super) fn candidate(
    key: &Key,
    handler: &str,
    label: Option<&str>,
    blocked: &[String],
    tag: Option<u16>,
) -> Option<Classic> {
    let registration = key
        .open(format!(r"shellex\ContextMenuHandlers\{handler}"))
        .ok()?;
    let value = if missing(registration.get_type("")) {
        String::new()
    } else {
        registration.get_string("").ok()?
    };
    let id = registered_id(handler, &value)?;
    if tag.is_some_and(|wanted| origin::class_tag(id) != wanted)
        || blocked.iter().any(|s| filter::id(s) == Some(id))
    {
        return None;
    }
    for flag in [
        "LegacyDisable",
        "ProgrammaticAccessOnly",
        "Extended",
        "AppliesTo",
    ] {
        if !missing(registration.get_type(flag)) {
            return None;
        }
    }
    let class = GUID::from_u128(id);
    let name = format!("{{{class:?}}}");
    let cls = CLASSES_ROOT.open(format!(r"CLSID\{name}")).ok()?;
    let server = cls.open("InprocServer32").ok()?.get_string("").ok()?;
    let path = Path::new(server.trim().trim_matches('"'));
    let matches = |s: &str| label.is_none_or(|l| alias(s, l));
    if !(matches(handler)
        || cls.get_string("").is_ok_and(|v| matches(&v))
        || path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(matches)
        || path
            .parent()?
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(matches))
        || !policy_allows(&name)
        || !missing(cls.open("TreatAs"))
    {
        return None;
    }
    let dll = local_dll(&name)?;
    if dll != path {
        return None;
    }
    Some(Classic {
        class,
        key: key.open("").ok()?,
        dll,
    })
}

// 多个文件类可注册同一处理器. 用实际类标识去重, 不猜同名不同来源的优先顺序
pub(super) fn classic(selection: &Selection, label: &str, blocked: &[String]) -> Option<Classic> {
    let mut found: Option<Classic> = None;
    for class in selection.classes() {
        let Ok(key) = CLASSES_ROOT.open(&class) else {
            continue;
        };
        let Ok(entries) = key.open(r"shellex\ContextMenuHandlers") else {
            continue;
        };
        for (i, handler) in entries.keys().ok()?.enumerate() {
            if i >= 128 {
                return None;
            }
            let Some(item) = candidate(&key, &handler, Some(label), blocked, None) else {
                continue;
            };
            if let Some(old) = &found {
                if old.class != item.class || old.dll != item.dll {
                    return None;
                }
            } else {
                found = Some(item);
            }
        }
    }
    found
}

// 图标仅使用已注册 DLL 同目录, 且文件名与级联名完全对应的本地程序
pub(super) fn icon(label: &str) -> Option<PathBuf> {
    if !xfm_platform::registered_menu_name(label) {
        return None;
    }
    let classic = classic(&Selection::Files(None), label, &[])
        .or_else(|| classic(&Selection::Folders, label, &[]))?;
    let path = classic.dll.with_file_name(format!("{label}.exe"));
    crate::menu_apps::discovery::candidate(&path).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_or_conflicting_handlers_cannot_fall_back_to_the_key_name() {
        let id = "{11223344-5566-7788-9900-aabbccddeeff}";
        let other = "{11223344-5566-7788-9900-aabbccddee00}";
        let expected = Some(0x11223344_5566_7788_9900_aabbccddeeff);
        assert_eq!(registered_id("Tool", id), expected);
        assert_eq!(registered_id(id, ""), expected);
        assert_eq!(registered_id(id, &id.to_ascii_uppercase()), expected);
        assert_eq!(registered_id(id, other), None);
        assert_eq!(registered_id(id, &format!("-{id}")), None);
        assert_eq!(registered_id(&format!("-{id}"), id), None);
        assert_eq!(registered_id("Tool", ""), None);
        assert_eq!(registered_id(id, "invalid"), None);
    }

    #[test]
    fn aliases_allow_registration_suffixes_but_not_parts_of_another_name() {
        for name in [
            "工具箱",
            "工具箱 Shell Extension",
            "工具箱ContextMenuHandler Class",
            "工具箱 ShellMenu",
        ] {
            assert!(alias(name, "工具箱"));
        }
        assert!(alias("sample_context_menu", "Sample"));
        for name in [
            "工具箱 Plus",
            "@工具箱",
            "安全工具箱",
            "工具箱 2",
            "工具箱.dll",
        ] {
            assert!(!alias(name, "工具箱"));
        }
    }
    #[test]
    fn file_folder_and_extension_contracts_do_not_leak_to_other_selections() {
        let files = Selection::Files(Some(".TXT".into()));
        assert!(files.accepts(".txt") && files.accepts("*"));
        assert!(!files.accepts(".zip") && !files.accepts("Directory"));
        assert!(!Selection::Files(None).accepts(".txt"));
        assert!(Selection::Folders.accepts("directory"));
        assert!(!Selection::Folders.accepts("*"));
        assert!(!Selection::Folders.accepts(r"Directory\Background"));
        assert!(Selection::inspect(&[]).is_none());
    }
}
