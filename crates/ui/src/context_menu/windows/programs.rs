use super::*;
use xfm_core::menu_apps::{Catalog, MAX_FILES, Target};
use xfm_platform::{DriveKind, MenuInput};

pub(super) struct Selection {
    catalog: Arc<Catalog>,
    items: Vec<MenuInput>,
    blank: bool,
}
impl Selection {
    fn targets(&self) -> Vec<Target<'_>> {
        self.items
            .iter()
            .map(|v| Target {
                path: &v.path,
                folder: v.directory,
            })
            .collect()
    }
    fn capture(p: &Popup, ws: &Workspace, catalog: &Arc<Catalog>) -> Option<Self> {
        let tab = ws.pane(p.pane).tab();
        if p.drive
            || p.tree
            || p.paths.len() > MAX_FILES
            || tab.virtual_location()
            || tab.navigation.pending().is_some()
            || tab.error.is_some()
        {
            return None;
        }
        let local = |path: &std::path::Path| {
            matches!(
                crate::browser::drive_for(&ws.browser.places, path),
                Some(DriveKind::Fixed | DriveKind::Removable)
            )
        };
        let blank = p.hit.is_none();
        let items = if blank {
            if p.pane == PaneId::Results || tab.search.recursive() || !local(&p.dir) {
                return None;
            }
            vec![MenuInput {
                path: p.dir.clone(),
                directory: true,
                created: None,
                modified: None,
                size: None,
            }]
        } else {
            let list = tab.visible()?;
            p.paths
                .iter()
                .map(|path| {
                    let e = list.entry(list.row_for(path)?)?;
                    if !local(path)
                        || e.symlink
                        || !matches!(e.kind, Kind::File | Kind::Directory)
                        || e.details.attributes().is_some_and(|a| a.offline || a.link)
                    {
                        return None;
                    }
                    Some(MenuInput {
                        path: path.clone(),
                        directory: e.kind == Kind::Directory,
                        created: e.details.created,
                        modified: e.modified,
                        size: e.size,
                    })
                })
                .collect::<Option<Vec<_>>>()?
        };
        Some(Self {
            catalog: catalog.clone(),
            items,
            blank,
        })
    }
}

impl Popup {
    pub(super) fn program_icon(&self, row: &Row) -> Option<xfm_platform::FileIconKind> {
        use xfm_platform::{FileIconKind, PinnedHandler};
        fn provider(r: &Row) -> Option<&str> {
            r.binding
                .as_deref()
                .and_then(layout::leaf_parts)
                .map(|v| v.0)
        }
        if let Action::Branch(id) = row.action
            && is_group(id)
            && let Some(items) = self.branches.get(&id)
            && let Some(first) = items.first()
            && let Some(name) = provider(first)
            && !matches!(first.action, Action::Branch(_))
            && items.iter().skip(1).all(|r| provider(r) == Some(name))
        {
            return self.program_icon(first);
        }
        if let Some((parent, _, _, _)) = row.binding.as_deref().and_then(layout::leaf_parts) {
            if parent.is_empty() {
                return None;
            }
            return Some(
                layout::provider(parent)
                    .and_then(layout::source_handler)
                    .map_or_else(
                        || FileIconKind::MenuBranch(parent.to_owned()),
                        FileIconKind::MenuExtension,
                    ),
            );
        }
        if let Some(handler) = native::slot(row).and_then(priority::source) {
            return Some(match handler {
                PinnedHandler::Registered(_) => FileIconKind::MenuBranch(row.label.clone()),
                other => FileIconKind::MenuExtension(other),
            });
        }
        if matches!(row.action, Action::Branch(_))
            && row.icon == "menu-windows"
            && let Some(handler) = layout::provider(&row.label).and_then(layout::source_handler)
        {
            return Some(xfm_platform::FileIconKind::MenuExtension(handler));
        }
        self.app_path(row).map(crate::icons::program_key)
    }
    // 保留真实 Shell 子菜单编号, 首次展开时才向同一个宿主请求子项
    pub(super) fn bind_open_with(&mut self, rows: &mut Vec<Row>) {
        if self.routes.remove(&OPEN_WITH).is_none() {
            return;
        }
        let mut native = Vec::new();
        if let Some(index) = rows
            .iter()
            .position(|r| r.verb == "openas" || layout::open_with_label(&r.label))
        {
            let row = rows.remove(index);
            if let Action::Branch(child) = row.action
                && row.enabled
            {
                self.redirects.insert(OPEN_WITH, child);
                return;
            }
            native.push(row)
        }
        let mut choices = self.with_openers(native);
        if choices.is_empty() {
            choices.push(Row::disabled(tr("没有可用的扩展命令")))
        }
        access::assign(&mut choices, &[]);
        self.branches.insert(OPEN_WITH, choices);
    }
    pub(super) fn with_openers(&mut self, mut native: Vec<Row>) -> Vec<Row> {
        let mut local = self.branches.remove(&OPEN_WITH).unwrap_or_default();
        let mut names = HashSet::new();
        local.retain(|r| names.insert(xfm_platform::menu_label_key(&r.label)));
        native.retain(|r| {
            r.line()
                || (self.hidden.choice_visible(&r.label)
                    && !names.contains(&xfm_platform::menu_label_key(&r.label)))
        });
        local.push(Row::separator());
        local.extend(native);
        if !self.hidden.has(visibility::MANAGE) {
            local.push(Row::separator());
            let mut manage = Row::new(tr("管理打开方式..."), Action::ManageOpeners);
            manage.icon = "plus";
            local.push(manage);
        }
        layout::clip(local)
    }
    fn app_path(&self, row: &Row) -> Option<&std::path::Path> {
        let selection = self.programs.as_ref()?;
        let path = |r: &Row| {
            if let Action::Program(i) = r.action {
                selection
                    .catalog
                    .commands
                    .get(i)
                    .map(|c| c.program.as_path())
            } else {
                None
            }
        };
        if let Action::Branch(id) = row.action
            && is_group(id)
        {
            let rows = self.branches.get(&id)?;
            let first = path(rows.first()?)?;
            // 7-Zip 的文件管理器和图形命令工具分别绑定, 同一安装目录共用组图标
            let seven = |p: &std::path::Path| {
                p.file_name().is_some_and(|s| {
                    s.eq_ignore_ascii_case("7zg.exe") || s.eq_ignore_ascii_case("7zfm.exe")
                })
            };
            return rows
                .iter()
                .all(|r| {
                    path(r).is_some_and(|p| {
                        p == first || (seven(first) && seven(p) && p.parent() == first.parent())
                    })
                })
                .then_some(first);
        }
        path(row)
    }
    pub(super) fn prepare_programs(&mut self, ws: &Workspace) -> u64 {
        let Ok(Some(catalog)) = &ws.menu_programs else {
            return 0;
        };
        if !catalog.commands.iter().any(|c| c.enabled) {
            return 0;
        }
        let Some(selection) = Selection::capture(self, ws, catalog) else {
            return 0;
        };
        let targets = selection.targets();
        let mut mask = 0;
        for (i, c) in catalog.commands.iter().enumerate() {
            if c.matches(&targets, selection.blank) && !layout::replaced_preset(c, &ws.menu_order) {
                mask |= 1u64 << i
            }
        }
        if mask != 0 {
            self.programs = Some(Box::new(selection));
        }
        mask
    }

