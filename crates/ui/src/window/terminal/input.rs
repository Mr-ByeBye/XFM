use super::*;
use gpui::{InputHandler, UTF16Selection, WeakEntity};
use std::ops::Range;

// ConPTY 接收 CR 表示一次 Enter, CRLF 只提交一次. 保留中间的空行
pub(super) fn command_bytes(text: &str) -> Option<Vec<u8>> {
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r'))
    {
        return None;
    }
    let mut data = text.replace("\r\n", "\r").replace('\n', "\r");
    if !data.ends_with('\r') {
        data.push('\r');
    }
    Some(data.into_bytes())
}

impl Tab {
    pub(super) fn paste(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        #[cfg(windows)]
        {
            let id = self.id;
            let direct = self.direct;
            cx.spawn_in(w, async move |weak, cx| {
                let _ = weak.update_in(cx, |v, w, cx| {
                    v.read_paste(true, false, w, cx, move |v, data, w, cx| {
                        if let xfm_platform::PasteData::Text(text) = data
                            && let Some(tab) = v.console_mut()
                            && tab.id == id
                            && tab.direct == direct
                            && (tab.focus.contains_focused(w, cx)
                                || gpui::Focusable::focus_handle(tab.input.read(cx), cx)
                                    .is_focused(w))
                        {
                            tab.paste_text(text, w, cx)
                        }
                    })
                });
            })
            .detach();
        }
        #[cfg(target_os = "macos")]
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.paste_text(text, w, cx)
        }
    }
    fn paste_text(&mut self, text: String, w: &mut Window, cx: &mut Context<Workspace>) {
        if text.len() > 32768 {
            self.notice = xfm_core::tr("粘贴内容过长").into();
            return;
        }
        if text.contains(['\r', '\n']) {
            if !self.input.read(cx).value().is_empty() {
                self.notice = xfm_core::tr("输入栏中还有草稿, 请先处理").into();
                return;
            }
            self.fill(text.replace("\r\n", "\n").replace('\r', "\n"), w, cx);
            self.notice = xfm_core::tr("已放入输入栏, 检查后按 Ctrl+Enter 执行").into();
        } else if text.chars().any(char::is_control) {
            self.notice = xfm_core::tr("粘贴内容含控制字符").into();
        } else if !text.is_empty() && !self.direct {
            self.input
                .update(cx, |input, cx| input.replace(text, w, cx));
        } else if !text.is_empty() {
            self.send(text.into_bytes());
        }
    }
}

// 每次绘制绑定具体会话, IME 提交晚于焦点变化时不能写进另一个 shell
pub(super) struct ConsoleInput {
    pub owner: WeakEntity<Workspace>,
    pub id: usize,
    pub caret: Bounds<Pixels>,
    pub marked: String,
}
impl ConsoleInput {
    fn change(&self, preedit: bool, text: &str, w: &mut Window, cx: &mut App) {
        let _ = self.owner.update(cx, |this, cx| {
            if this.tools.visible
                && let Some(tab) = this.console_mut()
                && tab.id == self.id
                && tab.direct
                && tab.focus.is_focused(w)
            {
                tab.composition.clear();
                if preedit {
                    tab.composition.push_str(text);
                } else if !text.is_empty() && !text.chars().any(char::is_control) {
                    tab.send(text.as_bytes().to_vec());
                }
                cx.notify();
            }
        });
    }
}
impl InputHandler for ConsoleInput {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        let text = self.marked.encode_utf16().collect::<Vec<_>>();
        String::from_utf16(text.get(r)?).ok()
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.marked.clear();
        self.change(false, text, w, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.marked = text.to_owned();
        self.change(true, text, w, cx);
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut App) {
        self.marked.clear();
        self.change(true, "", w, cx);
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        Some(self.caret)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn submit_preserves_line_breaks_without_doubling_enter() {
        for (source, expected) in [
            ("", "\r"),
            ("echo 甲\n\necho 乙", "echo 甲\r\recho 乙\r"),
            ("a\r\nb\r\n", "a\rb\r"),
            ("a\rb", "a\rb\r"),
        ] {
            assert_eq!(command_bytes(source), Some(expected.as_bytes().to_vec()));
        }
        assert_eq!(command_bytes("ok\x1b[2J"), None);
    }
}
