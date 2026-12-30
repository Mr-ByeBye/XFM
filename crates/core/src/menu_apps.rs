mod archive;
use crate::tr;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub const LIMIT: usize = 64;
pub const MAX_FILES: usize = 256;
// v1 配置拒绝未知字段. 在既有分组中标识显式命令, 与用户输入的本地化同名分组区分
const COMMAND_GROUP: &str = "xfm:command:";
pub const ARCHIVES: &str = "zip 7z rar tar gz bz2 xz tgz zst cab iso jar";
pub const TEXT: &str =
    "txt md log ini cfg csv json xml yaml yml toml rs c cpp h js ts css html py sql";
pub const PEA: [(&str, &str); 7] = [
    ("-ext2browse", "浏览压缩包"),
    ("-add2archive", "添加到压缩包..."),
    ("-add2zip", "压缩为 ZIP"),
    ("-ext2here", "解压到此处"),
    ("-ext2newfolder", "解压到同名文件夹"),
    ("-ext2folder", "智能解压"),
    ("-ext2main", "打开解压设置..."),
];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub enum Scope {
    Files,
    Folders,
    Both,
    Background,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub id: u64,
    pub program: PathBuf,
    pub digest: String,
    pub title: String,
    pub group: String,
    pub args: Vec<String>,
    pub extensions: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_for: String,
    pub scope: Scope,
    pub enabled: bool,
    pub pinned: bool,
    pub single: bool,
    pub template: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub version: u8,
    pub revision: u64,
    pub commands: Vec<Command>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            commands: Vec::new(),
        }
    }
}
impl Catalog {
    pub fn valid(&self) -> bool {
        self.version == 1
            && self.commands.len() <= LIMIT
            && self.commands.iter().enumerate().all(|(i, c)| {
                c.valid()
                    && c.id != 0
                    && self.commands[..i].iter().all(|prev| {
                        prev.id != c.id
                            && !c
                                .default_for
                                .split_ascii_whitespace()
                                .any(|ext| prev.default_for(ext))
                    })
            })
    }
}

#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub path: &'a Path,
    pub folder: bool,
}

