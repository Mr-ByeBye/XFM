//! 选择锚点保存原文的字节位置. 差异占位, 行号和视觉折行不进入剪贴板
use super::*;
use gpui::{ClipboardItem, HighlightStyle, StyledText};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Selection {
    side: usize,
    anchor: usize,
    end: usize,
    pub dragging: bool,
}
impl Selection {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.end)..self.anchor.max(self.end)
    }
    pub fn selected(&self) -> bool {
        self.anchor != self.end
    }
    fn content<'a>(&self, diff: &'a Diff) -> Option<&'a str> {
        diff.text(self.side)?
            .get(self.range())
            .filter(|s| !s.is_empty())
    }
    pub fn select_all(&mut self, diff: &Diff) {
        self.anchor = 0;
        self.end = diff.text(self.side).map_or(0, str::len);
        self.dragging = false;
    }
}

// 每个制表符显示为 4 个空格. 点击展开区域时就近落在制表符前后
fn original_byte(text: &str, display: usize) -> usize {
    let mut byte = display;
    for (at, _) in text.match_indices('\t') {
        if byte <= at {
            break;
        }
        if byte < at + 4 {
            return at + usize::from(byte - at >= 2);
        }
        byte -= 3;
    }
    text.floor_char_boundary(byte.min(text.len()))
}
fn visual_byte(text: &str, byte: usize) -> usize {
    byte + text[..byte].matches('\t').count() * 3
}

impl Pair {
    pub(super) fn copy_selection(&self, cx: &mut Context<Self>) {
        if !self.originals
            && let Some(text) = self.diff.as_ref().and_then(|d| self.selection.content(d))
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }

    pub(super) fn selectable_piece(
        &self,
        span: Span<'_>,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let Span {
            side,
            start,
            text,
            left,
        } = span;
        let selected = self.selection.range();
        let from = selected.start.saturating_sub(start).min(text.len());
        let to = selected.end.saturating_sub(start).min(text.len());
        let mut styled = StyledText::new(text.replace('\t', "    "));
        if self.selection.side == side && from < to {
            styled = styled.with_highlights([(
                visual_byte(text, from)..visual_byte(text, to),
                HighlightStyle {
                    background_color: Some(p.accent),
                    color: Some(p.canvas),
                    ..Default::default()
                },
            )]);
        }
        let layout = styled.layout().clone();
        let text = gpui::SharedString::from(text.to_owned());
        let hit = move |pos: Point<Pixels>| {
            if text.is_empty() {
                return start;
            }
            let index = layout.index_for_position(pos).unwrap_or_else(|n| n);
            start + original_byte(&text, index)
        };
        let down = hit.clone();
        div()
            .min_w_0()
            .flex_1()
            .relative()
            .overflow_hidden()
            .h_full()
            .cursor_text()
            .child(
                div()
                    .absolute()
                    .left(left)
                    .whitespace_nowrap()
                    .line_height(px(24.))
                    .font_family(if cfg!(windows) { "Consolas" } else { "Menlo" })
                    .child(styled),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    v.focus.focus(w);
                    let byte = down(e.position);
                    if !e.modifiers.shift || v.selection.side != side {
                        v.selection.anchor = byte;
                    }
                    v.selection.side = side;
                    v.selection.end = byte;
                    v.selection.dragging = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                let selection = &mut v.selection;
                if !selection.dragging {
                    return;
                }
                selection.dragging = e.pressed_button == Some(MouseButton::Left);
                if selection.dragging && selection.side == side {
                    let byte = hit(e.position);
                    if selection.end != byte {
                        selection.end = byte;
                        cx.notify();
                    }
                }
            }))
    }
}
pub(super) struct Span<'a> {
    pub side: usize,
    pub start: usize,
    pub text: &'a str,
    pub left: Pixels,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_skips_padding_and_visual_breaks_and_keeps_tabs() {
        let a = "前\tABC中文\nlast";
        let diff = Diff::new(a.as_bytes().to_vec(), b"extra\nfirst\nlast".to_vec()).unwrap();
        let selection = Selection {
            side: 0,
            anchor: a.len() - 1,
            end: "前".len(),
            dragging: false,
        };
        assert_eq!(selection.content(&diff), Some("\tABC中文\nlas"));
        for (i, _) in a.char_indices() {
            assert_eq!(original_byte(a, visual_byte(a, i)), i);
        }
        assert_eq!(original_byte(a, 4), 3);
        assert_eq!(original_byte(a, 6), 4);
    }
}
