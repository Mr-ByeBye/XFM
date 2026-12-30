use super::*;
use gpui_component::input::InputEvent;
use std::path::Path;
use xfm_platform::MenuRecommendation;

mod panel;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Suggested,
    Installed,
    Manual,
}

struct Choice {
    path: Option<PathBuf>,
    title: String,
    origin: Origin,
    checked: bool,
}

impl Choice {
    fn new(path: Option<PathBuf>, name: Option<String>, origin: Origin) -> Self {
        let app = name
            .or_else(|| {
                let p = path.as_deref()?;
                Some(known(p).map(String::from).unwrap_or_else(|| {
                    p.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }))
            })
            .unwrap_or_default();
        let title = tr("用 {app} 打开").replace("{app}", &app);
        Self {
            path,
            title,
            origin,
            checked: false,
        }
    }

    fn matches(&self, search: &str) -> bool {
        search.is_empty()
            || self.title.to_lowercase().contains(search)
            || self
                .path
                .as_ref()
                .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(search))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    Main,
    Secondary,
    Only,
}

pub(super) struct Picker {
    extensions: Entity<InputState>,
    filter: Entity<InputState>,
    entries: Vec<Choice>,
    scroll: gpui::ScrollHandle,
    placement: Placement,
    title: Entity<InputState>,
    loading: bool,
    asked: String,
    failed: bool,
    _subscriptions: [gpui::Subscription; 2],
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

pub(in crate::settings::menu) fn normalize(input: &str) -> Option<String> {
    if input.len() > 2048 {
        return None;
    }
    let mut result = Vec::new();
    for s in input
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
        .filter(|s| !s.is_empty())
    {
        let s = s
            .strip_prefix("*.")
            .or_else(|| s.strip_prefix('.'))
            .unwrap_or(s);
        if s.is_empty()
            || s.len() > 64
            || !s.chars().all(|c| c.is_alphanumeric() || "_-+".contains(c))
        {
            return None;
        }
        let ext = s.to_ascii_lowercase();
        if !result.contains(&ext) {
            result.push(ext);
        }
    }
    let s = result.join(" ");
    (s.len() <= 512 && (!s.is_empty() || input.trim().is_empty())).then_some(s)
}

// 重新查询时保留手选路径及已勾选项. 只按完整路径合并, 同名的便携版和安装版各自独立
fn combine(
    old: Vec<Choice>,
    recommended: Vec<MenuRecommendation>,
    installed: Vec<PathBuf>,
) -> Vec<Choice> {
    let mut list = Vec::new();
    let add = |list: &mut Vec<Choice>, entry: Choice| {
        if let Some(path) = &entry.path
            && let Some(item) = list
                .iter_mut()
                .find(|e| e.path.as_ref().is_some_and(|p| same(p, path)))
        {
            item.checked |= entry.checked;
            if entry.origin == Origin::Suggested {
                item.origin = entry.origin;
                item.title = entry.title;
            }
            return;
        }
        list.push(entry);
    };
    for entry in old
        .into_iter()
        .filter(|e| e.origin == Origin::Manual || e.checked)
    {
        add(
            &mut list,
            Choice {
                origin: Origin::Manual,
                ..entry
            },
        );
    }
    for app in recommended {
        add(
            &mut list,
            Choice::new(
                app.path,
                Some(app.name),
                if app.recommended {
                    Origin::Suggested
                } else {
                    Origin::Installed
                },
            ),
        )
    }
    for path in installed {
        add(&mut list, Choice::new(Some(path), None, Origin::Installed))
    }
    list
}

impl Picker {
    fn extensions(&self, cx: &Context<Settings>) -> Option<String> {
        normalize(&self.extensions.read(cx).value())
    }
    fn search(&self, cx: &Context<Settings>) -> String {
        self.filter.read(cx).value().trim().to_lowercase()
    }
    pub(super) fn icons<'a>(&'a self, cx: &Context<Settings>) -> impl Iterator<Item = &'a Path> {
        let query = self.search(cx);
        self.entries
            .iter()
            .filter(move |e| e.matches(&query))
            .filter_map(|e| e.path.as_deref())
            .take(8)
    }
    pub(super) fn append_path(
        &mut self,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let mut entry = if let Some(i) = self
            .entries
            .iter()
            .position(|e| e.path.as_ref().is_some_and(|p| same(p, &path)))
        {
            self.entries.remove(i)
        } else {
            Choice::new(Some(path), None, Origin::Manual)
        };
        entry.checked = true;
        self.title
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.entries.insert(0, entry);
        self.filter
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
    }
}

