use super::*;
use gpui::{MouseButton, ScrollHandle, anchored, deferred, point};

pub(super) struct Popup {
    items: Vec<Option<i16>>,
    index: usize,
    scroll: ScrollHandle,
}

fn label(offset: Option<i16>) -> String {
    let minutes =
        offset.unwrap_or_else(|| (chrono::Local::now().offset().local_minus_utc() / 60) as i16);
    format!("UTC{}", offset_text(minutes))
}

// 按固定偏移列出常用选项, 系统时区独立保存, 兼容旧版自定义分钟数
fn choices(query: &str, selected: Option<i16>) -> Vec<Option<i16>> {
    const FRACTIONS: [i16; 12] = [-570, -210, 210, 270, 330, 345, 390, 525, 570, 630, 765, 825];
    let text = query.trim().to_ascii_lowercase();
    let numeric = text.strip_prefix("utc").unwrap_or(&text).trim();
    let exact = parse_offset(numeric).flatten();
    let mut offsets: Vec<_> = (-12..=14)
        .map(|h| h * 60)
        .chain(FRACTIONS)
        .chain(selected)
        .chain(exact)
        .collect();
    offsets.sort_unstable();
    offsets.dedup();
    let mut matches = Vec::new();
    if text.is_empty()
        || [tr("自动"), tr("跟随系统")]
            .iter()
            .any(|name| name.to_lowercase().contains(&text))
    {
        matches.push(None);
    }
    for value in offsets {
        let visible = if numeric.is_empty() || exact == Some(value) {
            true
        } else {
            let canonical = offset_text(value);
            let short = canonical.replacen("+0", "+", 1).replacen("-0", "-", 1);
            [canonical, short].iter().any(|s| {
                s.starts_with(numeric)
                    || s.strip_prefix('+').is_some_and(|v| v.starts_with(numeric))
            })
        };
        if visible {
            matches.push(Some(value));
        }
    }
    matches
}

impl Popup {
    fn new(query: &str, selected: Option<i16>) -> Self {
        let items = choices(query, selected);
        let target = if query.is_empty() {
            selected
        } else {
            parse_offset(
                query
                    .trim()
                    .trim_start_matches("UTC")
                    .trim_start_matches("utc")
                    .trim(),
            )
            .flatten()
        };
        let index = items.iter().position(|v| *v == target).unwrap_or(0);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_top_of_item(index.saturating_sub(3));
        Self {
            items,
            index,
            scroll,
        }
    }
}

impl Settings {
    fn open_zone(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.lighting.popup = Some(Popup::new("", self.lighting.selection.get()));
        self.lighting.fields[4].update(cx, |field, cx| {
            field.set_value("", w, cx);
            field.focus(w, cx);
        });
        cx.notify();
    }

    fn finish_zone(&mut self, choice: Option<Option<i16>>, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(offset) = choice {
            self.lighting.selection.set(offset);
        }
        self.lighting.popup = None;
        w.blur();
        cx.notify();
    }

