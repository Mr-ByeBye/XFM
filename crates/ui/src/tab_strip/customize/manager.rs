use super::*;
use crate::{marks::COLORS, tab::path_title, tab_strip::groups::color};
use gpui_component::button::{Button, ButtonVariants};

pub(super) struct State {
    pub groups: Vec<TabGroup>,
    pub index: usize,
}

// 组管理窗口使用独立快照, 编辑操作按组名核对主窗口中的记录
pub(super) fn open(
    main: &Workspace,
    id: PaneId,
    selected: Option<&str>,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let p = main.palette;
    let owner = cx.weak_entity();
    let index = main
        .tab_groups
        .iter()
        .position(|g| g.name == selected.unwrap_or(&main.pane(id).tab().group))
        .unwrap_or_default();
    let state = cx.new(|_| State {
        groups: main.tab_groups.clone(),
        index,
    });
    let parent = w.window_handle();
    crate::tool_window::open(
        "group-manager",
        "管理标签页组",
        [754., 445.],
        [660., 315.],
        w,
        cx,
        move |_, cx| {
            crate::tool_window::content(
                move |w, cx| {
                    let current = state.read(cx);
                    let header = div()
                        .id("group-title")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("folder").text_color(p.accent))
                        .child(xfm_core::tr("管理标签页组"))
                        .child(
                            div()
                                .text_color(p.muted)
                                .text_size(theme::SMALL_TEXT)
                                .child(xfm_core::i18n::render(
                                    "{} 个组",
                                    &[format!("{}", current.groups.len())],
                                )),
                        );
                    let height = (w.viewport_size().height - px(115.)).max(px(164.));
                    let dialog = div().flex().flex_col().gap(px(9.)).child(header);
                    let Some(group) = current.groups.get(current.index) else {
                        return dialog.child(
                            div()
                                .h(height)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(p.muted)
                                .child(xfm_core::tr("暂无标签页组, 右键标签页即可新建")),
                        );
                    };
                    let mut list = div()
                        .id("group-list")
                        .w(px(178.))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_y_scroll()
                        .bg(p.sidebar)
                        .border_r_1()
                        .border_color(p.border)
                        .p(px(5.));
                    for (i, g) in current.groups.iter().enumerate() {
                        let active = i == current.index;
                        let state = state.clone();
                        list = list.child(
                            div()
                                .id(("group-row", i))
                                .flex()
                                .items_center()
                                .h(px(32.))
                                .px(px(8.))
                                .gap(px(7.))
                                .rounded(theme::RADIUS)
                                .cursor_pointer()
                                .when(active, |row| row.bg(p.selected))
                                .when(!active, |row| row.hover(move |s| s.bg(p.hover)))
                                .child(
                                    div()
                                        .size(px(9.))
                                        .flex_shrink_0()
                                        .rounded(px(3.))
                                        .bg(color(p, g.color)),
                                )
                                .child(div().min_w_0().flex_1().truncate().child(g.name.clone()))
                                .child(
                                    div()
                                        .text_color(p.muted)
                                        .text_size(theme::SMALL_TEXT)
                                        .child(g.tabs.len().to_string()),
                                )
                                .on_click(move |_, w, cx| {
                                    state.update(cx, |s, cx| {
                                        s.index = i;
                                        cx.notify();
                                    });
                                    w.refresh();
                                }),
                        );
                    }
                    let mut swatches = div().flex().items_center().gap(px(5.));
                    for (i, (tint, label)) in COLORS.into_iter().enumerate() {
                        let label = xfm_core::tr(label);
                        let active =
                            group.color == tint || (group.color == TabColor::Default && i == 0);
                        let name = group.name.clone();
                        let owner = owner.clone();
                        let state = state.clone();
                        swatches = swatches.child(
                            div()
                                .id(("tint", i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .size(px(19.))
                                .rounded(theme::RADIUS)
                                .bg(p.tab_color(tint))
                                .when(active, |b| {
                                    b.child(icon("check").size(px(14.)).text_color(p.canvas))
                                })
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(label).build(w, cx)
                                })
                                .on_click(move |_, w, cx| {
                                    let _ = crate::tool_window::with_main(
                                        parent,
                                        &owner,
                                        cx,
                                        |main, w, cx| {
                                            if let Some(g) =
                                                main.tab_groups.iter_mut().find(|g| g.name == name)
                                            {
                                                g.color = tint;
                                                state.update(cx, |s, cx| {
                                                    s.groups[s.index].color = tint;
                                                    cx.notify();
                                                });
                                                main.remember(w);
                                                cx.notify();
                                            }
                                        },
                                    );
                                    w.refresh();
                                }),
                        );
                    }
                    let title = div()
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .h(px(40.))
                        .flex_shrink_0()
                        .px(theme::INSET)
                        .bg(p.header)
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(group.name.clone()),
                        )
                        .child(swatches);
                    let mut contents = div()
                        .id(("group-folders", current.index))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll();
                    for (i, tab) in group.tabs.iter().enumerate() {
                        let title = if tab.alias.is_empty() {
                            path_title(&tab.path)
                        } else {
                            tab.alias.clone()
                        };
                        let tint = if tab.color == TabColor::Default {
                            p.text
                        } else {
                            p.tab_color(tab.color)
                        };
                        let symbol = if tab.locked_path.is_some() {
                            crate::tab_strip::path_lock_icon(tab.locked)
                        } else if tab.locked {
                            "lock"
                        } else if crate::tab::volume_root(&tab.path) {
                            "disk"
                        } else {
                            "folder"
                        };
                        contents = contents.child(
                            div()
                                .h(px(43.))
                                .px(theme::INSET)
                                .flex()
                                .items_center()
                                .gap(px(9.))
                                .when(i % 2 == 1, |b| b.bg(p.alternate))
                                .child(
                                    icon(symbol)
                                        .monochrome(tab.color != TabColor::Default)
                                        .text_color(
                                            if tab.locked_path.is_some()
                                                && tab.color == TabColor::Default
                                            {
                                                p.accent
                                            } else {
                                                p.tab_color(tab.color)
                                            },
                                        ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().truncate().text_color(tint).child(title))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(theme::SMALL_TEXT)
                                                .text_color(p.muted)
                                                .child(tab.path.display().to_string()),
                                        ),
                                )
                                .when(i == group.current, |b| {
                                    b.child(
                                        div()
                                            .text_color(p.accent)
                                            .text_size(theme::SMALL_TEXT)
                                            .child(xfm_core::tr("打开时选中")),
                                    )
                                }),
                        );
                    }
                    let body = div()
                        .mx(px(22.))
                        .flex()
                        .h(height)
                        .overflow_hidden()
                        .rounded(theme::RADIUS)
                        .border_1()
                        .border_color(p.border)
                        .child(list)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .bg(p.canvas)
                                .child(title)
                                .child(contents),
                        );
                    let mut footer = div()
                        .px(px(22.))
                        .mt(px(14.))
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .w_full();
                    for (label, edit) in [
                        (xfm_core::tr("重命名"), Edit::Rename(group.name.clone())),
                        (
                            xfm_core::tr("选择标签页更新"),
                            Edit::Replace(group.name.clone()),
                        ),
                        (xfm_core::tr("删除组"), Edit::Remove(group.name.clone())),
                    ] {
                        let owner = owner.clone();
                        let state = state.clone();
                        footer = footer.child(Button::new(label).label(label).on_click(
                            move |_, w, cx| {
                                let _ = owner.update(cx, |main, cx| {
                                    main.prompt_tab(id, edit.clone(), Some(state.clone()), w, cx)
                                });
                            },
                        ));
                    }
                    let open = owner.clone();
                    let name = group.name.clone();
                    dialog.child(body).child(
                        footer.child(div().flex_1()).child(
                            Button::new("group-open")
                                .primary()
                                .label(xfm_core::tr("打开组"))
                                .on_click(move |_, w, cx| {
                                    w.remove_window();
                                    let _ = crate::tool_window::with_main(
                                        parent,
                                        &open,
                                        cx,
                                        |main, w, cx| main.open_tab_group(id, &name, w, cx),
                                    );
                                }),
                        ),
                    )
                },
                cx,
            )
        },
    );
}
