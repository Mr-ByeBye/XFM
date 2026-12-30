use super::super::builtin::DEFAULT;
use super::*;
use crate::commands::shortcuts;
use xfm_platform::{BackgroundAction as Bg, menu_label_key as key};

pub(crate) use super::super::layout::*;

// 旧版直接保存了采样文件名. 首次加载时同步迁移顺序, 组名和隐藏项,
// 同一格式保留最早的固定位置. 不将两个历史条目绑定到同一条命令.
pub(crate) fn migrate_archive_items(
    order: &mut Vec<String>,
    groups: &mut std::collections::BTreeMap<String, String>,
    hidden: &mut Vec<String>,
) {
    let mut seen = HashSet::new();
    let mut moved = Vec::new();
    order.retain_mut(|id| {
        let Some(name) = id
            .strip_prefix("ext:")
            .and_then(xfm_platform::archive_template)
        else {
            return true;
        };
        let group = groups.remove(id);
        let canonical = extension_id(name);
        if !seen.insert(name) {
            return false;
        }
        if let Some(group) = group {
            moved.push((canonical.clone(), group));
        }
        *id = canonical;
        true
    });
    groups.extend(moved);
    seen.clear();
    hidden.retain_mut(|label| {
        if let Some(name) = xfm_platform::archive_template(label) {
            *label = name.to_owned();
            seen.insert(name)
        } else {
            true
        }
    });
}
pub(crate) fn builtin(name: &str) -> bool {
    let name = key(name);
    builtin_keys().any(|k| k == name)
}

#[derive(Clone, Copy)]
pub(super) enum PinScope {
    Selection,
    Background,
    Drive,
}
impl PinScope {
    pub(super) fn new(drive: bool, blank: bool) -> Self {
        if drive {
            Self::Drive
        } else if blank {
            Self::Background
        } else {
            Self::Selection
        }
    }

    // 和接收 Shell 结果时使用同一套保留名称. 避免为注定不会显示的固定项启动宿主
    fn reserved(self) -> impl Iterator<Item = String> {
        DEFAULT
            .iter()
            .filter(move |row| match row.0 {
                "|" => false,
                "copy" => !matches!(self, Self::Drive),
                "properties" => matches!(self, Self::Selection),
                _ => true,
            })
            .map(|row| key(tr(row.1)))
    }

    pub(super) fn action(self, id: &str) -> Option<Action> {
        let name = key(extension_name(id)?);
        // 空白处和磁盘固定的是系统属性. 点击时才为本次目标打开属性页
        if !matches!(self, Self::Selection) && id.starts_with("ext:") && name == key(tr("属性")) {
            return Some(Action::SystemProperties);
        }
        (!self.reserved().any(|k| k == name)).then_some(Action::Waiting)
    }
}

pub(crate) fn reserved_keys(drive: bool, blank: bool) -> HashSet<String> {
    PinScope::new(drive, blank).reserved().collect()
}

// 仅在整个子菜单与同一来源的所有平铺命令一一对应时允许共用查询.
// 最高位只记录这一关系, 每次仍从当前选区取得可用命令
pub(crate) const FLAT: u64 = 1 << 63;
pub(crate) fn mirrored_source(
    root: &[xfm_platform::ShellRow],
    children: &[xfm_platform::ShellRow],
) -> Option<u64> {
    use xfm_platform::shell_caption;
    let mut source = None;
    let mut seen = HashSet::new();
    for child in children.iter().filter(|r| !r.label.is_empty()) {
        if child.submenu || !child.enabled {
            return None;
        }
        let label = shell_caption(&child.label);
        let mut same = root.iter().filter(|r| {
            !r.submenu
                && r.verb.eq_ignore_ascii_case(&child.verb)
                && shell_caption(&r.label) == label
        });
        let flat = same.next()?;
        let id = flat.origin?;
        if same.next().is_some()
            || !flat.enabled
            || flat.checked != child.checked
            || !seen.insert(flat.id)
            || source.is_some_and(|s| s != id)
        {
            return None;
        }
        source = Some(id);
    }
    let id = source?;
    (seen.len() > 1 && seen.len() == root.iter().filter(|r| r.origin == Some(id)).count())
        .then_some(id | FLAT)
}

// 预览只留下标签和层级, 不保存或路由 Shell 的可执行命令
pub(crate) fn preview_rows(
    raw: &[xfm_platform::ShellRow],
    children: &HashMap<u32, Vec<xfm_platform::ShellRow>>,
) -> Vec<xfm_platform::ShellRow> {
    let project = |i: &xfm_platform::ShellRow| {
        let mut r = Row::new(
            xfm_platform::shell_caption(&i.label),
            if i.submenu {
                Action::Branch(i.id)
            } else {
                Action::Shell(i.id)
            },
        );
        r.verb.clone_from(&i.verb);
        r.checked = i.checked;
        r.enabled = i.enabled;
        r
    };
    let mut rows = raw.iter().map(project).collect::<Vec<_>>();
    let mut reserved = reserved_keys(false, false);
    for root in raw {
        if root.submenu
            && !open_with_label(&xfm_platform::shell_caption(&root.label))
            && let Some(sub) = children.get(&root.id)
        {
            native::remove_duplicates(&mut rows, &sub.iter().map(project).collect::<Vec<_>>());
        }
    }
    raw.iter()
        .filter(|i| {
            let name = xfm_platform::shell_caption(&i.label);
            !name.is_empty()
                && !name.starts_with("XFM - ")
                && xfm_platform::show_shell_command(&i.verb, false, 1)
                && (i.submenu
                    || rows
                        .iter()
                        .any(|r| matches!(r.action,Action::Shell(id) if id==i.id)))
                && reserved.insert(key(&name))
        })
        .cloned()
        .collect()
}

