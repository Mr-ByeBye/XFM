use std::path::PathBuf;

use crate::display::Display;
use gpui::{AppContext, ClipboardItem, Context, Pixels, Point, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use xfm_core::{Entry, Kind};
use xfm_platform::{BackgroundAction as Background, MacMenuItem};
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
fn toggles() -> [(&'static str, Background); 3] {
    [
        (xfm_core::tr("显示 / 隐藏隐藏项"), Background::Hidden),
        (xfm_core::tr("显示 / 隐藏滚动条"), Background::Scrollbar),
        (xfm_core::tr("显示 / 隐藏侧边栏"), Background::Sidebar),
    ]
}

use super::{FileCommand, PaneId, PathCommand, Workspace};

enum Command {
    Inspect(crate::inspector::Tool),
    Open,
    Share,
    Pin,
    Color,
    Display(Display),
    Background(Background),
    System(SystemCommand),
    CopyText { names: bool },
    Path(PathCommand),
    File(FileCommand),
}

enum SystemCommand {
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
    commands: Vec<Command>,
}

impl Menu {
    fn add(&mut self, title: &str, command: Command, enabled: bool) {
        let id = self.commands.len();
        self.commands.push(command);
        self.items.push(MacMenuItem::Command {
            id,
            title: title.into(),
            enabled,
        });
    }

    fn submenu(
        &mut self,
        title: &str,
        commands: impl IntoIterator<Item = (&'static str, Command)>,
    ) {
        let mut items = Vec::new();
        for (name, command) in commands {
            items.push((self.commands.len(), name.to_owned()));
            self.commands.push(command);
        }
        self.items.push(MacMenuItem::Submenu {
            title: title.into(),
            items,
        });
    }

    fn separator(&mut self) {
        self.items.push(MacMenuItem::Separator);
    }
}

impl Workspace {
    pub(crate) fn mac_menu_labels(&self) -> Vec<String> {
        let mut labels = vec![
            xfm_core::tr("打开"),
            xfm_core::tr("打开方式"),
            xfm_core::tr("在新标签页打开"),
            xfm_core::tr("在另一面板打开"),
            xfm_core::tr("分享..."),
            xfm_core::tr("在 Finder 中显示"),
            xfm_core::tr("显示方式"),
            xfm_core::tr("排序方式"),
            xfm_core::tr("新建文件夹"),
            xfm_core::tr("新建空文件"),
            xfm_core::tr("剪切"),
            xfm_core::tr("移动到另一面板"),
            xfm_core::tr("置顶"),
            xfm_core::tr("取消置顶"),
            xfm_core::tr("设置名称颜色..."),
            xfm_core::tr("复制"),
            xfm_core::tr("粘贴到当前目录"),
            xfm_core::tr("重命名"),
            xfm_core::tr("批量重命名..."),
            xfm_core::tr("删除..."),
            xfm_core::tr("复制到另一面板"),
            xfm_core::tr("复制完整路径"),
            xfm_core::tr("复制当前目录路径"),
            xfm_core::tr("复制名称"),
            xfm_core::tr("添加到收藏夹"),
            xfm_core::tr("收藏当前目录"),
            xfm_core::tr("在此处打开终端"),
            xfm_core::tr("刷新当前目录"),
        ];
        labels.extend(Display::MODES.map(|mode| mode.item().1));
        labels.extend(sort().into_iter().chain(toggles()).map(|(title, _)| title));
        let mut seen = std::collections::HashSet::new();
        labels
            .into_iter()
            .map(str::to_owned)
            .chain(self.mac_app_labels.iter().cloned())
            .filter(|s| seen.insert(xfm_platform::menu_label_key(s)))
            .collect()
    }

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
        let show_open_with = !self.mac_menu_item_hidden(xfm_core::tr("打开方式"));
        let platform = self.browser.platform.clone();
        self.shell_menu_open = true;
        cx.spawn_in(window, async move |view, cx| {
            let applications = if show_open_with
                && paths.len() == 1
                && entry.as_ref().is_some_and(|entry| entry.kind == Kind::File)
            {
                let platform = platform.clone();
                let path = paths[0].clone();
                cx.background_spawn(async move { platform.mac_open_with_apps(&path) })
                    .await
            } else {
                Vec::new()
            };
            let prepared = view.update_in(cx, |this, window, _| {
                if this.pane(pane).tab().id != tab_id || this.pane(pane).tab().path() != directory {
                    return None;
                }
                let handle = appkit_view(window)?;
                for (name, _) in &applications {
                    if !this.mac_app_labels.contains(name) {
                        if this.mac_app_labels.len() >= 128 {
                            this.mac_app_labels.remove(0);
                        }
                        this.mac_app_labels.push(name.clone());
                    }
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
                )
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.shell_menu_open = false;
                match result {
                    Ok(Some(index))
                        if this.pane(pane).tab().id == tab_id
                            && this.pane(pane).tab().path() == directory =>
                    {
                        if let Some(command) = menu.commands.into_iter().nth(index) {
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

    fn mac_context_menu(
        &self,
        pane: PaneId,
        entry: Option<&Entry>,
        paths: &[PathBuf],
        applications: Vec<(String, PathBuf)>,
    ) -> Menu {
        let count = paths.len();
        let blank = entry.is_none();
        let directory = entry.is_none_or(|entry| entry.kind == Kind::Directory);
        let mut menu = Menu::default();
        if let Some(entry) = entry {
            menu.add(
                xfm_core::tr("打开"),
                Command::Open,
                count == 1
                    && (matches!(entry.kind, Kind::Directory | Kind::File | Kind::Application)
                        || entry.symlink),
            );
        }
        if !applications.is_empty() {
            let mut items = Vec::with_capacity(applications.len());
            for (title, application) in applications {
                items.push((menu.commands.len(), title));
                menu.commands
                    .push(Command::System(SystemCommand::OpenWith(application)));
            }
            menu.items.push(MacMenuItem::Submenu {
                title: xfm_core::tr("打开方式").into(),
                items,
            });
        }
        if blank {
            menu.submenu(
                xfm_core::tr("显示方式"),
                Display::MODES.map(|mode| (mode.item().1, Command::Display(mode))),
            );
            menu.submenu(
                xfm_core::tr("排序方式"),
                sort().map(|(title, action)| (title, Command::Background(action))),
            );
            for (title, action) in toggles() {
                menu.add(title, Command::Background(action), true);
            }
            menu.separator();
        }
        if directory && count <= 1 {
            menu.add(
                xfm_core::tr("在新标签页打开"),
                Command::Path(PathCommand::OpenTab),
                true,
            );
            menu.add(
                xfm_core::tr("在另一面板打开"),
                Command::Path(PathCommand::OpenOther),
                true,
            );
        }
        use crate::inspector::Tool;
        menu.add(
            xfm_core::tr("属性"),
            Command::Inspect(Tool::FileDetails),
            true,
        );
        if directory && count <= 1 {
            menu.add(
                xfm_core::tr("空间分析"),
                Command::Inspect(Tool::AnalyzeSpace),
                true,
            );
        } else if !blank {
            menu.add(
                xfm_core::tr("文件校验值"),
                Command::Inspect(Tool::FileChecksum),
                true,
            );
        }
        if !blank {
            menu.add(xfm_core::tr("分享..."), Command::Share, true);
        }
        menu.add(
            xfm_core::tr("在 Finder 中显示"),
            Command::System(SystemCommand::Reveal),
            true,
        );
        menu.separator();
        for (label, command, show) in [
            (xfm_core::tr("新建文件夹"), FileCommand::Create(true), blank),
            (
                xfm_core::tr("新建空文件"),
                FileCommand::Create(false),
                blank,
            ),
            (xfm_core::tr("剪切"), FileCommand::Cut, !blank),
            (xfm_core::tr("复制"), FileCommand::Copy, !blank),
            (
                xfm_core::tr("移动到另一面板"),
                FileCommand::MoveOther,
                !blank,
            ),
            (xfm_core::tr("粘贴到当前目录"), FileCommand::Paste, true),
            (
                xfm_core::tr("重命名"),
                FileCommand::Rename,
                !blank && count == 1,
            ),
            (
                xfm_core::tr("批量重命名..."),
                FileCommand::BatchRename,
                !blank,
            ),
            (xfm_core::tr("删除..."), FileCommand::Delete(None), !blank),
            (
                xfm_core::tr("复制到另一面板"),
                FileCommand::CopyOther,
                !blank,
            ),
        ] {
            if show {
                menu.add(
                    label,
                    Command::File(command),
                    self.can_file_command(pane, command, entry),
                );
            }
        }
        menu.separator();
        menu.add(
            if blank {
                xfm_core::tr("复制当前目录路径")
            } else {
                xfm_core::tr("复制完整路径")
            },
            Command::CopyText { names: false },
            true,
        );
        if !blank {
            menu.add(
                xfm_core::tr("复制名称"),
                Command::CopyText { names: true },
                true,
            );
            menu.add(
                if self.marks.all_pinned(paths) {
                    xfm_core::tr("取消置顶")
                } else {
                    xfm_core::tr("置顶")
                },
                Command::Pin,
                count > 0,
            );
            menu.add(xfm_core::tr("设置名称颜色..."), Command::Color, count > 0);
        }
        if count <= 1
            && entry.is_none_or(|entry| {
                matches!(entry.kind, Kind::Directory | Kind::File | Kind::Application)
            })
        {
            menu.add(
                if blank {
                    xfm_core::tr("收藏当前目录")
                } else {
                    xfm_core::tr("添加到收藏夹")
                },
                Command::Path(PathCommand::AddFavorite { file: !directory }),
                true,
            );
        }
        if self.macos_settings.show_terminal && count <= 1 {
            menu.add(
                xfm_core::tr("在此处打开终端"),
                Command::System(SystemCommand::Terminal),
                true,
            );
        }
        menu.separator();
        menu.add(
            xfm_core::tr("刷新当前目录"),
            Command::Path(PathCommand::Refresh),
            true,
        );
        menu.items.retain_mut(|item| match item {
            MacMenuItem::Separator => true,
            MacMenuItem::Command { title, .. } => !self.mac_menu_item_hidden(title),
            MacMenuItem::Submenu { title, items } => {
                items.retain(|(_, label)| !self.mac_menu_item_hidden(label));
                !items.is_empty() && !self.mac_menu_item_hidden(title)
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

    fn mac_menu_item_hidden(&self, label: &str) -> bool {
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
            Command::CopyText { names } => {
                let lines = paths
                    .iter()
                    .map(|path| {
                        let path = path.as_path();
                        if names {
                            path.file_name().unwrap_or(path.as_os_str()).to_str()
                        } else {
                            path.to_str()
                        }
                    })
                    .collect::<Option<Vec<_>>>();
                if let Some(lines) = lines {
                    cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
                } else {
                    self.shell_menu_feedback(
                        xfm_core::tr("路径或名称含有无法复制为文本的字符"),
                        cx,
                    );
                }
            }
            Command::System(command) => {
                let platform = self.browser.platform.clone();
                let target_directory = entry
                    .filter(|entry| entry.kind == Kind::Directory)
                    .map_or(directory, |entry| entry.path);
                let task = cx.background_spawn(async move {
                    match command {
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

pub(crate) fn appkit_view(window: &Window) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(handle.ns_view)
}