impl Settings {
    pub(in crate::settings::menu) fn begin_open_with(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sample = &self.catalog;
        let ext = if !matches!(sample.scope(), plan::Scope::All | plan::Scope::Current) {
            Some(sample.studio.extension().to_owned())
        } else if sample.editor.kind == plan::Scope::File && !sample.editor.multi {
            Path::new(&sample.sample)
                .extension()
                .and_then(|s| s.to_str())
                .and_then(normalize)
        } else {
            None
        }
        .unwrap_or_else(|| "txt".into());
        let extensions = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(ext)
                .placeholder(tr("留空匹配所有扩展名"))
        });
        let filter = cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索应用或输入 EXE 路径")));
        let changes = cx.subscribe_in(&extensions, w, |this, _, e, _, cx| match e {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.load_open_with(cx),
            _ => {}
        });
        let search = cx.subscribe_in(&filter, w, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(p) = &this.catalog.programs.picker
            {
                p.scroll.set_offset(gpui::point(px(0.), px(0.)));
                cx.notify();
            }
        });
        self.catalog.programs = State {
            picker: Some(Box::new(Picker {
                extensions,
                filter,
                entries: Vec::new(),
                placement: Placement::Main,
                title: cx.new(|cx| InputState::new(w, cx).placeholder(tr("菜单名称"))),
                scroll: gpui::ScrollHandle::new(),
                asked: String::new(),
                failed: false,
                loading: false,
                _subscriptions: [changes, search],
            })),
            ..State::default()
        };
        self.load_open_with(cx)
    }

    fn load_open_with(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let platform = owner.read(cx).browser.platform.clone();
        let state = &mut self.catalog.programs;
        let Some(d) = &mut state.picker else { return };
        if state.busy || d.loading {
            return;
        }
        let Some(ext) = d.extensions(cx) else {
            state.error = Some("请检查扩展名, 例如 txt md json");
            cx.notify();
            return;
        };
        let ext = ext.split_whitespace().next().unwrap_or_default().to_owned();
        d.asked.clone_from(&ext);
        d.loading = true;
        state.error = None;
        let id = d.extensions.entity_id();
        cx.notify();
        // 只在打开或手动刷新选择器时启动一个 STA. 关闭后不持有窗口和应用列表
        let (tx, rx) = async_channel::bounded(1);
        let worker = std::thread::Builder::new()
            .name("xfm-open-with".into())
            .spawn(move || {
                let recommended = if ext.is_empty() {
                    Ok(Vec::new())
                } else {
                    platform.recommended_menu_programs(&ext)
                };
                if !tx.is_closed() {
                    let _ = tx.try_send((recommended, platform.installed_menu_programs(true)));
                }
            });
        if worker.is_err() {
            d.loading = false;
            d.failed = true;
            return;
        }
        cx.spawn(async move |weak, cx| {
            let results = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                let Some(d) = &mut this.catalog.programs.picker else {
                    return;
                };
                if d.extensions.entity_id() != id {
                    return;
                }
                d.loading = false;
                match results {
                    Ok((apps, other)) => {
                        d.failed = apps.is_err();
                        d.entries = combine(
                            std::mem::take(&mut d.entries),
                            apps.unwrap_or_default(),
                            other,
                        );
                        d.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    }
                    Err(_) => d.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_open_with(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let platform = ws.browser.platform.clone();
        let state = &mut self.catalog.programs;
        let Some(picker) = &state.picker else { return };
        if state.busy || picker.loading {
            return;
        }
        let Some(extensions) = picker.extensions(cx) else {
            state.error = Some("请检查扩展名, 例如 txt md json");
            cx.notify();
            return;
        };
        let choices: Vec<_> = picker
            .entries
            .iter()
            .filter(|e| e.checked)
            .filter_map(|c| {
                let path = c.path.clone()?;
                let title = if c.origin == Origin::Manual {
                    quick::default_title(&path, false, &extensions)
                } else {
                    c.title.clone()
                };
                Some((path, title))
            })
            .collect();
        if choices.is_empty() {
            return;
        }
        if choices.len() > LIMIT {
            state.error = Some("最多添加 64 条命令");
            cx.notify();
            return;
        }
        let placement = picker.placement;
        let pinned = placement == Placement::Main;
        let title_override = picker.title.read(cx).value().trim().to_owned();
        let rename = choices.len() == 1 && !title_override.is_empty();
        let id = picker.extensions.entity_id();
        let previous = ws.menu_programs.clone();
        state.busy = true;
        state.error = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let mut additions = Vec::new();
            for (path, title) in choices {
                let (program, digest) = platform.bind_menu_program(&path)?;
                if !same(&path, &program) {
                    return Err(std::io::ErrorKind::InvalidInput.into());
                }
                let title = if rename {
                    title_override.clone()
                } else {
                    title
                };
                let mut cmd = quick::make_command(program, title, &extensions, None, pinned)
                    .map_err(|_| std::io::ErrorKind::InvalidInput)?;
                cmd.digest = digest;
                additions.push(cmd);
            }
            Ok::<_, std::io::Error>(additions)
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |this, cx| {
                let state = &mut this.catalog.programs;
                if state
                    .picker
                    .as_ref()
                    .is_none_or(|p| p.extensions.entity_id() != id)
                {
                    return;
                }
                state.busy = false;
                cx.notify();
                let ws = owner.read(cx);
                if previous.as_ref().ok() != ws.menu_programs.as_ref().ok() {
                    state.error = Some("应用列表已变化, 请重新添加");
                    return;
                }
                let Ok(additions) = result else {
                    state.error = Some("无法绑定所选应用, 请核对程序路径");
                    return;
                };
                let mut cmds = configured(ws).to_vec();
                let ids = if rename {
                    additions
                        .into_iter()
                        .map(|cmd| quick::merge(&mut cmds, cmd, next_id(ws)))
                        .collect()
                } else {
                    merge_open_with(&mut cmds, additions, next_id(ws))
                };
                let placement_changes = ids
                    .into_iter()
                    .filter_map(|id| {
                        let c = cmds.iter().find(|c| c.id == id)?;
                        (c.group == "打开方式").then(|| quick::Added {
                            id,
                            pinned,
                            secondary: placement == Placement::Secondary,
                            label: c.title.clone(),
                        })
                    })
                    .collect();
                this.commit_commands(cmds, placement_changes, None, cx);
            });
        })
        .detach();
    }
}