fn native_rank(saved: &[String], r: &Row) -> usize {
    if let Some(id) = r.binding.as_deref() {
        return saved.iter().position(|k| k == id).unwrap_or(usize::MAX);
    }
    let label = key(&r.label);
    saved
        .iter()
        .position(|id| {
            source_handler(id).is_some() && provider(&r.label) == Some(id.as_str())
                || extension_name(id).is_some_and(|s| key(s) == label)
        })
        .unwrap_or(usize::MAX)
}

pub(super) fn clip(mut rows: Vec<Row>) -> Vec<Row> {
    let mut prev = true;
    rows.retain(|r| {
        let line = r.line();
        let keep = !line || !prev;
        prev = line;
        keep
    });
    if rows.last().is_some_and(Row::line) {
        rows.pop();
    }
    rows
}
pub(crate) fn allowed(hidden: &HashSet<String>, label: &str) -> bool {
    !hidden.contains(&key(label)) && !hidden.contains(&key(&format!("XFM - {label}")))
}

fn bind_commands<'a>(pins: impl Iterator<Item = &'a mut Row>, rows: &mut Vec<Row>) {
    // 有固定项时才构建名称表. 同名命令保留在原位置, 不凭出现先后猜测对应关系.
    let mut names: Option<HashMap<String, Option<usize>>> = None;
    let mut taken = Vec::new();
    for pin in pins {
        let Some(id) = pin.binding.as_deref() else {
            continue;
        };
        if id.starts_with("branch:")
            || matches!(pin.action, Action::SystemProperties | Action::Shortcut(_))
        {
            continue;
        }
        pin.action = Action::Waiting;
        pin.enabled = false;
        pin.checked = false;
        let index = if id == "properties" {
            let mut candidates = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.verb == "properties");
            candidates
                .next()
                .filter(|_| candidates.next().is_none())
                .map(|(i, _)| i)
        } else {
            let lookup = names.get_or_insert_with(|| {
                let mut map = HashMap::with_capacity(rows.len());
                for (index, row) in rows.iter().enumerate().filter(|(_, row)| !row.line()) {
                    map.entry(key(&row.label))
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(index));
                }
                map
            });
            lookup
                .get(&key(id.strip_prefix("ext:").unwrap_or(&pin.label)))
                .copied()
                .flatten()
        };
        if let Some(i) = index {
            if taken.is_empty() {
                taken.resize(rows.len(), false);
            }
            if !std::mem::replace(&mut taken[i], true) {
                pin.enabled = rows[i].enabled;
                pin.checked = rows[i].checked;
                pin.action = rows[i].action;
                if id.starts_with("ext:") {
                    pin.icon = rows[i].icon;
                }
                // 扩展提供本次文件名和省略号等提示, 设置中的模板只用于匹配.
                if id.starts_with("ext:") && pin.label != rows[i].label {
                    pin.label.clone_from(&rows[i].label);
                }
            }
        }
    }
    if !taken.is_empty() {
        let mut flags = taken.into_iter();
        rows.retain(|_| !flags.next().unwrap_or_default());
    }
}

fn drive_rows(hidden: &HashSet<String>, filtered: bool, saved: &[String]) -> Vec<Row> {
    let mut rows = Vec::new();
    for id in order(saved) {
        let (action, icon) = match id.as_str() {
            "open" => (Action::Open, "folder"),
            "tab" => (Action::Path(PathCommand::OpenTab), "plus"),
            "other" => (Action::Path(PathCommand::OpenOther), "dual"),
            "analyze-space" => (Action::AnalyzeSpace, "disk"),
            "more" | "win:inline" => (Action::Branch(0), "menu-windows"),
            "native" => (Action::Native, glyph("native")),
            "|" => {
                rows.push(Row::separator());
                continue;
            }
            s => match PinScope::Drive.action(s) {
                Some(action) => (action, glyph(s)),
                None => continue,
            },
        };
        let label = title(&id);
        if allowed(hidden, &label) && allowed(hidden, id.strip_prefix("ext:").unwrap_or(&label)) {
            let mut row = Row::new(label, action);
            row.icon = icon;
            row.access = access::builtin(&id);
            if matches!(action, Action::Waiting | Action::SystemProperties) {
                row.enabled = matches!(action, Action::SystemProperties);
                row.binding = Some(id);
            }
            rows.push(row);
        }
    }
    if filtered {
        let mut row = Row::new(tr("已启用扩展过滤"), Action::DriveHealth);
        row.icon = "menu-warning";
        rows.push(row);
    }
    access::assign(&mut rows, &[]);
    clip(rows)
}

pub(super) fn match_submenu(label: &str, rows: &[Row]) -> Option<(usize, u32)> {
    let name = key(label);
    let mut candidates = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.line() && key(&r.label) == name);
    let (at, row) = candidates.next()?;
    if candidates.next().is_some() || !row.enabled {
        return None;
    }
    let Action::Branch(child) = row.action else {
        return None;
    };
    Some((at, child))
}

fn merge_root(mut root: Vec<Row>, shell: &[Row]) -> Vec<Row> {
    if let Some(at) = root
        .iter()
        .position(|r| matches!(r.action, Action::Branch(0)))
    {
        root.splice(at..=at, shell.iter().cloned());
    }
    clip(root)
}

