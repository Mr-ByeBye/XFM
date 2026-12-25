use super::*;
use crate::commands::shortcuts;
use xfm_platform::{BackgroundAction as Bg, menu_label_key as key};

// 顺序保存稳定的内置标识. ext: 保存的是固定项名称, 从不把名字当作可执行的命令.
const DEFAULT: &[(&str, &str, &str, &str)] = &[
    ("open", "打开", "folder", "OpenSelection"),
    ("tab", "在新标签页打开", "plus", ""),
    ("other", "在另一面板打开", "dual", ""),
    ("reveal", "打开所在文件夹并选中", "folder", ""),
    ("sort", "排序方式", "list", ""),
    ("view", "查看", "view-details", ""),
    ("refresh", "刷新当前目录", "refresh", "RefreshDirectory"),
    ("folder", "新建文件夹", "folder-new", "CreateFolder"),
    ("create", "新建空文件", "file", "CreateFile"),
    ("|", "", "", ""),
    ("cut", "剪切", "menu-cut", "CutItems"),
    ("copy", "复制", "copy", "CopyItems"),
    ("paste", "粘贴", "paste", "PasteItems"),
    ("rename", "重命名", "rename", "RenameItem"),
    ("batch", "批量重命名...", "batch-rename", "BatchRename"),
    ("delete", "删除...", "trash", "DeleteSelected"),
    ("transfer", "双栏操作", "dual", ""),
    ("|", "", "", ""),
    ("path", "复制完整路径", "link", ""),
    ("name", "复制名称", "text", ""),
    ("favorite", "添加到收藏夹", "star", ""),
    ("collect", "加入文件驿站", "collection", "AddToCollection"),
    ("pin", "置顶", "pushpin", ""),
    ("tags", "文件标签...", "tag", "ManageFileTags"),
    ("color", "设置名称颜色...", "menu-color", ""),
    ("terminal", "在此处打开终端", "terminal", ""),
    ("|", "", "", ""),
    ("more", "更多选项", "menu-more", ""),
    ("native", "完整 Windows 菜单...", "menu-windows", ""),
    ("analyze-space", "空间分析", "disk", "AnalyzeSpace"),
    ("file-checksum", "文件校验值", "check", "FileChecksum"),
    ("properties", "属性", "info", "FileDetails"),
];

pub(crate) fn order(saved: &[String]) -> Vec<String> {
    if saved.is_empty() {
        return DEFAULT.iter().map(|r| r.0.to_owned()).collect();
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for id in saved.iter().take(128) {
        if id == "|"
            || (id.len() <= 512
                && (id.starts_with("ext:") || DEFAULT.iter().any(|d| d.0 == id))
                && seen.insert(id.clone()))
        {
            result.push(id.clone())
        }
    }
    for &(id, ..) in DEFAULT {
        if id != "|" && seen.insert(id.into()) {
            result.push(id.into())
        }
    }
    result
}

pub(crate) fn title(id: &str) -> String {
    if let Some(v) = id.strip_prefix("ext:") {
        return v.to_owned();
    }
    if id == "|" {
        return tr("分隔线").into();
    }
    DEFAULT
        .iter()
        .find(|r| r.0 == id)
        .map_or("", |r| tr(r.1))
        .into()
}
pub(crate) fn builtin(name: &str) -> bool {
    DEFAULT
        .iter()
        .any(|d| d.0 != "|" && key(tr(d.1)) == key(name))
}

pub(crate) fn group_name(value: &str) -> Option<&str> {
    let s = value.trim();
    (!s.is_empty() && s.chars().count() <= 32 && !s.chars().any(char::is_control)).then_some(s)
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
fn allowed(hidden: &HashSet<String>, label: &str) -> bool {
    !hidden.contains(&key(label)) && !hidden.contains(&key(&format!("XFM - {label}")))
}

fn bind_commands<'a>(pins: impl Iterator<Item = &'a mut Row>, rows: &mut Vec<Row>, partial: bool) {
    // 常规菜单只有属性, 不必构建名称表. 有固定项时只规范化每个名称一次.
    // 同名命令保持在更多选项中, 绝不凭出现先后猜测对应关系.
    let mut names: Option<HashMap<String, Option<usize>>> = None;
    let mut taken = Vec::new();
    for pin in pins {
        let Some(id) = pin.binding.as_deref() else {
            continue;
        };
        if partial && matches!(pin.action,Action::Branch(id)|Action::Shell(id) if is_quick(id)) {
            continue;
        }
        if !partial {
            pin.action = Action::Waiting;
            pin.enabled = false;
        }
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
            lookup.get(&key(&pin.label)).copied().flatten()
        };
        if let Some(i) = index {
            if taken.is_empty() {
                taken.resize(rows.len(), false);
            }
            if !std::mem::replace(&mut taken[i], true) {
                pin.enabled = rows[i].enabled;
                pin.action = rows[i].action;
            }
        }
    }
    if !taken.is_empty() {
        let mut flags = taken.into_iter();
        rows.retain(|_| !flags.next().unwrap_or_default());
    }
}

