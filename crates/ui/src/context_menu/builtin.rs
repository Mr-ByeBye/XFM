use std::{collections::HashSet, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{Context, Styled, WeakEntity, Window, px};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use xfm_core::{Entry, Kind, tr};

use super::{FileCommand, PaneId, PathCommand, Workspace};
use crate::{icons::line_icon, inspector::Tool, theme};

// 顺序保存稳定的内置标识. ext: 保存的是固定项名称, 从不把名字当作可执行的命令.
pub(super) const DEFAULT: &[(&str, &str, &str, &str)] = &[
    ("open", "打开", "folder", "OpenSelection"),
    #[cfg(target_os = "macos")]
    ("mac-open-with", "打开方式", "menu-mac", ""),
    ("tab", "在新标签页打开", "plus", ""),
    ("other", "在另一面板打开", "dual", ""),
    ("reveal", "打开所在文件夹并选中", "folder", ""),
    ("sort", "排序方式", "list", ""),
    ("view", "查看", "view-details", ""),
    #[cfg(target_os = "macos")]
    ("mac-hidden", "显示 / 隐藏隐藏项", "hidden-off", ""),
    #[cfg(target_os = "macos")]
    ("mac-scroll", "显示 / 隐藏滚动条", "list", ""),
    #[cfg(target_os = "macos")]
    ("mac-sidebar", "显示 / 隐藏侧边栏", "dual", ""),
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
    #[cfg(target_os = "macos")]
    ("mac-share", "分享...", "menu-mac", ""),
    #[cfg(target_os = "macos")]
    ("mac-finder", "在 Finder 中显示", "menu-mac", ""),
    #[cfg(target_os = "macos")]
    ("terminal", "在此处打开终端", "menu-mac", ""),
    #[cfg(target_os = "macos")]
    ("mac-look", "快速查看", "menu-mac", ""),
    #[cfg(target_os = "macos")]
    ("mac-alias", "制作替身", "menu-mac", ""),
    #[cfg(target_os = "macos")]
    ("mac-services", "服务...", "menu-mac", ""),
    #[cfg(target_os = "macos")]
    ("mac-shortcuts", "快捷指令...", "menu-mac", ""),
    #[cfg(windows)]
    ("terminal", "在此处打开终端", "terminal", ""),
    ("|", "", "", ""),
    #[cfg(target_os = "macos")]
    ("more", "其他 macOS 操作", "menu-mac", ""),
    #[cfg(windows)]
    ("more", "其他 Windows 操作", "menu-windows", ""),
    #[cfg(windows)]
    ("native", "完整 Windows 菜单...", "menu-complete", ""),
    ("analyze-space", "空间分析", "disk", "AnalyzeSpace"),
    ("file-checksum", "文件校验值", "check", "FileChecksum"),
    ("properties", "属性", "info", "FileDetails"),
];

#[derive(Clone, Copy)]
enum Action {
    Open,
    File(FileCommand),
    Path(PathCommand),
    Inspect(Tool),
    CopyText {
        names: bool,
    },
    Collect,
    Pin,
    Tags,
    Color,
    #[cfg(target_os = "macos")]
    Share,
    #[cfg(target_os = "macos")]
    Finder,
}

struct Target {
    view: WeakEntity<Workspace>,
    pane: PaneId,
    tab: usize,
    directory: PathBuf,
    tree: bool,
    hit: Option<Entry>,
    selection: Arc<HashSet<PathBuf>>,
    paths: Arc<Vec<PathBuf>>,
    hide_icons: bool,
    icon_tint: Option<gpui::Hsla>,
    danger: gpui::Hsla,
}

impl Target {
    fn icon(&self, name: &'static str) -> Option<gpui_component::Icon> {
        if self.hide_icons {
            return None;
        }
        #[cfg(target_os = "macos")]
        if self.icon_tint.is_some() {
            return Some(gpui_component::Icon::popup_image(format!(
                "xfm/color/{name}.svg"
            )));
        }
        let icon = line_icon(name);
        Some(match self.icon_tint {
            Some(tint) => icon.text_color(if name == "trash" { self.danger } else { tint }),
            None => icon,
        })
    }
    fn item(
        self: &Rc<Self>,
        label: &'static str,
        icon: &'static str,
        action: Action,
        enabled: bool,
    ) -> PopupMenuItem {
        let target = self.clone();
        let mut item = PopupMenuItem::new(tr(label));
        if let Some(icon) = self.icon(icon) {
            item = item.icon(icon);
        }
        item.disabled(!enabled).on_click(move |_, w, cx| {
            let _ = target
                .view
                .update(cx, |ws, cx| target.run(ws, action, w, cx));
        })
    }

    fn run(&self, ws: &mut Workspace, action: Action, w: &mut Window, cx: &mut Context<Workspace>) {
        let pane = self.pane;
        let tab = ws.pane(pane).tab();
        // 菜单停留期间可能发生异步刷新, 只对右键时的目标执行操作
        if tab.id != self.tab
            || tab.path() != self.directory
            || tab.tree_active() != self.tree
            || tab.selection.snapshot() != self.selection
            || self.hit.as_ref().is_some_and(|hit| {
                tab.visible()
                    .is_none_or(|list| list.row_for(&hit.path).is_none())
            })
        {
            ws.shell_menu_feedback(tr("目标目录已改变"), cx);
            return;
        }
        match action {
            Action::Open => {
                if let Some(hit) = &self.hit {
                    ws.open_item(pane, hit.clone(), w, cx);
                }
            }
            Action::File(cmd) => ws.file_command(pane, cmd, self.hit.clone(), w, cx),
            Action::Path(cmd) => {
                let path = self.hit.as_ref().map_or(&self.directory, |e| &e.path);
                ws.path_command(pane, cmd, path.clone(), w, cx);
            }
            Action::CopyText { names } => {
                let paths = if self.hit.is_none() {
                    std::slice::from_ref(&self.directory)
                } else {
                    self.paths.as_slice()
                };
                ws.copy_menu_text(paths, names, cx);
            }
            Action::Collect => ws.collect_paths((*self.paths).clone(), w, cx),
            Action::Tags => ws.edit_tags(self.paths.clone(), w, cx),
            Action::Pin => ws.toggle_pin(&self.paths, w, cx),
            Action::Color => ws.file_color((*self.paths).clone(), w, cx),
            Action::Inspect(tool) => {
                let paths = if self.hit.is_none() {
                    vec![self.directory.clone()]
                } else {
                    (*self.paths).clone()
                };
                ws.show_inspector(tool, Some(paths), w, cx);
            }
            #[cfg(target_os = "macos")]
            Action::Share => ws.share_files(&self.paths, w, cx),
            #[cfg(target_os = "macos")]
            Action::Finder => ws.reveal_in_finder((*self.paths).clone(), w, cx),
        }
    }
}

#[derive(Clone, Copy)]
struct Layout {
    kind: Option<Kind>,
    single: bool,
    results: bool,
    recursive: bool,
    dual: bool,
    tags: bool,
    collection: bool,
    tree: bool,
}

#[derive(PartialEq, Debug)]
enum Section {
    Main,
    More,
}

impl Layout {
    fn section(&self, id: &str) -> Option<Section> {
        use Section::*;
        let blank = self.kind.is_none();
        let folder = self.kind == Some(Kind::Directory);
        match id {
            "open" | "rename" | "favorite" if self.single => Some(Main),
            "tab" | "other" if self.single && folder => Some(Main),
            "reveal" if self.single && (self.results || self.recursive) => Some(Main),
            "refresh" if blank => Some(Main),
            "refresh" => Some(More),
            "folder" | "create" | "favorite" if blank && !self.results => Some(Main),
            "paste" if !self.results && (blank || self.tree && self.single) => Some(Main),
            "paste" if !self.results => Some(More),
            "cut" | "copy" | "delete" | "properties" if !blank => Some(Main),
            "batch" if !blank && self.single => Some(More),
            "batch" if !blank => Some(Main),
            "transfer" if !blank && (self.dual || self.results) => Some(Main),
            "path" if !blank || !self.results => Some(Main),
            "name" if !blank => Some(More),
            "collect" if !blank && self.collection => Some(Main),
            "tags" if !blank && self.tags => Some(Main),
            "pin" | "color" if !blank => Some(More),
            "analyze-space" if self.single && folder => Some(More),
            "analyze-space" | "properties" if blank && !self.results => Some(Main),
            "file-checksum" if self.kind == Some(Kind::File) => Some(More),
            "more" if !blank => Some(Main),
            _ => None,
        }
    }
}

pub(crate) fn file_menu(
    menu: PopupMenu,
    pane: PaneId,
    hit: Option<Entry>,
    view: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(entity) = view.upgrade() else {
        return menu;
    };
    let ws = entity.read(cx);
    let tab = ws.pane(pane).tab();
    #[cfg(target_os = "macos")]
    if !tab.virtual_location() || pane == PaneId::Results {
        return super::macos::drawn::build(menu, pane, hit, view, window, cx);
    }
    let paths = Arc::new(ws.menu_paths(pane, hit.as_ref()));
    let layout = Layout {
        kind: hit.as_ref().map(|e| e.kind),
        single: paths.len() == 1,
        results: pane == PaneId::Results,
        recursive: tab.search.recursive(),
        dual: ws.dual,
        tags: !ws.desktop.quick_tools.disable_tags,
        collection: !ws.desktop.view.hide_collection,
        tree: tab.tree_active(),
    };
    let target = Rc::new(Target {
        view,
        pane,
        tab: tab.id,
        directory: tab.path().to_owned(),
        tree: layout.tree,
        hit,
        selection: tab.selection.snapshot(),
        paths,
        hide_icons: ws.desktop.view.hide_menu_icons,
        icon_tint: ws
            .desktop
            .view
            .menu_uses_color()
            .then_some(ws.palette.accent),
        danger: ws.palette.error,
    });
    let mut menu = menu.item_height(theme::POPUP_ITEM_HEIGHT).min_w(px(184.));
    #[cfg(windows)]
    let rows = DEFAULT
        .iter()
        .copied()
        .filter(|row| row.0 == "|" || layout.section(row.0) == Some(Section::Main));
    #[cfg(target_os = "macos")]
    let rows = super::layout::order(&ws.menu_order)
        .into_iter()
        .filter_map(|key| {
            let row = DEFAULT.iter().find(|row| row.0 == key)?;
            let show = match row.0 {
                "|" => true,
                "more" => false,
                "mac-share" | "mac-finder" => false,
                _ => layout.section(row.0).is_some(),
            };
            (show && !ws.mac_menu_item_hidden(tr(row.1))).then_some(*row)
        })
        .collect::<Vec<_>>();
    let mut separated = false;
    let mut has_items = false;
    for (id, label, icon, _) in rows {
        if id == "|" {
            separated = has_items;
            continue;
        }
        if separated {
            menu = menu.separator();
            separated = false;
        }
        has_items = true;
        let target = target.clone();
        let ws = entity.read(cx);
        match id {
            "transfer" => {
                let copy = if layout.results {
                    "复制到活动面板"
                } else {
                    "复制到另一面板"
                };
                let items = [
                    (copy, "copy", FileCommand::CopyOther),
                    ("移动到另一面板", "move", FileCommand::MoveOther),
                ]
                .map(|(name, icon, cmd)| {
                    (
                        name,
                        icon,
                        cmd,
                        ws.can_file_command(pane, cmd, target.hit.as_ref()),
                    )
                });
                menu = menu.submenu_with_icon(
                    target.icon(icon),
                    tr(label),
                    window,
                    cx,
                    move |mut sub, _, _| {
                        for (name, icon, cmd, enabled) in items {
                            sub = sub.item(target.item(name, icon, Action::File(cmd), enabled));
                        }
                        sub
                    },
                );
            }
            "more" => {
                menu = menu.submenu_with_icon(
                    target.icon(icon),
                    tr(label),
                    window,
                    cx,
                    move |mut sub, _, cx| {
                        if let Some(entity) = target.view.upgrade() {
                            for &(key, name, glyph, _) in DEFAULT {
                                if layout.section(key) == Some(Section::More)
                                    && let Some(item) =
                                        target.command(entity.read(cx), key, name, glyph)
                                {
                                    sub = sub.item(item);
                                }
                            }
                        }
                        sub
                    },
                );
            }
            _ => {
                if let Some(item) = target.command(ws, id, label, icon) {
                    menu = menu.item(item);
                }
            }
        }
    }
    menu
}

impl Target {
    fn command(
        self: &Rc<Self>,
        ws: &Workspace,
        id: &str,
        mut label: &'static str,
        icon: &'static str,
    ) -> Option<PopupMenuItem> {
        use Action::{File, Inspect, Path};
        let hit = self.hit.as_ref();
        let blank = hit.is_none();
        let path = hit.map_or(&self.directory, |e| &e.path);
        let mut enabled = true;
        let action = match id {
            "open" => {
                enabled = hit.is_some_and(|e| {
                    matches!(e.kind, Kind::Directory | Kind::File | Kind::Application) || e.symlink
                });
                Action::Open
            }
            "tab" => Path(PathCommand::OpenTab),
            "other" => Path(PathCommand::OpenOther),
            "reveal" => Path(PathCommand::Reveal),
            "refresh" => {
                if self.pane == PaneId::Results {
                    label = "刷新搜索结果";
                }
                Path(PathCommand::Refresh)
            }
            "folder" => File(FileCommand::Create(true)),
            "create" => File(FileCommand::Create(false)),
            "cut" => File(FileCommand::Cut),
            "copy" => File(FileCommand::Copy),
            "paste" => {
                label = match hit {
                    Some(e) if self.tree && e.kind == Kind::Directory => "粘贴到此文件夹",
                    Some(_) if self.tree => "粘贴到所在文件夹",
                    _ => "粘贴到当前目录",
                };
                File(FileCommand::Paste)
            }
            "rename" => File(FileCommand::Rename),
            "batch" => File(FileCommand::BatchRename),
            "delete" => File(FileCommand::Delete(None)),
            "path" => {
                if blank {
                    label = "复制当前目录路径";
                }
                enabled = path.to_str().is_some();
                Action::CopyText { names: false }
            }
            "name" => {
                enabled = path.file_name().is_some_and(|n| n.to_str().is_some());
                Action::CopyText { names: true }
            }
            "favorite" => {
                if blank {
                    label = "收藏当前目录";
                }
                enabled = hit.is_none_or(|e| {
                    matches!(e.kind, Kind::Directory | Kind::File | Kind::Application)
                });
                Path(PathCommand::AddFavorite {
                    file: hit.is_some_and(|e| e.kind != Kind::Directory),
                })
            }
            #[cfg(target_os = "macos")]
            "mac-share" => Action::Share,
            #[cfg(target_os = "macos")]
            "mac-finder" => Action::Finder,
            "collect" => Action::Collect,
            "pin" => {
                if ws.marks.all_pinned(&self.paths) {
                    label = "取消置顶";
                }
                Action::Pin
            }
            "tags" => Action::Tags,
            "color" => Action::Color,
            "analyze-space" => Inspect(Tool::AnalyzeSpace),
            "file-checksum" => Inspect(Tool::FileChecksum),
            "properties" => Inspect(Tool::FileDetails),
            _ => return None,
        };
        if let File(cmd) = action {
            enabled = ws.can_file_command(self.pane, cmd, hit);
        }
        Some(self.item(label, icon, action, enabled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;

    fn layout(kind: Option<Kind>) -> Layout {
        Layout {
            kind,
            single: kind.is_some(),
            results: false,
            recursive: false,
            dual: true,
            tags: true,
            collection: true,
            tree: false,
        }
    }

    fn ids(layout: Layout, section: Section) -> Vec<&'static str> {
        DEFAULT
            .iter()
            .filter(|row| layout.section(row.0).as_ref() == Some(&section))
            .map(|row| row.0)
            .collect()
    }

    #[test]
    fn application_menu_hides_directory_actions_and_groups_secondary_commands() {
        let app = layout(Some(Kind::Application));
        assert_eq!(
            ids(app, Section::Main),
            [
                "open",
                "cut",
                "copy",
                "rename",
                "delete",
                "transfer",
                "path",
                "favorite",
                "collect",
                "tags",
                "more",
                "properties"
            ]
        );
        assert_eq!(
            ids(app, Section::More),
            ["refresh", "paste", "batch", "name", "pin", "color"]
        );
    }

    #[test]
    fn file_and_folder_actions_follow_the_target_and_features() {
        let mut dir = layout(Some(Kind::Directory));
        dir.tree = true;
        dir.dual = false;
        dir.tags = false;
        dir.collection = false;
        assert_eq!(
            ids(dir, Section::Main),
            [
                "open",
                "tab",
                "other",
                "cut",
                "copy",
                "paste",
                "rename",
                "delete",
                "path",
                "favorite",
                "more",
                "properties"
            ]
        );
        assert!(ids(dir, Section::More).contains(&"analyze-space"));
        let mut file = layout(Some(Kind::File));
        assert!(ids(file, Section::More).contains(&"file-checksum"));
        file.single = false;
        assert!(ids(file, Section::Main).contains(&"batch"));
        assert_eq!(file.section("rename"), None);
        assert_eq!(file.section("path"), Some(Section::Main));
        assert_eq!(file.section("name"), Some(Section::More));
    }

    #[test]
    fn results_never_offer_background_writes() {
        let mut blank = layout(None);
        assert_eq!(blank.section("paste"), Some(Section::Main));
        blank.results = true;
        assert_eq!(ids(blank, Section::Main), ["refresh"]);
        let mut result = layout(Some(Kind::File));
        result.results = true;
        assert_eq!(result.section("reveal"), Some(Section::Main));
        assert_eq!(result.section("paste"), None);
    }

    #[test]
    fn file_menu_icons_resolve_to_embedded_assets() {
        for name in DEFAULT
            .iter()
            .filter(|row| row.0 != "|")
            .map(|row| row.2)
            .chain(["menu-share", "folder-path", "move"])
        {
            let path = format!("xfm/{name}.svg");
            let color_path = format!("xfm/color/{name}.svg");
            assert!(
                crate::icons::XfmAssets.load(&color_path).unwrap().is_some(),
                "{color_path}"
            );
            assert!(
                crate::icons::XfmAssets.load(&path).unwrap().is_some(),
                "{name}"
            );
        }
    }
}
