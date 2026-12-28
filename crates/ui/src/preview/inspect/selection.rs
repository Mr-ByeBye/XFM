//! 选区仅引用当前只读页, 翻页或重新读取时重置, 复制不再访问文件
use super::*;
use gpui::{ClipboardItem, MouseUpEvent};
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use std::fmt::Write;

pub(super) fn printable(byte: u8) -> char {
    if (32..=126).contains(&byte) {
        char::from(byte)
    } else {
        '.'
    }
}

fn content(data: &[u8], ascii: bool) -> String {
    if ascii {
        return data.iter().map(|&b| printable(b)).collect();
    }
    let mut text = String::with_capacity(data.len() * 3);
    for &byte in data {
        if !text.is_empty() {
            text.push(' ');
        }
        let _ = write!(text, "{byte:02X}");
    }
    text
}

fn span(anchor: u64, end: u64) -> (u64, usize) {
    (anchor.min(end), anchor.abs_diff(end) as usize + 1)
}

impl Inspector {
    fn select(&mut self, byte: u64, extend: bool) {
        let Some(page) = &mut self.page else { return };
        if !extend {
            self.anchor = byte;
        }
        (page.cursor, page.count) = span(self.anchor, byte);
        self.query = None;
        // 用户重新选取字节后, 作废旧查找令牌, 防止迟到的结果改写复制范围
        self.pending = None;
        self.message = "";
    }

    fn hit(&self, grid: view::Grid, pos: Point<Pixels>, drag: bool) -> Option<u64> {
        let page = self.page.as_ref()?;
        let scroll = self.scroll.0.borrow();
        let rel = pos - scroll.base_handle.bounds().origin - scroll.base_handle.offset();
        let index = grid.hit(rel.x.into(), rel.y.into(), page.data.len(), drag)?;
        Some(page.start + index as u64)
    }
}

impl Preview {
    pub(super) fn select_hex_page(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.inspector else { return };
        if let Some(page) = &s.page
            && !page.data.is_empty()
        {
            s.anchor = page.start;
            s.dragging = false;
            s.select(page.start + page.data.len() as u64 - 1, true);
            cx.notify();
        }
    }

    pub(super) fn copy_hex(&self, ascii: bool, cx: &mut Context<Self>) {
        let Some(page) = self.inspector.as_ref().and_then(|s| s.page.as_ref()) else {
            return;
        };
        let start = (page.cursor - page.start) as usize;
        if let Some(data) = page.data.get(start..start + page.count)
            && !data.is_empty()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(content(data, ascii)));
        }
    }

    pub(super) fn selectable_hex(
        table: gpui::UniformList,
        grid: view::Grid,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        let release =
            |v: &mut Preview, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Preview>| {
                if let Some(s) = &mut v.inspector {
                    s.dragging = false;
                }
            };
        div()
            .size_full()
            .cursor_text()
            .child(table)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    let Some(s) = &mut v.inspector else { return };
                    if let Some(byte) = s.hit(grid, e.position, false) {
                        w.prevent_default();
                        v.focus.focus(w);
                        s.select(byte, e.modifiers.shift);
                        s.dragging = true;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                let Some(s) = &mut v.inspector else { return };
                if s.dragging && e.pressed_button != Some(MouseButton::Left) {
                    s.dragging = false;
                }
                if s.dragging
                    && let Some(byte) = s.hit(grid, e.position, true)
                    && s.page
                        .as_ref()
                        .is_some_and(|p| (p.cursor, p.count) != span(s.anchor, byte))
                {
                    s.select(byte, true);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    let Some(s) = &mut v.inspector else { return };
                    v.focus.focus(w);
                    if let Some(byte) = s.hit(grid, e.position, false)
                        && s.page
                            .as_ref()
                            .is_some_and(|p| byte < p.cursor || byte - p.cursor >= p.count as u64)
                    {
                        s.select(byte, false);
                        cx.notify();
                    }
                }),
            )
            .context_menu(move |mut menu, _, _| {
                for (label, ascii) in [("复制为 HEX", false), ("复制为 ASCII", true)] {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |v, cx| {
                            v.focus.focus(w);
                            v.copy_hex(ascii, cx)
                        });
                    }));
                }
                let weak = weak.clone();
                menu.separator()
                    .item(
                        PopupMenuItem::new(tr("全选本页")).on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |v, cx| {
                                v.focus.focus(w);
                                v.select_hex_page(cx)
                            });
                        }),
                    )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{content, span};
    #[test]
    fn reversed_hex_ranges_and_ascii_are_display_independent() {
        let source = b"xxXFM-HEX\0\x7f\x80!abc";
        for (start, count) in [span(2, 12), span(12, 2)] {
            let selected = &source[start as usize..start as usize + count];
            assert_eq!(content(selected, false), "58 46 4D 2D 48 45 58 00 7F 80 21");
            assert_eq!(content(selected, true), "XFM-HEX...!");
        }
        assert_eq!(span(4096, 4096), (4096, 1));
        assert_eq!(content(&[0, 1, 15, 255], false), "00 01 0F FF");
    }
}
