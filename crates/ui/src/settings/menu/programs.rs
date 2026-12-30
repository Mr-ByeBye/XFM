use super::*;
use gpui_component::checkbox::Checkbox;
use std::sync::Arc;
use xfm_core::menu_apps::{Catalog as Apps, Command, LIMIT, Scope};

pub(super) mod native;
pub(super) mod open_with;
mod quick;
mod view;

#[derive(Default)]
pub(super) struct State {
    draft: Option<Box<Draft>>,
    native: Option<Box<native::Picker>>,
    picker: Option<Box<open_with::Picker>>,
    busy: bool,
    error: Option<&'static str>,
    pub(super) remove: Option<u64>,
}
impl State {
    pub(super) fn editing(&self) -> bool {
        self.picker.is_some() || self.draft.is_some() || self.native.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.busy
    }
    pub(super) fn error(&self) -> Option<&'static str> {
        self.error
    }
}
struct Draft {
    inputs: [Entity<InputState>; 5],
    custom: bool,
    editing: Option<u64>,
    binding: Option<(PathBuf, String)>,
    choices: Vec<Command>,
    installed: Option<Vec<PathBuf>>,
    scope: Scope,
    single: bool,
    pinned: bool,
}
impl Draft {
    fn text(&self, i: usize, cx: &Context<Settings>) -> String {
        self.inputs[i].read(cx).value().trim().to_owned()
    }
    fn path(&self, cx: &Context<Settings>) -> PathBuf {
        PathBuf::from(self.text(0, cx).trim_matches('"'))
    }
    fn fill(&mut self, cmd: &Command, w: &mut Window, cx: &mut Context<Settings>) {
        for (field, value) in self.inputs.iter().zip([
            cmd.program.to_string_lossy().into_owned(),
            cmd.label().to_owned(),
            cmd.extensions.clone(),
            cmd.args.join(" | "),
            cmd.group_label().to_owned(),
        ]) {
            field.update(cx, |s, cx| s.set_value(value, w, cx))
        }
        self.scope = cmd.scope;
        self.single = cmd.single;
        self.pinned = cmd.pinned;
        self.binding = Some((cmd.program.clone(), cmd.digest.clone()));
    }
}
pub(super) fn configured(ws: &Workspace) -> &[Command] {
    ws.menu_programs
        .as_ref()
        .ok()
        .and_then(|v| v.as_ref())
        .map_or(&[], |a| a.commands.as_slice())
}

fn next_id(ws: &Workspace) -> u64 {
    configured(ws)
        .iter()
        .map(|c| c.id)
        .chain(
            ws.menu_order
                .iter()
                .chain(&ws.menu_secondary)
                .filter_map(|s| layout::program_id(s)),
        )
        .max()
        .unwrap_or(0)
}

pub(super) fn command<'a>(ws: &'a Workspace, key: &str) -> Option<&'a Command> {
    let id = layout::program_id(key)?;
    configured(ws).iter().find(|c| c.id == id)
}

pub(super) enum Update {
    Enable(bool),
    Group(String),
    Delete,
}

fn known(path: &std::path::Path) -> Option<&'static str> {
    let name = path.file_name()?;
    [
        "Bandizip",
        "7-Zip",
        "WinRAR",
        "PeaZip",
        "Notepad++",
        "Notepad3",
    ]
    .into_iter()
    .find(|app| {
        if *app == "7-Zip" {
            name.eq_ignore_ascii_case("7zG.exe")
        } else {
            path.file_stem()
                .is_some_and(|s| s.eq_ignore_ascii_case(app))
        }
    })
}

