use super::*;
use gpui::{ScrollWheelEvent, SharedString};
use tools::ToolPage::{self, Collection, Results, Terminal};

struct TabDrag {
    page: ToolPage,
    side: xfm_core::ToolPosition,
    index: usize,
}

struct DragLabel(SharedString, theme::Palette);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.selected)
            .text_color(self.1.text)
            .text_size(theme::BODY_TEXT)
            .px(theme::INSET)
            .py(theme::GAP)
            .child(self.0.clone())
    }
}

struct ToolLabel {
    page: ToolPage,
    text: SharedString,
    width: f32,
    show: bool,
}

impl ToolLabel {
    fn new(page: ToolPage, text: impl Into<SharedString>, window: &Window) -> Self {
        let text = text.into();
        let mut style = window.text_style();
        style.font_family = theme::FONT.into();
        let run = style.to_run(text.len());
        let line = window
            .text_system()
            .shape_line(text.clone(), px(12.), &[run], None);
        Self {
            page,
            text,
            width: f32::from(line.width).ceil(),
            show: false,
        }
    }
}

// 先为每个图标和关闭键留出空间, 再优先保留当前页的完整标题
fn fit_labels(labels: &mut [ToolLabel], active: ToolPage, mut room: f32) {
    room -= labels.len() as f32 * (25. + 20.);
    for selected in [true, false] {
        for tab in labels.iter_mut().filter(|t| (t.page == active) == selected) {
            let cost = tab.width + 4.;
            tab.show = cost <= room;
            if tab.show {
                room -= cost;
            }
        }
    }
}

impl Workspace {
    pub(in crate::window) fn tool_tabs(
        &self,
        page: ToolPage,
        width: f32,
        queue: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let side = self.tools.side(page);
        let terminals = side == self.tools.side(Terminal(0));
        let plus = matches!(page, Terminal(_));
        let mut labels = Vec::with_capacity(2 + self.consoles.tabs.len());
        for target in self.tools.tabs_on(side) {
            let title = match target {
                Results => xfm_core::tr("搜索结果").to_owned(),
                Collection => self.collection_title(),
                Terminal(id) => {
                    let Some(tab) = self.consoles.tabs.iter().find(|t| t.id == id) else {
                        continue;
                    };
                    tab.title(self.stacked)
                }
            };
            labels.push(ToolLabel::new(target, title, window));
        }
        let controls = 2. * f32::from(theme::GAP)
            + 60.
            + if plus { 20. } else { 0. }
            + if queue { 84. } else { 0. };
        fit_labels(&mut labels, page, width - controls);
        let mut strip = div()
            .id("tools-title")
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .when(terminals, |d| d.track_scroll(&self.consoles.strip))
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                if !terminals {
                    return;
                }
                let delta = e.delta.pixel_delta(px(38.));
                if delta.x == px(0.) {
                    let mut offset = this.consoles.strip.offset();
                    offset.x += delta.y;
                    this.consoles.strip.set_offset(offset);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                if e.click_count() == 2 {
                    this.maximize_tools(page, w, cx)
                }
            }));

        for (index, label) in labels.into_iter().enumerate() {
            let target = label.page;
            let ghost = label.text.clone();
            let (id, glyph, tip) = match target {
                Results => (
                    ElementId::from("results-tab"),
                    "search",
                    xfm_core::tr("独立搜索结果").to_owned(),
                ),
                Collection => (
                    ElementId::from("collection-tab"),
                    "collection",
                    label.text.to_string(),
                ),
                Terminal(id) => {
                    let Some(tab) = self.consoles.tabs.iter().find(|t| t.id == id) else {
                        continue;
                    };
                    (
                        ElementId::from(("console-tab", id)),
                        "terminal",
                        format!("{} | {}", label.text, tab.origin.directory.display()),
                    )
                }
            };
            let button = Button::new(id)
                .ghost()
                .xsmall()
                .compact()
                .selected(page == target)
                .child(icon(glyph).size(px(15.)))
                .when(label.show, |b| {
                    b.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .line_height(gpui::relative(1.))
                            .child(label.text),
                    )
                })
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, w, cx| match target {
                    Results => {
                        this.set_separate(true, w, cx);
                        this.reveal_tools(w);
                        this.activate_pane(PaneId::Results, w, cx);
                        this.pane(PaneId::Results).list_focus.focus(w);
                        cx.notify();
                    }
                    Collection if !this.tools.collection() => this.toggle_collection(w, cx),
                    Collection => {}
                    Terminal(id) => this.switch_console(id, w, cx),
                }));
            let (key, hint) = match target {
                Results => (0, xfm_core::tr("关闭搜索结果")),
                Collection => (1, xfm_core::tr("关闭文件驿站, 保留已加入的文件")),
                Terminal(id) => (id + 2, xfm_core::tr("关闭会话")),
            };
            let p = self.palette;
            let item = div()
                .id(("tool-tab", key))
                .flex()
                .flex_none()
                .items_center()
                .drag_over::<TabDrag>(move |style, drag, _, _| {
                    if drag.side != side || drag.page == target {
                        style
                    } else if drag.index < index {
                        style.border_r_2().border_color(p.accent)
                    } else {
                        style.border_l_2().border_color(p.accent)
                    }
                })
                .on_drop(cx.listener(move |this, drag: &TabDrag, w, cx| {
                    if this.tools.reorder(drag.page, target) {
                        this.tools.save_order(&mut this.toolbar_settings);
                        this.remember(w);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .id(("tool-drag", key))
                        .on_drag(
                            TabDrag {
                                page: target,
                                side,
                                index,
                            },
                            move |_, _, _, cx| cx.new(|_| DragLabel(ghost.clone(), p)),
                        )
                        .child(button),
                )
                .child(
                    tool(("tool-close", key), "close", Some(hint))
                        .xsmall()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Terminal(id) = target {
                                this.confirm_consoles(Some(id), w, cx);
                            } else {
                                this.close_tool_tab(target, w, cx);
                            }
                        })),
                );
            strip = strip.child(item);
        }
        if page == Results {
            strip = strip.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(self.palette.muted)
                    .child(self.pane(PaneId::Results).tab().search.query.clone()),
            );
        }
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .child(strip)
            .when(plus, |row| row.child(self.terminal_menu(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_priority_tracks_active_tab_and_recovers_after_resize() {
        let mut tabs = [Results, Collection, Terminal(1)].map(|page| ToolLabel {
            page,
            text: "".into(),
            width: 60.,
            show: false,
        });
        for active in [Results, Collection, Terminal(1)] {
            fit_labels(&mut tabs, active, 330.);
            assert!(tabs.iter().all(|t| t.show));
            fit_labels(&mut tabs, active, 200.);
            assert!(tabs.iter().all(|t| t.show == (t.page == active)));
            fit_labels(&mut tabs, active, 90.);
            assert!(tabs.iter().all(|t| !t.show));
        }
    }
}
