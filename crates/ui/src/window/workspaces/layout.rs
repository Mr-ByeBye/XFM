use super::*;

fn diagram(layout: &WorkspaceLayout, p: Palette) -> Div {
    let mut frame = div()
        .flex()
        .flex_none()
        .w(px(78.))
        .h(px(48.))
        .gap(px(3.))
        .p(px(3.))
        .bg(p.canvas)
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(p.border)
        .when(layout.dual && layout.stacked, |d| d.flex_col());
    for (i, pane) in layout.panes.iter().enumerate() {
        let active = i == layout.active.min(1);
        if !active && !layout.dual {
            continue;
        }
        let ink = if active { p.accent } else { p.muted };
        let mut panel = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .p(px(4.))
            .gap(px(3.))
            .bg(ink.opacity(0.14));
        let max = if layout.dual && layout.stacked { 2 } else { 5 };
        for width in [0.96, 0.71, 0.84, 0.57, 0.78]
            .into_iter()
            .take(pane.tabs.len().min(max))
        {
            panel = panel.child(
                div()
                    .w(gpui::relative(width))
                    .h(px(2.))
                    .bg(ink.opacity(0.84)),
            );
        }
        frame = frame.child(panel)
    }
    frame
}

pub(super) fn preview(layout: &WorkspaceLayout, p: Palette) -> Div {
    let mut summary = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .truncate()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(description(layout)),
        );
    for (i, pane) in layout.panes.iter().enumerate() {
        if !layout.dual && i != layout.active.min(1) {
            continue;
        }
        if let Some(tab) = pane.tabs.get(pane.current).or_else(|| pane.tabs.first()) {
            let path = if xfm_core::is_virtual_location(&tab.path) {
                crate::tab::path_title(&tab.path)
            } else {
                tab.path.to_string_lossy().into_owned()
            };
            // 目录前缀相同的工作区以末级目录区分, 悬停保留完整路径
            let (prefix, last) = path.split_at(path.rfind(std::path::MAIN_SEPARATOR).unwrap_or(0));
            let label = div()
                .flex()
                .min_w_0()
                .child(div().min_w_0().truncate().child(prefix.to_owned()))
                .child(
                    div()
                        .flex_none()
                        .max_w(gpui::relative(if prefix.is_empty() { 1. } else { 0.72 }))
                        .truncate()
                        .child(last.to_owned()),
                );
            let tip = path;
            summary = summary.child(
                div()
                    .id(("workspace-path", i))
                    .truncate()
                    .text_color(p.muted)
                    .text_size(theme::SMALL_TEXT)
                    .child(label)
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    }),
            );
        }
    }
    div()
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(10.))
        .p(px(10.))
        .bg(p.chrome)
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(p.border)
        .child(diagram(layout, p))
        .child(summary)
}

pub(super) fn shortcut_row(
    index: usize,
    editor: &Entity<Recorder>,
    state: &Entity<Arc<Workspaces>>,
    owner: &gpui::WeakEntity<Workspace>,
    p: Palette,
    cx: &App,
) -> Div {
    let rec = editor.read(cx);
    let active = rec.active.is_some();
    let key = state
        .read(cx)
        .saved
        .get(index)
        .map_or(&rec.draft, |item| &item.shortcut);
    let label = if active {
        tr("请按键...").into()
    } else if key.is_empty() {
        tr("可选").into()
    } else {
        shortcuts::display(key).replace(" + ", "+")
    };
    let keys = editor.clone();
    let view = owner.clone();
    let snapshot = state.clone();
    let mut row = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .items_center()
        .child(div().text_color(p.muted).child(tr("快捷键")))
        .child(
            Button::new("workspace-key")
                .outline()
                .small()
                .label(label)
                .on_click(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.record_workspace_key(index, &keys, snapshot.clone(), w, cx)
                    });
                }),
        );
    if !active && !key.is_empty() {
        let view = owner.clone();
        let state = state.clone();
        let editor = editor.clone();
        row = row.child(
            Button::new("clear-key")
                .ghost()
                .small()
                .label(tr("清除"))
                .on_click(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if !this.can_save_workspace()
                            || !Arc::ptr_eq(state.read(cx), &this.workspaces)
                        {
                            return;
                        }
                        if index == this.workspaces.saved.len() {
                            editor.update(cx, |r, _| r.draft.clear());
                        } else if let Some(item) =
                            Arc::make_mut(&mut this.workspaces).saved.get_mut(index)
                        {
                            item.shortcut.clear();
                            shortcuts::install(cx, &this.desktop, &this.workspaces);
                            state.update(cx, |s, _| *s = this.workspaces.clone());
                            this.remember(w);
                        }
                        w.refresh();
                    });
                }),
        );
    }
    let hint = rec
        .error
        .as_deref()
        .or_else(|| active.then(|| tr("按组合键或 F1-F24, Backspace 清除, Esc 取消")));
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(row)
        .when_some(hint, |d, text| {
            d.child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(if rec.error.is_some() {
                        p.error
                    } else {
                        p.muted
                    })
                    .child(text.to_owned()),
            )
        })
}
