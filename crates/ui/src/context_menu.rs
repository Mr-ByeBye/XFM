use std::path::{Path, PathBuf};

use gpui::{AppContext, ClipboardItem, Context, InteractiveElement, ParentElement, Window};
use gpui_component::{
    WindowExt,
    input::{Input, InputState},
    menu::{PopupMenu, PopupMenuItem},
};
use xfm_core::Entry;
#[cfg(windows)]
use xfm_core::Kind;

use crate::{
    operations::FileCommand,
    tab::path_title,
    window::{PaneId, Workspace},
};

mod builtin;
pub(crate) use builtin::file_menu;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) use windows::WindowsMenus;

impl Workspace {
    pub(crate) fn open_platform_context_menu(
        &mut self,
        pane: PaneId,
        point: gpui::Point<gpui::Pixels>,
        entry: Option<&Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        #[cfg(target_os = "macos")]
        if pane == PaneId::Results {
            return false;
        }
        #[cfg(windows)]
        {
            // 虚拟结果没有可供 Shell 粘贴或新建文件的背景目录
            if pane == PaneId::Results && entry.is_none() {
                return true;
            }
            let tab = self.pane(pane).tab();
            let path = entry.map_or_else(|| tab.path(), |item| item.path.as_path());
            if crate::browser::drive_for(&self.browser.places, path)
                == Some(xfm_platform::DriveKind::Network)
                && (tab.normal_listing().is_none()
                    || tab.error.is_some()
                    || tab.navigation.pending().is_some()
                    || self.operations.transfer_unresponsive())
            {
                self.shell_menu_feedback(xfm_core::tr("网络位置不可用或无权访问"), cx);
                return true;
            }
            self.open_unified(pane, point, entry, window, cx);
            true
        }
        #[cfg(target_os = "macos")]
        {
            self.macos_settings.native_menu
                && self.open_mac_context_menu(pane, point, entry, window, cx)
        }
    }

    fn apply_background(
        &mut self,
        pane: PaneId,
        action: xfm_platform::BackgroundAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use xfm_core::SortKey;
        use xfm_platform::BackgroundAction as Background;
        let sort = &mut self.panes[pane.index()].tab_mut().sort;
        if matches!(
            action,
            Background::Name | Background::Kind | Background::Size | Background::Modified
        ) {
            sort.extra.then = [None; 2];
        }
        match action {
            Background::Name => sort.key = SortKey::Name,
            Background::Kind => sort.key = SortKey::Kind,
            Background::Size => sort.key = SortKey::Size,
            Background::Modified => sort.key = SortKey::Modified,
            Background::Ascending => sort.descending = false,
            Background::Descending => sort.descending = true,
            Background::Hidden => sort.show_hidden = !sort.show_hidden,
            Background::Scrollbar => self.file_scrollbar = !self.file_scrollbar,
            Background::Sidebar => {
                self.sidebar_visible = !self.sidebar_visible;
                self.refresh_space(cx);
            }
        }
        match action {
            Background::Sidebar | Background::Scrollbar => {}
            Background::Hidden => {
                self.change_view(pane, window, cx);
            }
            _ => self.sort_changed(pane, window, cx),
        }
        self.remember(window);
        cx.notify();
    }

    pub(crate) fn menu_paths(&self, pane: PaneId, entry: Option<&Entry>) -> Vec<PathBuf> {
        let tab = self.pane(pane).tab();
        match entry {
            Some(entry) if tab.selection.len() > 1 && tab.selection.contains(&entry.path) => {
                let mut paths = tab
                    .selection
                    .paths()
                    .map(Path::to_owned)
                    .collect::<Vec<_>>();
                paths.sort_unstable();
                paths
            }
            Some(entry) => vec![entry.path.clone()],
            None => Vec::new(),
        }
    }
}

#[derive(Clone, Copy)]
enum PathCommand {
    OpenTab,
    Reveal,
    OpenOther,
    AddFavorite { file: bool },
    Refresh,
}

#[derive(Clone, Copy)]
enum FavoriteCommand {
    Rename,
    Up,
    Down,
    Remove,
}

