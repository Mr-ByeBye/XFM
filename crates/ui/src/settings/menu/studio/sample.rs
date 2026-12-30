//! 设置页只在切换样例, 手动刷新或展开未读取的组时查询. 使用临时样例, 绝不传入用户文件
use super::*;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use xfm_platform::{ShellBridge, ShellInteraction, ShellMenuOptions, ShellRow, shell_caption};

#[derive(Default)]
pub(super) struct Snapshot {
    pub origins: HashMap<String, u64>,
    pub entries: Vec<(String, String)>,
    pub children: HashMap<String, Vec<Child>>,
    pub locked: HashSet<String>,
    pub failed: bool,
}

pub(super) struct Child {
    pub id: Option<String>,
    pub label: String,
}

fn branch_id(row: &ShellRow) -> String {
    filter::shell_id(&shell_caption(&row.label), row.submenu, &row.verb)
}

impl Snapshot {
    fn build(root: &[ShellRow], children: &HashMap<u32, Vec<ShellRow>>, scope: &str) -> Self {
        let mut result = Self::default();
        let mut count = HashMap::new();
        for r in root {
            *count.entry(key(&shell_caption(&r.label))).or_insert(0) += 1;
        }
        for r in layout::preview_rows(root, children) {
            let name = shell_caption(&r.label);
            let legacy = branch_id(&r);
            let id = if r.submenu || legacy == OPEN_AS {
                legacy.clone()
            } else if let Some(id) = layout::leaf_id("", &name, &r.verb, scope) {
                id
            } else {
                result.locked.insert(legacy.clone());
                legacy.clone()
            };
            // 同名父项不能可靠定位. 只允许在真实菜单里手动选择
            if !r.enabled || count.get(&key(&name)) != Some(&1) {
                result.locked.insert(id.clone());
            } else if !r.submenu
                && let Some(source) = r.origin
                && layout::leaf_parts(&id).is_some()
            {
                result.origins.insert(id.clone(), source);
            }
            if let Some(rows) = children.get(&r.id) {
                let source = r.origin.or_else(|| layout::mirrored_source(root, rows));
                let mut items = vec![];
                let mut ids = HashMap::new();
                for row in rows {
                    let label = shell_caption(&row.label);
                    if label.is_empty() {
                        continue;
                    }
                    let bound = if !row.submenu && !result.locked.contains(&id) && id != OPEN_AS {
                        layout::leaf_id(&name, &label, &row.verb, scope)
                    } else {
                        None
                    };
                    if let Some(k) = &bound {
                        *ids.entry(k.clone()).or_insert(0) += 1;
                    }
                    items.push(Child {
                        id: bound.filter(|_| row.enabled),
                        label,
                    });
                }
                for item in &mut items {
                    if item.id.as_ref().is_some_and(|k| ids[k] > 1) {
                        item.id = None;
                    }
                    if let (Some(k), Some(source)) = (&item.id, source) {
                        result.origins.insert(k.clone(), source);
                    }
                }
                result.children.insert(id.clone(), items);
            }
            result.entries.push((id, name));
        }
        result
    }
    pub fn has_leaf(&self, id: &str) -> bool {
        !self.locked.contains(id)
            && (self.entries.iter().any(|(k, _)| k == id)
                || self
                    .children
                    .values()
                    .flatten()
                    .any(|c| c.id.as_deref() == Some(id)))
    }
    pub fn exhausted(&self, id: &str, order: &[String]) -> bool {
        self.children.get(id).is_some_and(|v| {
            !v.is_empty()
                && v.iter()
                    .all(|r| r.id.as_ref().is_some_and(|k| order.contains(k)))
        })
    }
}

pub(super) struct Request {
    pub ext: String,
    scene: Scope,
    cancel: Arc<AtomicBool>,
    pub pending: bool,
    queried: HashSet<String>,
}
impl Drop for Request {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}

