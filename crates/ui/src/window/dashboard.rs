//! 首页只消费窗口已有的数据, 不主动探测路径或读取文件图标
use super::*;
use gpui_component::tooltip::Tooltip;
use xfm_core::tr;

impl Workspace {
    pub(super) fn dashboard(
        &self,
        id: PaneId,
        width: f32,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.palette;
        let wide = width > 520.;
        let columns = ((width - 24.) / 152.).floor().clamp(1., 6.) as usize;
        let mut destinations = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in self
            .favorites
            .items()
            .iter()
            .filter(|i| !self.item_hidden("favorite", &i.path))
            .take(12)
        {
            if seen.insert(item.path.clone()) {
                destinations.push((
                    item.path.clone(),
                    item.name.clone(),
                    if item.file { "file" } else { "star" },
                    item.file,
                ));
            }
        }
        for place in self
            .browser
            .places
            .iter()
            .filter(|item| item.kind != xfm_platform::PlaceKind::Volume)
        {
            if !self
                .hidden_common_places
                .iter()
                .any(|k| Some(k.as_str()) == crate::sidebar::preference_key(place.kind))
                && seen.insert(place.path.clone())
            {
                let (symbol, title) = crate::sidebar::place_label(place);
                destinations.push((place.path.clone(), title, symbol, false));
            }
        }
        let heading = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .flex_none()
                .h(px(36.))
                .text_color(p.accent)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(tr(label))
        };
        let mut body = div()
            .id(("dashboard", id.index()))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(14.))
            .pb(px(10.))
            .overflow_y_scroll()
            .child(heading("常用位置"));
        let mut grid = div().flex().flex_wrap().gap(px(6.));
        for (i, (path, name, symbol, file)) in destinations.into_iter().enumerate() {
            let hint = path.display().to_string();
            grid = grid.child(
                div()
                    .id(("dashboard-place", i))
                    .w(px(((width - 28.) / columns as f32 - 7.).max(76.)))
                    .h(px(35.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .bg(p.header)
                    .rounded(theme::RADIUS)
                    .hover(|d| d.bg(p.hover))
                    .cursor_pointer()
                    .child(icon(symbol).size(px(16.)).text_color(p.accent))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        if ws.privacy.active() {
                            return;
                        }
                        ws.activate_pane(id, w, cx);
                        if file {
                            ws.open_entry(id, path.clone(), w, cx);
                        } else {
                            ws.navigate(id, path.clone(), w, cx);
                        }
                    })),
            );
        }
        body = body.child(grid).child(
            div()
                .mt_2()
                .flex()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(p.border)
                .child(heading("最近打开"))
                .child(
                    tool(
                        ("dashboard-settings", id.index()),
                        "settings",
                        Some(tr("记住文件使用频率")),
                    )
                    .on_click(cx.listener(|ws, _, w, cx| ws.open_usage_settings(w, cx))),
                ),
        );
        if !self.desktop.view.remember_files || self.marks.recent.is_empty() {
            return body.child(div().mt_3().text_color(p.muted).child(
                if self.desktop.view.remember_files {
                    tr("暂无最近打开的文件")
                } else {
                    tr("记录已关闭, 可在文件列表设置中开启")
                },
            ));
        }
        for (i, entry) in self.marks.recent.iter().take(32).enumerate() {
            let path = entry.path.clone();
            let file = path.clone();
            let hint = path.display().to_string();
            let folder = path
                .parent()
                .map(|v| v.display().to_string())
                .unwrap_or_default();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            body = body.child(
                div()
                    .id(("recent-row", i))
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .gap_1()
                    .px_1()
                    .hover(|d| d.bg(p.hover))
                    .child(
                        div()
                            .id(("recent-open", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .h_full()
                            .child(icon("file").size(px(15.)).text_color(p.accent))
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .when(wide, |d| {
                                d.child(
                                    div()
                                        .w(gpui::relative(0.44))
                                        .text_color(p.muted)
                                        .text_size(theme::SMALL_TEXT)
                                        .truncate()
                                        .child(folder),
                                )
                            })
                            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                            .on_click(cx.listener(move |ws, _, w, cx| {
                                if !ws.privacy.active() {
                                    ws.open_entry(id, path.clone(), w, cx);
                                }
                            })),
                    )
                    .child(
                        tool(("recent-locate", i), "folder", Some(tr("打开所在文件夹"))).on_click(
                            cx.listener(move |ws, _, w, cx| {
                                if !ws.privacy.active() {
                                    ws.activate_pane(id, w, cx);
                                    ws.open_target(
                                        xfm_platform::ExternalTarget::Reveal(file.clone()),
                                        w,
                                        cx,
                                    );
                                }
                            }),
                        ),
                    ),
            );
        }
        body
    }
}
