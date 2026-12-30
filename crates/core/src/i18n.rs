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

// 默认简体中文直接使用键名. 仅在切换语言或校验外部语言包时构建索引
fn bundled() -> &'static Bundled {
    static INDEX: OnceLock<Bundled> = OnceLock::new();
    INDEX.get_or_init(build_index)
}

fn build_index() -> Bundled {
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
    external: Vec<Strings>,
    issues: Vec<PackIssue>,
    directory: Option<std::path::PathBuf>,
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
        bundled().get(key).map_or(key, |row| row[language - 1])
    }
}
#[derive(Debug)]
pub struct PackIssue {
    pub file: String,
    failure: Failure,
}
#[derive(Debug)]
enum Failure {
    Message(&'static str),
    Json(usize, usize),
}
impl PackIssue {
    pub fn reason(&self) -> String {
        match self.failure {
            Failure::Message(key) => tr(key).into(),
            Failure::Json(line, column) => render(
                "JSON 格式错误, 第 {} 行, 第 {} 列",
                &[line.to_string(), column.to_string()],
            ),
        }
    }
}
pub fn pack_directory() -> Option<&'static Path> {
    LOCALE.get()?.directory.as_deref()
}
pub fn pack_issues() -> &'static [PackIssue] {
    LOCALE.get().map_or(&[], |l| &l.issues)
}
const READ_ERROR: Failure = Failure::Message("无法读取文件, 请使用普通文件并检查权限");
const DIR_ERROR: Failure = Failure::Message("无法读取语言包目录");
const LARGE: Failure = Failure::Message("文件超过 1 MiB");
const MAX_BYTES: u64 = 1_048_576;

