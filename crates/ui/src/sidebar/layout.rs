use super::*;
use xfm_core::{SidebarMode, tr};

pub(crate) const SECTIONS: [(&str, &str); 5] = [
    ("favorites", "收藏夹"),
    ("common", "常用目录"),
    ("tags", "文件标签"),
    ("network", "网络存储"),
    ("volumes", "磁盘与位置"),
];

pub(crate) fn modes(key: &str) -> &'static [(SidebarMode, &'static str)] {
    use SidebarMode::*;
    const ALL: &[(SidebarMode, &str)] = &[
        (Single, "单列"),
        (Double, "双列"),
        (Auto, "自适应"),
        (Cloud, "标签云"),
    ];
    if key == "tags" { ALL } else { &ALL[..3] }
}

pub(crate) fn grid(columns: usize) -> Div {
    div().when(columns > 1, |d| d.flex().flex_wrap())
}

pub(crate) fn compact(row: Div) -> Div {
    row.gap(px(5.)).px(px(5.)).mx(px(3.))
}

pub(crate) fn cell(columns: usize, item: impl IntoElement) -> Div {
    div()
        .min_w_0()
        .when(columns > 1, |d| {
            d.w(gpui::relative(1. / columns as f32)).flex_none()
        })
        .child(item)
}

pub(crate) fn heading(
    title: gpui::Stateful<Div>,
    key: &'static str,
    ws: &Workspace,
    cx: &Context<Workspace>,
) -> gpui::AnyElement {
    if !SECTIONS.iter().any(|s| s.0 == key) {
        return title.into_any_element();
    }
    let current = ws.desktop.view.sidebar_mode(key);
    let layout = ws.desktop.view.sidebar_layout;
    let owner = cx.weak_entity();
    title
        .context_menu(move |menu, w, cx| {
            let mut menu = menu.item_height(theme::POPUP_ITEM_HEIGHT).min_w(px(136.));
            if key == "tags" {
                let view = owner.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(tr("管理文件标签")).on_click(move |_, w, cx| {
                            let _ =
                                view.update(cx, |ws, cx| ws.edit_tags(Default::default(), w, cx));
                        }),
                    )
                    .separator();
            }
            let view = owner.clone();
            menu = menu.submenu(tr("显示方式"), w, cx, move |mut menu, _, _| {
                for &(mode, label) in modes(key) {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr(label))
                            .checked(current == mode)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ws, cx| {
                                    ws.desktop.view.set_sidebar_mode(key, mode);
                                    ws.remember(w);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });
            if key == "tags" {
                for (label, checked, counts) in [
                    ("显示标签数量", layout.counts, true),
                    ("彩色标签背景", layout.colors, false),
                ] {
                    let view = owner.clone();
                    menu = menu.item(PopupMenuItem::new(tr(label)).checked(checked).on_click(
                        move |_, w, cx| {
                            let _ = view.update(cx, |ws, cx| {
                                let layout = &mut ws.desktop.view.sidebar_layout;
                                if counts {
                                    layout.counts = !checked;
                                } else {
                                    layout.colors = !checked;
                                }
                                ws.remember(w);
                                cx.notify();
                            });
                        },
                    ));
                }
            }
            let view = owner.clone();
            menu.separator().item(
                PopupMenuItem::new(tr("隐藏此分区")).on_click(move |_, w, cx| {
                    let _ = view.update(cx, |ws, cx| {
                        ws.desktop.view.hidden_sidebar.insert(key.into());
                        if key == "tags" {
                            ws.marks.hover = None;
                            ws.marks.brush = None;
                        }
                        ws.refresh_space(cx);
                        ws.remember(w);
                        cx.notify();
                    });
                }),
            )
        })
        .into_any_element()
}

#[derive(Clone)]
pub(super) struct FavoriteDrag(pub PathBuf);
pub(super) struct FavoriteGhost(pub String, pub Palette);
impl gpui::Render for FavoriteGhost {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_1()
            .bg(self.1.canvas)
            .text_color(self.1.text)
            .child(self.0.clone())
    }
}
