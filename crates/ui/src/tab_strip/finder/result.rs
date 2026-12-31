use super::*;

pub(super) fn result_row(
    ws: &Workspace,
    pane: PaneId,
    tab: &DirectoryTab,
    selected: bool,
    height: Pixels,
    details: bool,
    cx: &Context<Finder>,
) -> gpui::Stateful<gpui::Div> {
    let p = ws.palette;
    let current = ws.pane(pane).tab().id == tab.id;
    let target = (pane, tab.id);
    // 两栏的标签 ID 分别计数, 同时出现在结果中时分开保存交互状态
    let row_id = if pane == PaneId::Left {
        "found-left"
    } else {
        "found-right"
    };
    let path = tab.address();
    let tint = ws
        .tab_groups
        .iter()
        .find(|g| g.name == tab.group)
        .map_or(p.muted, |g| groups::color(p, g.color));
    let symbol = tab_symbol(tab);
    let glyph = if matches!(symbol, "folder" | "disk")
        && tab.analysis.is_none()
        && !tab.locked
        && let Some(row) = ws.browser.clouds.root(tab.path())
    {
        ws.browser.clouds.glyph(row, 16.)
    } else {
        icon(symbol)
            .size(px(16.))
            .monochrome(tab.color != TabColor::Default)
            .text_color(p.tab_color(tab.color))
            .into_any_element()
    };
    let tip = path.clone();
    // 长路径优先保留紧邻文件夹的父目录, 完整地址留在悬停提示
    let path = path_tail(
        &path,
        if ws.dual && !tab.group.is_empty() {
            28
        } else {
            40
        },
    );
    div()
        .id((row_id, tab.id))
        .w_full()
        .h(height)
        .group("found-row")
        .flex()
        .items_center()
        .px_2()
        .py_1()
        .gap_2()
        .rounded(theme::RADIUS)
        .cursor_pointer()
        .when(selected, |d| d.bg(p.selected))
        .hover(move |s| s.bg(p.hover))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .child(glyph)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .line_height(px(17.))
                        .child(ws.tab_title(tab)),
                )
                .when(details, |d| {
                    d.child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .line_height(px(15.))
                            .child(path),
                    )
                }),
        )
        .when(!tab.group.is_empty(), |d| {
            d.child(
                div()
                    .max_w(px(80.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(tint)
                    .child(tab.group.clone()),
            )
        })
        .when(ws.dual, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(pane.label(ws.stacked)),
            )
        })
        .when(current, |d| {
            d.child(icon("check").size(px(13.)).text_color(p.accent))
        })
        .when(tab.locked && symbol != "lock", |d| {
            d.child(icon("lock").size(px(13.)))
        })
        .when(!tab.locked && ws.pane(pane).tabs.len() > 1, |d| {
            d.child(
                div()
                    .id("close-found")
                    .p_1()
                    .opacity(0.)
                    .group_hover("found-row", |s| s.opacity(1.))
                    .child(icon("close").size(px(13.)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.choose(Some(target), true, w, cx)
                    })),
            )
        })
        .on_click(cx.listener(move |this, _, w, cx| this.choose(Some(target), false, w, cx)))
}

fn path_tail(path: &str, limit: usize) -> String {
    let mut width = 0;
    for (index, c) in path.char_indices().rev() {
        width += if c.is_ascii() { 1 } else { 2 };
        if width > limit {
            return format!("...{}", &path[index + c.len_utf8()..]);
        }
    }
    path.to_owned()
}

#[test]
fn same_name_results_keep_the_parent_at_the_end() {
    assert_eq!(path_tail("D:/设计稿", 10), "D:/设计稿");
    assert_eq!(path_tail("D:/Archive/项目/设计稿", 11), "...项目/设计稿");
}