impl Settings {
    pub(in crate::settings) fn program_icons(
        &self,
        owner: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) {
        let ws = owner.read(cx);
        if ws.desktop.view.hide_menu_icons {
            return;
        }
        let mut paths = Vec::new();
        if let Some(picker) = &self.catalog.programs.picker {
            paths.extend(picker.icons(cx));
        } else if let Some(d) = &self.catalog.programs.draft {
            if let Some((p, _)) = &d.binding {
                paths.push(p.as_path())
            } else if let Some(apps) = &d.installed {
                paths.extend(
                    apps.iter()
                        .filter(|p| known(p).is_some())
                        .map(|s| s.as_path()),
                );
            }
        } else {
            paths.extend(configured(ws).iter().map(|c| c.program.as_path()));
        }
        let native = ws
            .menu_order
            .iter()
            .filter_map(|s| layout::source_handler(s))
            .chain(self.catalog.studio.found.iter().copied())
            .chain(
                self.catalog
                    .programs
                    .native
                    .iter()
                    .flat_map(|d| d.found.iter().copied()),
            )
            .chain(
                self.catalog
                    .labels
                    .iter()
                    .filter_map(|s| layout::provider(s).and_then(layout::source_handler)),
            );
        let keys = ws.shell_icons.missing_programs(
            native
                .map(xfm_platform::FileIconKind::MenuExtension)
                .chain(self.catalog.studio.branch_icons())
                .chain(paths.into_iter().map(crate::icons::program_key)),
        );
        if !keys.is_empty() {
            let _ = self.owner_window.update(cx, |_, w, cx| {
                owner.update(cx, |ws, cx| ws.load_shell_icons(keys, w, cx))
            });
        }
    }
    pub(super) fn program_begin(
        &mut self,
        custom: bool,
        command: Option<&Command>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inputs = [
            "选择程序或输入完整路径",
            "菜单名称",
            "留空匹配所有扩展名",
            "{files}",
            "留空显示在主菜单",
        ]
        .map(|s| cx.new(|cx| InputState::new(w, cx).placeholder(tr(s))));
        let mut draft = Box::new(Draft {
            inputs,
            custom,
            editing: command.map(|c| c.id),
            binding: None,
            choices: Vec::new(),
            installed: None,
            scope: Scope::Files,
            single: false,
            pinned: true,
        });
        if let Some(c) = command {
            draft.fill(c, w, cx)
        }
        draft.inputs[0].update(cx, |v, cx| v.focus(w, cx));
        self.catalog.programs = State {
            draft: Some(draft),
            ..State::default()
        };
        if !custom
            && command.is_none()
            && let Some(owner) = self.owner.upgrade()
        {
            let platform = owner.read(cx).browser.platform.clone();
            let id = self
                .catalog
                .programs
                .draft
                .as_ref()
                .map(|d| d.inputs[0].entity_id());
            let job = cx.background_spawn(async move { platform.installed_menu_programs(false) });
            cx.spawn(async move |weak, cx| {
                let apps = job.await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(d) = this.catalog.programs.draft.as_mut()
                        && Some(d.inputs[0].entity_id()) == id
                    {
                        d.installed = Some(apps);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn program_pick(&mut self, folder: bool, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: None,
        });
        self.catalog.programs.busy = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let selected = dialog.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.catalog.programs.busy = false;
                match selected {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            if let Some(picker) = &mut this.catalog.programs.picker {
                                picker.append_path(path, w, cx);
                                this.catalog.programs.error = None;
                            } else {
                                this.program_probe(path, w, cx);
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.catalog.programs.error = Some("无法打开目录选择窗口"),
                }
                cx.notify()
            });
        })
        .detach();
    }

