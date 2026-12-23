//! 只有代码中明确标记的界面文案才查词典. 文件名, 路径和用户输入不参与查找.
use serde::Deserialize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{collections::HashMap, fs, io::Read, path::Path, sync::OnceLock};
type Strings = HashMap<String, String>;
type Bundled = HashMap<&'static str, [&'static str; 3]>;
static LOCALE: OnceLock<Locale> = OnceLock::new();
const BUILTIN: [(&str, &str); 4] = [
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
    ("en-US", "English"),
    ("ja-JP", "日本語"),
];
const ENGLISH: usize = 2;

fn bundled() -> Bundled {
    // build.rs 已验证每行包含一个键和三份译文. 直接借用程序中的文本, 切换语言时共用索引.
    let data = include_str!(concat!(env!("OUT_DIR"), "/translations.bin"));
    let count = env!("XFM_TRANSLATION_COUNT").parse().unwrap_or_default();
    let mut table = Bundled::with_capacity(count);
    let mut fields = data.split_terminator('\0');
    while let (Some(key), Some(tw), Some(en), Some(ja)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    {
        table.insert(key, [tw, en, ja]);
    }
    table
}
#[derive(Deserialize)]
struct Pack {
    name: String,
    strings: Strings,
}
struct Locale {
    active: AtomicUsize,
    automatic: usize,
    options: Vec<(String, String)>,
    bundled: Bundled,
    external: Vec<Strings>,
}
impl Locale {
    fn lookup<'a>(&'a self, index: usize, key: &'a str) -> &'a str {
        if index == 0 {
            return key;
        }
        let language = if index < BUILTIN.len() {
            index
        } else {
            if let Some(value) = self.external[index - BUILTIN.len()].get(key) {
                return value;
            }
            ENGLISH
        };
        self.bundled.get(key).map_or(key, |row| row[language - 1])
    }
}
fn read_pack(path: &Path) -> Option<Pack> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut data = vec![];
    fs::File::open(path)
        .ok()?
        .take(1_048_577)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > 1_048_576 {
        return None;
    }
    let pack = match serde_json::from_slice::<Pack>(&data) {
        Ok(pack) => pack,
        Err(_) => Pack {
            name: path.file_stem()?.to_str()?.to_owned(),
            strings: serde_json::from_slice(&data).ok()?,
        },
    };
    if pack.strings.is_empty() {
        return None;
    }
    if pack.name.trim().is_empty()
        || pack.name.chars().count() > 30
        || pack.name.chars().any(char::is_control)
    {
        return None;
    }
    Some(pack)
}
fn resolve(request: &str, system: &str, options: &[(String, String)]) -> usize {
    let lookup = |s: &str| {
        options
            .iter()
            .position(|(id, _)| id.eq_ignore_ascii_case(s))
    };
    if let Some(id) = lookup(request) {
        return id;
    }
    let system = system.replace('_', "-").to_ascii_lowercase();
    if let Some(id) = lookup(&system) {
        return id;
    }
    let mut parts = system.split('-');
    let base = parts.next().unwrap_or_default();
    let code = match base {
        "zh" => {
            if parts.any(|p| matches!(p, "hant" | "tw" | "hk" | "mo")) {
                "zh-TW"
            } else {
                "zh-CN"
            }
        }
        "ja" => "ja-JP",
        _ => base,
    };
    lookup(code).unwrap_or(ENGLISH)
}
fn load(root: Option<&Path>, system: &str) -> Locale {
    let mut options: Vec<_> = BUILTIN
        .iter()
        .map(|(id, name)| (id.to_string(), name.to_string()))
        .collect();
    let bundled = bundled();
    let mut external = Vec::new();
    if let Some(dir) = root
        .map(|p| p.join("lang"))
        .filter(|p| p.symlink_metadata().is_ok_and(|m| m.is_dir()))
        && let Ok(entries) = fs::read_dir(dir)
    {
        let mut files = entries
            .flatten()
            .take(64)
            .map(|e| e.path())
            .collect::<Vec<_>>();
        files.sort();
        let mut budget = 8 * 1024 * 1024;
        for path in files {
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().is_none_or(|e| e != "json")
                || id.is_empty()
                || id.len() > 32
                || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                || options.iter().any(|(k, _)| k.eq_ignore_ascii_case(id))
            {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.len() > budget {
                continue;
            }
            let Some(mut pack) = read_pack(&path) else {
                continue;
            };
            pack.strings.retain(|k, v| {
                bundled.contains_key(k.as_str())
                    && !v.trim().is_empty()
                    && v.len() <= 4096
                    && !v.contains('\0')
            });
            if pack.strings.is_empty() {
                continue;
            }
            budget -= meta.len();
            options.push((id.to_owned(), pack.name));
            external.push(pack.strings);
        }
    }
    let automatic = resolve("", system, &options);
    Locale {
        options,
        bundled,
        external,
        automatic,
        active: AtomicUsize::new(automatic),
    }
}
pub fn init(code: &str, root: Option<&Path>, writable: bool, system: &str) -> &'static str {
    LOCALE.get_or_init(|| {
        if writable
            && let Some(root) = root
            && let Err(error) = fs::create_dir(root.join("lang"))
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            eprintln!("XFM lang: {error}");
        }
        load(root, system)
    });
    select(code)
}
pub fn select(code: &str) -> &'static str {
    let Some(l) = LOCALE.get() else {
        return "zh-CN";
    };
    let index = l
        .options
        .iter()
        .position(|(id, _)| id.eq_ignore_ascii_case(code))
        .unwrap_or(l.automatic);
    l.active.store(index, Ordering::Relaxed);
    &l.options[index].0
}
pub fn options() -> &'static [(String, String)] {
    LOCALE.get().map_or(&[], |l| &l.options)
}
pub fn system_name() -> &'static str {
    LOCALE
        .get()
        .map_or("", |l| l.options[l.automatic].1.as_str())
}
pub fn tr(key: &'static str) -> &'static str {
    let Some(l) = LOCALE.get() else { return key };
    l.lookup(l.active.load(Ordering::Relaxed), key)
}
// 占位符按原顺序填充, 只拼接独立的值, 避免文件名里的大括号被二次解释
pub fn render(key: &'static str, values: &[String]) -> String {
    interpolate(tr(key), values)
        .or_else(|| interpolate(key, values))
        .unwrap_or_else(|| key.into())
}
fn interpolate(template: &str, values: &[String]) -> Option<String> {
    let mut rest = template;
    let mut out = String::with_capacity(rest.len());
    for value in values {
        let (before, tail) = rest.split_once('{')?;
        rest = tail.split_once('}')?.1;
        out.push_str(before);
        out.push_str(value);
    }
    if rest.contains('{') {
        return None;
    }
    out.push_str(rest);
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_languages_and_placeholders() {
        let l = load(None, "zh-Hant-HK");
        let source: Strings =
            serde_json::from_str(include_str!("../../../locales/zh-CN.json")).unwrap();
        assert_eq!(l.bundled.len(), source.len());
        for (i, data) in [
            include_str!("../../../locales/zh-TW.json"),
            include_str!("../../../locales/en-US.json"),
            include_str!("../../../locales/ja-JP.json"),
        ]
        .into_iter()
        .enumerate()
        {
            let code = BUILTIN[i + 1].0;
            let map: Strings = serde_json::from_str(data).unwrap();
            assert_eq!(source.len(), map.len(), "{code}");
            assert!(source.keys().all(|k| map.contains_key(k)), "{code}");
            for (key, value) in map {
                assert_eq!(l.lookup(0, &key), key);
                assert_eq!(l.lookup(i + 1, &key), value, "{code} {key}");
                assert!(!value.trim().is_empty(), "{code} {key}");
                assert!(!value.contains('\u{fffd}'), "{code} {key}");
                if code == "zh-TW" {
                    assert_eq!(
                        key.matches('?').count(),
                        value.matches('?').count(),
                        "{code} {key}"
                    );
                }
                assert_eq!(
                    key.matches('{').count(),
                    value.matches('{').count(),
                    "{code} {key}"
                );
            }
        }
        assert_eq!(
            interpolate("{} {} ", &["{name}".into(), "two".into()]).unwrap(),
            "{name} two "
        );
        for (locale, want) in [
            ("zh_CN", 0),
            ("zh-HK", 1),
            ("zh-Hant", 1),
            ("zh-SG", 0),
            ("en-GB", 2),
            ("fr-FR", 2),
            ("ja", 3),
        ] {
            assert_eq!(resolve("", locale, &l.options), want)
        }
        assert_eq!(resolve("en-US", "zh-CN", &l.options), 2);
        assert_eq!(resolve("../../en-US", "ja-JP", &l.options), 3);
    }

    #[test]
    fn external_packs_keep_overrides_and_fall_back_to_english() {
        let root = std::env::temp_dir().join(format!("xfm-i18n-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("lang");
        fs::create_dir(&dir).unwrap();
        let files = [
            (
                "fr.json",
                r#"{"name":"Français","strings":{"删除":"Supprimer","新建文件夹":" ","unknown":"no"}}"#,
            ),
            ("de.json", r#"{"删除":"Löschen"}"#),
            ("en-US.json", r#"{"删除":"ignored"}"#),
        ];
        for (name, data) in files {
            fs::write(dir.join(name), data).unwrap();
        }
        let locale = load(Some(&root), "fr");
        for (name, _) in files {
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
        assert_eq!(locale.options.len(), BUILTIN.len() + 2);
        assert_eq!(locale.lookup(ENGLISH, "删除"), "Delete");
        assert_eq!(locale.lookup(locale.automatic, "删除"), "Supprimer");
        assert_eq!(locale.lookup(locale.automatic, "新建文件夹"), "New folder");
        assert_eq!(locale.lookup(locale.automatic, "unknown"), "unknown");
        let de = resolve("de", "en-US", &locale.options);
        assert_eq!(locale.lookup(de, "删除"), "Löschen");
    }
}
