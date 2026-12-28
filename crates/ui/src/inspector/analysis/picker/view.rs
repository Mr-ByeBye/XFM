use super::*;
use gpui_component::scroll::Scrollbar;

fn section(name: &'static str, count: usize, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(34.))
        .flex_none()
        .px(px(9.))
        .gap_2()
        .text_size(px(12.))
        .text_color(p.muted)
        .font_weight(FontWeight::SEMIBOLD)
        .child(tr(name))
        .child(
            div()
                .text_size(theme::SMALL_TEXT)
                .px(px(5.))
                .rounded(theme::RADIUS)
                .bg(p.header)
                .text_color(p.accent)
                .child(count.to_string()),
        )
}

fn nav(
    id: &'static str,
    glyph: &'static str,
    tip: &'static str,
    enabled: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::RADIUS)
        .when(enabled, |d| {
            d.cursor_pointer().hover(move |d| d.bg(p.hover))
        })
        .when(!enabled, |d| d.opacity(0.4))
        .child(icon(glyph).size(px(16.)))
        .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
}

fn path_tail(path: &Path, limit: usize) -> String {
    // 中间优先折叠完整父目录, 盘符及末级名称在窄窗口下仍能辨认
    let text = path.to_string_lossy();
    let units = |s: &str| {
        s.chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum::<usize>()
    };
    if units(&text) <= limit {
        return text.into_owned();
    }
    let Some(root) = path.ancestors().last() else {
        return text.into_owned();
    };
    let sep = std::path::MAIN_SEPARATOR;
    let prefix = format!("{}...{sep}", root.display());
    let remaining = limit.saturating_sub(units(&prefix));
    let mut tail = String::new();
    for part in path.iter().rev() {
        let name = part.to_string_lossy();
        if units(&name) + units(&tail) + usize::from(!tail.is_empty()) > remaining {
            break;
        }
        if !tail.is_empty() {
            tail.insert(0, sep);
        }
        tail.insert_str(0, &name);
    }
    if tail.is_empty() {
        let last = path.file_name().unwrap_or_default().to_string_lossy();
        let mut room = remaining.saturating_sub(3);
        for c in last.chars().rev() {
            let width = if c.is_ascii() { 1 } else { 2 };
            if width > room {
                break;
            }
            room -= width;
            tail.insert(0, c);
        }
        tail.insert_str(0, "...");
    }
    format!("{prefix}{tail}")
}

