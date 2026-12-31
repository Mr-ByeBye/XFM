use super::*;
use gpui::{ContentMask, WeakEntity};
use std::collections::BTreeSet;
use xfm_core::tr;

pub(super) const BADGE: Pixels = px(32.);

// 只修改本栏已打开的组, 保留没有活动成员的快照入口
pub(super) fn isolate(
    tabs: &[DirectoryTab],
    pins: &BTreeSet<String>,
    folded: &mut BTreeSet<String>,
    keep: Option<&str>,
) {
    for tab in tabs {
        let g = &tab.group;
        if !g.is_empty() && Some(g.as_str()) != keep && !pins.contains(g) && !folded.contains(g) {
            folded.insert(g.clone());
        }
    }
}

pub(super) fn header(
    id: PaneId,
    index: usize,
    count: usize,
    ws: &Workspace,
    owner: WeakEntity<Workspace>,
    sticky: bool,
) -> gpui::Stateful<gpui::Div> {
    let group = &ws.tab_groups[index];
    let name = gpui::SharedString::from(group.name.clone());
    let pane = ws.pane(id);
    let active = pane.tab().group == group.name;
    let folded = pane.collapsed_groups.contains(&group.name)
        && ws.drag_group(id) != Some(group.name.as_str());
    let pinned = pane.line.tree_pins.contains(&group.name);
    let p = ws.palette;
    let tint = groups::color(p, group.color);
    let receiving = ws
        .tab_drag
        .as_ref()
        .and_then(|drag| drag.destination)
        .is_some_and(|to| to.pane == id && to.group == Some(index));
    let arrow = if receiving {
        "plus"
    } else if folded {
        "chevron"
    } else {
        "down"
    };
    div()
        .id((if sticky { "tree-sticky" } else { "tree-group" }, index))
        .relative()
        .w_full()
        .h(theme::TAB_HEIGHT)
        .flex_none()
        .flex()
        .items_center()
        .pl(px(8.))
        .gap(px(6.))
        .overflow_hidden()
        .cursor_pointer()
        .bg(if active && folded {
            p.selected
        } else {
            p.chrome
        })
        .text_color(p.text)
        .when(sticky, |d| d.block_mouse_except_scroll())
        .when(receiving, |d| {
            d.child(div().absolute().inset_0().bg(tint.opacity(0.25)))
        })
        .hover(move |s| s.bg(p.hover))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(if active { 2. } else { 1. }))
                .bg(if active { tint } else { p.border }),
        )
        .child(icon(arrow).size(px(13.)).text_color(tint))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(!folded || active, |d| {
                    d.font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .child(name.clone()),
        )
        .when(pinned, |d| {
            d.child(icon("pushpin").size(px(12.)).text_color(tint))
        })
        .child(
            div()
                .flex_none()
                .w(BADGE)
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .child(if folded {
                    line::stack_count(count, tint, p)
                } else {
                    groups::member_count(count, tint)
                }),
        )
        .on_click(move |_, w, cx| {
            let _ = owner.update(cx, |ws, cx| groups::toggle(ws, id, &name, w, cx));
        })
}

// 组头只在它自己的成员区间内吸顶. 下一组和未分组页会把旧组头向上推走
pub(super) fn sticky_y(top: Pixels, end: Pixels, edge: Pixels) -> Option<Pixels> {
    (top < edge && end > edge).then(|| edge.min(end - theme::TAB_HEIGHT))
}

pub(super) fn sticky(
    id: PaneId,
    targets: Targets,
    owner: WeakEntity<Workspace>,
) -> impl IntoElement {
    canvas(
        move |_, w, cx| {
            let (index, count, bounds) = targets.borrow().sticky?;
            let view = targets.borrow().scroll.bounds();
            let entity = owner.upgrade()?;
            let ws = entity.read(cx);
            ws.tab_groups.get(index)?;
            let mut element = header(id, index, count, ws, owner, true)
                .w(bounds.size.width)
                .into_any_element();
            let mask = ContentMask { bounds: view };
            w.with_content_mask(Some(mask.clone()), |w| {
                element.prepaint_as_root(
                    bounds.origin,
                    bounds.size.map(gpui::AvailableSpace::Definite),
                    w,
                    cx,
                );
            });
            Some((element, mask))
        },
        |_, state, w, cx| {
            if let Some((mut el, mask)) = state {
                w.with_content_mask(Some(mask), |w| el.paint(w, cx));
            }
        },
    )
    .absolute()
    .inset_0()
}

