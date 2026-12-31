use super::*;
use crate::{marks::COLORS, tab::path_title, tab_strip::groups::color};
use gpui_component::button::{Button, ButtonVariants};

pub(super) struct State {
    pub name: String,
    pub parent: gpui::AnyWindowHandle,
    saved: bool,
}

// 管理器不保留全量快照. 只保存选择, 列表每次从主窗口的当前注册表读取
pub(super) fn open(
    main: &Workspace,
    id: PaneId,
    selected: Option<&str>,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let p = main.palette;
    let owner = cx.weak_entity();
    let parent = w.window_handle();
    let state = cx.new(|_| State {
        name: selected.unwrap_or(&main.pane(id).tab().group).to_owned(),
        parent,
        saved: false,
    });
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
                    let Some(workspace) = owner.upgrade() else {
                        return div();
                    };
                    let main = workspace.read(cx);
                    if main.privacy.active() {
                        return div();
                    }
                    let current = state.read(cx);
                    let occupied = main.open_groups(id);
                    let groups = &main.tab_groups;
                    let open_count = groups
                        .iter()
                        .filter(|g| occupied.contains_key(g.name.as_str()))
                        .count();
                    let mut header = div()
                        .id("group-title")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("folder").text_color(p.accent))
                        .child(xfm_core::tr("管理标签页组"))
                        .child(div().flex_1());
                    for (saved, label, count) in [
                        (false, xfm_core::tr("已打开"), open_count),
                        (true, xfm_core::tr("未打开"), groups.len() - open_count),
                    ] {
                        let state = state.clone();
                        header = header.child(
                            Button::new(label)
                                .small()
                                .label(format!("{label}  {count}"))
                                .when(saved == current.saved, |b| b.primary())
                                .on_click(move |_, w, cx| {
                                    state.update(cx, |s, cx| {
                                        if s.saved != saved {
                                            s.saved = saved;
                                            s.name.clear();
                                            cx.notify();
                                        }
                                    });
                                    w.refresh();
                                }),
                        );
                    }
                    let visible = groups
                        .iter()
                        .enumerate()
                        .filter(|(_, g)| occupied.contains_key(g.name.as_str()) != current.saved);
                    let selected = visible
                        .clone()
                        .find(|(_, g)| g.name == current.name)
                        .or_else(|| visible.clone().next());
                    let height = (w.viewport_size().height - px(115.)).max(px(164.));
                    let dialog = div().flex().flex_col().gap(px(9.)).child(header);
                    let Some((index, group)) = selected else {
                        return dialog.child(
                            div()
                                .h(height)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(p.muted)
                                .child(if current.saved {
                                    xfm_core::tr("没有未打开的标签页组")
                                } else if groups.is_empty() {
                                    xfm_core::tr("暂无标签页组, 右键标签页即可新建")
                                } else {
                                    xfm_core::tr("当前没有打开的组, 可从未打开列表恢复")
                                }),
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
                    for (i, g) in visible {
                        let active = i == index;
                        let row_name = g.name.clone();
                        let count = occupied
                            .get(g.name.as_str())
                            .map_or(g.tabs.len(), |(_, n)| *n);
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
                                        .child(count.to_string()),
                                )
                                .on_click(move |_, w, cx| {
                                    state.update(cx, |s, cx| {
                                        s.name.clone_from(&row_name);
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
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child(format!("{}  {}", xfm_core::tr("已保存"), group.tabs.len())),
                        )
                        .child(swatches);
                    use xfm_core::GroupPosition;
                    let mut placement = div()
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .px(theme::INSET)
                        .h(px(34.))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex_1()
                                .text_color(p.muted)
                                .child(xfm_core::tr("分组位置")),
                        );
                    for (key, label, position) in [
                        ("free", "自由排列", GroupPosition::Free),
                        ("start", "固定在前", GroupPosition::Start),
                        ("end", "固定在后", GroupPosition::End),
                    ] {
                        let owner = owner.clone();
                        let name = group.name.clone();
                        placement = placement.child(
                            Button::new(key)
                                .small()
                                .label(xfm_core::tr(label))
                                .when(group.position == position, |b| b.primary())
                                .on_click(move |_, w, cx| {
                                    let _ = crate::tool_window::with_main(
                                        parent,
                                        &owner,
                                        cx,
                                        |main, w, cx| {
                                            if let Some(g) =
                                                main.tab_groups.iter_mut().find(|g| g.name == name)
                                                && g.position != position
                                            {
                                                g.position = position;
                                                for target in &main.tab_targets {
                                                    target.borrow_mut().active_tab = None;
                                                }
                                                main.remember(w);
                                                cx.notify();
                                            }
                                        },
                                    );
                                    w.refresh();
                                }),
                        );
                    }
                    let mut contents = div()
                        .id(("group-folders", index))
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
                                                .child(
                                                    xfm_filesystem::operation_display_path(
                                                        &tab.path,
                                                    )
                                                    .into_owned(),
                                                ),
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
                                .child(placement)
                                .child(contents),
                        );
                    let mut footer = div()
                        .px(px(22.))
                        .mt(px(14.))
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .w_full();
                    let target = occupied
                        .get(group.name.as_str())
                        .map_or(id, |(pane, _)| *pane);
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
                                    main.prompt_tab(
                                        target,
                                        edit.clone(),
                                        Some(state.clone()),
                                        w,
                                        cx,
                                    )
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
                                .label(if current.saved {
                                    xfm_core::tr("打开组")
                                } else {
                                    xfm_core::tr("切换到此组")
                                })
                                .on_click(move |_, w, cx| {
                                    let opened = crate::tool_window::with_main(
                                        parent,
                                        &open,
                                        cx,
                                        |main, w, cx| {
                                            let pane = [id, id.other()]
                                                .into_iter()
                                                .find(|&slot| main.has_group_in(slot, &name))
                                                .unwrap_or(id);
                                            main.open_tab_group(pane, &name, w, cx)
                                        },
                                    );
                                    if opened.is_some() {
                                        w.remove_window();
                                    }
                                }),
                        ),
                    )
                },
                cx,
            )
        },
    );
}
