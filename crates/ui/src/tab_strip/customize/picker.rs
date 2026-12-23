use super::*;
use gpui::Div;
use gpui_component::{
    checkbox::Checkbox,
    scroll::{Scrollbar, ScrollbarShow},
    tooltip::Tooltip,
};
use std::collections::BTreeSet;

struct Choice {
    key: usize,
    title: String,
    path: String,
    group: String,
}

#[derive(Clone)]
pub(super) struct Picker {
    rows: Rc<Vec<Choice>>,
    replacing: bool,
    pub selected: Rc<RefCell<BTreeSet<usize>>>,
    scroll: gpui::UniformListScrollHandle,
    palette: theme::Palette,
}

impl Picker {
    pub fn new(
        workspace: &Workspace,
        id: PaneId,
        single: Option<usize>,
        replace: Option<&str>,
    ) -> Self {
        let pane = workspace.pane(id);
        // 使用标签栏显示顺序, 也允许用户明确挑选折叠组里的成员
        let rows = groups::slots(
            &pane.tabs,
            &workspace.tab_groups,
            &BTreeSet::new(),
            pane.current,
        )
        .into_iter()
        .filter_map(|slot| {
            let groups::Slot::Tab(i) = slot else {
                return None;
            };
            let tab = &pane.tabs[i];
            Some(Choice {
                key: tab.id,
                title: workspace.browser.clouds.tab_title(tab),
                path: tab.address(),
                group: tab.group.clone(),
            })
        })
        .collect::<Vec<_>>();
        let selected = if let Some(name) = replace {
            pane.tabs
                .iter()
                .filter(|t| t.group == name)
                .map(|t| t.id)
                .collect()
        } else {
            groups::initial_selection(&pane.tabs, single)
        };
        let scroll = gpui::UniformListScrollHandle::default();
        if let Some(first) = rows.iter().position(|row| selected.contains(&row.key)) {
            scroll.scroll_to_item(first, gpui::ScrollStrategy::Center);
        }
        Self {
            rows: Rc::new(rows),
            replacing: replace.is_some(),
            selected: Rc::new(RefCell::new(selected)),
            scroll,
            palette: workspace.palette,
        }
    }

    pub fn height(&self, w: &Window) -> Pixels {
        (theme::MENU * self.rows.len().min(9) as f32)
            .min((w.viewport_size().height - px(280.)).max(theme::MENU * 2.))
    }

    pub fn render(&self, w: &Window) -> Div {
        let p = self.palette;
        let selection = self.selected.borrow();
        let moving = self
            .rows
            .iter()
            .filter(|row| !row.group.is_empty() && selection.contains(&row.key))
            .count();
        let mut bar = div()
            .w_full()
            .flex()
            .items_center()
            .gap(theme::INSET)
            .text_size(theme::SMALL_TEXT)
            .text_color(p.muted)
            .child(xfm_core::i18n::render(
                "已选 {} / {} 页",
                &[
                    format!("{}", selection.len()),
                    format!("{}", self.rows.len()),
                ],
            ))
            .when(!self.replacing && moving > 0, |d| {
                d.child(div().text_color(p.accent).child(xfm_core::i18n::render(
                    "将从原组移入 {moving} 页",
                    &[format!("{}", moving)],
                )))
            })
            .child(div().flex_1());
        for (label, select) in [
            (xfm_core::tr("仅选未分组"), true),
            (xfm_core::tr("清空选择"), false),
        ] {
            let picker = self.clone();
            bar = bar.child(
                div()
                    .id(label)
                    .cursor_pointer()
                    .text_color(p.accent)
                    .hover(|d| d.underline())
                    .child(label)
                    .on_click(move |_, w, _| {
                        let mut keys = picker.selected.borrow_mut();
                        keys.clear();
                        if select {
                            keys.extend(
                                picker
                                    .rows
                                    .iter()
                                    .filter(|row| row.group.is_empty())
                                    .map(|row| row.key),
                            );
                        }
                        w.refresh();
                    }),
            );
        }
        let picker = self.clone();
        let list = gpui::uniform_list("group-choices", self.rows.len(), move |range, _, _| {
            range
                .map(|index| {
                    let row = &picker.rows[index];
                    let key = row.key;
                    let checked = picker.selected.borrow().contains(&key);
                    let selected = picker.selected.clone();
                    let tip = row.path.clone();
                    div()
                        .id(("group-choice", key))
                        .h(theme::MENU)
                        .w_full()
                        .flex()
                        .items_center()
                        .pl(theme::GAP)
                        .pr(theme::INSET)
                        .gap(theme::GAP)
                        .bg(if checked { p.selected } else { p.canvas })
                        .hover(|s| s.bg(p.hover))
                        .cursor_pointer()
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .child(
                            Checkbox::new(("group-check", key))
                                .small()
                                .checked(checked)
                                .tab_stop(false),
                        )
                        .child(
                            div()
                                .w(px(24.))
                                .text_right()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child((index + 1).to_string()),
                        )
                        .child(div().max_w(px(164.)).truncate().child(row.title.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child(row.path.clone()),
                        )
                        .when(!row.group.is_empty(), |d| {
                            d.child(
                                div()
                                    .max_w(px(90.))
                                    .truncate()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(p.muted)
                                    .child(xfm_core::i18n::render(
                                        "组 {}",
                                        std::slice::from_ref(&row.group),
                                    )),
                            )
                        })
                        .on_click(move |_, w, _| {
                            let mut keys = selected.borrow_mut();
                            if !keys.remove(&key) {
                                keys.insert(key);
                            }
                            w.refresh();
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(self.scroll.clone())
        .size_full();
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(theme::GAP)
            .mt(theme::GAP)
            .child(bar)
            .child(
                div()
                    .relative()
                    .h(self.height(w) + px(2.))
                    .w_full()
                    .border_1()
                    .border_color(p.border)
                    .child(list)
                    .child(div().absolute().inset_0().child(
                        Scrollbar::vertical(&self.scroll).scrollbar_show(ScrollbarShow::Scrolling),
                    )),
            )
    }
}