pub fn favorite_menu(
    mut menu: PopupMenu,
    path: &std::path::Path,
    index: usize,
    count: usize,
    view: gpui::WeakEntity<Workspace>,
) -> PopupMenu {
    for (label, command, enabled) in [
        (xfm_core::tr("修改显示名称"), FavoriteCommand::Rename, true),
        (xfm_core::tr("上移"), FavoriteCommand::Up, index > 0),
        (
            xfm_core::tr("下移"),
            FavoriteCommand::Down,
            index + 1 < count,
        ),
        (xfm_core::tr("移除收藏"), FavoriteCommand::Remove, true),
    ] {
        let view = view.clone();
        let path = path.to_path_buf();
        menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
            move |_, window, cx| {
                let _ = view.update(cx, |workspace, cx| {
                    workspace.favorite_command(command, path.clone(), window, cx)
                });
            },
        ));
    }
    menu
}

impl Workspace {
    fn copy_menu_text(&mut self, paths: &[PathBuf], names: bool, cx: &mut Context<Self>) {
        let lines = paths
            .iter()
            .map(|path| {
                if names {
                    path.file_name().unwrap_or(path.as_os_str()).to_str()
                } else {
                    path.to_str()
                }
            })
            .collect::<Option<Vec<_>>>();
        if let Some(lines) = lines {
            let newline = if cfg!(windows) { "\r\n" } else { "\n" };
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join(newline)));
        } else {
            self.shell_menu_feedback(xfm_core::tr("路径或名称含有无法复制为文本的字符"), cx);
        }
    }

    fn path_command(
        &mut self,
        pane: PaneId,
        command: PathCommand,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dest = if pane == PaneId::Results {
            self.active
        } else {
            pane
        };
        match command {
            PathCommand::Reveal => {
                if let Some(parent) = path.parent() {
                    self.navigate(dest, parent.to_owned(), window, cx);
                    self.panes[dest.index()].tab_mut().reveal = Some(path);
                    self.pane(dest).list_focus.focus(window);
                }
            }
            PathCommand::OpenTab => {
                self.tools.maximized = false;
                self.new_tab_at(dest, path, window, cx)
            }
            PathCommand::OpenOther => {
                self.dual = true;
                self.navigate(dest.other(), path, window, cx);
                self.pane(dest.other()).list_focus.focus(window);
                self.remember(window);
            }
            PathCommand::AddFavorite { file } => self.add_favorite_target(path, file, window, cx),
            PathCommand::Refresh => self.refresh_directory(pane, window, cx),
        }
    }

    pub fn add_favorite(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        self.add_favorite_target(path, false, window, cx);
    }

    fn add_favorite_target(
        &mut self,
        path: PathBuf,
        file: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let name = path_title(&path);
        if self.favorites.add_target(path, name, file) {
            self.remember(window);
            cx.notify();
        }
    }

    fn favorite_command(
        &mut self,
        command: FavoriteCommand,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = match command {
            FavoriteCommand::Up => self.favorites.shift(&path, -1),
            FavoriteCommand::Down => self.favorites.shift(&path, 1),
            FavoriteCommand::Remove => self.favorites.remove(&path),
            FavoriteCommand::Rename => {
                let Some(name) = self
                    .favorites
                    .items()
                    .iter()
                    .find(|item| item.path == path)
                    .map(|item| item.name.clone())
                else {
                    return;
                };
                let input = cx.new(|cx| {
                    let mut state =
                        InputState::new(window, cx).placeholder(xfm_core::tr("显示名称"));
                    state.set_value(name, window, cx);
                    state
                });
                let view = cx.weak_entity();
                let placement =
                    crate::operations::dialog_drag::DialogDrag::named("favorite-edit", true, cx);
                window.open_dialog(cx, move |dialog, popup, _| {
                    let input = input.clone();
                    let path = path.clone();
                    let view = view.clone();
                    placement
                        .place(
                            dialog,
                            popup,
                            gpui::div()
                                .id("favorite-edit-title")
                                .child(xfm_core::tr("修改收藏名称")),
                            gpui::px(460.),
                            gpui::px(188.),
                        )
                        .confirm()
                        .child(Input::new(&input))
                        .on_ok(move |_, window, cx| {
                            let value = input.read(cx).value();
                            if value.trim().is_empty() {
                                return false;
                            }
                            let _ = view.update(cx, |workspace, cx| {
                                if workspace.favorites.rename(&path, value.to_string()) {
                                    workspace.remember(window);
                                    cx.notify();
                                }
                            });
                            true
                        })
                });
                cx.notify();
                return;
            }
        };
        if changed {
            self.remember(window);
            cx.notify();
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum MenuTarget<'a> {
    Listing(Option<&'a Entry>),
    Drive(&'a Path),
}
#[cfg(windows)]
impl Workspace {
    fn has_menu_drive(&self, root: &Path) -> bool {
        self.browser
            .places
            .iter()
            .any(|p| p.kind == xfm_platform::PlaceKind::Volume && p.path == root)
            || self
                .browser
                .drives
                .rows
                .iter()
                .any(|(path, _)| path == root)
    }

    fn open_shell_menu(
        &mut self,
        pane: PaneId,
        point: gpui::Point<gpui::Pixels>,
        target: MenuTarget<'_>,
        interaction: xfm_platform::ShellInteraction,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use xfm_core::Intent;
        use xfm_platform::{BackgroundAction as Background, ShellMenuAction, ShellMenuOptions};
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return false;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return false;
        };
        let handle = handle.hwnd;
        let scale = window.scale_factor();
        let position = (
            (f32::from(point.x) * scale).round() as i32,
            (f32::from(point.y) * scale).round() as i32,
        );
        let tab = self.pane(pane).tab();
        let tab_id = tab.id;
        let directory = tab.path().to_owned();
        let (entry, paths, drive_menu) = match target {
            MenuTarget::Drive(root) if self.has_menu_drive(root) => {
                (None, vec![root.to_owned()], true)
            }
            MenuTarget::Drive(_) => return false,
            MenuTarget::Listing(entry) => (entry, self.menu_paths(pane, entry), false),
        };
        // 不同父目录的搜索结果通过绝对 PIDL 数组绑定, 不使用首项作为公共父目录
        let working_directory = crate::operations::common_parent(&paths)
            .unwrap_or_else(|| if drive_menu { &paths[0] } else { &directory })
            .to_owned();
        let entry = entry.cloned();
        let mut checked = Vec::new();
        if paths.is_empty() {
            checked.extend(match tab.sort.key {
                xfm_core::SortKey::Name => Some(Background::Name),
                xfm_core::SortKey::Size => Some(Background::Size),
                xfm_core::SortKey::Kind => Some(Background::Kind),
                xfm_core::SortKey::Modified => Some(Background::Modified),
                _ => None,
            });
            checked.push(if tab.sort.descending {
                Background::Descending
            } else {
                Background::Ascending
            });
            if tab.sort.show_hidden {
                checked.push(Background::Hidden);
            }
            if self.file_scrollbar {
                checked.push(Background::Scrollbar);
            }
            if self.sidebar_visible {
                checked.push(Background::Sidebar);
            }
        }
        let options = ShellMenuOptions {
            blocked: if drive_menu && interaction.bridge.is_some() {
                self.menu_health.drive_filters(interaction.extended)
            } else {
                self.menu_health.ids()
            },
            can_reveal: paths.len() == 1 && (pane == PaneId::Results || tab.search.recursive()),
            all_pinned: self.marks.all_pinned(&paths),
            checked,
            open_directory_in_pane: drive_menu
                || paths.len() == 1
                    && entry
                        .as_ref()
                        .is_some_and(|entry| entry.kind == Kind::Directory),
            can_favorite: paths.len() <= 1
                && entry.as_ref().is_none_or(|entry| {
                    matches!(entry.kind, Kind::Directory | Kind::File | Kind::Application)
                }),
            show_terminals: self.windows_shell_terminals && paths.len() <= 1,
            hidden_labels: self
                .hidden_native_menu_items
                .iter()
                .filter(|_| !interaction.extended)
                .map(|label| xfm_platform::menu_label_key(label))
                .chain(
                    self.desktop
                        .view
                        .hide_collection
                        .then(|| xfm_platform::menu_label_key(xfm_core::tr("XFM - 加入文件驿站"))),
                )
                .collect(),
            dark_theme: (interaction.bridge.is_none() && self.windows_shell_menu_follows_theme)
                .then(|| gpui_component::Theme::global(cx).is_dark()),
        };
        let platform = self.browser.platform.clone();
        let (tx, rx) = async_channel::bounded(1);
        let generation = self.menus.generation;
        let custom = interaction.bridge.is_some();
        let priority = interaction
            .bridge
            .as_ref()
            .is_some_and(|b| b.priority.is_some());
        let flag = interaction.cancel.clone();
        // 监督线程只负责本次弹窗. 不能在 GPUI 窗口线程或占用共享文件执行器等待用户选菜单.
        if std::thread::Builder::new()
            .name("xfm-menu".into())
            .spawn(move || {
                let result = platform.shell_menu(
                    handle,
                    position,
                    &working_directory,
                    &paths,
                    options,
                    interaction,
                );
                let _ = tx.try_send((result, working_directory, paths));
            })
            .is_err()
        {
            return false;
        }
        cx.spawn_in(window, async move |view, cx| {
            let reply = rx.recv().await;
            let _ = view.update_in(cx, |this, window, cx| {
                let cancelled = flag.load(std::sync::atomic::Ordering::Acquire)
                    || generation != this.menus.generation;
                if !custom
                    && this
                        .menus
                        .native
                        .as_ref()
                        .is_some_and(|f| std::sync::Arc::ptr_eq(f, &flag))
                {
                    this.menus.native = None;
                }
                if this.privacy.active() {
                    return;
                }
                if priority
                    && !cancelled
                    && let Some(p) = this.menus.open.as_mut()
                {
                    p.finish_priority();
                    cx.notify();
                    return;
                }
                let Ok((result, working_directory, paths)) = reply else {
                    if !cancelled {
                        this.menu_error(custom, std::io::ErrorKind::BrokenPipe, cx);
                    }
                    return;
                };
                let in_same_tab =
                    this.pane(pane).tab().id == tab_id && this.pane(pane).tab().path() == directory;
                if matches!(result, Ok(ShellMenuAction::Invoked)) && in_same_tab {
                    if drive_menu {
                        this.refresh_drives(cx);
                    } else {
                        this.request_directory(pane, Intent::Refresh, window, cx);
                    }
                    return;
                }
                if matches!(result, Ok(ShellMenuAction::Unconfirmed)) {
                    this.shell_menu_feedback(
                        xfm_core::tr("无法确认系统命令的执行结果, 请先检查再重试"),
                        cx,
                    );
                    return;
                }
                if !in_same_tab || cancelled {
                    return;
                }
                // 盘符不是普通文件, 禁止落入删除, 剪切和批量重命名等文件命令
                if drive_menu {
                    match result {
                        Ok(ShellMenuAction::OpenDirectory) => {
                            this.navigate(pane, paths[0].clone(), window, cx)
                        }
                        Err(error) => this.menu_error(false, error.kind(), cx),
                        _ => {}
                    }
                    return;
                }
                match result {
                    Ok(ShellMenuAction::CreateFile) if paths.is_empty() => {
                        this.file_command(pane, FileCommand::Create(false), None, window, cx)
                    }
                    Ok(ShellMenuAction::CreateFolders) if paths.is_empty() => {
                        this.file_command(pane, FileCommand::Create(true), None, window, cx)
                    }
                    Ok(ShellMenuAction::Background(action)) => {
                        this.apply_background(pane, action, window, cx);
                    }
                    Ok(ShellMenuAction::Collect) => this.collect_paths(paths, window, cx),
                    Ok(ShellMenuAction::CopyPaths | ShellMenuAction::CopyNames) => {
                        let names_only = matches!(result, Ok(ShellMenuAction::CopyNames));
                        let targets = if paths.is_empty() {
                            std::slice::from_ref(&directory)
                        } else {
                            &paths
                        };
                        let lines = targets
                            .iter()
                            .map(|path| {
                                let text = if names_only {
                                    path.file_name().unwrap_or(path.as_os_str())
                                } else {
                                    path.as_os_str()
                                };
                                text.to_str()
                            })
                            .collect::<Option<Vec<_>>>();
                        if let Some(lines) = lines {
                            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\r\n")));
                        } else {
                            this.shell_menu_feedback(
                                xfm_core::tr("路径或名称含有无法复制为文本的字符"),
                                cx,
                            );
                        }
                    }
                    Ok(ShellMenuAction::Reveal) if paths.len() == 1 => {
                        this.path_command(pane, PathCommand::Reveal, paths[0].clone(), window, cx);
                    }
                    Ok(ShellMenuAction::OpenDirectory) => {
                        if let Some(entry) = entry {
                            this.open_item(pane, entry, window, cx);
                        }
                    }
                    Ok(ShellMenuAction::Delete { permanent }) if !paths.is_empty() => {
                        let mode = if permanent {
                            xfm_core::DeleteMode::Permanent
                        } else {
                            this.desktop.delete_mode
                        };
                        this.confirm_delete(pane, paths, mode, window, cx);
                    }
                    Ok(action @ (ShellMenuAction::Cut | ShellMenuAction::Copy))
                        if !paths.is_empty() =>
                    {
                        if this.menu_paths(pane, entry.as_ref()) == paths {
                            let command = if matches!(action, ShellMenuAction::Copy) {
                                FileCommand::Copy
                            } else {
                                FileCommand::Cut
                            };
                            this.file_command(pane, command, entry, window, cx);
                        } else {
                            this.shell_menu_feedback(
                                xfm_core::tr("选择已改变, 请重新打开菜单"),
                                cx,
                            );
                        }
                    }
                    Ok(ShellMenuAction::BatchRename) if !paths.is_empty() => {
                        if this.menu_paths(pane, entry.as_ref()) == paths {
                            this.file_command(pane, FileCommand::BatchRename, entry, window, cx);
                        } else {
                            this.shell_menu_feedback(
                                xfm_core::tr("选择已改变, 请重新打开菜单"),
                                cx,
                            );
                        }
                    }
                    Ok(ShellMenuAction::Rename) => {
                        this.file_command(pane, FileCommand::Rename, entry, window, cx);
                    }
                    Ok(ShellMenuAction::TogglePin) if !paths.is_empty() => {
                        this.toggle_pin(&paths, window, cx)
                    }
                    Ok(ShellMenuAction::FileColor) if !paths.is_empty() => {
                        this.file_color(paths, window, cx)
                    }
                    Ok(ShellMenuAction::Favorite) => {
                        let (target, file) = entry.map_or_else(
                            || (directory.clone(), false),
                            |entry| (entry.path, entry.kind != Kind::Directory),
                        );
                        this.add_favorite_target(target, file, window, cx);
                    }
                    Ok(ShellMenuAction::OpenTerminal(kind)) => {
                        let target = entry
                            .filter(|entry| entry.kind == Kind::Directory)
                            .map_or(working_directory, |entry| entry.path);
                        this.open_terminal(target, kind, window, cx);
                    }
                    Err(error) => this.menu_error(custom, error.kind(), cx),
                    _ => {}
                }
            });
        })
        .detach();
        true
    }

    fn open_terminal(
        &mut self,
        directory: PathBuf,
        kind: xfm_platform::TerminalKind,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let platform = self.browser.platform.clone();
        let task = cx.background_spawn(async move { platform.open_terminal(&directory, kind) });
        cx.spawn_in(window, async move |view, cx| {
            if let Err(error) = task.await {
                let _ = view.update_in(cx, |this, _, cx| {
                    this.shell_menu_feedback(
                        &xfm_core::i18n::render("无法打开终端: {error}", &[format!("{}", error)]),
                        cx,
                    );
                });
            }
        })
        .detach();
    }
}