    pub(super) fn add_program(
        &mut self,
        rows: &mut Vec<Row>,
        i: usize,
        cmd: &xfm_core::menu_apps::Command,
    ) {
        let mut row = Row::new(cmd.label(), Action::Program(i));
        row.icon = if cmd.template { "archive" } else { "rename" };
        if !cmd.pinned && !cmd.group.is_empty() && !(cmd.opener() && cmd.group == "打开方式") {
            self.add_grouped(rows, cmd.group_label(), row)
        } else {
            if cmd.template {
                row.hint = cmd.app_name().into()
            }
            rows.push(row)
        }
    }
}
impl Workspace {
    // 只为当前列表中已确认的本地常规文件绑定默认应用, 异步启动时再次校验程序和目标
    pub(crate) fn preferred_program(
        &self,
        pane: PaneId,
        path: &std::path::Path,
    ) -> Option<(xfm_core::menu_apps::Command, MenuInput)> {
        let catalog = self.menu_programs.as_ref().ok()?.as_ref()?;
        let ext = path.extension()?.to_str()?;
        let command = catalog
            .commands
            .iter()
            .find(|c| c.enabled && c.default_for(ext) && c.opener() && c.handles(ext))?;
        let tab = self.pane(pane).tab();
        if tab.virtual_location()
            || tab.navigation.pending().is_some()
            || tab.error.is_some()
            || !matches!(
                crate::browser::drive_for(&self.browser.places, path),
                Some(DriveKind::Fixed | DriveKind::Removable)
            )
        {
            return None;
        }
        let list = tab.visible()?;
        let e = list.entry(list.row_for(path)?)?;
        if e.path != path
            || e.symlink
            || e.kind != Kind::File
            || e.details.attributes().is_some_and(|a| a.offline || a.link)
        {
            return None;
        }
        Some((
            command.clone(),
            MenuInput {
                path: path.to_owned(),
                directory: false,
                created: e.details.created,
                modified: e.modified,
                size: e.size,
            },
        ))
    }
    pub(super) fn run_menu_program(&mut self, p: Popup, index: usize, cx: &mut Context<Self>) {
        let Some(state) = p.programs else { return };
        let Ok(Some(current)) = &self.menu_programs else {
            return;
        };
        if !Arc::ptr_eq(current, &state.catalog) {
            self.shell_menu_feedback(tr("选择已改变, 请重新打开菜单"), cx);
            return;
        }
        let Some(cmd) = current.commands.get(index) else {
            return;
        };
        let Some(args) = cmd.expand(&state.targets(), state.blank) else {
            return;
        };
        let api = self.browser.platform.clone();
        let program = cmd.program.clone();
        let digest = cmd.digest.clone();
        let destination = cmd.new_archive(&args);
        let job = cx.background_spawn(async move {
            if let Some(dest) = destination {
                match std::fs::symlink_metadata(dest) {
                    Ok(_) => return Err(std::io::ErrorKind::AlreadyExists.into()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            api.launch_menu_program(&program, &digest, &args, &state.items)
        });
        cx.spawn(async move |weak, cx| {
            if let Err(err) = job.await {
                let _ = weak.update(cx, |ws, cx| {
                    use std::io::ErrorKind;
                    let msg = match err.kind() {
                        ErrorKind::AlreadyExists => tr("同名压缩包已存在, 请改名或选择其他位置"),
                        ErrorKind::InvalidData => tr("选择已改变, 请重新打开菜单"),
                        ErrorKind::InvalidInput => tr("请检查参数或减少选中的文件数量"),
                        _ => tr("无法启动应用, 请检查文件或重新绑定程序"),
                    };
                    ws.shell_menu_feedback(msg, cx)
                });
            }
        })
        .detach()
    }
}