fn drive_rows(hidden: &HashSet<String>, filtered: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for (id, action, icon) in [
        ("open", Action::Open, "folder"),
        ("tab", Action::Path(PathCommand::OpenTab), "plus"),
        ("other", Action::Path(PathCommand::OpenOther), "dual"),
        ("analyze-space", Action::AnalyzeSpace, "disk"),
    ] {
        let label = title(id);
        if allowed(hidden, &label) {
            let mut row = Row::new(label, action);
            row.icon = icon;
            row.access = access::builtin(id);
            rows.push(row);
        }
    }
    if filtered {
        let mut row = Row::new(tr("已启用扩展过滤"), Action::DriveHealth);
        row.icon = "menu-warning";
        rows.push(row);
    }
    access::assign(&mut rows, &[]);
    if !rows.is_empty() {
        rows.push(Row::separator());
    }
    rows
}

fn drive_shell_command(verb: &str) -> bool {
    // 系统提供复制, 属性和磁盘专用命令. 不把磁盘根当作普通文件执行修改操作
    !matches!(
        verb,
        "open" | "opennewtab" | "cut" | "delete" | "permanentdelete" | "rename"
    )
}

impl Popup {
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
        if self.drive {
            self.root = drive_rows(
                &hidden,
                !ws.menu_health.drive_filters(self.extended).is_empty(),
            );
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
            self.inline_start = Some(self.root.len());
            self.root
                .push(Row::disabled(tr("正在读取 Windows 菜单...")));
            return;
        }
        let catalog = shortcuts::catalog();
        for id in order(&ws.menu_order) {
            if id == "|" {
                rows.push(Row::separator());
                continue;
            }
            let mut label = title(&id);
            let mut enabled = true;
            let action = match id.as_str() {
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
                "more" if !self.extended => Action::Branch(0),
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
                other if other.starts_with("ext:") => Action::Waiting,
                _ => continue,
            };
            if !allowed(&hidden, &label) || !allowed(&hidden, &title(&id)) {
                continue;
            }
            if let Action::File(cmd) = action {
                enabled = ws.can_file_command(pane, cmd, self.hit.as_ref())
            }
            let mut r = Row::new(label, action);
            r.access = access::builtin(&id);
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
            if matches!(action, Action::Waiting) {
                r.binding = Some(id)
            }
            if let Some(name) = r
                .binding
                .as_ref()
                .filter(|id| id.starts_with("ext:"))
                .and_then(|id| ws.menu_groups.get(id))
                .and_then(|s| group_name(s))
            {
                self.add_grouped(&mut rows, name, r);
            } else {
                rows.push(r);
            }
        }
        self.root = clip(rows);
        access::assign(&mut self.root, &[]);
        if self.extended {
            if !self.root.is_empty() {
                self.root.push(Row::separator());
            }
            self.inline_start = Some(self.root.len());
            self.root
                .push(Row::disabled(tr("正在读取 Windows 菜单...")));
        }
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