    pub(super) fn zone_event(
        &mut self,
        event: &InputEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.lighting.popup.as_ref() else {
            return;
        };
        match event {
            InputEvent::Change => {
                let query = self.lighting.fields[4].read(cx).value();
                self.lighting.popup = Some(Popup::new(&query, self.lighting.selection.get()));
            }
            InputEvent::Blur => self.lighting.popup = None,
            InputEvent::PressEnter { .. } => {
                if let Some(&offset) = menu.items.get(menu.index) {
                    self.finish_zone(Some(offset), w, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    pub(in crate::settings) fn zone_key(
        &mut self,
        e: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.lighting.popup.as_mut() else {
            return false;
        };
        match e.keystroke.key.as_str() {
            "escape" => self.finish_zone(None, w, cx),
            "up" | "down" => {
                menu.index = if e.keystroke.key == "up" {
                    menu.index.saturating_sub(1)
                } else {
                    (menu.index + 1).min(menu.items.len().saturating_sub(1))
                };
                menu.scroll.scroll_to_item(menu.index);
                cx.notify();
            }
            "enter" => {
                if let Some(&offset) = menu.items.get(menu.index) {
                    self.finish_zone(Some(offset), w, cx);
                }
            }
            _ => return false,
        }
        w.prevent_default();
        cx.stop_propagation();
        true
    }

    pub(super) fn zone_picker(&self, p: Palette, cx: &Context<Self>) -> Div {
        let width = px(120.);
        let group = div().flex().items_center().gap(px(4.)).child(tr("时区"));
        let Some(menu) = &self.lighting.popup else {
            return group.child(
                Button::new("theme-time-zone")
                    .small()
                    .w(width)
                    .label(label(self.lighting.selection.get()))
                    .dropdown_caret(true)
                    .on_click(cx.listener(|this, _, w, cx| this.open_zone(w, cx))),
            );
        };
        let list = div()
            .id("zone-choices")
            .w(width)
            .max_h(px(184.))
            .overflow_y_scroll()
            .track_scroll(&menu.scroll)
            .occlude()
            .shadow_sm()
            .border_1()
            .border_color(p.border)
            .rounded(theme::RADIUS)
            .text_color(p.text)
            .bg(p.canvas)
            .when(menu.items.is_empty(), |d| {
                d.child(div().px_2().h(theme::ROW).child(tr("没有匹配项")))
            })
            .children(menu.items.iter().copied().enumerate().map(|(i, offset)| {
                div()
                    .id(("zone-option", i))
                    .flex()
                    .items_center()
                    .h(theme::ROW)
                    .px_2()
                    .cursor_pointer()
                    .when(i == menu.index, |d| d.bg(p.selected))
                    .when(offset == self.lighting.selection.get(), |d| {
                        d.text_color(p.accent)
                    })
                    .hover(move |d| d.bg(p.hover))
                    .child(if offset.is_none() {
                        tr("自动").to_owned()
                    } else {
                        label(offset)
                    })
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.finish_zone(Some(offset), w, cx)),
                    )
            }));
        group.child(
            div()
                .relative()
                .w(width)
                // 空白处不会触发失焦. 列表单独浮在输入框外, 使用滚动区域实际位置排除内部点击
                .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, w, cx| {
                    if this
                        .lighting
                        .popup
                        .as_ref()
                        .is_some_and(|menu| !menu.scroll.bounds().contains(&event.position))
                    {
                        this.finish_zone(None, w, cx);
                    }
                }))
                .child(Input::new(&self.lighting.fields[4]).small().w_full())
                .child(
                    div().absolute().left_0().top_0().child(
                        deferred(anchored().offset(point(px(0.), theme::ROW)).child(list))
                            .with_priority(1),
                    ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_and_fractional_offsets() {
        for (input, expected) in [
            ("+8", 480),
            ("8", 480),
            ("-5", -300),
            ("+5:30", 330),
            ("5.5", 330),
            ("0", 0),
            ("UTC+05:45", 345),
            ("-3.5", -210),
            ("8.75", 525),
        ] {
            let menu = Popup::new(input, None);
            assert_eq!(menu.items.get(menu.index), Some(&Some(expected)));
        }
        for bad in ["14:30", "-13", "abc", "5.55", "25"] {
            assert!(choices(bad, None).is_empty());
        }
    }

    #[test]
    fn compact_caption_and_automatic_choice() {
        assert_eq!(label(Some(-210)), "UTC-03:30");
        assert_eq!(label(Some(840)), "UTC+14:00");
        assert_eq!(label(None).len(), 9);
        for name in [tr("自动"), tr("跟随系统")] {
            assert_eq!(choices(name, Some(480)), vec![None]);
        }
    }

    #[test]
    fn follow_system_and_fixed_utc_remain_distinct() {
        let items = choices("", Some(13));
        assert_eq!(items.first(), Some(&None));
        for v in [-720, -570, 0, 13, 345, 525, 825, 840] {
            assert!(items.contains(&Some(v)));
        }
        assert!(items.windows(2).all(|w| w[0] < w[1]));
    }
}