impl Command {
    pub fn command_group(&self) -> Option<&str> {
        // 已指定默认打开的旧配置仍按打开方式读取
        if self.template || !self.default_for.is_empty() {
            return None;
        }
        self.group.strip_prefix(COMMAND_GROUP)
    }
    pub fn set_command_group(&mut self, name: &str) {
        self.group = format!("{COMMAND_GROUP}{name}");
    }
    // 只有单纯传入文件路径的打开方式可设为默认, 自定义操作不能隐式执行
    pub fn opener(&self) -> bool {
        !self.template
            && self.command_group().is_none()
            && self.scope == Scope::Files
            && (self.args == ["{files}"]
                || self.args == ["{file}"]
                || self.args == ["+", "{files}"]
                    && self
                        .program
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("Notepad3.exe")))
    }
    pub fn handles(&self, ext: &str) -> bool {
        self.extensions.trim().is_empty()
            || self
                .extensions
                .split([' ', ','])
                .any(|s| s.eq_ignore_ascii_case(ext))
    }
    pub fn default_for(&self, ext: &str) -> bool {
        self.default_for
            .split_ascii_whitespace()
            .any(|s| s.eq_ignore_ascii_case(ext))
    }
    pub fn set_default(&mut self, ext: &str, selected: bool) {
        let mut types: Vec<_> = self
            .default_for
            .split_ascii_whitespace()
            .filter(|s| !s.eq_ignore_ascii_case(ext))
            .collect();
        if selected && self.opener() && self.handles(ext) {
            types.push(ext);
        }
        self.default_for = types.join(" ");
    }
    pub fn custom(program: PathBuf) -> Self {
        let name = program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let editor = ["notepad3", "notepad++"]
            .iter()
            .any(|v| name.eq_ignore_ascii_case(v));
        let title = if editor {
            tr("用 {app} 编辑").replace(
                "{app}",
                if name.eq_ignore_ascii_case("notepad3") {
                    "Notepad3"
                } else {
                    "Notepad++"
                },
            )
        } else {
            name.to_owned()
        };
        let notepad3 = name.eq_ignore_ascii_case("notepad3");
        Self {
            id: 0,
            program,
            digest: String::new(),
            title,
            group: String::new(),
            args: if notepad3 {
                vec!["+".into(), "{files}".into()]
            } else {
                vec!["{files}".into()]
            },
            extensions: if editor { TEXT.into() } else { String::new() },
            default_for: String::new(),
            scope: Scope::Files,
            enabled: true,
            pinned: true,
            single: false,
            template: false,
        }
    }
    pub fn pea(program: PathBuf, flag: &str) -> Self {
        let archive = flag.starts_with("-ext");
        Self {
            template: true,
            title: flag.to_owned(),
            group: "PeaZip".into(),
            args: vec![flag.into(), "{files}".into()],
            extensions: if archive {
                ARCHIVES.into()
            } else {
                String::new()
            },
            scope: if archive { Scope::Files } else { Scope::Both },
            pinned: false,
            ..Self::custom(program)
        }
    }
    pub fn group_label(&self) -> &str {
        if let Some(group) = self.command_group() {
            if group.is_empty() {
                tr("自定义命令")
            } else {
                group
            }
        } else if self.group == "打开方式" {
            tr("打开方式")
        } else {
            &self.group
        }
    }
    pub fn label(&self) -> &str {
        if self.template
            && let Some(name) = self.preset_label()
        {
            return tr(name);
        }
        if self.template
            && let Some((_, name)) = PEA.iter().find(|(flag, _)| *flag == self.title)
        {
            return tr(name);
        }
        &self.title
    }
    pub fn valid(&self) -> bool {
        let plain = |s: &str| s.len() <= 160 && !s.chars().any(char::is_control);
        if self.default_for.len() > 512
            || (!self.default_for.is_empty()
                && (!self.opener()
                    || self.default_for.split_ascii_whitespace().any(|ext| {
                        !self.handles(ext)
                            || !ext
                                .chars()
                                .all(|c| c.is_alphanumeric() || "_-+".contains(c))
                    })))
            || !self.program.is_absolute()
            || self.program.to_str().is_none()
            || self.digest.len() != 64
            || !self.digest.bytes().all(|b| b.is_ascii_hexdigit())
            || self.title.trim().is_empty()
            || !plain(&self.title)
            || !plain(&self.group)
            || self.extensions.len() > 512
            || !self
                .extensions
                .chars()
                .all(|c| c.is_alphanumeric() || " _-+,".contains(c))
            || self.args.is_empty()
            || self.args.len() > 32
        {
            return false;
        }
        if self.template && self.archive_preset() {
            return self.scope
                == if self.args.iter().any(|s| s == "a" || s == "cd") {
                    Scope::Both
                } else {
                    Scope::Files
                };
        }
        if self.template
            && (!PEA.iter().any(|(f, _)| *f == self.title)
                || self
                    .program
                    .file_name()
                    .is_none_or(|s| !s.eq_ignore_ascii_case("peazip.exe"))
                || self.args != [self.title.as_str(), "{files}"])
        {
            return false;
        }
        let mut target = false;
        for part in &self.args {
            if part.is_empty() || part.len() > 1024 || part.chars().any(char::is_control) {
                return false;
            }
            match part.as_str() {
                "{files}" | "{file}" | "{dir}" | "{stem}" | "{name}" => target = true,
                _ if part.contains(['{', '}']) => return false,
                _ => {}
            }
        }
        target
    }
    pub fn matches(&self, items: &[Target<'_>], blank: bool) -> bool {
        if !self.enabled
            || items.is_empty()
            || items.len() > MAX_FILES
            || blank != (self.scope == Scope::Background)
        {
            return false;
        }
        // Notepad3 多选会为每个文件新开一个进程, 限制误操作的影响范围
        if items.len() > 8
            && self
                .program
                .file_name()
                .is_some_and(|v| v.eq_ignore_ascii_case("notepad3.exe"))
        {
            return false;
        }
        let first = items[0].path;
        if items.len() > 1 {
            if self.template
                && !self
                    .program
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("PeaZip.exe"))
                && items.iter().any(|x| x.path.parent() != first.parent())
            {
                return false;
            }
            if self.single
                || self
                    .args
                    .iter()
                    .any(|s| matches!(s.as_str(), "{file}" | "{stem}" | "{name}"))
            {
                return false;
            }
            // PeaZip 批量快捷解压以首包父目录为输出位置, 跨目录仅提供交互选项
            if (self.args.iter().any(|s| s == "{dir}")
                || self
                    .program
                    .file_name()
                    .is_some_and(|v| v.eq_ignore_ascii_case("peazip.exe"))
                    && self.args.iter().any(|s| {
                        ["-ext2here", "-ext2folder", "-ext2newfolder", "-add2zip"]
                            .iter()
                            .any(|flag| s.eq_ignore_ascii_case(flag))
                    }))
                && items.iter().any(|x| {
                    x.path.parent() != first.parent()
                        || x.folder && self.args.iter().any(|s| s == "{dir}")
                })
            {
                return false;
            }
        }
        items.iter().all(|item| {
            if item.folder {
                return self.scope != Scope::Files;
            }
            if !matches!(self.scope, Scope::Files | Scope::Both) {
                return false;
            }
            self.extensions.trim().is_empty()
                || item.path.extension().is_some_and(|ext| {
                    self.extensions
                        .split([' ', ','])
                        .any(|s| !s.is_empty() && ext.eq_ignore_ascii_case(s))
                })
        })
    }
    pub fn expand(&self, items: &[Target<'_>], blank: bool) -> Option<Vec<OsString>> {
        if !self.matches(items, blank) {
            return None;
        }
        let item = items[0];
        let mut args = Vec::new();
        for arg in &self.args {
            match arg.as_str() {
                "{files}" => args.extend(items.iter().map(|x| x.path.as_os_str().to_owned())),
                "{file}" => args.push(item.path.into()),
                "{name}" => args.push(item.path.file_name()?.into()),
                "{stem}" => args.push(item.path.file_stem()?.into()),
                "{dir}" => args.push(
                    if item.folder {
                        item.path
                    } else {
                        item.path.parent()?
                    }
                    .into(),
                ),
                s if self.template && s.contains('{') => args.push(self.archive_arg(s, item)?),
                s => args.push(s.into()),
            }
        }
        Some(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(p: &str) -> Target<'_> {
        Target {
            path: Path::new(p),
            folder: false,
        }
    }
    #[test]
    fn arguments_are_literal_and_mixed_selection_is_not_truncated() {
        let mut c = Command::custom("notepad++.exe".into());
        let inputs = [file("a/1 & 2.txt"), file("a/中文 %PATH%.MD")];
        assert_eq!(
            c.expand(&inputs, false).unwrap(),
            inputs.map(|x| x.path.as_os_str())
        );
        assert!(!c.matches(&[inputs[0], file("a/data.zip")], false));
        c.args = vec![
            "{file}".into(),
            "{dir}".into(),
            "{name}".into(),
            "{stem}".into(),
        ];
        assert!(!c.matches(&inputs, false));
        assert_eq!(
            c.expand(&inputs[..1], false).unwrap(),
            ["a/1 & 2.txt", "a", "1 & 2.txt", "1 & 2"]
        );
    }
    #[test]
    fn notepad3_multifile_is_explicit_and_bounded() {
        let c = Command::custom("Notepad3.exe".into());
        let f = file("sample.txt");
        assert_eq!(
            c.expand(&[f, f], false).unwrap(),
            ["+", "sample.txt", "sample.txt"]
        );
        assert!(!c.matches(&[f; 9], false));
    }
    #[test]
    fn default_is_explicit_per_type_and_requires_a_plain_opener() {
        let mut editor = Command::custom(std::env::current_dir().unwrap().join("Notepad3.exe"));
        editor.digest = "a".repeat(64);
        editor.id = 1;
        editor.extensions = "txt md".into();
        editor.set_default("TXT", true);
        editor.set_default("zip", true);
        assert!(editor.default_for("txt"));
        assert!(!editor.default_for("md"));
        assert!(!editor.default_for("zip"));
        let mut other = editor.clone();
        other.id = 2;
        other.set_default("txt", true);
        let mut catalog = Catalog {
            commands: vec![editor, other],
            ..Default::default()
        };
        assert!(!catalog.valid());
        catalog.commands[0].set_default("Txt", false);
        assert!(catalog.valid());
        catalog.commands[1].args.insert(0, "/custom".into());
        assert!(!catalog.valid());
        catalog.commands[1].set_default("txt", false);
        assert!(catalog.valid());
    }
    #[test]
    fn explicit_actions_and_existing_default_openers_keep_distinct_roles() {
        let mut app = Command::custom(std::env::current_dir().unwrap().join("Editor.exe"));
        app.id = 7;
        app.digest = "a".repeat(64);
        app.extensions = "txt".into();
        app.group = "自定义命令".into();
        app.set_default("txt", true);
        assert!(app.valid() && app.opener() && app.default_for("txt"));
        let mut cmd = app.clone();
        cmd.set_default("txt", false);
        cmd.set_command_group("");
        cmd.set_default("txt", true);
        assert!(cmd.valid() && !cmd.opener() && !cmd.default_for("txt"));
        assert_eq!(cmd.group_label(), tr("自定义命令"));
        assert_eq!(
            cmd.expand(&[file("sample.txt")], false).unwrap(),
            ["sample.txt"]
        );
        cmd.set_command_group("Tools");
        cmd.args = vec!["{file}".into()];
        assert!(cmd.valid() && !cmd.opener());
        assert_eq!(cmd.group_label(), "Tools");
        app.group.clone_from(&cmd.group);
        assert!(app.valid() && app.opener() && app.default_for("txt"));
    }
    #[test]
    fn archive_output_and_folder_context() {
        let paths = [file("a/1.zip"), file("b/2.RAR")];
        let pea = |flag| Command::pea("peazip.exe".into(), flag);
        assert!(!pea("-ext2here").matches(&paths, false));
        assert!(pea("-ext2main").matches(&paths, false));
        assert!(!pea("-ext2main").matches(&[file("x/a.txt")], false));
        let dir = Target {
            path: Path::new("a/folder"),
            folder: true,
        };
        assert!(pea("-add2archive").matches(&[dir], false));
        assert!(!pea("-add2archive").matches(&[dir], true));
        assert!(!pea("-ext2here").matches(&[dir], false));
    }
}
