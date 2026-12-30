use super::plan::Scope;
use super::*;
use xfm_core::{Kind, tr};

impl Settings {
    pub(in crate::settings) fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if self.catalog.loading {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let main = owner.read(cx);
        let tab = main.pane(main.active).tab();
        let scope = self.catalog.scope();
        let selected = tab.selection.paths().next();
        let directory = if tab.virtual_location() {
            main.home()
        } else {
            tab.path()
        };
        let is_folder = |path: &std::path::Path| {
            tab.visible()
                .and_then(|list| {
                    list.row_for(path)
                        .and_then(|i| list.entry(i).map(|entry| entry.kind == Kind::Directory))
                })
                .unwrap_or(false)
        };
        let sample_kind = match scope {
            Scope::All | Scope::Current if tab.computer() && tab.selected_drive.is_some() => {
                Scope::Drive
            }
            Scope::All | Scope::Current => match selected {
                Some(path) if is_folder(path) => Scope::Folder,
                Some(_) => Scope::File,
                None => Scope::Blank,
            },
            s => s,
        };
        let mut paths = Vec::new();
        let selecting = matches!(scope, Scope::Current | Scope::All);
        match sample_kind {
            Scope::Drive => {
                if let Some(root) = tab
                    .selected_drive
                    .clone()
                    .or_else(|| {
                        main.browser
                            .drives
                            .rows
                            .iter()
                            .find(|(root, _)| directory.starts_with(root))
                            .map(|(root, _)| root.clone())
                    })
                    .or_else(|| directory.ancestors().last().map(PathBuf::from))
                {
                    paths.push(root)
                }
            }
            Scope::Blank => paths.push(directory.to_owned()),
            _ if selecting => {
                // 完整读取小选区, 大选区不截取前几项冒充整体.
                if tab.selection.len() <= 64 {
                    paths.extend(tab.selection.paths().map(PathBuf::from));
                    paths.sort_unstable();
                }
            }
            Scope::Folder => paths.push(
                selected
                    .filter(|path| is_folder(path))
                    .unwrap_or(directory)
                    .to_owned(),
            ),
            Scope::File => {
                if let Some(path) = selected.filter(|path| !is_folder(path)) {
                    paths.push(path.to_owned());
                } else if let Some(list) = tab.visible()
                    && let Some(entry) = list
                        .directory
                        .entries
                        .iter()
                        .take(128)
                        .find(|e| e.kind == Kind::File)
                {
                    paths.push(entry.path.clone())
                }
            }
            _ => {}
        }
        self.catalog.reset_selection();
        self.catalog.search_changed();
        self.catalog.editor.kind = sample_kind;
        self.catalog.editor.multi = paths.len() > 1;
        self.catalog.labels.clear();
        self.catalog.submenus.clear();
        self.catalog.failed = false;
        if paths.is_empty() {
            self.catalog.sample = tr(if selecting && tab.selection.len() > 64 {
                "选区超过 64 项, 请缩小选区后重新读取"
            } else {
                "请先在文件列表中选择一个文件"
            })
            .into();
            cx.notify();
            return;
        }
        let first = &paths[0];
        self.catalog.mixed_parents = paths.iter().any(|p| p.parent() != first.parent());
        self.catalog.sample = if paths.len() > 1 {
            format!("{} {}", paths.len(), tr("个选中项"))
        } else {
            first
                .file_name()
                .unwrap_or(first.as_os_str())
                .to_string_lossy()
                .into_owned()
        };
        let platform = main.browser.platform.clone();
        let drive = sample_kind == Scope::Drive;
        let blocked = if drive {
            main.menu_health.drive_filters(false)
        } else {
            main.menu_health.ids()
        };
        self.catalog.loading = true;
        let (tx, rx) = async_channel::bounded(1);
        let launched = std::thread::Builder::new()
            .name("xfm-menu-catalog".into())
            .spawn(move || {
                let result =
                    platform.shell_labels(paths, blocked, sample_kind == Scope::Blank, drive);
                let _ = tx.try_send(result);
            });
        if launched.is_err() {
            self.catalog.loading = false;
            self.catalog.failed = true;
            cx.notify();
            return;
        }
        cx.spawn(async move |weak, cx| {
            let result = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                this.catalog.loading = false;
                this.catalog.editor.revision = this.catalog.editor.revision.wrapping_add(1);
                this.catalog.editor.at = None;
                if let Ok(Ok(names)) = result {
                    let mut keys = layout::reserved_keys(drive, sample_kind == Scope::Blank);
                    for xfm_platform::ShellLabel { name, submenu } in names {
                        let canonical = key(&name);
                        if layout::open_with_label(&name)
                            || canonical.is_empty()
                            || name.starts_with("XFM - ")
                            || !keys.insert(canonical.clone())
                        {
                            continue;
                        }
                        if submenu {
                            this.catalog.submenus.insert(canonical);
                        }
                        this.catalog.labels.push(name);
                    }
                } else {
                    this.catalog.failed = true
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
