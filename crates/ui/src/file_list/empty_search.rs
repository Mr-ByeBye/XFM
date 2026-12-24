use super::*;
use crate::search::Scope;
use gpui_component::button::{Button, ButtonVariants};
use xfm_core::tr;

pub(super) fn view(workspace: &Workspace, id: PaneId, cx: &mut Context<Workspace>) -> Div {
    let pane = workspace.pane(id);
    let tab = pane.tab();
    let search = &tab.search;
    let key = tab.id;
    let tree = search.scope == Scope::List;
    let p = workspace.palette;
    let action = |name, label, next, cx: &mut Context<Workspace>| {
        Button::new((name, id.index()))
            .small()
            .label(label)
            .on_click(cx.listener(move |this, _, w, cx| {
                let tab = this.pane(id).tab();
                if tab.id != key || !tab.search.active() || tab.navigation.pending().is_some() {
                    return;
                }
                let regex = tab.search.regex;
                this.activate_pane(id, w, cx);
                if let Some(scope) = next {
                    this.search_mode(id, scope, regex, w, cx);
                } else {
                    this.close_filter(id, w, cx);
                }
            }))
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .size_full()
        .p(theme::INSET)
        .gap_2()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(tr("没有匹配项")),
        )
        .child(
            div().text_color(p.muted).child(
                search
                    .scope
                    .label(pane.restricted_search, pane.remote_search),
            ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap_1()
                .w_full()
                .when(tree, |d| {
                    d.child(action(
                        "expand-tree",
                        tr("搜索子目录"),
                        Some(Scope::Tree),
                        cx,
                    ))
                })
                .child(action("clear-query", tr("清除搜索"), None, cx).ghost()),
        )
}