fn read_pack(path: &Path, id: &str, budget: u64) -> Result<(Pack, u64), Failure> {
    let meta = path.symlink_metadata().map_err(|_| READ_ERROR)?;
    if !meta.is_file() {
        return Err(READ_ERROR);
    }
    if meta.len() > MAX_BYTES {
        return Err(LARGE);
    }
    let total = Failure::Message("语言包总大小超过 8 MiB");
    if meta.len() > budget {
        return Err(total);
    }
    let mut data = vec![];
    fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut data))
        .map_err(|_| READ_ERROR)?;
    let bytes = data.len() as u64;
    if bytes > MAX_BYTES {
        return Err(LARGE);
    }
    if bytes > budget {
        return Err(total);
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Format {
        Named(Pack),
        Flat(Strings),
    }
    let pack = match serde_json::from_slice(&data) {
        Ok(Format::Named(pack)) => pack,
        Ok(Format::Flat(strings)) => Pack {
            name: id.to_owned(),
            strings,
        },
        Err(e) if e.is_data() => {
            return Err(Failure::Message(
                "请使用字符串词典或包含 name 和 strings 的对象",
            ));
        }
        Err(e) => return Err(Failure::Json(e.line(), e.column())),
    };
    if pack.name.trim().is_empty()
        || pack.name.chars().count() > 30
        || pack.name.chars().any(char::is_control)
    {
        return Err(Failure::Message(
            "语言名称需为 1 到 30 个字符, 不能含控制字符",
        ));
    }
    Ok((pack, bytes))
}
fn pack_files(dir: &Path, issues: &mut Vec<PackIssue>) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let mut warn = |failure| {
        issues.push(PackIssue {
            file: "lang".into(),
            failure,
        })
    };
    let entries = match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return files,
        Ok(m) if m.is_dir() => fs::read_dir(dir).ok(),
        _ => None,
    };
    let Some(entries) = entries else {
        warn(DIR_ERROR);
        return files;
    };
    for (i, entry) in entries.enumerate() {
        if i == 64 {
            warn(Failure::Message("仅检查前 64 个目录项"));
            break;
        }
        match entry {
            Ok(e) => files.push(e.path()),
            Err(_) => warn(DIR_ERROR),
        }
    }
    files.sort();
    files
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
    let mut external = Vec::new();
    let mut issues = Vec::new();
    if let Some(root) = root {
        let mut budget = 8 * MAX_BYTES;
        for path in pack_files(&root.join("lang"), &mut issues) {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let mut reject = |failure| {
                issues.push(PackIssue {
                    file: file.replace(char::is_control, " "),
                    failure,
                })
            };
            let lower = file.to_ascii_lowercase();
            if !file.ends_with(".json") {
                if lower.ends_with(".json") || lower.ends_with(".json.txt") {
                    reject(Failure::Message("扩展名请使用小写 .json"));
                }
                continue;
            }
            let id = &file[..file.len() - 5];
            if id.is_empty()
                || id.len() > 32
                || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                reject(Failure::Message(
                    "文件名仅支持 1 到 32 个英文字母, 数字或连字符",
                ));
                continue;
            }
            if options.iter().any(|(k, _)| k.eq_ignore_ascii_case(id)) {
                reject(Failure::Message("语言 ID 与内置或已加载的语言重复"));
                continue;
            }
            let (mut pack, bytes) = match read_pack(&path, id, budget) {
                Ok(result) => result,
                Err(e) => {
                    reject(e);
                    continue;
                }
            };
            pack.strings.retain(|k, v| {
                bundled().contains_key(k.as_str())
                    && !v.trim().is_empty()
                    && v.len() <= 4096
                    && !v.contains('\0')
            });
            if pack.strings.is_empty() {
                reject(Failure::Message("没有有效译文, 请核对中文键和译文"));
                continue;
            }
            budget -= bytes;
            options.push((id.to_owned(), pack.name));
            external.push(pack.strings);
        }
    }
    let automatic = resolve("", system, &options);
    Locale {
        options,
        external,
        directory: root.map(|p| p.join("lang")),
        issues,
        automatic,
        active: AtomicUsize::new(automatic),
    }
}
pub fn init(code: &str, root: Option<&Path>, writable: bool, system: &str) -> &'static str {
    LOCALE.get_or_init(|| {
        let failed = writable
            && root.is_some_and(|p| {
                fs::create_dir(p.join("lang"))
                    .is_err_and(|e| e.kind() != std::io::ErrorKind::AlreadyExists)
            });
        let mut locale = load(root, system);
        if failed && locale.issues.is_empty() {
            locale.issues.push(PackIssue {
                file: "lang".into(),
                failure: DIR_ERROR,
            });
        }
        locale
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
        assert_eq!(bundled().len(), source.len());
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
            ("es.json", "{\n  x}"),
            ("empty.json", r#"{"unknown":"x"}"#),
            ("bad name.json", "{}"),
            ("bad.json", r#"{"name":" ","strings":{}}"#),
            ("de.json.txt", "{}"),
            ("shape.json", r#"{"strings":{"删除":"Löschen"}}"#),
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
        assert_eq!(locale.issues.len(), 7);
        let issue = |name: &str| locale.issues.iter().find(|i| i.file == name).unwrap();
        assert!(matches!(issue("es.json").failure, Failure::Json(2, 3)));
        for (file, part) in [
            ("en-US.json", "重复"),
            ("empty.json", "有效译文"),
            ("bad name.json", "文件名"),
            ("bad.json", "语言名称"),
            ("de.json.txt", "小写"),
            ("shape.json", "strings"),
        ] {
            assert!(matches!(issue(file).failure,Failure::Message(s) if s.contains(part)));
        }
        assert_eq!(locale.lookup(ENGLISH, "删除"), "Delete");
        assert_eq!(locale.lookup(locale.automatic, "删除"), "Supprimer");
        assert_eq!(locale.lookup(locale.automatic, "新建文件夹"), "New folder");
        assert_eq!(locale.lookup(locale.automatic, "unknown"), "unknown");
        let de = resolve("de", "en-US", &locale.options);
        assert_eq!(locale.lookup(de, "删除"), "Löschen");
    }
}