#[derive(Clone, Copy)]
enum Action {
    Pin,
    Only,
    Single,
    Expand,
    Fold,
}

pub(super) fn commands(
    mut menu: PopupMenu,
    id: PaneId,
    group: Option<&str>,
    ws: &Workspace,
    view: &WeakEntity<Workspace>,
) -> PopupMenu {
    let pane = ws.pane(id);
    let action = |label: &'static str, cmd: Action| {
        let view = view.clone();
        let group = group.map(str::to_owned);
        PopupMenuItem::new(label)
            .checked(matches!(cmd, Action::Single) && ws.desktop.view.single_tree_group)
            .on_click(move |_, w, cx| {
                let _ = view.update(cx, |ws, cx| {
                    ws.group_peek = None;
                    let pane = &mut ws.panes[id.index()];
                    match cmd {
                        Action::Single => {
                            ws.desktop.view.single_tree_group = !ws.desktop.view.single_tree_group;
                            for pane in &mut ws.panes[..2] {
                                pane.sync_line(&ws.desktop.view)
                            }
                        }
                        Action::Expand => {
                            for tab in &pane.tabs {
                                pane.collapsed_groups.remove(&tab.group);
                            }
                        }
                        Action::Fold => isolate(
                            &pane.tabs,
                            &pane.line.tree_pins,
                            &mut pane.collapsed_groups,
                            None,
                        ),
                        Action::Pin | Action::Only => {
                            let Some(name) = group
                                .as_ref()
                                .filter(|g| pane.tabs.iter().any(|t| &t.group == *g))
                            else {
                                return;
                            };
                            if matches!(cmd, Action::Only) {
                                isolate(
                                    &pane.tabs,
                                    &pane.line.tree_pins,
                                    &mut pane.collapsed_groups,
                                    Some(name),
                                );
                                ws.open_tab_group(id, name, w, cx);
                                return;
                            }
                            if !pane.line.tree_pins.remove(name) {
                                pane.collapsed_groups.remove(name);
                                pane.line.tree_pins.insert(name.clone());
                            } else if ws.desktop.view.single_tree_group && &pane.tab().group != name
                            {
                                pane.collapsed_groups.insert(name.clone());
                            }
                        }
                    }
                    ws.remember(w);
                    cx.notify();
                });
            })
    };
    if let Some(name) = group.filter(|g| pane.tabs.iter().any(|t| t.group == *g)) {
        menu = menu
            .item(action(
                line::pin_label(pane.line.tree_pins.contains(name)),
                Action::Pin,
            ))
            .item(action(tr("收起其他组"), Action::Only));
    }
    menu.item(action(tr("单组展开"), Action::Single))
        .item(action(tr("全部展开"), Action::Expand))
        .item(action(
            if pane.line.tree_pins.is_empty() {
                tr("全部收起")
            } else {
                tr("收起未固定组")
            },
            Action::Fold,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_moves_out_before_next_group_or_ungrouped_row() {
        assert_eq!(sticky_y(px(100.), px(190.), px(100.)), None);
        assert_eq!(sticky_y(px(70.), px(190.), px(100.)), Some(px(100.)));
        assert_eq!(
            sticky_y(px(35.), px(115.), px(100.)),
            Some(px(115.) - theme::TAB_HEIGHT)
        );
        assert_eq!(sticky_y(px(20.), px(100.), px(100.)), None);
    }
    #[test]
    fn single_and_fold_all_preserve_pins_and_saved_groups() {
        let tabs = ["A", "B", "C", "B", ""]
            .into_iter()
            .enumerate()
            .map(|(id, name)| {
                let mut t = DirectoryTab::new(id, "x".into());
                t.group = name.to_owned();
                t
            })
            .collect::<Vec<_>>();
        let pins = BTreeSet::from(["A".to_owned()]);
        let mut folded = BTreeSet::from(["Saved".to_owned()]);
        isolate(&tabs, &pins, &mut folded, Some("C"));
        assert_eq!(folded, BTreeSet::from(["B".into(), "Saved".into()]));
        isolate(&tabs, &pins, &mut folded, None);
        assert_eq!(
            folded,
            BTreeSet::from(["B".into(), "C".into(), "Saved".into()])
        );
    }
}
