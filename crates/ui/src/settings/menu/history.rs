//! 只在用户实际改动布局时保留有限的回退记录. 应用命令独立保存, 成功后清除旧布局记录
use super::*;
use std::collections::BTreeMap;

#[derive(Default, PartialEq, Eq)]
pub(in crate::settings) struct Layout {
    pub(super) order: Vec<String>,
    #[cfg(windows)]
    pub(super) other: Vec<String>,
    pub(super) groups: BTreeMap<String, String>,
    #[cfg(windows)]
    pub(super) origins: BTreeMap<String, u64>,
    pub(super) hidden: Vec<String>,
    pub(super) rules: xfm_core::MenuHides,
}
impl Layout {
    pub(super) fn capture(ws: &Workspace) -> Self {
        Self {
            order: ws.menu_order.clone(),
            #[cfg(windows)]
            origins: ws.menu_origins.clone(),
            #[cfg(windows)]
            other: ws.menu_secondary.clone(),
            groups: ws.menu_groups.clone(),
            hidden: ws.hidden_native_menu_items.clone(),
            rules: ws.menu_hides.clone(),
        }
    }
    pub(in crate::settings) fn restore(self, ws: &mut Workspace) {
        ws.menu_order = self.order;
        #[cfg(windows)]
        {
            ws.menu_origins = self.origins;
            ws.menu_secondary = self.other;
        }
        ws.menu_groups = self.groups;
        ws.hidden_native_menu_items = self.hidden;
        ws.menu_hides = self.rules;
    }
}
#[derive(Default)]
pub(super) struct History {
    undo: Vec<Layout>,
    redo: Vec<Layout>,
}
impl History {
    pub(super) fn push(&mut self, before: Layout) {
        if self.undo.last() == Some(&before) {
            return;
        }
        if self.undo.len() == 16 {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }
    fn step(&mut self, current: Layout, redo: bool) -> Option<Layout> {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let next = from.pop()?;
        to.push(current);
        Some(next)
    }
}
impl Catalog {
    pub(in crate::settings::menu) fn reset_history(&self) {
        self.history.replace(History::default());
    }
}
impl Settings {
    pub(in crate::settings) fn record_menu_change(&self, change: &Change, ws: &Workspace) {
        let s = &self.catalog;
        match change {
            Change::MenuHides(r) if *r != ws.menu_hides => {}
            Change::MenuTree(..) | Change::EditGroup(_) => {}
            Change::MenuOrder(v) if *v != ws.menu_order => {}
            Change::HiddenNativeMenuItems(v) if *v != ws.hidden_native_menu_items => {}
            #[cfg(windows)]
            Change::MenuPlacement(v, o) if *v != ws.menu_order || *o != ws.menu_secondary => {}
            Change::MenuGroup(k, v) if ws.menu_groups.get(k).map_or("", String::as_str) != v => {}
            Change::Restore | Change::RestorePage(Category::Menu) => {
                s.reset_history();
                return;
            }
            _ => return,
        }
        s.history.borrow_mut().push(Layout::capture(ws));
    }
    fn step_layout(&mut self, redo: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if ws.session_writer.is_none() || self.menu_busy() {
            return;
        }
        let next = self
            .catalog
            .history
            .borrow_mut()
            .step(Layout::capture(ws), redo);
        if let Some(layout) = next {
            self.catalog.reset_selection();
            self.catalog.search_changed();
            #[cfg(windows)]
            self.catalog.studio.clear_tools();
            self.apply(Change::MenuRestore(Box::new(layout)), w, cx);
            cx.notify();
        }
    }
    pub(super) fn history_controls(
        &self,
        ws: &Workspace,
        narrow: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let history = self.catalog.history.borrow();
        let disabled = ws.session_writer.is_none()
            || self.menu_busy()
            || cfg!(windows) && ws.windows_native_menu;
        let empty = ws.menu_order.is_empty() && ws.menu_groups.is_empty();
        #[cfg(windows)]
        let empty = empty && ws.menu_secondary.is_empty();
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .text_color(p.muted)
            .children(
                [
                    (false, "back", "撤销布局更改", history.undo.is_empty()),
                    (true, "forward", "重做布局更改", history.redo.is_empty()),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (redo, glyph, hint, empty))| {
                    Button::new(("layout-undo", i))
                        .ghost()
                        .small()
                        .disabled(disabled || empty)
                        .tooltip(tr(hint))
                        .compact()
                        .w_6()
                        .child(
                            icon(glyph)
                                .size(px(15.))
                                .when(disabled || empty, |i| i.opacity(0.4)),
                        )
                        .on_click(cx.listener(move |this, _, w, cx| this.step_layout(redo, w, cx)))
                }),
            )
            .child(div().bg(p.border).w(px(1.)).h(px(15.)))
            .child(
                Button::new("layout-reset")
                    .small()
                    .ghost()
                    .disabled(disabled || empty)
                    .when(narrow, |b| {
                        b.compact()
                            .w_6()
                            .tooltip(tr("恢复默认顺序"))
                            .child(icon("refresh").size(px(15.)))
                    })
                    .when(!narrow, |b| {
                        b.child(button_label("refresh", tr("恢复默认顺序")))
                    })
                    .on_click(cx.listener(|this, _, w, cx| {
                        #[cfg(windows)]
                        this.catalog.studio.clear_tools();
                        this.catalog.search_changed();
                        this.apply(Change::MenuOrder(vec![]), w, cx);
                        cx.notify();
                    })),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn entry(n: usize) -> Layout {
        Layout {
            order: vec![n.to_string()],
            ..Default::default()
        }
    }
    #[test]
    fn bounded_history_drops_future_on_new_edit() {
        let mut h = History::default();
        for n in 0..24 {
            h.push(entry(n))
        }
        assert_eq!(h.undo.len(), 16);
        assert!(h.step(entry(24), false) == Some(entry(23)));
        assert!(h.step(entry(23), true) == Some(entry(24)));
        assert!(h.step(entry(24), false) == Some(entry(23)));
        h.push(entry(23));
        assert!(h.step(entry(30), true).is_none());
    }
}