impl Popup {
    pub(super) fn present(&mut self, w: &Window) {
        if self.presented.is_some() || self.waiting(ROOT) {
            return;
        }
        self.finish_shortcuts();
        self.hide_unavailable();
        if self.inline {
            self.root = merge_root(std::mem::take(&mut self.root), self.rows(0));
        }
        if self.root.is_empty() {
            let mut row = Row::new(tr("完整 Windows 菜单..."), Action::Native);
            row.icon = glyph("native");
            self.root.push(row);
        }
        self.resize(w);
        self.presented = Some(w.viewport_size());
        if self.keyboard && self.levels[0].selected.is_none() {
            self.step(0, "home", w)
        }
    }

    fn add_configured(&mut self, rows: &mut Vec<Row>, ws: &Workspace, row: Row) {
        if let Some(name) = row
            .binding
            .as_ref()
            .filter(|id| !id.starts_with("branch:"))
            .and_then(|id| ws.menu_groups.get(id))
            .and_then(|s| group_name(s))
        {
            self.add_grouped(rows, name, row);
        } else {
            rows.push(row);
        }
    }

    pub(super) fn prepare(&mut self, ws: &Workspace) {
        let hit = self.hit.as_ref();
        let dir = hit.is_some_and(|e| e.kind == Kind::Directory);
        let regular = hit.is_some_and(|e| e.kind == Kind::File && !e.symlink);
        let folder = hit.is_some_and(|e| e.kind == Kind::Directory && !e.symlink);
        let blank = hit.is_none();
        let single = self.paths.len() == 1;
        let pane = self.pane;
        let tab = ws.pane(pane).tab();
        let result = pane == PaneId::Results;
        let mut rows = Vec::new();
        let hidden = if self.extended {
            HashSet::new()
        } else {
            ws.hidden_native_menu_items.iter().map(|s| key(s)).collect()
        };
        self.inline = ws
            .menu_order
            .iter()
            .find(|s| matches!(s.as_str(), "win:inline" | "more"))
            .is_some_and(|id| id == "win:inline");
        if self.drive {
            let drive = drive_rows(
                &hidden,
                !ws.menu_health.drive_filters(self.extended).is_empty(),
                &ws.menu_order,
            );
            for row in drive {
                self.add_configured(&mut rows, ws, row);
            }
            if self.group_count > 0 && !hidden.is_empty() {
                rows.retain(|r| {
                    !matches!(r.action, Action::Branch(id) if pins::is_group(id))
                        || allowed(&hidden, &r.label)
                });
            }
            self.root = clip(rows);
            let root = &self.paths[0];
            let info = ws
                .browser
                .drives
                .rows
                .iter()
                .find(|(path, _)| path == root)
                .and_then(|(_, info)| info.as_ref());
            let volumes = &ws.browser.volumes;
            self.eject_token = volumes
                .usb
                .get(root)
                .cloned()
                .unwrap_or_else(|| info.and_then(|i| i.usb.clone()));
            let unlock = volumes
                .unlock
                .get(root)
                .copied()
                .or_else(|| info.map(|i| i.unlock))
                .unwrap_or_default();
            if unlock != xfm_platform::UnlockHint::None {
                let label = if unlock == xfm_platform::UnlockHint::Locked {
                    "使用 BitLocker 解锁..."
                } else {
                    "尝试使用 BitLocker 解锁..."
                };
                self.root
                    .insert(0, Row::new(tr(label), Action::UnlockDrive));
            }
            if self.eject_token.is_some() {
                self.root.insert(
                    self.root.len().saturating_sub(1),
                    Row::new(tr("安全弹出 USB 设备"), Action::EjectDrive),
                );
            }
            return;
        }
        if !self.extended && regular && !ws.menu_hides.is_empty() {
            self.hidden = visibility::selection(&ws.menu_hides, &self.paths);
        }
        let catalog = shortcuts::catalog();
        let mask = self.prepare_programs(ws);
        let apps = ws
            .menu_programs
            .as_ref()
            .ok()
            .and_then(|a| a.as_ref())
            .map_or(&[][..], |a| a.commands.as_slice());
        let ordered = effective_order(&ws.menu_order, if mask == 0 { &[] } else { apps });
        let mut secondary = Vec::new();
        let mut choices = Vec::new();
        let secondary_at = |id: &str| ws.menu_secondary.iter().position(|k| k == id);
        for id in ordered {
            if let Some(key) = program_id(&id) {
                if let Some((i, cmd)) = apps.iter().enumerate().find(|(_, c)| c.id == key)
                    && mask & (1u64 << i) != 0
                {
                    if cmd.opener()
                        && single
                        && regular
                        && self.hidden.choice_visible(cmd.app_name())
                    {
                        let mut choice = Row::new(cmd.app_name(), Action::Program(i));
                        choice.icon = "file";
                        if self.paths[0]
                            .extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(|e| cmd.default_for(e))
                        {
                            choice.hint = tr("XFM 默认").into();
                        }
                        choices.push(choice);
                    }
                    if self.hidden.has(&id) {
                        continue;
                    }
                    if let Some(at) = secondary_at(&id) {
                        let mut row = Row::new(cmd.label(), Action::Program(i));
                        row.icon = "rename";
                        row.binding = Some(id.clone());
                        secondary.push((at, row));
                    } else {
                        self.add_program(&mut rows, i, cmd)
                    }
                }
                continue;
            }
            if id == "|" {
                rows.push(Row::separator());
                continue;
            }
            if self.hidden.has(&id) {
                continue;
            }
            if id.starts_with("leaf:") {
                if let Some(row) =
                    self.shortcut_row(&id, dir, blank, ws.menu_origins.get(&id).copied())
                {
                    self.add_configured(&mut rows, ws, row);
                }
                continue;
            }
            let mut label = title(&id);
            let mut enabled = true;
            let action = match id.as_str() {
                OPEN_AS if single && regular => Action::Branch(OPEN_WITH),
                "open" if single => Action::Open,
                "tab" if single && dir => Action::Path(PathCommand::OpenTab),
                "other" if single && dir => Action::Path(PathCommand::OpenOther),
                "reveal" if single && (result || tab.search.recursive()) => {
                    Action::Path(PathCommand::Reveal)
                }
                "refresh" if blank => Action::Path(PathCommand::Refresh),
                "folder" if blank => Action::File(FileCommand::Create(true)),
                "create" if blank => Action::File(FileCommand::Create(false)),
                "sort" if blank => Action::Branch(SORT),
                "view" if blank => Action::Branch(VIEW),
                "copy" if !blank => Action::File(FileCommand::Copy),
                "cut" if !blank => Action::File(FileCommand::Cut),
                "paste" if !result && (blank || dir && single) => {
                    if dir {
                        label = tr("粘贴到此文件夹").into()
                    }
                    Action::File(FileCommand::Paste)
                }
                "rename" if single => Action::File(FileCommand::Rename),
                "batch" if !blank => Action::File(FileCommand::BatchRename),
                "delete" if !blank => Action::File(FileCommand::Delete(None)),
                "transfer" if !blank && (ws.dual || result) => Action::Branch(PANES),
                "path" => {
                    if blank {
                        label = tr("复制当前目录路径").into()
                    }
                    Action::Copy(false)
                }
                "name" if !blank => Action::Copy(true),
                "favorite" if single || blank => {
                    if blank {
                        label = tr("收藏当前目录").into()
                    }
                    Action::Path(PathCommand::AddFavorite {
                        file: !blank && !dir,
                    })
                }
                "collect" if !blank && !ws.desktop.view.hide_collection => Action::Collect,
                "pin" if !blank => {
                    if ws.marks.all_pinned(&self.paths) {
                        label = tr("取消置顶").into()
                    }
                    Action::Pin
                }
                "tags" if !blank && !ws.desktop.quick_tools.disable_tags => Action::Tags,
                "color" if !blank => Action::Color,
                "terminal" if ws.windows_shell_terminals && (single || blank) => {
                    Action::Branch(TERMINAL)
                }
                "more" | "win:inline" => Action::Branch(0),
                s if s.starts_with("source:")
                    && !blank
                    && self.paths.len() <= 64
                    && self
                        .paths
                        .iter()
                        .all(|path| path.parent() == self.paths[0].parent()) =>
                {
                    let Some(route) = source_handler(s).and_then(priority::slot) else {
                        continue;
                    };
                    Action::Branch(route)
                }
                "native" => Action::Native,
                "analyze-space"
                    if (single && folder) || (blank && !result && !tab.search.active()) =>
                {
                    Action::AnalyzeSpace
                }
                "file-checksum"
                    if !blank
                        && regular
                        && (single || ws.menu_state(&crate::commands::FileChecksum).0) =>
                {
                    Action::Checksums
                }
                "properties" if !blank => Action::Properties,
                other => match PinScope::new(false, blank).action(other) {
                    Some(action) => action,
                    None => continue,
                },
            };
            if !id.starts_with("source:")
                && !hidden.is_empty()
                && (!allowed(&hidden, &label)
                    || !allowed(&hidden, extension_name(&id).unwrap_or(&title(&id))))
            {
                continue;
            }
            if let Action::File(cmd) = action {
                enabled = ws.can_file_command(pane, cmd, self.hit.as_ref())
            }
            let mut r = Row::new(label, action);
            r.access = access::builtin(&id);
            r.icon = glyph(&id);
            r.enabled = enabled && !matches!(action, Action::Waiting);
            if let Some(&(_, _, icon, binding)) = DEFAULT.iter().find(|d| d.0 == id) {
                r.icon = icon;
                if let Some(k) = catalog.iter().find(|x| x.id == binding) {
                    let key = k.value(&ws.desktop.shortcuts);
                    if !key.is_empty() {
                        r.hint = shortcuts::display(key)
                            .replace(" + ", "+")
                            .replace("DELETE", "Del")
                            .replace("ENTER", "Enter");
                    }
                }
            }
            if id == "open" && !dir {
                r.icon = "file"
            }
            if matches!(action, Action::Waiting | Action::SystemProperties) {
                r.binding = Some(id.clone())
            }
            if id == OPEN_AS {
                self.routes.insert(OPEN_WITH, 0);
                if let Some(at) = secondary_at(&id) {
                    r.binding = Some(id.clone());
                    secondary.push((at, r));
                    continue;
                }
            }
            if r.binding.is_none()
                && !matches!(action, Action::Branch(_))
                && ws.menu_groups.contains_key(&id)
            {
                r.binding = Some(id.clone());
            }
            self.add_configured(&mut rows, ws, r);
        }
        if !secondary.is_empty() {
            secondary.sort_by_key(|(i, _)| *i);
            self.branches
                .insert(SECONDARY, secondary.into_iter().map(|(_, r)| r).collect());
        }
        if !choices.is_empty() && self.routes.contains_key(&OPEN_WITH) {
            self.branches.insert(OPEN_WITH, choices);
        }
        if self.hidden.has(visibility::SYSTEM_CHOICES) {
            // 仅有本地打开方式时无需查询 Shell. 其他 Windows 操作的原生回包也会过滤同名入口
            self.bind_open_with(&mut Vec::new());
        }
        if self.group_count > 0 && !hidden.is_empty() {
            rows.retain(|r| {
                !matches!(r.action, Action::Branch(id) if pins::is_group(id))
                    || allowed(&hidden, &r.label)
            });
        }
        self.root = clip(rows);
        access::assign(&mut self.root, &[]);
        let mut terminals = vec![];
        for (name, kind) in [
            ("在此处打开 CMD", TerminalKind::Cmd),
            ("在此处打开 PowerShell", TerminalKind::PowerShell),
        ] {
            if allowed(&hidden, tr(name)) {
                terminals.push(Row::new(tr(name), Action::Terminal(kind)))
            }
        }
        access::assign(&mut terminals, &[]);
        self.branches.insert(TERMINAL, terminals);
        let mut transfer = Vec::new();
        for (name, cmd) in [
            ("复制到另一面板", FileCommand::CopyOther),
            ("移动到另一面板", FileCommand::MoveOther),
        ] {
            if allowed(&hidden, tr(name)) {
                let mut row = Row::new(tr(name), Action::File(cmd));
                row.enabled = ws.can_file_command(pane, cmd, self.hit.as_ref());
                transfer.push(row);
            }
        }
        access::assign(&mut transfer, &[]);
        self.branches.insert(PANES, transfer);
        let mut sort = vec![];
        let mut view = vec![];
        use xfm_core::SortKey;
        for (label, action, on) in [
            ("名称", Bg::Name, tab.sort.key == SortKey::Name),
            ("修改日期", Bg::Modified, tab.sort.key == SortKey::Modified),
            ("类型", Bg::Kind, tab.sort.key == SortKey::Kind),
            ("大小", Bg::Size, tab.sort.key == SortKey::Size),
            ("递增", Bg::Ascending, !tab.sort.descending),
            ("递减", Bg::Descending, tab.sort.descending),
            ("显示隐藏项", Bg::Hidden, tab.sort.show_hidden),
            ("显示滚动条", Bg::Scrollbar, ws.file_scrollbar),
            ("显示侧边栏", Bg::Sidebar, ws.sidebar_visible),
        ] {
            let mut r = Row::new(tr(label), Action::Background(action));
            r.checked = on;
            if on {
                r.icon = "check"
            }
            if matches!(action, Bg::Hidden | Bg::Scrollbar | Bg::Sidebar) {
                view.push(r)
            } else {
                sort.push(r)
            }
        }
        access::assign(&mut view, &[]);
        self.branches.insert(VIEW, view);
        access::assign(&mut sort, &[]);
        self.branches.insert(SORT, sort);
    }