impl Picker {
    fn location(
        &self,
        i: usize,
        item: &Location,
        disk: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let path = item.path.clone();
        let here = path == self.current;
        let title = path.display().to_string();
        let mut details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(item.label.clone()),
                    )
                    .when_some(item.space.filter(|s| s.total > 0), |d, space| {
                        d.child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child(format_size(space.total)),
                        )
                    })
                    .when_some(item.pane, |d, pane| {
                        d.child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child(pane),
                        )
                    }),
            );
        if let Some(space) = item.space.filter(|s| s.total > 0) {
            let fill =
                (space.total.saturating_sub(space.available) as f64 / space.total as f64) as f32;
            details = details
                .child(
                    div().h(px(4.)).w_full().bg(p.border).rounded(px(2.)).child(
                        div()
                            .h_full()
                            .w(relative(fill))
                            .rounded(px(2.))
                            .bg(if fill >= 0.9 { p.error } else { p.accent }),
                    ),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(format!(
                            "{}  {}",
                            tr("可用空间"),
                            format_size(space.available)
                        )),
                );
        } else if !disk && let Some(parent) = path.parent() {
            details = details.child(
                div()
                    .truncate()
                    .text_color(p.muted)
                    .text_size(theme::SMALL_TEXT)
                    .child(path_tail(parent, 23)),
            );
        }
        div()
            .id((if disk { "disk" } else { "tab" }, i))
            .flex()
            .items_center()
            .flex_none()
            .py(px(5.))
            .px(px(8.))
            .gap(px(9.))
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .when(here, |d| d.bg(p.selected).text_color(p.accent))
            .when(!here, |d| d.hover(move |d| d.bg(p.hover)))
            .child(
                icon(if disk { "disk" } else { "folder" })
                    .text_color(if here { p.accent } else { p.muted })
                    .size(px(17.))
                    .flex_none(),
            )
            .child(details)
            .when(!here && !disk, |d| {
                d.tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
            })
            .on_click(cx.listener(move |v, _, w, cx| v.browse(path.clone(), true, w, cx)))
    }

    fn locations(&self, p: Palette, cx: &Context<Self>) -> Div {
        let group = |items: &[Location], disk: bool, scroll: &ScrollHandle| {
            let title = if disk {
                "本地磁盘"
            } else {
                "已打开的标签页"
            };
            let rows = div()
                .id(if disk { "usage-volumes" } else { "usage-tabs" })
                .size_full()
                .flex()
                .flex_col()
                .px(px(6.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, t)| self.location(i, t, disk, p, cx)),
                );
            div()
                .flex()
                .flex_col()
                .min_h_0()
                .when(disk, |d| d.flex_1().border_t_1().border_color(p.line))
                .when(!disk, |d| {
                    d.flex_none()
                        .h(px(items.len().min(5) as f32 * 51. + 40.))
                        .max_h(relative(0.54))
                })
                .child(section(title, items.len(), p).mx(px(6.)))
                .child(
                    div()
                        .relative()
                        .min_h_0()
                        .flex_1()
                        .mb(px(5.))
                        .child(rows)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(Scrollbar::vertical(scroll)),
                        ),
                )
        };
        div()
            .h_full()
            .flex()
            .flex_col()
            .w(relative(0.33))
            .min_w(px(183.))
            .max_w(px(278.))
            .flex_none()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .when(!self.tabs.is_empty(), |d| {
                d.child(group(&self.tabs, false, &self.rail))
            })
            .child(group(&self.disks, true, &self.disk_scroll))
    }
    fn row(&self, index: usize, p: Palette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let item = self.visible[index];
        let path = &self.folders[item];
        let selected = self.selected == Some(index);
        let tip = path_title(path);
        div()
            .id(("folder-row", item))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .h(px(34.))
            .px(px(9.))
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .when(selected, |d| d.bg(p.selected).text_color(p.accent))
            .when(!selected, |d| d.hover(move |d| d.bg(p.hover)))
            .child(icon("folder").size(px(17.)).flex_none())
            .child(div().flex_1().min_w_0().truncate().child(path_title(path)))
            .when(selected, |d| {
                d.child(icon("check").size(px(14.)).flex_none())
            })
            .child(
                div()
                    .id(("folder-enter", item))
                    .size(px(26.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS)
                    .hover(move |d| d.bg(p.header))
                    .child(
                        icon("chevron")
                            .text_color(if selected {
                                p.accent
                            } else {
                                p.muted.opacity(0.7)
                            })
                            .size(px(13.)),
                    )
                    .tooltip(|w, cx| Tooltip::new(tr("打开文件夹")).build(w, cx))
                    .on_click(cx.listener(move |v, _, w, cx| {
                        cx.stop_propagation();
                        v.enter(item, w, cx);
                    })),
            )
            .when(tip.chars().count() > 25, |d| {
                d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            })
            .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                if e.click_count() == 2 {
                    v.enter(item, w, cx);
                } else {
                    v.focus.focus(w);
                    v.select((!selected).then_some(index), w, cx);
                }
            }))
    }
    fn select(&mut self, at: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        if self.typed(cx).is_some() {
            self.address.update(cx, |f, cx| {
                f.set_value(self.current.to_string_lossy().to_string(), w, cx)
            });
        }
        self.selected = at;
        self.error = None;
        cx.notify();
    }
    fn folders_view(&self, p: Palette, cx: &Context<Self>) -> Div {
        let count = self.visible.len();
        let head = div()
            .h(px(43.))
            .flex()
            .items_center()
            .flex_none()
            .px(px(6.))
            .pr(px(11.))
            .border_b_1()
            .border_color(p.line)
            .child(section("子文件夹", count, p))
            .child(div().flex_1())
            .child(
                div().w(relative(0.53)).max_w(px(240.)).child(
                    Input::new(&self.filter)
                        .small()
                        .cleanable(true)
                        .prefix(icon("search").size(px(14.)).text_color(p.muted)),
                ),
            );
        let mut body = div().relative().flex_1().min_h_0().py(px(4.));
        if count > 0 {
            let list = uniform_list(
                "usage-folders",
                count,
                cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                    range.map(|i| v.row(i, p, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scroll.clone())
            .size_full()
            .pl(px(5.))
            .pr(px(9.));
            body = body.child(list).child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.scroll)),
            );
        } else {
            let message = if self.loading || self.filtering.is_some() {
                tr("正在加载")
            } else if let Some(error) = self.error {
                error
            } else if self.current.as_os_str().is_empty() {
                tr("选择一个标签页或磁盘, 也可以输入路径")
            } else if !self.folders.is_empty() {
                tr("没有匹配的子文件夹")
            } else {
                tr("当前目录没有可浏览的子文件夹")
            };
            body = body
                .flex()
                .flex_col()
                .gap_2()
                .items_center()
                .justify_center()
                .text_color(if self.error.is_some() {
                    p.error
                } else {
                    p.muted
                })
                .child(icon("folder").size(px(26.)))
                .child(message);
        }
        div()
            .flex()
            .flex_col()
            .h_full()
            .min_w_0()
            .flex_1()
            .bg(p.canvas)
            .child(head)
            .child(body)
    }

    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if k == "l" && (m.control || (cfg!(target_os = "macos") && m.platform)) {
            self.address.update(cx, |f, cx| f.focus(w, cx));
        } else if !self.focus.is_focused(w) {
            return;
        } else {
            match k {
                "backspace" => self.up(w, cx),
                "left" if m.alt => self.back(w, cx),
                "up" | "down" if !self.visible.is_empty() => {
                    let next = match self.selected {
                        Some(i) if k == "up" => i.saturating_sub(1),
                        Some(i) => (i + 1).min(self.visible.len() - 1),
                        None => 0,
                    };
                    self.select(Some(next), w, cx);
                    self.scroll.scroll_to_item(next, ScrollStrategy::Center);
                }
                "enter" if !e.is_held => self.confirm(w, cx),
                "right" if self.selected.is_some() => {
                    if let Some(&i) = self.selected.and_then(|i| self.visible.get(i)) {
                        self.enter(i, w, cx);
                    }
                }
                _ => return,
            }
        }
        cx.stop_propagation();
    }
}

