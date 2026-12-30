//! 打开方式和自定义命令共用的编辑规则
use super::*;
use crate::context_menu::windows::visibility::ALL_FILES;
use std::path::Path;

pub(super) struct Added {
    pub id: u64,
    pub pinned: bool,
    pub secondary: bool,
    pub label: String,
}
impl Added {
    pub fn place(&self, ws: &mut Workspace) {
        self.place_in(&mut ws.menu_secondary, &mut ws.menu_hides);
    }
    fn place_in(&self, other: &mut Vec<String>, rules: &mut xfm_core::MenuHides) {
        let key = format!("app:{}", self.id);
        other.retain(|id| id != &key);
        if self.secondary {
            show_on_main(rules, &key);
            other.push(key);
        } else if !self.pinned {
            rules
                .entry(ALL_FILES.to_string())
                .or_default()
                .insert(key, self.label.clone());
        } else {
            show_on_main(rules, &key);
        }
    }
}

// 重新固定时仅撤销所有文件的隐藏, 不动用户另外指定的类型规则
pub(super) fn show_on_main(rules: &mut xfm_core::MenuHides, key: &str) {
    if let Some(hidden) = rules.get_mut(ALL_FILES) {
        hidden.remove(key);
        if hidden.is_empty() {
            rules.remove(ALL_FILES);
        }
    }
}

fn exe(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
}
pub(super) fn default_title(path: &Path, custom: bool, ext: &str) -> String {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if custom || name.is_empty() {
        return name.to_owned();
    }
    let text = !ext.is_empty()
        && ext.split_whitespace().all(|s| {
            xfm_core::menu_apps::TEXT
                .split_ascii_whitespace()
                .any(|t| s.eq_ignore_ascii_case(t))
        });
    tr(if text {
        "用 {app} 编辑"
    } else {
        "用 {app} 打开"
    })
    .replace("{app}", name)
}
fn add_arg(input: &str, token: &str) -> String {
    let input = input.trim();
    if input.is_empty() || input == "{files}" {
        return token.into();
    }
    if input.ends_with('|') {
        format!("{input} {token}")
    } else {
        format!("{input} | {token}")
    }
}

pub(super) fn make_command(
    path: PathBuf,
    title: String,
    extensions: &str,
    args: Option<&str>,
    pinned: bool,
) -> Result<Command, &'static str> {
    if !exe(&path) {
        return Err("请选择本机程序的 EXE 文件");
    }
    let mut cmd = Command::custom(path);
    cmd.title = title;
    cmd.extensions = open_with::normalize(extensions).ok_or("请检查扩展名, 例如 txt md json")?;
    if let Some(args) = args {
        cmd.set_command_group("");
        cmd.args = args.split('|').map(|arg| arg.trim().to_owned()).collect();
    } else {
        cmd.group = "打开方式".to_owned();
        cmd.pinned = pinned;
    }
    Ok(cmd)
}

// 同程序, 参数和适用文件类型都相同时更新原位置, 不覆盖已有的分组, 默认打开或高级命令
pub(super) fn merge(commands: &mut Vec<Command>, mut entry: Command, next: u64) -> u64 {
    if let Some(old) = commands.iter_mut().find(|old| {
        !old.template
            && !old.single
            && old.scope == entry.scope
            && old
                .program
                .as_os_str()
                .eq_ignore_ascii_case(entry.program.as_os_str())
            && old.args == entry.args
            && old.group == entry.group
            && open_with::normalize(&old.extensions).as_ref() == Some(&entry.extensions)
    }) {
        old.title = entry.title;
        old.pinned = entry.pinned;
        old.digest = entry.digest;
        old.enabled = true;
        return old.id;
    }
    entry.id = next.saturating_add(1);
    let id = entry.id;
    commands.push(entry);
    id
}