    pub(super) fn receive(
        &mut self,
        parent: u32,
        items: Vec<xfm_platform::ShellRow>,
        providers: &[u32],
    ) {
        let mut rows = vec![];
        // 定向级联的第一批已经是子项, 不应按根菜单保留字再次过滤
        let primary = priority::base(parent) == parent && self.routes.get(&parent) != Some(&parent);
        let reserved = if primary {
            let mut reserved = reserved_keys(self.drive, self.paths.is_empty());
            if (self.drive || self.paths.is_empty())
                && self
                    .root
                    .iter()
                    .chain(
                        self.branches
                            .iter()
                            .filter(|(id, _)| is_group(**id))
                            .flat_map(|(_, rows)| rows),
                    )
                    .any(|r| matches!(r.action, Action::SystemProperties))
            {
                reserved.insert(key(tr("属性")));
            }
            reserved
        } else {
            HashSet::new()
        };
        for i in items {
            if i.label.is_empty() {
                rows.push(Row::separator());
                continue;
            }
            let label = xfm_platform::shell_caption(&i.label);
            let mut row = Row::new(
                label,
                if i.submenu {
                    Action::Branch(i.id)
                } else {
                    Action::Shell(i.id)
                },
            );
            row.icon = if i.checked { "check" } else { "menu-windows" };
            row.checked = i.checked;
            row.access = access::native(&i.label);
            row.enabled = i.enabled;
            row.verb = i.verb;
            if primary {
                if !reserved.is_empty() && reserved.contains(&key(&row.label)) {
                    continue;
                }
                if !xfm_platform::show_shell_command(&row.verb, self.drive, self.paths.len())
                    || (self.eject_token.is_some() && row.verb == "eject")
                {
                    continue;
                }
            }
            rows.push(row);
        }
        // 只有同时放入整组和具体命令时才需保留两种视图, 二者使用同一份真实命令表
        let whole = (primary
            && is_quick(parent)
            && self
                .root
                .iter()
                .any(|r| matches!(r.action,Action::Branch(id) if id==parent))
            && self.routes.values().any(|base| *base == parent))
        .then(|| rows.clone());
        if primary {
            // 首层一旦可见, 后续回包只能进入对应子菜单
            if self.routes.get(&ROOT) == Some(&parent) && self.presented.is_none() {
                self.routes.remove(&ROOT);
                bind_commands(self.root.iter_mut(), &mut rows);
            }
            for group in pins::GROUP..pins::GROUP + self.group_count {
                if self.routes.get(&group) != Some(&parent) {
                    continue;
                }
                self.routes.remove(&group);
                if let Some(items) = self.branches.get_mut(&group) {
                    bind_commands(items.iter_mut(), &mut rows);
                    pins::compact(items, &mut None);
                    if items.is_empty() {
                        items.push(Row::disabled(tr("没有可用的扩展命令")));
                    }
                    access::assign(items, &[]);
                }
            }
            if parent == 0 {
                self.bind_open_with(&mut rows);
                self.promote_native(&mut rows);
                // 在固定项和普通项汇合前过滤原生回包, 避免隐藏的入口落回其他 Windows 操作
                self.hidden.filter_shell(&mut rows);
            }
            // 设置页只保存该项是子菜单. 展开时仍向本次选区核对唯一标题和实际类型
            for row in &self.root {
                let Action::Branch(branch) = row.action else {
                    continue;
                };
                if branch < pins::CASCADE || self.routes.get(&branch) != Some(&parent) {
                    continue;
                }
                let Some(label) = row
                    .binding
                    .as_deref()
                    .and_then(|s| s.strip_prefix("branch:"))
                else {
                    continue;
                };
                self.routes.remove(&branch);
                if let Some((index, child)) = match_submenu(label, &rows) {
                    self.redirects.insert(branch, child);
                    rows.remove(index);
                } else {
                    self.branches
                        .insert(branch, vec![Row::disabled(tr("没有可用的扩展命令"))]);
                }
            }
            // 单项和整组固定均已取走各自的行, 剩下的原生项才参与去重和收纳
            if !providers.is_empty() {
                native::organize(&mut rows, providers, &mut self.branches, self.inline);
            }
            // 其他 Windows 操作中不重复展示已由定向会话绑定的固定项
            if parent == 0 && !self.inline {
                let bound: HashSet<_> = self
                    .root
                    .iter()
                    .chain(
                        self.branches
                            .iter()
                            .filter(|(id, _)| is_group(**id))
                            .flat_map(|(_, rows)| rows.iter()),
                    )
                    .filter(|r| r.binding.is_some() && r.enabled && matches!(r.action,Action::Branch(id)|Action::Shell(id) if is_quick(id)))
                    .map(|r| key(&r.label))
                    .collect();
                if !bound.is_empty() {
                    rows.retain(|r| r.line() || !bound.contains(&key(&r.label)));
                }
            }
        }
        if parent == 0 {
            if let Some(mut local) = self.branches.remove(&SECONDARY) {
                local.extend(rows);
                rows = local;
            }
            if !self.secondary.is_empty() {
                rows.sort_by_key(|r| native_rank(&self.secondary, r));
            }
        } else if self.redirects.get(&OPEN_WITH) == Some(&parent) {
            rows = self.with_openers(rows);
        }
        let mut rows = clip(whole.unwrap_or(rows));
        if rows.is_empty() && (parent != 0 || !self.inline) {
            rows.push(Row::disabled(tr("没有可用的扩展命令")));
        }
        access::assign(&mut rows, if parent == 0 { &self.root } else { &[] });
        // 软件只提供一个同名级联菜单时, 展开整组直接进入其实际子菜单
        if primary
            && is_quick(parent)
            && let [only] = rows.as_slice()
            && let Action::Branch(child) = only.action
            && only.enabled
            && xfm_platform::PinnedHandler::for_label(&only.label) == priority::source(parent)
        {
            self.redirects.insert(parent, child);
        }
        self.branches.insert(parent, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn properties_pin_is_local_only_on_background_and_drive() {
        let label = title("properties");
        let id = extension_id(&label);
        assert!(PinScope::Selection.action(&id).is_none());
        for scope in [PinScope::Background, PinScope::Drive] {
            let action = scope.action(&id).unwrap();
            assert!(matches!(action, Action::SystemProperties));
            let mut pin = Row::new(&label, action);
            pin.binding = Some(id.clone());
            let mut rows = vec![Row::new(&label, Action::Shell(123))];
            bind_commands(std::iter::once(&mut pin), &mut rows);
            assert!(matches!(pin.action, Action::SystemProperties));
            assert!(pin.enabled);
            assert!(matches!(
                scope.action(&format!("branch:{label}")),
                Some(Action::Waiting)
            ));
        }
        assert!(matches!(
            PinScope::Selection.action("ext:Tool settings"),
            Some(Action::Waiting)
        ));
    }

    #[test]
    fn sampled_submenu_must_still_be_a_unique_enabled_branch() {
        let mut rows = vec![Row::new("Example", Action::Branch(0x10003))];
        assert_eq!(match_submenu("Example", &rows), Some((0, 0x10003)));
        rows[0].enabled = false;
        assert_eq!(match_submenu("Example", &rows), None);
        rows[0].enabled = true;
        rows.push(Row::new("Example", Action::Shell(1)));
        assert_eq!(match_submenu("Example", &rows), None);
        assert_eq!(match_submenu("Example", &rows[1..]), None);
        let order = order(&["branch:Example".into(), "ext:Example".into()]);
        assert_eq!(order[0], "branch:Example");
        assert!(!order.iter().any(|id| id == "ext:Example"));
    }
    #[test]
    fn regular_menu_merges_only_once_and_preserves_the_anchor() {
        let root = vec![
            Row::new("Open", Action::Open),
            Row::separator(),
            Row::new("Extensions", Action::Branch(0)),
            Row::separator(),
            Row::new("Details", Action::Properties),
        ];
        let rows = vec![
            Row::new("Test", Action::Shell(42)),
            Row::new("Nested", Action::Branch(0x10007)),
        ];
        let merged = merge_root(root.clone(), &rows);
        assert!(matches!(merged[2].action, Action::Shell(42)));
        assert!(matches!(merged[3].action, Action::Branch(0x10007)));
        assert_eq!(merged.len(), 6);
        assert_eq!(merge_root(merged, &rows).len(), 6);
        let empty = merge_root(root, &[]);
        assert_eq!(empty.len(), 3);
        assert!(empty[1].line());
    }

    #[test]
    fn late_results_cannot_push_another_command_under_the_pointer() {
        let mut root = [
            Row::new("Open", Action::Open),
            Row::new("Windows", Action::Branch(0)),
            Row::new("Details", Action::Properties),
        ];
        let before = root.iter().map(|r| r.label.clone()).collect::<Vec<_>>();
        let mut rows = vec![
            Row::new("First", Action::Shell(1)),
            Row::new("Second", Action::Shell(2)),
        ];
        bind_commands(root.iter_mut(), &mut rows);
        assert_eq!(
            root.iter().map(|r| r.label.clone()).collect::<Vec<_>>(),
            before
        );
        assert!(matches!(root[2].action, Action::Properties));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn inline_and_lazy_windows_slots_never_duplicate_on_restore() {
        for (first, other) in [("more", "win:inline"), ("win:inline", "more")] {
            let saved = [
                first,
                "source:7zip",
                "source:unknown",
                other,
                "source:7zip",
                "source:winrar",
            ]
            .map(str::to_owned);
            let items = order(&saved);
            assert_eq!(items[0], first);
            assert_eq!(items.iter().filter(|s| s.starts_with("source:")).count(), 2);
            assert!(!items.iter().any(|s| s == other));
            assert_eq!(order(&items), items);
        }
    }
    #[test]
    fn archive_pins_keep_only_templates_and_rebind_the_actual_caption_and_id() {
        let mut pins = [
            "压缩为\"sample.zip\"",
            "压缩为\"sample.7z\"",
            "新建压缩包 (Bandizip)",
        ]
        .map(|label| {
            let mut row = Row::disabled(label);
            row.binding = Some(extension_id(label));
            assert!(!row.binding.as_deref().unwrap().contains("sample"));
            row
        });
        let zip = "压缩为\u{201c}Another (2).zip\u{201d}";
        let mut early = vec![Row::new(zip, Action::Shell(8))];
        bind_commands(pins.iter_mut(), &mut early);
        assert_eq!(pins[0].label, zip);
        assert!(matches!(pins[0].action, Action::Shell(8)));
        let mut rows = vec![
            Row::new("压缩为\"Another.zip\"并删除", Action::Shell(2)),
            Row::new("压缩为独立的\"name.zip\"", Action::Shell(3)),
            Row::new("压缩为\"Another.7z\"", Action::Shell(4)),
            Row::new("新建压缩包 (Bandizip)...", Action::Shell(5)),
            Row::new(zip, Action::Shell(6)),
        ];
        bind_commands(pins.iter_mut(), &mut rows);
        assert_eq!(rows.len(), 2);
        assert!(matches!(pins[0].action, Action::Shell(6)));
        assert!(matches!(pins[1].action, Action::Shell(4)));
        assert!(matches!(pins[2].action, Action::Shell(5)));
        assert_eq!(pins[2].label, "新建压缩包 (Bandizip)...");
        assert_eq!(pins[1].label, "压缩为\"Another.7z\"");
        let mut ambiguous = vec![
            Row::new(zip, Action::Shell(7)),
            Row::new("压缩为\"Other.zip\"", Action::Shell(9)),
        ];
        bind_commands(pins.iter_mut(), &mut ambiguous);
        assert_eq!(ambiguous.len(), 2);
        assert!(
            pins.iter()
                .all(|r| !r.enabled && matches!(r.action, Action::Waiting))
        );
    }

    #[test]
    fn old_archive_pin_order_visibility_and_first_group_survive_reload() {
        let mut list = [
            "open",
            "ext:压缩为\"old.zip\"",
            "|",
            "ext:压缩为\"文件名.zip\"",
            "ext:压缩为\"folder.7z\"",
            "more",
        ]
        .map(str::to_owned)
        .to_vec();
        let mut groups = std::collections::BTreeMap::from([
            (list[1].clone(), "First".into()),
            (list[3].clone(), "Later".into()),
            (list[4].clone(), "Other".into()),
        ]);
        let mut hidden = vec![
            "压缩为\"old.zip\"".into(),
            "压缩为\"two.zip\"".into(),
            "Custom".into(),
        ];
        for _ in 0..2 {
            migrate_archive_items(&mut list, &mut groups, &mut hidden);
            assert_eq!(
                list,
                [
                    "open",
                    "ext:压缩为\"文件名.zip\"",
                    "|",
                    "ext:压缩为\"文件名.7z\"",
                    "more"
                ]
            );
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[&list[1]], "First");
            assert_eq!(groups[&list[3]], "Other");
            assert_eq!(hidden, ["压缩为\"文件名.zip\"", "Custom"]);
        }
    }
    #[test]
    fn drives_keep_shell_commands_and_never_use_file_background_actions() {
        let rows = drive_rows(&HashSet::new(), true, &[]);
        assert!(matches!(rows[0].action, Action::Open));
        assert_eq!(glyph("ext:Example"), "menu-windows");
        assert!(
            rows.iter()
                .any(|r| matches!(r.action, Action::Native) && r.icon == "menu-complete")
        );
        assert!(
            rows.iter()
                .any(|r| matches!(r.action, Action::DriveHealth) && r.icon == "menu-warning")
        );
        assert!(
            !drive_rows(&HashSet::new(), false, &[])
                .iter()
                .any(|r| matches!(r.action, Action::DriveHealth))
        );
        for verb in ["copy", "properties", "copyaspath", "format", "eject", ""] {
            assert!(xfm_platform::show_shell_command(verb, true, 1));
        }
        for verb in [
            "open",
            "opennewtab",
            "cut",
            "delete",
            "permanentdelete",
            "rename",
        ] {
            assert!(!xfm_platform::show_shell_command(verb, true, 1));
        }
    }

    #[test]
    fn matching_uses_current_identifiers_and_leaves_ambiguous_rows_alone() {
        let mut a = Row::disabled("Bandizip");
        a.binding = Some("ext:Bandizip".into());
        let mut b = Row::disabled("Extract");
        b.binding = Some("ext:Extract".into());
        let mut pins = [a, b];
        let mut rows = vec![
            Row::new("Extract...", Action::Shell(10)),
            Row::new("Bandizip...", Action::Branch(42)),
            Row::new("Extract", Action::Shell(11)),
        ];
        rows[1].icon = "menu-windows";
        bind_commands(pins.iter_mut(), &mut rows);
        assert_eq!(pins[0].icon, "menu-windows");
        assert!(matches!(pins[0].action, Action::Branch(42)));
        assert!(!pins[1].enabled);
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0].action, Action::Shell(10)));
        assert!(matches!(rows[1].action, Action::Shell(11)));
        bind_commands(pins.iter_mut(), &mut rows);
        assert!(!pins[0].enabled);
    }
    #[test]
    fn checked_state_is_not_a_command_icon_and_follows_the_current_binding() {
        let mut command = Row::new(title("file-checksum"), Action::Checksums);
        command.icon = glyph("file-checksum");
        assert_eq!(command.icon, "check");
        assert!(!command.checked);
        let mut pinned = Row::disabled("Option");
        pinned.binding = Some("ext:Option".into());
        for checked in [true, false] {
            let mut option = Row::new("Option", Action::Shell(9));
            option.checked = checked;
            bind_commands(std::iter::once(&mut pinned), &mut vec![option]);
            assert_eq!(pinned.checked, checked);
        }
    }

    #[test]
    fn fresh_binding_never_reuses_a_previous_session_id() {
        let mut pin = Row::new("Send", Action::Branch(QUICK + 1));
        pin.binding = Some("ext:Send".into());
        let mut rows = vec![Row::new("Send", Action::Branch(22))];
        bind_commands(std::iter::once(&mut pin), &mut rows);
        assert!(matches!(pin.action, Action::Branch(22)));
        assert!(rows.is_empty());
    }
    #[test]
    fn saved_order_preserves_pins_and_adds_missing_builtins_once() {
        let saved = ["copy", "|", "ext:Send to", "copy", "obsolete", "open"].map(str::to_owned);
        let actual = order(&saved);
        assert_eq!(&actual[..4], &["copy", "|", "ext:Send to", "open"]);
        assert_eq!(actual.iter().filter(|id| *id == "copy").count(), 1);
        assert_eq!(actual, order(&actual));
        assert!(!actual.iter().any(|x| x == "obsolete"));
    }
    #[test]
    fn context_filter_removes_dangling_dividers() {
        let rows = clip(vec![
            Row::separator(),
            Row::new("Open", Action::Open),
            Row::separator(),
            Row::separator(),
            Row::disabled("Properties"),
            Row::separator(),
        ]);
        assert_eq!(rows.len(), 3);
        assert!(rows[1].line());
        assert!(!rows[2].enabled);
    }
    #[test]
    fn legacy_hidden_titles_apply_to_local_commands() {
        assert!(!allowed(&HashSet::from([key("XFM - 置顶")]), "置顶"));
        assert!(!allowed(&HashSet::from([key("重命名(&M)")]), "重命名"));
    }
    #[test]
    fn captions_keep_real_parentheses_and_ampersands() {
        use xfm_platform::shell_caption;
        assert_eq!(shell_caption("归档 (ZIP)(&Z)...\tAlt+Z"), "归档 (ZIP)...");
        assert_eq!(shell_caption("Save && &Exit"), "Save & Exit");
    }
}

#[cfg(test)]
#[test]
fn live_preview_filters_identical_archive_actions_but_keeps_other_handlers() {
    let row = |id, label: &str, verb: &str| xfm_platform::ShellRow {
        origin: None,
        id,
        label: label.into(),
        verb: verb.into(),
        submenu: id > 0x10000,
        checked: false,
        enabled: true,
    };
    let root = [
        row(0x10001, "Bandizip", ""),
        row(1, "Extract here", "a"),
        row(2, "Extract here", "b"),
    ];
    let children = HashMap::from([(0x10001, vec![row(3, "Extract here", "a")])]);
    let view = preview_rows(&root, &children);
    assert_eq!(view.iter().map(|r| r.id).collect::<Vec<_>>(), [0x10001, 2]);
}
