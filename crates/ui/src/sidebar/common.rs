use super::Workspace;
#[cfg(windows)]
use gpui::AppContext;
use gpui::{Context, WeakEntity, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use std::path::Path;
use xfm_core::tr;

fn item(
    owner: &WeakEntity<Workspace>,
    title: &'static str,
    action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> PopupMenuItem {
    let owner = owner.clone();
    PopupMenuItem::new(tr(title)).on_click(move |_, w, cx| {
        let _ = owner.update(cx, |ws, cx| {
            if !ws.privacy.active() {
                action(ws, w, cx);
            }
        });
    })
}

pub(super) fn menu(
    mut menu: PopupMenu,
    view: WeakEntity<Workspace>,
    key: &'static str,
    path: Option<&Path>,
) -> PopupMenu {
    if let Some(path) = path {
        let open = path.to_owned();
        let tab = open.clone();
        let favorite = open.clone();
        menu = menu
            .item(item(&view, "打开", move |ws, w, cx| {
                ws.navigate(ws.active, open.clone(), w, cx)
            }))
            .item(item(&view, "在新标签页中打开", move |ws, w, cx| {
                ws.new_tab_at(ws.active, tab.clone(), w, cx)
            }))
            .item(item(&view, "添加到收藏夹", move |ws, w, cx| {
                ws.add_favorite(favorite.clone(), w, cx)
            }));
    } else {
        match key {
            "dashboard" => {
                for (title, exclusive) in [("打开首页", false), ("打开首页(独占)", true)]
                {
                    menu = menu.item(item(&view, title, move |ws, w, cx| {
                        ws.open_place_mode(xfm_core::DASHBOARD, Some(exclusive), w, cx);
                    }));
                }
            }
            "recycle-bin" => {
                let (browse, system) = if cfg!(windows) {
                    ("浏览回收站", "打开 Windows 回收站")
                } else {
                    ("浏览废纸篓", "在 Finder 中打开废纸篓")
                };
                menu = menu
                    .item(item(&view, browse, |ws, w, cx| ws.open_place(true, w, cx)))
                    .item(item(&view, system, |ws, _, cx| ws.open_system_bin(cx)));
                #[cfg(windows)]
                {
                    menu = menu.item(item(&view, "清空回收站", Workspace::confirm_empty_bin));
                }
            }
            #[cfg(windows)]
            "computer" => {
                use xfm_platform::ComputerAction::*;
                menu = menu.item(item(&view, "打开", |ws, w, cx| {
                    ws.open_place(false, w, cx)
                }));
                for (title, action) in [
                    ("映射网络驱动器", MapDrive),
                    ("断开网络驱动器", DisconnectDrive),
                    ("管理", Manage),
                    ("重命名此电脑...", Rename),
                ] {
                    menu = menu.item(item(&view, title, move |ws, w, cx| {
                        let Some(owner) = crate::title_bar::native_handle(w) else {
                            return;
                        };
                        let api = ws.browser.platform.clone();
                        let job =
                            cx.background_spawn(async move { api.computer_action(owner, action) });
                        cx.spawn(async move |weak, cx| {
                            // 断开对话框可在用户选择前返回, 由现有挂载监听在盘符实际变化时统一刷新
                            if let Err(error) = job.await {
                                let _ = weak.update(cx, |ws, cx| {
                                    if !ws.privacy.active() {
                                        ws.shell_menu_feedback(
                                            &format!("{} | {error}", tr(title)),
                                            cx,
                                        );
                                    }
                                });
                            }
                        })
                        .detach();
                    }));
                }
            }
            _ => {}
        }
    }
    menu.separator()
        .item(item(&view, "从常用目录移除", move |ws, w, cx| {
            if !ws.hidden_common_places.iter().any(|old| old == key) {
                ws.hidden_common_places.push(key.into());
                ws.remember(w);
                cx.notify();
            }
        }))
}