impl Settings {
    pub(super) fn argument_menu(&self, busy: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        Button::new("quick-args")
            .small()
            .outline()
            .disabled(busy)
            .label(tr("插入占位符"))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                for (token, label) in [
                    ("{files}", "多个文件"),
                    ("{file}", "单个文件"),
                    ("{dir}", "目录"),
                    ("{name}", "文件名"),
                    ("{stem}", "不含扩展名的文件名"),
                ] {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{token}   {}", tr(label))).on_click(
                            move |_, w, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    if let Some(form) = &this.catalog.programs.draft {
                                        form.inputs[3].update(cx, |input, cx| {
                                            let next = add_arg(&input.value(), token);
                                            input.set_value(next, w, cx);
                                            input.focus(w, cx);
                                        })
                                    }
                                });
                            },
                        ),
                    );
                }
                menu
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_action_uses_the_file_type_instead_of_a_list_of_editors() {
        let app = Path::new(r"D:\Portable\Unknown Third Party.EXE");
        assert_eq!(
            default_title(app, false, "txt MD"),
            tr("用 {app} 编辑").replace("{app}", "Unknown Third Party")
        );
        assert_eq!(
            default_title(app, false, "png"),
            tr("用 {app} 打开").replace("{app}", "Unknown Third Party")
        );
        assert_eq!(default_title(app, true, "txt"), "Unknown Third Party");
        let entry = make_command(app.into(), "Edited".into(), " *.TXT,md ", None, true).unwrap();
        assert_eq!(entry.extensions, "txt md");
        assert_eq!(entry.title, "Edited");
        assert!(entry.opener() && entry.pinned && !entry.handles("zip"));
        assert_eq!(entry.group, "打开方式");
        assert!(make_command(app.into(), "Edited".into(), "*.txt|bat", None, true).is_err());
        assert!(make_command("editor.exe".into(), "Edited".into(), "txt", None, true).is_err());
    }

    #[test]
    fn explicit_command_keeps_its_own_role_with_the_default_arguments() {
        let path = PathBuf::from(r"D:\Apps\Editor.exe");
        let mut app = make_command(path.clone(), "Editor".into(), "txt", None, true).unwrap();
        app.id = 1;
        app.set_default("txt", true);
        let cmd = make_command(path, "Action".into(), "txt", Some("{files}"), true).unwrap();
        assert_eq!(cmd.args, app.args);
        assert!(cmd.pinned && !cmd.opener());
        let mut list = vec![app];
        assert_eq!(merge(&mut list, cmd.clone(), 1), 2);
        assert_eq!(merge(&mut list, cmd, 2), 2);
        assert_eq!(list.len(), 2);
        assert!(list[0].opener() && list[0].default_for("txt"));
        assert!(!list[1].opener());
    }

    #[test]
    fn selected_file_type_takes_precedence_over_old_preset_extensions() {
        let entry = make_command(
            r"D:\Apps\Notepad3.exe".into(),
            "Test".into(),
            "txt",
            None,
            false,
        )
        .unwrap();
        assert_eq!(entry.extensions, "txt");
        assert!(entry.opener() && !entry.pinned && !entry.handles("md"));
        assert!(entry.default_for.is_empty());
    }

    #[test]
    fn opener_without_main_entry_is_not_duplicated_under_other_commands() {
        let mut entry = Added {
            id: 11,
            pinned: false,
            secondary: false,
            label: "Editor".to_owned(),
        };
        let mut other = vec!["app:11".into(), "app:22".into()];
        let mut rules = xfm_core::MenuHides::default();
        entry.place_in(&mut other, &mut rules);
        assert_eq!(other, ["app:22"]);
        assert_eq!(rules[ALL_FILES]["app:11"], "Editor");
        entry.pinned = true;
        entry.place_in(&mut other, &mut rules);
        assert!(rules.is_empty());
        entry.pinned = false;
        entry.place_in(&mut other, &mut rules);
        rules
            .entry("txt".into())
            .or_default()
            .insert("app:11".into(), "Editor".into());
        show_on_main(&mut rules, "app:11");
        assert!(!rules.contains_key(ALL_FILES));
        assert_eq!(rules["txt"]["app:11"], "Editor");
        entry.secondary = true;
        entry.place_in(&mut other, &mut rules);
        assert_eq!(other, ["app:22", "app:11"]);
        assert!(!rules.contains_key(ALL_FILES));
        assert_eq!(rules["txt"]["app:11"], "Editor");
    }

    #[test]
    fn insert_arguments_check_and_merge_do_not_change_other_commands() {
        let path = PathBuf::from(r"C:\Program Files\Unknown.exe");
        assert_eq!(add_arg("{files}", "{file}"), "{file}");
        let args = add_arg("--edit |", "{files}");
        let mut cmd = make_command(path, "Read".into(), "TXT", Some(&args), true).unwrap();
        cmd.digest = "a".repeat(64);
        assert!(cmd.valid());
        assert_eq!(cmd.args, ["--edit", "{files}"]);
        let mut list = Vec::new();
        assert_eq!(merge(&mut list, cmd.clone(), 8), 9);
        cmd.title = "Rename".into();
        assert_eq!(merge(&mut list, cmd.clone(), 9), 9);
        assert_eq!(list[0].title, "Rename");
        cmd.args = vec!["--read-only".into(), "{files}".into()];
        assert_eq!(merge(&mut list, cmd.clone(), 9), 10);
        assert_eq!(list.len(), 2);
        cmd.args = vec!["{unknown}".into()];
        assert!(!cmd.valid());
    }
}
