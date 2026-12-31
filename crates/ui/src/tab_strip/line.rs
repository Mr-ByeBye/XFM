//! 横排只在折叠时占用一个标签位, 展开时组首宽键与成员共用顶线
use super::*;
mod peek;
mod push;
pub(super) use push::Push;
mod state;
pub(super) use peek::{Grip, overlay};
pub(crate) use peek::{Peek, popup};
pub(crate) use state::State;
use xfm_core::{TabLayout, tr};

const LINE_HEIGHT: Pixels = px(2.);

// 展开成员和折叠组共用一条顶线, 选中时向内加粗, 不改变标签高度
pub(super) fn stripe_height(selected: bool) -> Pixels {
    if selected {
        LINE_HEIGHT * 2.
    } else {
        LINE_HEIGHT
    }
}

pub(super) struct Span {
    pub index: usize,
    pub first: usize,
    count: usize,
    pub tint: gpui::Hsla,
    pub stack: bool,
}

// 仅快照仍使用原组头, 不为未打开的目录创建标签或读取文件
pub(super) fn collect(id: PaneId, slots: &[groups::Slot], ws: &Workspace, spans: &mut Vec<Span>) {
    use groups::Slot::*;
    for (first, slot) in slots.iter().enumerate() {
        let (index, count, stack) = match *slot {
            Group(i, n) if matches!(slots.get(first+1),Some(Tab(t)) if ws.pane(id).tabs[*t].group==ws.tab_groups[i].name) => {
                (i, n + 1, false)
            }
            Stack(i, ..) => (i, 1, true),
            _ => continue,
        };
        spans.push(Span {
            index,
            first,
            count,
            tint: groups::color(ws.palette, ws.tab_groups[index].color),
            stack,
        });
    }
}

pub(super) fn handle(span: &Span) -> gpui::Stateful<gpui::Div> {
    let tint = span.tint;
    div()
        .id(("group-handle", span.index))
        .relative()
        .flex_none()
        .w(px(27.))
        .h(theme::TAB_HEIGHT)
        .ml(px(3.))
        .bg(tint.opacity(0.10))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(LINE_HEIGHT)
                .bg(tint),
        )
}

pub(super) fn toggle(
    ws: &mut Workspace,
    id: PaneId,
    name: &str,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    ws.group_peek = None;
    if ws.pane(id).line.folded(name) {
        ws.open_tab_group(id, name, w, cx);
        return;
    }
    if let Some(g) = ws.panes[id.index()].line.groups.get_mut(name) {
        g.pinned = false;
        g.folded = true;
    }
    ws.activate_pane(id, w, cx);
    ws.remember(w);
    cx.notify();
}

pub(super) fn pin_label(pinned: bool) -> &'static str {
    if pinned {
        tr("取消固定展开")
    } else {
        tr("固定展开")
    }
}

fn toggle_pin(
    ws: &mut Workspace,
    id: PaneId,
    name: &str,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    ws.group_peek = None;
    let pane = &mut ws.panes[id.index()];
    let current = &pane.tabs[pane.current].group;
    let hide = ws.desktop.view.single_tab_group
        && current != name
        && pane
            .line
            .groups
            .iter()
            .any(|(other, g)| other != name && !g.folded && (!g.pinned || other == current));
    if let Some(g) = pane.line.groups.get_mut(name) {
        g.pinned = !g.pinned;
        g.folded = !g.pinned && hide;
    }
    ws.remember(w);
    cx.notify();
}