// 同一程序原有规则已覆盖全部新类型时复用原位置, 不改名或丢失原有类型和分组
fn merge_open_with(
    commands: &mut Vec<Command>,
    additions: Vec<Command>,
    mut next: u64,
) -> Vec<u64> {
    let mut ids = Vec::new();
    for mut cmd in additions {
        let covered = |old: &Command| {
            let Some(ext) = normalize(&old.extensions) else {
                return false;
            };
            ext.is_empty()
                || !cmd.extensions.is_empty()
                    && cmd
                        .extensions
                        .split_whitespace()
                        .all(|s| ext.split_whitespace().any(|existing| s == existing))
        };
        if let Some(old) = commands.iter_mut().find(|c| {
            same(&c.program, &cmd.program)
                && c.args == cmd.args
                && c.opener()
                && !c.single
                && covered(c)
        }) {
            ids.push(old.id);
            old.enabled = true;
            old.digest = cmd.digest;
            old.pinned = cmd.pinned;
            if old.group.is_empty() {
                old.group = cmd.group
            }
            continue;
        }
        next = next.saturating_add(1);
        cmd.id = next;
        ids.push(next);
        commands.push(cmd);
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extensions_accept_common_forms_without_widening_bad_input() {
        assert_eq!(
            normalize(" .TXT; *.md txt,JsOn ").as_deref(),
            Some("txt md json")
        );
        assert_eq!(normalize("  ").as_deref(), Some(""));
        for s in [
            ", ;",
            "*.",
            "*.*",
            "../txt",
            "..md",
            "*.jpg|*.png",
            "txt\0",
            "a/b",
            "*.tar.gz",
        ] {
            assert!(normalize(s).is_none());
        }
    }
    #[test]
    fn suggestions_require_opt_in_and_preserve_distinct_portable_copies() {
        let path = PathBuf::from(r"D:\Portable\Editor.exe");
        let install = PathBuf::from(r"C:\Tools\Editor.exe");
        let mut items = combine(
            Vec::new(),
            vec![
                MenuRecommendation {
                    recommended: true,
                    name: "Editor".into(),
                    path: Some(install.clone()),
                },
                MenuRecommendation {
                    recommended: true,
                    name: "System".into(),
                    path: None,
                },
            ],
            vec![PathBuf::from(r"C:\tools\editor.exe"), path.clone()],
        );
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|v| !v.checked));
        assert!(items[0].origin == Origin::Suggested);
        assert!(items[1].path.is_none());
        assert!(items[2].matches("portable"));
        items[2].checked = true;
        let list = combine(items, Vec::new(), vec![install, path.clone()]);
        assert_eq!(list.len(), 2);
        assert!(list[0].checked && list[0].path.as_ref() == Some(&path));
    }
    #[test]
    fn existing_editors_retain_layout_and_advanced_rules() {
        let path = PathBuf::from(r"D:\Portable\Notepad3.exe");
        let mut editor = Command::custom(path.clone());
        editor.id = 4;
        editor.group = "Editors".into();
        editor.pinned = false;
        let mut advanced = editor.clone();
        advanced.id = 7;
        advanced.args = vec!["--other".into(), "{files}".into()];
        let mut list = vec![advanced.clone(), editor.clone()];
        let mut add = Command::custom(path);
        add.group = "打开方式".into();
        add.extensions = "md txt".into();
        add.digest = "e".repeat(64);
        merge_open_with(&mut list, vec![add.clone()], 15);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], advanced);
        assert_eq!(list[1].id, 4);
        assert_eq!(list[1].group, "Editors");
        assert_eq!(list[1].extensions, editor.extensions);
        assert!(list[1].pinned);
        add.extensions = "png".into();
        add.pinned = false;
        merge_open_with(&mut list, vec![add], 15);
        assert_eq!(list[2].id, 16);
        assert!(!list[2].pinned);
        assert_eq!(list[2].group_label(), tr("打开方式"));
        assert!(list[2].valid());
    }
}