    fn program_probe(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let platform = owner.read(cx).browser.platform.clone();
        self.catalog.programs.busy = true;
        self.catalog.programs.error = None;
        cx.notify();
        let Some(d) = self.catalog.programs.draft.as_ref() else {
            return;
        };
        let id = d.inputs[0].entity_id();
        let automatic = !d.custom && d.editing.is_none();
        let job = cx.background_spawn(async move {
            let path = if automatic
                && path.file_name().is_some_and(|name| {
                    name.eq_ignore_ascii_case("7zFM.exe") || name.eq_ignore_ascii_case("7z.exe")
                }) {
                path.with_file_name("7zG.exe")
            } else {
                path
            };
            let (path, digest) = platform.bind_menu_program(&path)?;
            let mut choices = Vec::new();
            if automatic {
                if path
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("7zg.exe"))
                    && let Ok((fm, hash)) =
                        platform.bind_menu_program(&path.with_file_name("7zFM.exe"))
                {
                    choices = Command::presets(&fm, &hash);
                }
                choices.extend(Command::presets(&path, &digest));
            }
            Ok::<_, std::io::Error>((path, digest, choices))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                let state = &mut this.catalog.programs;
                state.busy = false;
                cx.notify();
                let Some(d) = state.draft.as_mut() else {
                    return;
                };
                if d.inputs[0].entity_id() != id {
                    return;
                }
                let Ok((path, digest, choices)) = result else {
                    state.error = Some("请选择本机应用的 EXE 文件, 或只含一个已知程序的目录");
                    return;
                };
                d.inputs[0].update(cx, |s, cx| {
                    s.set_value(path.to_string_lossy().into_owned(), w, cx)
                });
                d.binding = Some((path.clone(), digest.clone()));
                if d.editing.is_some() {
                    return;
                }
                d.choices = choices;
                if d.choices.is_empty() {
                    let mut c = Command::custom(path);
                    c.digest = digest;
                    d.fill(&c, w, cx)
                }
            });
        })
        .detach();
    }
    fn program_save(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut cmds = configured(owner.read(cx)).to_vec();
        let Some(d) = self.catalog.programs.draft.as_ref() else {
            return;
        };
        let Some((path, digest)) = d.binding.as_ref() else {
            return;
        };
        if d.path(cx) != *path {
            self.catalog.programs.error = Some("程序路径已更改, 请重新识别");
            cx.notify();
            return;
        }
        let mut next = next_id(owner.read(cx));
        let mut additions = Vec::new();
        if !d.choices.is_empty() {
            additions.extend(d.choices.iter().filter(|c| c.enabled).cloned())
        } else {
            let mut c = Command::custom(path.clone());
            c.digest = digest.clone();
            c.title = d.text(1, cx);
            let Some(types) = open_with::normalize(&d.text(2, cx)) else {
                self.catalog.programs.error = Some("请检查扩展名, 例如 txt md json");
                cx.notify();
                return;
            };
            c.extensions = types;
            c.args = d
                .text(3, cx)
                .split('|')
                .map(|s| s.trim().to_owned())
                .collect();
            let group = d.text(4, cx);
            c.pinned = group.is_empty() || d.pinned;
            let custom = d.editing.map_or(d.custom, |id| {
                cmds.iter()
                    .any(|old| old.id == id && old.command_group().is_some())
            });
            if custom {
                c.set_command_group(if group == tr("自定义命令") {
                    ""
                } else {
                    &group
                });
            } else if group == tr("打开方式") {
                c.group = "打开方式".into();
            } else {
                c.group = group;
            }
            c.single = d.single;
            c.scope = d.scope;
            if let Some(id) = d.editing {
                let Some(i) = cmds.iter().position(|c| c.id == id) else {
                    return;
                };
                let old = cmds.remove(i);
                c.id = old.id;
                c.enabled = old.enabled;
                if c.opener() && c.program == old.program && c.digest == old.digest {
                    for ext in old.default_for.split_ascii_whitespace() {
                        c.set_default(ext, true);
                    }
                }
                if old.template && old.args == c.args {
                    if old.label() == c.title {
                        c.template = true;
                        c.title = old.title;
                    } else {
                        c.template = c.archive_preset();
                    }
                }
                cmds.insert(i, c);
            } else {
                additions.push(c)
            }
        }
        for mut c in additions {
            if let Some(old) = cmds.iter_mut().find(|v| {
                v.program
                    .as_os_str()
                    .eq_ignore_ascii_case(c.program.as_os_str())
                    && v.args == c.args
                    && v.command_group() == c.command_group()
                    && v.extensions == c.extensions
                    && v.scope == c.scope
                    && v.single == c.single
            }) {
                old.enabled = true;
                old.digest = c.digest;
                continue;
            }
            next = next.saturating_add(1);
            c.id = next;
            cmds.push(c);
        }
        self.program_commit(cmds, cx)
    }
    pub(super) fn program_update(&mut self, id: u64, op: Update, cx: &mut Context<Self>) {
        if self.catalog.programs.busy() {
            return;
        }
        if self.catalog.programs.editing() {
            self.catalog.programs.error = Some("请先应用或取消当前编辑");
            cx.notify();
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut cmds = configured(owner.read(cx)).to_vec();
        let Some(i) = cmds.iter().position(|c| c.id == id) else {
            return;
        };
        match op {
            Update::Enable(on) => cmds[i].enabled = on,
            Update::Group(group) => {
                cmds[i].pinned = group.is_empty();
                if cmds[i].command_group().is_some() {
                    cmds[i].set_command_group(&group);
                } else {
                    cmds[i].group = group;
                }
            }
            Update::Delete => {
                if self.catalog.programs.remove != Some(id) {
                    self.catalog.programs.remove = Some(id);
                    cx.notify();
                    return;
                }
                cmds.remove(i);
            }
        }
        self.program_commit(cmds, cx);
    }
    pub(super) fn program_commit(&mut self, commands: Vec<Command>, cx: &mut Context<Self>) {
        self.commit_commands(commands, Vec::new(), None, cx);
    }
    pub(super) fn commit_group(
        &mut self,
        commands: Vec<Command>,
        edit: groups::EditGroup,
        cx: &mut Context<Self>,
    ) {
        self.commit_commands(commands, Vec::new(), Some(edit), cx);
    }
    fn commit_commands(
        &mut self,
        commands: Vec<Command>,
        added: Vec<quick::Added>,
        edit: Option<groups::EditGroup>,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let (Some(root), Ok(previous)) = (ws.zip_profile.clone(), ws.menu_programs.clone()) else {
            return;
        };
        if ws.session_writer.is_none() || self.catalog.programs.busy {
            return;
        }
        let data = Arc::new(Apps {
            version: 1,
            revision: previous
                .as_ref()
                .map_or(1, |a| a.revision.saturating_add(1)),
            commands,
        });
        let reveal = added.first().map(|item| item.id).or_else(|| {
            self.catalog
                .programs
                .draft
                .as_ref()
                .and_then(|d| d.editing)
                .or_else(|| {
                    data.commands
                        .iter()
                        .find(|c| !configured(ws).iter().any(|old| old.id == c.id))
                        .map(|c| c.id)
                })
        });
        let placements = data
            .commands
            .iter()
            .filter(|cmd| {
                let old = configured(ws).iter().find(|c| c.id == cmd.id);
                let opener = |c: &Command| c.opener() && c.group == "打开方式";
                (opener(cmd) && old.is_none_or(|old| old.pinned != cmd.pinned))
                    || (cmd.pinned && old.is_some_and(|old| !old.pinned && opener(old)))
            })
            .map(|cmd| (format!("app:{}", cmd.id), cmd.pinned))
            .collect::<Vec<_>>();
        let owner_window = self.owner_window;
        let state = &mut self.catalog.programs;
        cx.notify();
        if !data.valid() {
            state.error = Some(if data.commands.len() > LIMIT {
                "最多添加 64 条命令"
            } else {
                "请检查名称, 扩展名和参数占位符"
            });
            return;
        }
        state.busy = true;
        state.error = None;
        let job = cx.background_spawn(async move {
            xfm_filesystem::menu_programs::save(&root, previous.as_deref(), &data).map(|_| data)
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let ok = result.is_ok();
            if let Ok(data) = result {
                let _ = owner.update(cx, |ws, cx| {
                    prune_app_layout(
                        &mut ws.menu_order,
                        &mut ws.menu_groups,
                        &mut ws.menu_hides,
                        &data.commands,
                    );
                    ws.menu_secondary.retain(|k| {
                        layout::program_id(k)
                            .is_none_or(|id| data.commands.iter().any(|c| c.id == id))
                    });
                    for (key, main) in placements {
                        ws.menu_secondary.retain(|s| s != &key);
                        if main {
                            quick::show_on_main(&mut ws.menu_hides, &key);
                        } else {
                            ws.menu_secondary.push(key)
                        }
                    }
                    for item in &added {
                        item.place(ws);
                    }
                    if let Some(edit) = edit {
                        edit.apply(ws);
                    }
                    ws.menu_programs = Ok(Some(data));
                    cx.notify()
                });
            }
            if ok {
                let _ = owner_window.update(cx, |_, window, cx| owner.read(cx).remember(window));
            }
            let _ = weak.update(cx, |this, cx| {
                if ok {
                    this.catalog.programs = State::default();
                    this.catalog.reset_history();
                    this.catalog.editor.revision = this.catalog.editor.revision.wrapping_add(1);
                    this.catalog.editor.at = None;
                    if let Some(id) = reveal {
                        this.catalog.studio.select_app(id);
                        this.locate_program(id, cx)
                    }
                } else {
                    this.catalog.programs.busy = false;
                    this.catalog.programs.error = Some("保存失败, 请检查配置权限或重新启动 XFM")
                }
                cx.notify()
            });
        })
        .detach();
    }
}
