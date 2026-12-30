use super::*;
use crate::{icons::line_icon, theme};
use gpui::{WeakEntity, px};
use gpui_component::{
    Icon,
    menu::{PopupMenu, PopupMenuItem},
};
use xfm_core::tr;

struct Popup {
    view: WeakEntity<Workspace>,
    tab: usize,
    tree: bool,
    selection: std::sync::Arc<HashSet<PathBuf>>,
    target: MenuTarget,
    commands: Rc<RefCell<Vec<Command>>>,
    icons: Option<bool>,
}

impl Popup {
    fn icon(&self, title: &str, fallback: &'static str) -> Option<Icon> {
        let color = self.icons?;
        let name = super::super::builtin::DEFAULT
            .iter()
            .find(|row| !row.1.is_empty() && tr(row.1) == title)
            .map_or(fallback, |row| row.2);
        Some(if color {
            Icon::popup_image(format!("xfm/color/{name}.svg"))
        } else {
            line_icon(name)
        })
    }

    fn provider_icon(&self, ids: impl IntoIterator<Item = usize>) -> Option<Icon> {
        self.icons?;
        let commands = self.commands.borrow();
        let mut ids = ids.into_iter();
        let path = commands.get(ids.next()?)?.provider()?;
        if !ids.all(|i| commands.get(i).and_then(Command::provider) == Some(path)) {
            return None;
        }
        Some(Icon::popup_native(crate::icons::menu_image(
            self.view.clone(),
            path.to_owned(),
        )))
    }

    fn item(self: &Rc<Self>, id: usize, title: String, enabled: bool) -> PopupMenuItem {
        let popup = self.clone();
        let icon = self
            .provider_icon([id])
            .or_else(|| self.icon(&title, "menu-mac"));
        let mut item = PopupMenuItem::new(title).disabled(!enabled);
        if let Some(icon) = icon {
            item = item.icon(icon);
        }
        item.on_click(move |_, w, cx| {
            let _ = popup.view.update(cx, |ws, cx| {
                let t = &popup.target;
                let tab = ws.pane(t.pane).tab();
                if tab.id != popup.tab
                    || tab.tree_active() != popup.tree
                    || tab.path() != t.directory
                    || tab.selection.snapshot() != popup.selection
                    || ws.privacy.active()
                    || t.entry.as_ref().is_some_and(|e| {
                        !same_entry(
                            e,
                            tab.visible()
                                .and_then(|list| list.row_for(&e.path).and_then(|i| list.entry(i))),
                        )
                    })
                {
                    ws.shell_menu_feedback(tr("目标目录已改变"), cx);
                    return;
                }
                let commands = std::mem::take(&mut *popup.commands.borrow_mut());
                if let Some(command) = commands.into_iter().nth(id) {
                    ws.mac_menu_command(
                        command,
                        MenuTarget {
                            pane: t.pane,
                            directory: t.directory.clone(),
                            entry: t.entry.clone(),
                            paths: t.paths.clone(),
                        },
                        w,
                        cx,
                    );
                }
            });
        })
    }
}

// 自绘菜单与 AppKit 共用候选项, 动作表和分组规则, 只在显示时创建 GPUI 元素
pub(in crate::context_menu) fn build(
    mut menu: PopupMenu,
    pane: PaneId,
    entry: Option<Entry>,
    view: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(owner) = view.upgrade() else {
        return menu;
    };
    let ws = owner.read(cx);
    let tab = ws.pane(pane).tab();
    if ws.privacy.active() || pane == PaneId::Results && entry.is_none() {
        return menu;
    }
    let paths = ws.menu_paths(pane, entry.as_ref());
    let apps = (local_target(ws, pane, &paths)
        && paths.len() == 1
        && entry.as_ref().is_some_and(|e| e.kind == Kind::File)
        && needs_inline(&ws.menu_order, &ws.menu_groups, |name| {
            ws.mac_menu_item_hidden(name)
        }))
    .then(|| ws.browser.platform.mac_open_with_apps(&paths[0]));
    let model = ws.mac_context_menu(pane, entry.as_ref(), &paths, apps);
    let popup = Rc::new(Popup {
        view,
        tab: tab.id,
        tree: tab.tree_active(),
        selection: tab.selection.snapshot(),
        target: MenuTarget {
            pane,
            directory: tab.path().to_owned(),
            entry,
            paths,
        },
        commands: model.commands,
        icons: (!ws.desktop.view.hide_menu_icons).then(|| ws.desktop.view.menu_uses_color()),
    });
    menu = menu.item_height(theme::POPUP_ITEM_HEIGHT).min_w(px(184.));
    for row in model.items {
        menu = match row {
            MacMenuItem::Separator => menu.separator(),
            MacMenuItem::Command {
                id, title, enabled, ..
            } => menu.item(popup.item(id, title, enabled)),
            MacMenuItem::Submenu { title, items, .. } => {
                let state = popup.clone();
                menu.submenu_with_icon(
                    popup
                        .provider_icon(items.iter().map(|(id, _)| *id))
                        .or_else(|| popup.icon(&title, "menu-submenu")),
                    title,
                    window,
                    cx,
                    move |mut child, _, _| {
                        for (id, label) in &items {
                            child = child.item(state.item(*id, label.clone(), true));
                        }
                        child
                    },
                )
            }
            MacMenuItem::ApplicationSubmenu { title, load } => {
                let state = popup.clone();
                menu.submenu_with_icon(
                    popup.icon(&title, "menu-submenu"),
                    title,
                    window,
                    cx,
                    move |child, _, _| {
                        let state = state.clone();
                        let load = load.clone();
                        child.scrollable(true).deferred_items(move || {
                            let rows = load();
                            if rows.is_empty() {
                                return vec![PopupMenuItem::new(tr("暂无可用项")).disabled(true)];
                            }
                            rows.into_iter()
                                .map(|(id, label)| state.item(id, label, true))
                                .collect()
                        })
                    },
                )
            }
        };
    }
    menu
}