pub(super) fn stack_count(n: usize, tint: gpui::Hsla, p: theme::Palette) -> gpui::Div {
    div()
        .relative()
        .flex()
        .flex_none()
        .items_end()
        .justify_center()
        .h(px(19.))
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(3.))
                .right(px(3.))
                .h(px(2.))
                .rounded(px(1.))
                .bg(tint.opacity(0.68)),
        )
        .child(
            div()
                .min_w(px(18.))
                .h(px(15.))
                .px(px(3.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .bg(tint)
                .text_color(p.canvas)
                .font(theme::numeric_font())
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_size(theme::SMALL_TEXT)
                .line_height(px(14.))
                .child(n.to_string()),
        )
}

pub(super) fn stack(
    id: PaneId,
    i: usize,
    n: usize,
    representative: usize,
    adjacent: bool,
    ws: &Workspace,
    cx: &Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    let group = &ws.tab_groups[i];
    let name = gpui::SharedString::from(group.name.clone());
    let p = ws.palette;
    let tint = groups::color(p, group.color);
    let pane = ws.pane(id);
    let tab = &pane.tabs[representative];
    let active = pane.current == representative;
    let receiving = ws
        .tab_drag
        .as_ref()
        .and_then(|d| d.destination)
        .is_some_and(|to| to.pane == id && to.group == Some(i));
    let joined = ws.united_pane(id);
    let focused = id == ws.active;
    div()
        .id(("folded-group", i))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(theme::TAB_HEIGHT)
        .px(px(8.))
        .gap(px(5.))
        // 相邻折叠组只由右组画一条竖线, 不截断组色顶线和连接地址栏的底边
        .when(adjacent, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top(stripe_height(active))
                    .bottom(px(1.))
                    .w(px(1.))
                    .bg(p.border),
            )
        })
        .when(!adjacent, |d| d.ml(px(3.)))
        .cursor_pointer()
        .text_color(if active { p.text } else { p.muted })
        .when(!active, |d| d.hover(move |s| s.bg(p.hover)))
        .when(active, |d| {
            d.bg(joined.map_or_else(
                || gpui::Background::from(p.selected_tab_background(false, focused)),
                |v| v.tab(),
            ))
        })
        .when(receiving, |d| d.bg(tint.opacity(0.2)))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(stripe_height(active))
                .bg(tint),
        )
        .child(stack_count(n, tint, p))
        .when(tab.locked || tab.locked_path.is_some(), |d| {
            d.child(icon(tab_symbol(tab)).size(px(13.)))
        })
        .child(
            div()
                .max_w(px(136.))
                .truncate()
                .when(tab.color != TabColor::Default, |d| {
                    d.text_color(p.tab_color(tab.color))
                })
                .child(name.clone()),
        )
        .child(
            icon(if receiving { "plus" } else { "chevron" })
                .monochrome(true)
                .size(px(12.))
                .text_color(tint),
        )
        .on_click(cx.listener(move |ws, _, w, cx| ws.open_tab_group(id, &name, w, cx)))
}

pub(crate) fn footer(
    ws: &Workspace,
    id: PaneId,
    width: f32,
    cx: &Context<Workspace>,
) -> Option<gpui::Div> {
    if ws.desktop.view.tab_layout() != TabLayout::Line || ws.tab_groups.is_empty() || width < 330. {
        return None;
    }
    let pane = ws.pane(id);
    let current = &pane.tab().group;
    let mut buttons = div()
        .flex()
        .items_center()
        .gap(px(3.))
        .min_w_0()
        .overflow_hidden()
        .max_w(px(width * 0.31));
    let p = ws.palette;
    let mut used = 0;
    let mut extra = 0;
    let limit = if width >= 950. {
        3
    } else if width >= 590. {
        1
    } else {
        0
    };
    let mut shown = false;
    for (i, g) in ws
        .tab_groups
        .iter()
        .enumerate()
        .filter(|(_, g)| &g.name == current)
        .chain(
            ws.tab_groups
                .iter()
                .enumerate()
                .filter(|(_, g)| &g.name != current && pane.line.pinned(&g.name)),
        )
    {
        let selected = &g.name == current;
        if !selected && used >= limit {
            extra += 1;
            continue;
        }
        let mut total = 0;
        let mut ordinal = 0;
        for t in pane.tabs.iter().filter(|t| t.group == g.name) {
            total += 1;
            if t.id == pane.tab().id {
                ordinal = total;
            }
        }
        if total == 0 {
            continue;
        }
        shown = true;
        if !selected {
            used += 1;
        }
        let tint = groups::color(p, g.color);
        let name = g.name.clone();
        let tip = name.clone();
        let pinned = pane.line.pinned(&g.name);
        buttons = buttons.child(
            div()
                .id(("line-jump", i))
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .px(px(3.))
                .h(px(20.))
                .cursor_pointer()
                .rounded(theme::RADIUS)
                .hover(move |s| s.bg(p.hover))
                .when(pinned, |d| {
                    d.child(
                        icon("pushpin")
                            .monochrome(true)
                            .size(px(13.))
                            .text_color(tint),
                    )
                })
                .when(!pinned, |d| {
                    d.child(div().size(px(6.)).rounded_full().bg(tint))
                })
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(68.))
                        .truncate()
                        .child(name.clone()),
                )
                .when(selected && width >= 440., |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_color(tint)
                            .child(format!("{ordinal}/{total}")),
                    )
                })
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                })
                .on_click(cx.listener(move |ws, _, w, cx| {
                    ws.tab_targets[id.index()].borrow_mut().active_tab = None;
                    ws.open_tab_group(id, &name, w, cx);
                })),
        );
    }
    if extra > 0 {
        let owner = cx.weak_entity();
        buttons = buttons.child(
            Button::new("extra-pins")
                .ghost()
                .xsmall()
                .label(format!("+{extra}"))
                .tooltip(tr("其他固定组"))
                .dropdown_menu(move |mut menu, _, cx| {
                    if let Some(main) = owner.upgrade() {
                        let ws = main.read(cx);
                        for g in ws
                            .tab_groups
                            .iter()
                            .filter(|g| ws.pane(id).line.pinned(&g.name))
                        {
                            let name = g.name.clone();
                            let owner = owner.clone();
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, w, cx| {
                                    let _ = owner
                                        .update(cx, |ws, cx| ws.open_tab_group(id, &name, w, cx));
                                },
                            ));
                        }
                    }
                    menu
                }),
        );
    }
    (shown || extra > 0).then_some(buttons)
}