impl Render for Picker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(Theme::global(cx).is_dark());
        let target = self.target(cx);
        let address = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_none()
            .child(
                nav("back", "back", "后退", !self.history.is_empty(), p)
                    .on_click(cx.listener(|v, _, w, cx| v.back(w, cx))),
            )
            .child(
                nav("up", "up", "返回上级", self.current.parent().is_some(), p)
                    .on_click(cx.listener(|v, _, w, cx| v.up(w, cx))),
            )
            .child(
                div().ml(px(3.)).flex_1().min_w_0().child(
                    Input::new(&self.address)
                        .small()
                        .prefix(icon("folder").size(px(16.))),
                ),
            )
            .child(
                nav("go", "forward", "前往路径", true, p)
                    .on_click(cx.listener(|v, _, w, cx| v.go(w, cx))),
            );
        let content = div()
            .flex_1()
            .min_h_0()
            .flex()
            .w_full()
            .border_1()
            .border_color(p.border)
            .rounded(theme::RADIUS)
            .overflow_hidden()
            .child(self.locations(p, cx))
            .child(self.folders_view(p, cx));
        let title = target.display().to_string();
        let short = path_tail(
            &target,
            ((f32::from(w.viewport_size().width) - 265.) / 8.).max(18.) as usize,
        );
        let footer_error = self.error.filter(|_| !self.visible.is_empty());
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(
                div()
                    .id("usage-target")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(tr("分析位置")),
                    )
                    .child(
                        div()
                            .truncate()
                            .when(footer_error.is_some(), |d| d.text_color(p.error))
                            .child(footer_error.map(str::to_owned).unwrap_or(short)),
                    )
                    .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx)),
            )
            .when(self.selected.is_some(), |d| {
                d.child(
                    nav("reset", "close", "重新选择当前目录", true, p)
                        .on_click(cx.listener(|v, _, w, cx| v.select(None, w, cx))),
                )
            })
            .child(
                Button::new("cancel")
                    .small()
                    .label(tr("取消"))
                    .on_click(|_, w, _| w.remove_window()),
            )
            .child(
                Button::new("start")
                    .small()
                    .primary()
                    .disabled(target.as_os_str().is_empty() || self.confirming)
                    .label(tr("开始分析"))
                    .on_click(cx.listener(|v, _, w, cx| v.confirm(w, cx))),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(address)
            .child(content)
            .child(footer)
    }
}
