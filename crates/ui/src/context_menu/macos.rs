use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
};

use super::layout;
use crate::display::Display;
use gpui::{AppContext, Context, Pixels, Point, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use xfm_core::{Entry, Kind};
use xfm_platform::{BackgroundAction as Background, MacMenuItem, menu_label_key as key};
fn sort() -> [(&'static str, Background); 6] {
    [
        (xfm_core::tr("名称"), Background::Name),
        (xfm_core::tr("大小"), Background::Size),
        (xfm_core::tr("类型"), Background::Kind),
        (xfm_core::tr("修改时间"), Background::Modified),
        (xfm_core::tr("升序"), Background::Ascending),
        (xfm_core::tr("降序"), Background::Descending),
    ]
}
use super::{FileCommand, PaneId, PathCommand, Workspace};
mod actions;
pub(super) mod drawn;

enum Command {
    FileService(String, PathBuf),
    Inspect(crate::inspector::Tool),
    Open,
    Collect,
    Tags,
    Share,
    Look,
    Services,
    Shortcuts,
    Pin,
    Color,
    Display(Display),
    Background(Background),
    System(SystemCommand),
    CopyText { names: bool },
    Path(PathCommand),
    File(FileCommand),
}

impl Command {
    fn provider(&self) -> Option<&std::path::Path> {
        match self {
            Self::FileService(_, path) | Self::System(SystemCommand::OpenWith(path)) => Some(path),
            Self::System(SystemCommand::Program(c, _)) => Some(&c.program),
            _ => None,
        }
    }
}
enum SystemCommand {
    Program(Box<xfm_core::menu_apps::Command>, bool),
    Alias,
    OpenWith(PathBuf),
    Reveal,
    Terminal,
}

struct MenuTarget {
    pane: PaneId,
    directory: PathBuf,
    paths: Vec<PathBuf>,
    entry: Option<Entry>,
}

#[derive(Default)]
struct Menu {
    items: Vec<MacMenuItem>,
    commands: Rc<RefCell<Vec<Command>>>,
    lazy: Option<Rc<LazyApps>>,
}

// 只在本次弹出中共享当前文件的关联应用. 不把历史路径或用户输入当作命令
struct LazyApps {
    catalog: OnceCell<Applications>,
    fetch: Box<dyn Fn() -> Applications>,
    groups: HashMap<String, Vec<String>>,
    hidden: HashSet<String>,
}

impl LazyApps {
    fn rows(&self, group: Option<&str>, commands: &RefCell<Vec<Command>>) -> Vec<(usize, String)> {
        let apps = self.catalog.get_or_init(&self.fetch);
        let mut rows = Vec::new();
        let mut commands = commands.borrow_mut();
        let mut append = |name: &str, path: &std::path::Path| {
            if self.hidden.is_empty() || !self.hidden.contains(&key(name)) {
                rows.push((commands.len(), name.to_owned()));
                commands.push(Command::System(SystemCommand::OpenWith(path.to_owned())));
            }
        };
        if let Some(group) = group {
            if let Some(names) = self.groups.get(group) {
                for name in names {
                    if let Some(path) = apps.pinned.get(name) {
                        append(name, path);
                    }
                }
            }
        } else {
            for (name, path) in &apps.remaining {
                append(name, path);
            }
        }
        rows
    }
}

fn needs_inline(
    order: &[String],
    groups: &std::collections::BTreeMap<String, String>,
    hidden: impl Fn(&str) -> bool,
) -> bool {
    order.iter().take(layout::LIMIT).any(|id| {
        id.strip_prefix("ext:").is_some_and(|name| {
            !name.trim().is_empty()
                && id.len() <= 512
                && !hidden(name)
                && groups.get(id).and_then(|s| layout::group_name(s)).is_none()
        })
    })
}

#[derive(Default)]
struct Applications {
    pinned: std::collections::HashMap<String, PathBuf>,
    remaining: Vec<(String, PathBuf)>,
}

impl Applications {
    fn new(apps: Vec<(String, PathBuf)>, order: &[String]) -> Self {
        if apps.is_empty() || !order.iter().any(|id| id.starts_with("ext:")) {
            return Self {
                remaining: apps,
                ..Self::default()
            };
        }
        let mut names = std::collections::HashMap::new();
        for name in order.iter().filter_map(|id| id.strip_prefix("ext:")) {
            names.insert(name, 0usize);
        }
        for (name, _) in &apps {
            if let Some(count) = names.get_mut(name.as_str()) {
                *count += 1;
            }
        }
        let mut result = Self::default();
        for (name, path) in apps {
            if names.get(name.as_str()) == Some(&1) {
                result.pinned.insert(name, path);
            } else {
                result.remaining.push((name, path));
            }
        }
        result
    }
}

impl Menu {
    fn merge_app_groups(
        &mut self,
        groups: &HashMap<String, usize>,
        fixed: &HashMap<String, usize>,
    ) {
        for (name, slot) in fixed {
            if !groups.contains_key(name) {
                continue;
            }
            let Some(dynamic) = self
                .items
                .iter()
                .position(|i| matches!(i,MacMenuItem::ApplicationSubmenu{title,..} if title==name))
            else {
                continue;
            };
            let MacMenuItem::Submenu { items, .. } = &self.items[*slot] else {
                continue;
            };
            let children = items.clone();
            let MacMenuItem::ApplicationSubmenu { load, .. } = &self.items[dynamic] else {
                continue;
            };
            let load = load.clone();
            let first = dynamic.min(*slot);
            let apps_first = dynamic == first;
            self.items[first] = MacMenuItem::ApplicationSubmenu {
                title: name.clone(),
                load: Rc::new(move || {
                    let mut apps = load();
                    if apps_first {
                        apps.extend(children.iter().cloned());
                        apps
                    } else {
                        children.iter().cloned().chain(apps).collect()
                    }
                }),
            };
            self.items[dynamic.max(*slot)] = MacMenuItem::Separator;
        }
    }
    fn lazy_submenu(&mut self, title: &str, group: bool) {
        let Some(apps) = self.lazy.clone() else {
            return;
        };
        let name = group.then(|| title.to_owned());
        let commands = self.commands.clone();
        self.items.push(MacMenuItem::ApplicationSubmenu {
            title: title.into(),
            load: Rc::new(move || apps.rows(name.as_deref(), &commands)),
        });
    }

    fn application(
        &mut self,
        title: &str,
        path: PathBuf,
        group: Option<&str>,
        groups: &mut std::collections::HashMap<String, usize>,
    ) {
        let command = Command::System(SystemCommand::OpenWith(path));
        self.grouped(title, command, group, groups);
    }

    fn grouped(
        &mut self,
        title: &str,
        command: Command,
        group: Option<&str>,
        groups: &mut HashMap<String, usize>,
    ) {
        let Some(group) = group else {
            self.add(title, command, true);
            return;
        };
        let index = *groups.entry(group.into()).or_insert_with(|| {
            self.items.push(MacMenuItem::Submenu {
                title: group.into(),
                system: true,
                items: Vec::new(),
            });
            self.items.len() - 1
        });
        if let MacMenuItem::Submenu { items, .. } = &mut self.items[index] {
            let mut commands = self.commands.borrow_mut();
            items.push((commands.len(), title.into()));
            commands.push(command);
        }
    }

    fn add(&mut self, title: &str, command: Command, enabled: bool) {
        let id = self.commands.borrow().len();
        let system = matches!(
            command,
            Command::System(_)
                | Command::FileService(..)
                | Command::Share
                | Command::Look
                | Command::Services
                | Command::Shortcuts
        );
        self.commands.borrow_mut().push(command);
        self.items.push(MacMenuItem::Command {
            system,
            id,
            title: title.into(),
            enabled,
        });
    }

    fn submenu<S: Into<String>>(
        &mut self,
        title: &str,
        system: bool,
        commands: impl IntoIterator<Item = (S, Command)>,
    ) {
        let mut items = Vec::new();
        let mut actions = self.commands.borrow_mut();
        for (name, command) in commands {
            items.push((actions.len(), name.into()));
            actions.push(command);
        }
        if !items.is_empty() {
            self.items.push(MacMenuItem::Submenu {
                title: title.into(),
                system,
                items,
            });
        }
    }
}

impl Workspace {
    pub(super) fn open_mac_context_menu(
        &mut self,
        pane: PaneId,
        point: Point<Pixels>,
        entry: Option<&Entry>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.shell_menu_open {
            return true;
        }
        let point = point * window.content_zoom(cx);
        let tab = self.pane(pane).tab();
        let tab_id = tab.id;
        let directory = tab.path().to_owned();
        let paths = self.menu_paths(pane, entry);
        let entry = entry.cloned();
        let selection = tab.selection.snapshot();
        let tree = tab.tree_active();
        let inline = local_target(self, pane, &paths)
            && paths.len() == 1
            && entry.as_ref().is_some_and(|entry| entry.kind == Kind::File)
            && needs_inline(&self.menu_order, &self.menu_groups, |label| {
                self.mac_menu_item_hidden(label)
            });
        let icons =
            (!self.desktop.view.hide_menu_icons).then(|| self.desktop.view.menu_uses_color());
        let platform = self.browser.platform.clone();
        self.shell_menu_open = true;
        cx.spawn_in(window, async move |view, cx| {
            let applications = if inline {
                let platform = platform.clone();
                let path = paths[0].clone();
                Some(
                    cx.background_spawn(async move { platform.mac_open_with_apps(&path) })
                        .await,
                )
            } else {
                None
            };
            let prepared = view.update_in(cx, |this, window, _| {
                let tab = this.pane(pane).tab();
                if tab.id != tab_id
                    || tab.path() != directory
                    || tab.tree_active() != tree
                    || tab.selection.snapshot() != selection
                    || this.privacy.active()
                    || entry.as_ref().is_some_and(|e| {
                        tab.visible().is_none_or(|list| {
                            !same_entry(e, list.row_for(&e.path).and_then(|i| list.entry(i)))
                        })
                    })
                {
                    return None;
                }
                let handle = appkit_view(window)?;
                if let Some(apps) = &applications {
                    this.remember_menu_apps(apps.iter().map(|(name, _)| name));
                }
                Some((
                    handle,
                    this.mac_context_menu(pane, entry.as_ref(), &paths, applications),
                ))
            });
            let Ok(Some((handle, menu))) = prepared else {
                let _ = view.update_in(cx, |this, _, _| this.shell_menu_open = false);
                return;
            };
            if menu.items.is_empty() {
                let _ = view.update_in(cx, |this, _, _| this.shell_menu_open = false);
                return;
            }
            // 取到当前 AppKit 视图后,同一前台线程立即弹出菜单.菜单追踪期间不借用 GPUI.
            let result = unsafe {
                platform.mac_context_menu(
                    handle,
                    (f64::from(f32::from(point.x)), f64::from(f32::from(point.y))),
                    &menu.items,
                    icons,
                    {
                        let actions = menu.commands.clone();
                        Rc::new(move |id| Some(actions.borrow().get(id)?.provider()?.to_owned()))
                    },
                )
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.shell_menu_open = false;
                if let Some(apps) = menu.lazy.as_ref().and_then(|lazy| lazy.catalog.get()) {
                    this.remember_menu_apps(
                        apps.pinned
                            .keys()
                            .chain(apps.remaining.iter().map(|(name, _)| name)),
                    );
                }
                match result {
                    Ok(Some(index))
                        if this.pane(pane).tab().id == tab_id
                            && this.pane(pane).tab().path() == directory
                            && this.pane(pane).tab().tree_active() == tree
                            && this.pane(pane).tab().selection.snapshot() == selection
                            && !this.privacy.active()
                            && entry.as_ref().is_none_or(|e| {
                                this.pane(pane).tab().visible().is_some_and(|list| {
                                    same_entry(e, list.row_for(&e.path).and_then(|i| list.entry(i)))
                                })
                            }) =>
                    {
                        if let Some(command) = std::mem::take(&mut *menu.commands.borrow_mut())
                            .into_iter()
                            .nth(index)
                        {
                            this.mac_menu_command(
                                command,
                                MenuTarget {
                                    pane,
                                    directory,
                                    paths,
                                    entry,
                                },
                                window,
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        eprintln!("macOS 右键菜单: {error}");
                        this.shell_menu_feedback(
                            xfm_core::tr("无法打开 macOS 原生菜单, 可在设置中切换到 XFM 菜单"),
                            cx,
                        );
                    }
                    _ => {}
                }
            });
        })
        .detach();
        true
    }

    fn remember_menu_apps<'a>(&mut self, names: impl Iterator<Item = &'a String>) {
        for name in names.take(128) {
            if !self.mac_app_labels.contains(name) {
                if self.mac_app_labels.len() >= 128 {
                    self.mac_app_labels.remove(0);
                }
                self.mac_app_labels.push(name.clone());
            }
        }
    }

    fn mac_context_menu(
        &self,
        pane: PaneId,
        entry: Option<&Entry>,
        paths: &[PathBuf],
        applications: Option<Vec<(String, PathBuf)>>,
    ) -> Menu {
        use crate::inspector::Tool;
        let count = paths.len();
        let blank = entry.is_none();
        let directory = entry.is_none_or(|entry| entry.kind == Kind::Directory);
        let mut menu = Menu::default();
        let hidden = self
            .hidden_native_menu_items
            .iter()
            .map(|name| xfm_platform::menu_label_key(name))
            .collect::<std::collections::HashSet<_>>();
        let ext = paths
            .first()
            .and_then(|p| p.extension()?.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut choices = HashSet::new();
        for scope in ["*", ext.as_str()] {
            if let Some(set) = self.menu_hides.get(scope) {
                choices.extend(
                    set.keys()
                        .filter_map(|s| s.strip_prefix("choice:").map(str::to_owned)),
                );
            }
        }
        let is_hidden = |title: &str| {
            !hidden.is_empty() && hidden.contains(&xfm_platform::menu_label_key(title))
        };
        let configured = self
            .menu_programs
            .as_ref()
            .ok()
            .and_then(|c| c.as_ref())
            .map_or(&[][..], |c| c.commands.as_slice());
        let order = layout::program_order(&self.menu_order, configured);
        let local = local_target(self, pane, paths);
        let program_targets =
            if local && !configured.is_empty() && count <= xfm_core::menu_apps::MAX_FILES {
                let tab = self.pane(pane).tab();
                if blank {
                    Some(vec![xfm_core::menu_apps::Target {
                        path: tab.path(),
                        folder: true,
                    }])
                } else {
                    paths
                        .iter()
                        .map(|path| {
                            let list = tab.visible()?;
                            let item = list.entry(list.row_for(path)?)?;
                            (!item.symlink).then_some(xfm_core::menu_apps::Target {
                                path,
                                folder: matches!(item.kind, Kind::Directory | Kind::Application),
                            })
                        })
                        .collect::<Option<Vec<_>>>()
                }
            } else {
                None
            };
        let action =
            |id: &str| actions::action(id, entry, count, self.macos_settings.show_terminal, local);
        if local
            && applications.is_none()
            && count == 1
            && entry.is_some_and(|e| e.kind == Kind::File)
        {
            let choices = choices.clone();
            let mut grouped = HashMap::<String, Vec<String>>::new();
            let mut pinned = Vec::new();
            for id in &order {
                if let Some(name) = id.strip_prefix("ext:")
                    && !is_hidden(name)
                    && let Some(group) =
                        self.menu_groups.get(id).and_then(|s| layout::group_name(s))
                {
                    pinned.push(id.clone());
                    if !is_hidden(group) {
                        grouped.entry(group.into()).or_default().push(name.into());
                    }
                }
            }
            if !grouped.is_empty() || !is_hidden(xfm_core::tr("打开方式")) {
                let platform = self.browser.platform.clone();
                let path = paths[0].clone();
                menu.lazy = Some(Rc::new(LazyApps {
                    catalog: OnceCell::new(),
                    fetch: Box::new(move || {
                        let mut apps =
                            Applications::new(platform.mac_open_with_apps(&path), &pinned);
                        apps.remaining
                            .retain(|(label, _)| !choices.contains(&key(label)));
                        apps
                    }),
                    groups: grouped,
                    hidden: hidden.clone(),
                }));
            }
        }
        let mut apps = Applications::new(applications.unwrap_or_default(), &order);
        apps.remaining
            .retain(|(label, _)| !choices.contains(&key(label)));
        let mut groups = std::collections::HashMap::new();
        let mut app_groups = HashMap::new();
        for id in &order {
            if pane == PaneId::Results
                && matches!(
                    id.as_str(),
                    "paste"
                        | "folder"
                        | "create"
                        | "sort"
                        | "view"
                        | "refresh"
                        | "mac-hidden"
                        | "mac-scroll"
                        | "mac-sidebar"
                )
            {
                continue;
            }
            if id == "|" {
                if !matches!(menu.items.last(), None | Some(MacMenuItem::Separator)) {
                    menu.items.push(MacMenuItem::Separator);
                }
                continue;
            }
            let mut title = layout::title(id);
            if let Some(key) = layout::program_id(id) {
                if let Some(c) = configured.iter().find(|c| c.id == key)
                    && program_targets
                        .as_ref()
                        .is_some_and(|targets| c.matches(targets, blank))
                {
                    let group = (!c.pinned && !c.group.is_empty()).then(|| c.group_label());
                    menu.grouped(
                        c.label(),
                        Command::System(SystemCommand::Program(Box::new(c.clone()), blank)),
                        group,
                        &mut app_groups,
                    );
                }
                continue;
            }
            if is_hidden(&title) {
                continue;
            }
            if layout::service_title(id).is_some() {
                if local
                    && !blank
                    && count <= xfm_core::menu_apps::MAX_FILES
                    && let Some(provider) = self.mac_file_services.get(id)
                {
                    let group = self.menu_groups.get(id).and_then(|g| layout::group_name(g));
                    menu.grouped(
                        &title,
                        Command::FileService(id.clone(), provider.clone()),
                        group,
                        &mut app_groups,
                    );
                }
                continue;
            }
            if id == "more" {
                menu.submenu(
                    &title,
                    true,
                    order.iter().filter_map(|child| {
                        if !layout::secondary(child, &self.menu_groups) {
                            return None;
                        }
                        let command = action(child)?;
                        let name = layout::title(child);
                        (!is_hidden(&name)).then_some((name, command))
                    }),
                );
                continue;
            }
            if layout::movable(id) {
                if !layout::secondary(id, &self.menu_groups)
                    && let Some(command) = action(id)
                {
                    menu.add(&title, command, true);
                }
                continue;
            }
            if let Some(name) = id.strip_prefix("ext:") {
                let group = self.menu_groups.get(id).and_then(|s| layout::group_name(s));
                if menu.lazy.is_some() {
                    if let Some(group) = group
                        && !is_hidden(group)
                        && groups.insert(group.into(), menu.items.len()).is_none()
                    {
                        menu.lazy_submenu(group, true);
                    }
                    continue;
                }
                // 只绑定本次选择返回的唯一应用, 配置不提供可执行路径
                if let Some(path) = apps.pinned.remove(name) {
                    menu.application(name, path, group, &mut app_groups);
                }
                continue;
            }
            let mut enabled = true;
            let command = match id.as_str() {
                "open" if !blank => {
                    enabled = count == 1
                        && entry.is_some_and(|e| {
                            matches!(e.kind, Kind::Directory | Kind::File | Kind::Application)
                                || e.symlink
                        });
                    Command::Open
                }
                "mac-open-with" => {
                    if menu.lazy.is_some() {
                        menu.lazy_submenu(&title, false);
                        continue;
                    }
                    menu.submenu(
                        &title,
                        true,
                        std::mem::take(&mut apps.remaining)
                            .into_iter()
                            .map(|(name, path)| {
                                (name, Command::System(SystemCommand::OpenWith(path)))
                            }),
                    );
                    continue;
                }
                "view" if blank => {
                    menu.submenu(
                        xfm_core::tr("显示方式"),
                        false,
                        Display::MODES.map(|mode| (mode.item().1, Command::Display(mode))),
                    );
                    continue;
                }
                "sort" if blank => {
                    menu.submenu(
                        &title,
                        false,
                        sort().map(|(label, action)| (label, Command::Background(action))),
                    );
                    continue;
                }
                "mac-hidden" if blank => Command::Background(Background::Hidden),
                "mac-scroll" if blank => Command::Background(Background::Scrollbar),
                "mac-sidebar" if blank => Command::Background(Background::Sidebar),
                "tab" if directory && count <= 1 => Command::Path(PathCommand::OpenTab),
                "other" if directory && count <= 1 => Command::Path(PathCommand::OpenOther),
                "reveal"
                    if count == 1
                        && (pane == PaneId::Results
                            || self.pane(pane).tab().search.recursive()) =>
                {
                    Command::Path(PathCommand::Reveal)
                }
                "properties" => Command::Inspect(Tool::FileDetails),
                "analyze-space" if directory && count <= 1 => Command::Inspect(Tool::AnalyzeSpace),
                "file-checksum" if entry.is_some_and(|e| e.kind == Kind::File) => {
                    Command::Inspect(Tool::FileChecksum)
                }
                "folder" if blank => Command::File(FileCommand::Create(true)),
                "create" if blank => Command::File(FileCommand::Create(false)),
                "cut" if !blank => Command::File(FileCommand::Cut),
                "copy" if !blank => Command::File(FileCommand::Copy),
                "paste" => {
                    title = xfm_core::tr("粘贴到当前目录").into();
                    Command::File(FileCommand::Paste)
                }
                "rename" if count == 1 => Command::File(FileCommand::Rename),
                "batch" if !blank => Command::File(FileCommand::BatchRename),
                "delete" if !blank => Command::File(FileCommand::Delete(None)),
                "transfer" if !blank && (self.dual || pane == PaneId::Results) => {
                    menu.submenu(
                        &title,
                        false,
                        [
                            (
                                if pane == PaneId::Results {
                                    "复制到活动面板"
                                } else {
                                    "复制到另一面板"
                                },
                                FileCommand::CopyOther,
                            ),
                            ("移动到另一面板", FileCommand::MoveOther),
                        ]
                        .into_iter()
                        .filter(|(_, cmd)| self.can_file_command(pane, *cmd, entry))
                        .map(|(name, cmd)| (xfm_core::tr(name), Command::File(cmd))),
                    );
                    continue;
                }
                "path" => {
                    if blank {
                        title = xfm_core::tr("复制当前目录路径").into();
                    }
                    Command::CopyText { names: false }
                }
                "name" if !blank => Command::CopyText { names: true },
                "collect" if !blank && !self.desktop.view.hide_collection => Command::Collect,
                "tags" if !blank && !self.desktop.quick_tools.disable_tags => Command::Tags,
                "pin" if !blank => {
                    if self.marks.all_pinned(paths) {
                        title = xfm_core::tr("取消置顶").into();
                    }
                    Command::Pin
                }
                "color" if !blank => Command::Color,
                "favorite"
                    if count <= 1
                        && entry.is_none_or(|e| {
                            matches!(e.kind, Kind::Directory | Kind::File | Kind::Application)
                        }) =>
                {
                    if blank {
                        title = xfm_core::tr("收藏当前目录").into();
                    }
                    Command::Path(PathCommand::AddFavorite { file: !directory })
                }
                "refresh" => Command::Path(PathCommand::Refresh),
                _ => continue,
            };
            if let Command::File(cmd) = &command {
                enabled = self.can_file_command(pane, *cmd, entry)
            }
            if let Some(name) = self.menu_groups.get(id).and_then(|g| layout::group_name(g)) {
                if enabled {
                    menu.grouped(&title, command, Some(name), &mut app_groups);
                }
            } else {
                menu.add(&title, command, enabled);
            }
        }
        // 一个自建组可以同时包含固定应用和文件服务, 延迟展开时才查询应用
        if !groups.is_empty() && !app_groups.is_empty() {
            menu.merge_app_groups(&groups, &app_groups);
        }
        // 兼容旧版按实际标题隐藏的菜单, 包括打开方式和排序下的子项
        menu.items.retain_mut(|item| match item {
            MacMenuItem::Separator => true,
            MacMenuItem::Command { title, .. } => !is_hidden(title),
            MacMenuItem::ApplicationSubmenu { title, .. } => !is_hidden(title),
            MacMenuItem::Submenu { title, items, .. } => {
                items.retain(|(_, label)| !is_hidden(label));
                !items.is_empty() && !is_hidden(title)
            }
        });
        let mut previous_separator = true;
        menu.items.retain(|item| {
            let separator = matches!(item, MacMenuItem::Separator);
            let keep = !separator || !previous_separator;
            previous_separator = separator;
            keep
        });
        if matches!(menu.items.last(), Some(MacMenuItem::Separator)) {
            menu.items.pop();
        }
        menu
    }

    pub(super) fn mac_menu_item_hidden(&self, label: &str) -> bool {
        if self.hidden_native_menu_items.is_empty() {
            return false;
        }
        let key = xfm_platform::menu_label_key(label);
        self.hidden_native_menu_items
            .iter()
            .any(|label| xfm_platform::menu_label_key(label) == key)
    }

    pub(super) fn reveal_in_finder(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || paths.is_empty() {
            return;
        }
        let platform = self.browser.platform.clone();
        let task = cx.background_spawn(async move { platform.mac_reveal(&paths) });
        cx.spawn_in(window, async move |view, cx| {
            if let Err(error) = task.await {
                let _ = view.update_in(cx, |ws, _, cx| {
                    ws.shell_menu_feedback(&error.to_string(), cx)
                });
            }
        })
        .detach()
    }

    pub(super) fn share_files(
        &mut self,
        paths: &[PathBuf],
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || paths.is_empty() {
            return;
        }
        let Some(view) = appkit_view(window) else {
            return;
        };
        // 在前台同步借用当前 NSView, 不跨越 await
        if let Err(error) = unsafe { self.browser.platform.mac_share(view, paths) } {
            self.shell_menu_feedback(
                &xfm_core::i18n::render("无法完成系统操作: {error}", &[error.to_string()]),
                cx,
            )
        }
    }

    fn mac_menu_command(
        &mut self,
        command: Command,
        target: MenuTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let MenuTarget {
            pane,
            directory,
            paths,
            entry,
        } = target;
        let paths = if paths.is_empty() {
            vec![directory.clone()]
        } else {
            paths
        };
        match command {
            Command::Inspect(tool) => self.show_inspector(tool, Some(paths), window, cx),
            Command::Display(mode) => self.set_display(pane, mode, window, cx),
            Command::Background(action) => self.apply_background(pane, action, window, cx),
            Command::Share => self.share_files(&paths, window, cx),
            Command::Look => {
                if let Some(file) = entry {
                    self.menu_quick_look(pane, &file, window, cx);
                }
            }
            Command::Services => self.menu_services(&paths, window, cx),
            Command::FileService(id, _) => self.pinned_service(pane, id, paths, window, cx),
            Command::Shortcuts => self.menu_shortcuts(pane, paths, window, cx),
            Command::Collect => self.collect_paths(paths, window, cx),
            Command::Tags => self.edit_tags(std::sync::Arc::new(paths), window, cx),
            Command::Pin => self.toggle_pin(&paths, window, cx),
            Command::Color => self.file_color(paths, window, cx),
            Command::Open => {
                if let Some(entry) = entry {
                    self.open_item(pane, entry, window, cx);
                }
            }
            Command::Path(command) => {
                self.path_command(pane, command, paths[0].clone(), window, cx)
            }
            Command::File(command) => self.file_command(pane, command, entry, window, cx),
            Command::CopyText { names } => self.copy_menu_text(&paths, names, cx),
            Command::System(command) => {
                let platform = self.browser.platform.clone();
                let target_directory =
                    actions::terminal_directory(entry.as_ref(), &directory).to_owned();
                let task = cx.background_spawn(async move {
                    match command {
                        SystemCommand::Alias => platform.mac_create_alias(&paths[0]).map(|_| ()),
                        SystemCommand::Program(action, blank) => {
                            let items = paths
                                .iter()
                                .map(|path| xfm_core::menu_apps::Target {
                                    path,
                                    folder: path.is_dir(),
                                })
                                .collect::<Vec<_>>();
                            xfm_filesystem::menu_programs::mac::run(&action, &items, blank)
                        }
                        SystemCommand::Reveal => platform.mac_reveal(&paths),
                        SystemCommand::OpenWith(app) => platform.mac_open_with(&paths[0], &app),
                        SystemCommand::Terminal => platform.mac_open_terminal(&target_directory),
                    }
                });
                cx.spawn_in(window, async move |view, cx| {
                    if let Err(error) = task.await {
                        let _ = view.update_in(cx, |this, _, cx| {
                            this.shell_menu_feedback(
                                &xfm_core::i18n::render(
                                    "无法完成系统操作: {error}",
                                    &[format!("{}", error)],
                                ),
                                cx,
                            );
                        });
                    }
                })
                .detach();
            }
        }
    }
}

fn local_target(ws: &Workspace, pane: PaneId, paths: &[PathBuf]) -> bool {
    let tab = ws.pane(pane).tab();
    !ws.privacy.active()
        && (pane == PaneId::Results && !paths.is_empty() || !tab.virtual_location())
        && (if paths.is_empty() {
            tab.path().is_absolute()
        } else {
            paths
                .iter()
                .all(|p| p.is_absolute() && !xfm_core::is_virtual_location(p))
        })
}

fn same_entry(entry: &Entry, now: Option<&Entry>) -> bool {
    now.is_some_and(|e| {
        e.path == entry.path
            && e.kind == entry.kind
            && e.symlink == entry.symlink
            && e.details.created == entry.details.created
            && e.modified == entry.modified
            && e.size == entry.size
    })
}

pub(crate) fn appkit_view(window: &Window) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(handle.ns_view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_ungrouped_applications_need_a_first_level_query() {
        let groups = std::collections::BTreeMap::from([("ext:Text".into(), "Tools".into())]);
        let mut order = layout::order(&[]);
        assert!(!needs_inline(&order, &groups, |_| false));
        order.extend(["ext:Text".into(), "ext:Viewer".into()]);
        assert!(!needs_inline(&order, &groups, |name| name == "Viewer"));
        assert!(needs_inline(&order, &groups, |_| false));
    }

    #[test]
    fn mac_submenus_share_one_lookup_and_do_not_change_the_root() {
        let hits = Rc::new(std::cell::Cell::new(0));
        let count = hits.clone();
        let mut menu = Menu {
            lazy: Some(Rc::new(LazyApps {
                catalog: OnceCell::new(),
                fetch: Box::new(move || {
                    count.set(count.get() + 1);
                    Applications::new(
                        vec![
                            ("Viewer".into(), "V".into()),
                            ("Text".into(), "T".into()),
                            ("Hidden".into(), "H".into()),
                        ],
                        &["ext:Text".into()],
                    )
                }),
                groups: HashMap::from([("Tools".into(), vec!["Text".into()])]),
                hidden: HashSet::from([key("Hidden")]),
            })),
            ..Menu::default()
        };
        menu.lazy_submenu("Tools", true);
        menu.add("Open", Command::Open, true);
        menu.lazy_submenu("Applications", false);
        assert_eq!(hits.get(), 0);
        let load = |i: usize| match &menu.items[i] {
            MacMenuItem::ApplicationSubmenu { load, .. } => load(),
            _ => unreachable!(),
        };
        assert_eq!(load(2), vec![(1, "Viewer".into())]);
        assert_eq!(load(0), vec![(2, "Text".into())]);
        assert_eq!(hits.get(), 1);
        assert_eq!(menu.items.len(), 3);
        assert!(matches!(&menu.commands.borrow()[0], Command::Open));
        assert!(
            matches!(&menu.commands.borrow()[2], Command::System(SystemCommand::OpenWith(path)) if path == std::path::Path::new("T"))
        );
    }

    #[test]
    fn mac_system_actions_and_unambiguous_apps_follow_saved_order() {
        let order = crate::context_menu::layout::order(&[
            "ext:Text".into(),
            "mac-share".into(),
            "ext:Viewer".into(),
            "mac-share".into(),
        ]);
        assert_eq!(&order[..3], ["ext:Text", "mac-share", "ext:Viewer"]);
        assert_eq!(order.iter().filter(|s| *s == "mac-share").count(), 1);
        assert!(!order.iter().any(|id| id == "native"));
        for name in [
            "mac-share",
            "mac-open-with",
            "mac-finder",
            "terminal",
            "ext:Text",
        ] {
            assert_eq!(crate::context_menu::layout::glyph(name), "menu-mac");
        }
        let apps = Applications::new(
            vec![
                ("Text".into(), "A".into()),
                ("Viewer".into(), "B".into()),
                ("Viewer".into(), "C".into()),
            ],
            &order,
        );
        assert_eq!(apps.pinned.len(), 1);
        assert_eq!(apps.pinned["Text"], PathBuf::from("A"));
        assert_eq!(apps.remaining.len(), 2);
    }

    #[test]
    fn mac_groups_preserve_original_actions_and_markers() {
        let mut menu = Menu::default();
        let mut groups = std::collections::HashMap::new();
        menu.add("Open", Command::Open, true);
        menu.application("One", "X".into(), Some("Tools"), &mut groups);
        menu.add("Share", Command::Share, true);
        menu.application("Two", "Y".into(), Some("Tools"), &mut groups);
        assert!(matches!(
            &menu.items[0],
            MacMenuItem::Command { system: false, .. }
        ));
        assert!(
            matches!(&menu.items[1],MacMenuItem::Submenu {system:true, items,..} if items[0].0 == 1 && items[1].0 == 3)
        );
        assert!(matches!(
            &menu.items[2],
            MacMenuItem::Command { system: true, .. }
        ));
        assert!(
            matches!(&menu.commands.borrow()[3], Command::System(SystemCommand::OpenWith(path)) if path == std::path::Path::new("Y"))
        );
    }
}