    pub(super) fn receive(&mut self, parent: u32, items: Vec<xfm_platform::ShellRow>) {
        let mut rows = vec![];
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
            if i.checked {
                row.icon = "check"
            }
            row.access = access::native(&i.label);
            row.enabled = i.enabled;
            row.verb = i.verb;
            if self.drive {
                if parent != 0
                    || (drive_shell_command(&row.verb)
                        && !(self.eject_token.is_some() && row.verb == "eject"))
                {
                    row.icon = match row.verb.as_str() {
                        "copy" => "copy",
                        "copyaspath" => "link",
                        "properties" => "info",
                        _ => row.icon,
                    };
                    rows.push(row);
                }
                continue;
            }
            if parent == 0
                && matches!(
                    row.verb.as_str(),
                    "copy"
                        | "cut"
                        | "paste"
                        | "delete"
                        | "permanentdelete"
                        | "rename"
                        | "refresh"
                        | "copyaspath"
                )
            {
                continue;
            }
            if parent == 0 && self.paths.len() == 1 && row.verb == "open" {
                continue;
            }
            rows.push(row);
        }
        let partial = parent == xfm_platform::EARLY_PINS;
        if parent == 0 || partial {
            if !partial {
                self.complete = true;
                if !self.levels.iter().any(|l| is_quick(l.id)) {
                    self.quick = None;
                }
            }
            if self
                .root
                .iter()
                .any(|r| matches!(r.action, Action::Properties))
            {
                rows.retain(|r| r.verb != "properties");
            }
            bind_commands(self.pins_mut(), &mut rows, partial);
        }
        if parent == 0 || partial {
            self.refresh_groups();
        }
        if partial {
            return;
        }
        let mut rows = clip(rows);
        if rows.is_empty() {
            rows.push(Row::disabled(tr("没有可用的扩展命令")))
        }
        if parent == 0
            && let Some(start) = self.inline_start
        {
            self.root.truncate(start);
            access::assign(&mut rows, &self.root);
            self.root.extend(rows.iter().cloned());
        } else {
            access::assign(&mut rows, &[]);
        }
        self.branches.insert(parent, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drives_keep_shell_commands_and_never_use_file_background_actions() {
        let rows = drive_rows(&HashSet::new(), true);
        assert!(matches!(rows[0].action, Action::Open));
        assert!(
            rows.iter()
                .any(|r| matches!(r.action, Action::DriveHealth) && r.icon == "menu-warning")
        );
        assert!(
            !drive_rows(&HashSet::new(), false)
                .iter()
                .any(|r| matches!(r.action, Action::DriveHealth))
        );
        for verb in ["copy", "properties", "copyaspath", "format", "eject", ""] {
            assert!(drive_shell_command(verb));
        }
        for verb in [
            "open",
            "opennewtab",
            "cut",
            "delete",
            "permanentdelete",
            "rename",
        ] {
            assert!(!drive_shell_command(verb));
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
        bind_commands(pins.iter_mut(), &mut rows, false);
        assert!(matches!(pins[0].action, Action::Branch(42)));
        assert!(!pins[1].enabled);
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[0].action, Action::Shell(10)));
        assert!(matches!(rows[1].action, Action::Shell(11)));
        bind_commands(pins.iter_mut(), &mut rows, false);
        assert!(!pins[0].enabled);
    }
    #[test]
    fn complete_menu_supersedes_early_extension_without_replaying_its_id() {
        let mut pin = Row::new("Send", Action::Branch(QUICK + 1));
        pin.binding = Some("ext:Send".into());
        let mut rows = vec![Row::new("Send", Action::Branch(22))];
        bind_commands(std::iter::once(&mut pin), &mut rows, true);
        assert!(matches!(pin.action,Action::Branch(id) if id==QUICK+1));
        bind_commands(std::iter::once(&mut pin), &mut rows, false);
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