pub(super) fn commands(
    mut menu: PopupMenu,
    id: PaneId,
    group: Option<&str>,
    ws: &Workspace,
    view: &gpui::WeakEntity<Workspace>,
) -> PopupMenu {
    if ws.desktop.view.vertical_tabs {
        return super::tree::commands(menu, id, group, ws, view);
    }
    if ws.desktop.view.tab_layout() != TabLayout::Line || ws.pane(id).line.groups.is_empty() {
        return menu;
    }
    let state = &ws.pane(id).line;
    if let Some(name) = group
        && state.groups.contains_key(name)
    {
        let owner = view.clone();
        let key = name.to_owned();
        menu = menu.item(PopupMenuItem::new(pin_label(state.pinned(name))).on_click(
            move |_, w, cx| {
                let _ = owner.update(cx, |ws, cx| toggle_pin(ws, id, &key, w, cx));
            },
        ));
        let owner = view.clone();
        let key = name.to_owned();
        menu = menu.item(
            PopupMenuItem::new(tr("收起其他组")).on_click(move |_, w, cx| {
                let _ = owner.update(cx, |ws, cx| {
                    if ws.pane(id).line.groups.contains_key(&key) {
                        ws.panes[id.index()].line.isolate(&key);
                        ws.open_tab_group(id, &key, w, cx);
                    }
                });
            }),
        );
    }
    let collapse = if state.groups.values().any(|g| g.pinned) {
        tr("收起未固定组")
    } else {
        tr("全部收起")
    };
    let owner = view.clone();
    menu = menu.item(
        PopupMenuItem::new(tr("单组展开"))
            .checked(ws.desktop.view.single_tab_group)
            .on_click(move |_, w, cx| {
                let _ = owner.update(cx, |ws, cx| {
                    ws.desktop.view.single_tab_group = !ws.desktop.view.single_tab_group;
                    for pane in &mut ws.panes[..2] {
                        pane.sync_line(&ws.desktop.view);
                    }
                    ws.remember(w);
                    cx.notify();
                });
            }),
    );
    for (label, fold) in [(tr("全部展开"), false), (collapse, true)] {
        let owner = view.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, w, cx| {
            let _ = owner.update(cx, |ws, cx| {
                ws.panes[id.index()].line.spread(fold);
                ws.tab_targets[id.index()].borrow_mut().active_tab = None;
                ws.remember(w);
                cx.notify();
            });
        }));
    }
    menu
}
