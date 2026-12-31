use super::*;

type Key = (PaneId, String);
struct Section {
    key: Key,
    count: usize,
    target: usize,
    tint: gpui::Hsla,
}

#[derive(Default)]
pub(super) struct Sections {
    items: Vec<Section>,
    count: usize,
}

impl Sections {
    // 同名组可能同时在两个面板打开, 切换时只在命中的分栏内找上次激活页
    pub(super) fn add(&mut self, ws: &Workspace, pane: PaneId, index: usize) {
        let source = ws.pane(pane);
        let t = &source.tabs[index];
        self.count += 1;
        if let Some(g) = self
            .items
            .iter_mut()
            .find(|g| g.key.0 == pane && g.key.1 == t.group)
        {
            g.count += 1;
            if index == source.current
                || (g.target != source.tab().id
                    && source
                        .line
                        .finder_target(&t.group, ws.desktop.view.tab_layout())
                        == Some(t.id))
            {
                g.target = t.id;
            }
            return;
        }
        let tint = ws
            .tab_groups
            .iter()
            .find(|g| g.name == t.group)
            .map_or(ws.palette.muted, |g| groups::color(ws.palette, g.color));
        self.items.push(Section {
            key: (pane, t.group.clone()),
            count: 1,
            target: t.id,
            tint,
        });
    }
    pub(super) fn contains(&self, key: &Key) -> bool {
        self.items.iter().any(|g| &g.key == key)
    }
}

impl Finder {
    fn preview_group(&mut self, key: Option<Key>, cx: &mut Context<Self>) {
        if self.preview == key {
            return;
        }
        self.preview = key;
        self.cursor = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn group_hover(&mut self, hover: bool, key: Option<Key>, cx: &mut Context<Self>) {
        self.delay = None;
        if !hover || key == self.preview {
            return;
        }
        // 掠过组名不切页, 停留才刷新右侧, 鼠标移到结果时保留预览
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(105));
        self.delay = Some(cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| this.preview_group(key, cx));
        }));
    }

    pub(super) fn group_list(
        &self,
        ws: &Workspace,
        sections: Sections,
        width: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = ws.palette;
        let mut list = div()
            .id("found-groups-rail")
            .w((width * 0.31).clamp(px(112.), px(174.)))
            .flex_none()
            .flex()
            .flex_col()
            .pr_1()
            .border_r_1()
            .border_color(p.border)
            .overflow_y_scroll()
            .track_scroll(&self.rail)
            .child(
                div()
                    .id("all-tabs")
                    .flex_none()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .cursor_pointer()
                    .rounded(theme::RADIUS)
                    .when(self.preview.is_none(), |d| d.bg(p.selected))
                    .hover(move |s| s.bg(p.hover))
                    .child(icon("tab-groups").size(px(15.)))
                    .child(div().min_w_0().flex_1().truncate().child(tr("全部标签页")))
                    .child(groups::member_count(sections.count, p.accent))
                    .on_hover(cx.listener(|this, hover, _, cx| this.group_hover(*hover, None, cx)))
                    .on_click(cx.listener(|this, _, _, cx| this.preview_group(None, cx))),
            );
        let mut last = None;
        for (i, g) in sections.items.into_iter().enumerate() {
            let pane = g.key.0;
            if ws.dual && last != Some(pane) {
                last = Some(pane);
                list = list.child(
                    div()
                        .flex_none()
                        .px_1()
                        .py_1()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(pane.label(ws.stacked)),
                );
            }
            let active = ws.pane(pane).tab().group == g.key.1;
            let name = if g.key.1.is_empty() {
                tr("未分组").to_string()
            } else {
                g.key.1.clone()
            };
            let key = g.key;
            let target = (pane, g.target);
            list = list.child(
                div()
                    .id(("found-group", i))
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .gap(px(5.))
                    .px_1()
                    .rounded(theme::RADIUS)
                    .cursor_pointer()
                    .when(self.preview.as_ref() == Some(&key), |d| d.bg(p.selected))
                    .hover(move |s| s.bg(p.hover))
                    .child(div().size(px(7.)).flex_none().rounded_full().bg(g.tint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(active, |d| d.text_color(p.accent))
                            .child(name),
                    )
                    .when(active, |d| {
                        d.child(icon("check").size(px(12.)).text_color(p.accent))
                    })
                    .child(groups::member_count(g.count, g.tint))
                    .on_hover(cx.listener(move |this, hover, _, cx| {
                        this.group_hover(*hover, Some(key.clone()), cx)
                    }))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.choose(Some(target), false, w, cx)),
                    ),
            );
        }
        list
    }
}