impl Settings {
    pub(in crate::settings) fn menu_sample(
        &mut self,
        owner: &Entity<Workspace>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let s = &mut self.catalog.studio;
        if self.catalog.programs.editing() {
            return;
        }
        if s.input.is_none() {
            s.input = Some(cx.new(|cx| InputState::new(w, cx).placeholder(tr("扩展名, 如 ini"))))
        }
        if s.editing_type && s.type_input.is_none() {
            let input = cx.new(|cx| InputState::new(w, cx).placeholder(tr("扩展名, 如 ini")));
            s.type_events = Some(cx.subscribe_in(&input, w, |this, _, event, _, cx| {
                use gpui_component::input::InputEvent;
                match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.use_preview_type(cx),
                    _ => {}
                }
            }));
            s.type_input = Some(input);
        }
        let scene = s.scene();
        let ext = s.extension().to_owned();
        let same = s
            .request
            .as_ref()
            .is_some_and(|r| r.ext == ext && r.scene == scene);
        if !same {
            s.request = None;
            s.sample = Snapshot::default();
            s.expanded.clear();
            s.opened.clear();
            if std::mem::take(&mut s.reveal_choices) {
                if secondary(owner.read(cx), OPEN_AS) {
                    s.opened.insert("more".into());
                }
                s.opened.insert(OPEN_AS.into());
                s.select(OPEN_AS);
                s.reveal.set(true);
            }
            s.picked.clear();
            s.reset_source_scroll();
            s.preview_scroll.set_offset(gpui::point(px(0.), px(0.)));
            s.inspecting = false;
            s.notice = None;
            self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        }
        let mut queried = s
            .request
            .as_ref()
            .map(|r| r.queried.clone())
            .unwrap_or_default();
        for id in s.expanded.iter().chain(&s.opened) {
            if id.starts_with("branch:") && !s.sample.children.contains_key(id) {
                queried.insert(id.clone());
            }
        }
        // 固定的单项来自第三方子菜单时, 同步预览该组剩余命令
        for id in &owner.read(cx).menu_order {
            if let Some((parent, _, _, scope)) = layout::leaf_parts(id)
                && !parent.is_empty()
                && (scope == s.sample_scope()
                    || scope == "*" && matches!(scene, Scope::File | Scope::Folder))
            {
                let id = filter::shell_id(parent, true, "");
                if !s.sample.children.contains_key(&id) {
                    queried.insert(id);
                }
            }
        }
        if s.request.as_ref().is_some_and(|r| r.queried == queried) {
            return;
        }
        let Ok(handle) = HasWindowHandle::window_handle(w) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let handle = handle.hwnd;
        let ws = owner.read(cx);
        if ws.privacy.active() {
            return;
        }
        let platform = ws.browser.platform.clone();
        let blocked = ws.menu_health.ids();
        let cancel = Arc::new(AtomicBool::new(false));
        let name = sample_name(&ext);
        let scope = s.sample_scope().to_owned();
        s.request = Some(Request {
            scene,
            ext,
            queried: queried.clone(),
            cancel: cancel.clone(),
            pending: true,
        });
        let job = cx.background_spawn(async move {
            let found = platform.registered_menu_extensions();
            let result = read_sample(
                platform,
                handle,
                Example {
                    name,
                    scene,
                    scope,
                    queried,
                },
                blocked,
                cancel.clone(),
            );
            (cancel, found, result)
        });
        cx.spawn(async move |weak, cx| {
            let (cancel, found, result) = job.await;
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                let state = &mut this.catalog.studio;
                if let Some(request) = &mut state.request {
                    request.pending = false
                }
                state.found = found;
                this.catalog.editor.revision = this.catalog.editor.revision.wrapping_add(1);
                match result {
                    Ok(snapshot) => {
                        state.picked.retain(|id| snapshot.has_leaf(id));
                        state.sample = snapshot;
                    }
                    // 某个扩展展开失败时保留之前已经读出的其他项目
                    Err(_) => state.sample.failed = true,
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(in crate::settings) fn close_menu_sample(&mut self) {
        let s = &mut self.catalog.studio;
        if s.request.take().is_some() {
            s.sample = Snapshot::default();
            s.found = Vec::new();
        }
    }
}

struct Example {
    name: String,
    scene: Scope,
    scope: String,
    queried: HashSet<String>,
}

fn read_sample(
    platform: Arc<dyn xfm_platform::Platform>,
    handle: std::num::NonZeroIsize,
    example: Example,
    blocked: Vec<String>,
    cancel: Arc<AtomicBool>,
) -> std::io::Result<Snapshot> {
    use std::{
        fs,
        io::{ErrorKind, Write},
    };
    let Example {
        name,
        scene,
        scope,
        queried,
    } = example;
    // 磁盘页只预览 XFM 本地命令, 不查询用户的磁盘或网络驱动器
    if scene == Scope::Drive {
        return Ok(Snapshot::default());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("xfm-menu-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir)?;
    // 真实目录名会进入 Windows 提供的动态命令. 随机部分留在父目录, 样例名称与文件页一致
    let path = if scene == Scope::File {
        dir.join(name)
    } else {
        dir.join("XFM Sample")
    };
    let created = if scene == Scope::File {
        fs::File::create_new(&path).map(Some)
    } else {
        fs::create_dir(&path).map(|_| None)
    };
    let result = created.and_then(|file| {
        let result = (|| {
            if let Some(mut f) = file
                && path.extension().is_some_and(|e| e == "zip")
            {
                f.write_all(b"PK\x05\x06")?;
                f.write_all(&[0u8; 18])?;
            }
            if cancel.load(Ordering::Acquire) {
                return Err(ErrorKind::Interrupted.into());
            }
            let data = Arc::new(Mutex::new(HashMap::<u32, Vec<ShellRow>>::new()));
            let rows = data.clone();
            let (send, choice) = mpsc::channel();
            let bridge = ShellBridge {
                origin: (scene != Scope::Blank).then_some(0),
                cascade: None,
                priority: None,
                choice,
                rows: Box::new(move |parent, items| {
                    if parent == xfm_platform::SHELL_READING {
                        return true;
                    }
                    // 子菜单 ID 与动作 ID 的区间不重叠, 不允许样例触发任何可执行命令
                    if parent == 0 {
                        for row in &items {
                            if !row.enabled || !row.submenu || !(0x10001..0x20000).contains(&row.id)
                            {
                                continue;
                            }
                            let label = shell_caption(&row.label);
                            if (layout::provider(&label).is_some()
                                || layout::open_with_label(&label)
                                || queried.contains(&branch_id(row)))
                                && send.send(row.id).is_err()
                            {
                                return false;
                            }
                        }
                        if send.send(0).is_err() {
                            return false;
                        }
                    }
                    let Ok(mut out) = rows.lock() else {
                        return false;
                    };
                    out.insert(parent, items);
                    true
                }),
            };
            let targets = match scene {
                Scope::Blank => &[][..],
                _ => std::slice::from_ref(&path),
            };
            platform.shell_menu(
                handle,
                (0, 0),
                if scene == Scope::Blank { &path } else { &dir },
                targets,
                ShellMenuOptions {
                    blocked,
                    can_reveal: false,
                    all_pinned: false,
                    checked: vec![],
                    open_directory_in_pane: false,
                    can_favorite: false,
                    show_terminals: false,
                    dark_theme: None,
                    hidden_labels: vec![],
                },
                ShellInteraction {
                    extended: false,
                    cancel,
                    bridge: Some(bridge),
                },
            )?;
            let mut rows = data.lock().map_err(|_| ErrorKind::InvalidData)?;
            let root = rows.remove(&0).ok_or(ErrorKind::InvalidData)?;
            Ok(Snapshot::build(&root, &rows, &scope))
        })();
        if scene == Scope::File {
            fs::remove_file(&path)?;
        } else {
            fs::remove_dir(&path)?;
        }
        result
    });
    fs::remove_dir(dir)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: u32, text: &str) -> ShellRow {
        ShellRow {
            origin: None,
            id,
            label: text.into(),
            verb: String::new(),
            submenu: id > 0x10000,
            enabled: true,
            checked: false,
        }
    }

    #[test]
    fn flattened_equivalent_requires_all_rows_from_one_source() {
        let mut roots = [row(1, "Extract(&E)"), row(2, "Find"), row(0x10001, "Tools")];
        let children = [row(41, "Extract"), row(42, "Find")];
        roots[0].origin = Some(9);
        roots[1].origin = Some(9);
        assert_eq!(
            layout::mirrored_source(&roots, &children),
            Some(9 | layout::FLAT)
        );
        assert_eq!(layout::mirrored_source(&roots, &children[..1]), None);
        roots[1].checked = true;
        assert_eq!(layout::mirrored_source(&roots, &children), None);
        roots[1].checked = false;
        roots[1].origin = Some(8);
        assert_eq!(layout::mirrored_source(&roots, &children), None);
    }
    #[test]
    fn only_unique_enabled_sample_commands_carry_provider_hints() {
        let mut roots = [
            row(1, "Pack"),
            row(2, "Open here"),
            row(3, "Open here"),
            row(0x10001, "Tools"),
        ];
        for item in &mut roots {
            item.origin = Some(99);
        }
        let children = HashMap::from([(0x10001, vec![row(4, "Test content")])]);
        let snapshot = Snapshot::build(&roots, &children, "png");
        assert_eq!(snapshot.origins.len(), 2);
        assert_eq!(
            snapshot.origins[&layout::leaf_id("", "Pack", "", "png").unwrap()],
            99
        );
        assert_eq!(
            snapshot.origins[&layout::leaf_id("Tools", "Test content", "", "png").unwrap()],
            99
        );
    }
    #[test]
    fn unknown_commands_include_the_parent_scope_and_no_shell_numbers() {
        let roots = [row(0x10001, "Example"), row(89, "Single command")];
        let children = HashMap::from([(
            0x10001,
            vec![row(10, "Extract here"), row(12, "Extract XFM Sample")],
        )]);
        let snapshot = Snapshot::build(&roots, &children, "zip");
        let group = "branch:Example";
        let ids = snapshot.children[group]
            .iter()
            .map(|v| v.id.clone().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            layout::leaf_parts(&ids[0]),
            Some(("Example", "Extract here", "", "*"))
        );
        assert_eq!(
            layout::leaf_parts(&snapshot.entries[1].0),
            Some(("", "Single command", "", "zip"))
        );
        assert!(!snapshot.exhausted(group, &ids[..1]));
        assert!(snapshot.exhausted(group, &ids));
    }

    #[test]
    fn duplicate_and_nested_rows_cannot_turn_into_commands() {
        let roots = [row(0x10001, "Example")];
        let mut disabled = row(13, "Same");
        disabled.enabled = false;
        let children = HashMap::from([(
            0x10001,
            vec![row(12, "Same"), disabled, row(0x10002, "Nested")],
        )]);
        let snapshot = Snapshot::build(&roots, &children, "txt");
        assert!(
            snapshot.children["branch:Example"]
                .iter()
                .all(|child| child.id.is_none())
        );
    }
}
