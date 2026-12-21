use super::*;
use gpui::{ClipboardItem, HighlightStyle, Hsla, ScrollWheelEvent, StyledText, canvas, rgb};
use gpui_component::input::{Enter, Input, MoveDown, MoveUp};
use std::ops::Range;
use vt100::Color;

#[cfg(windows)]
pub(super) const FONT: &str = "Consolas";
#[cfg(target_os = "macos")]
pub(super) const FONT: &str = "Menlo";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InsertAction {
    Paste,
    Copy,
}

fn insert_action(key: &gpui::Keystroke) -> Option<InsertAction> {
    let m = key.modifiers;
    if !cfg!(windows) || key.key != "insert" || m.alt || m.platform {
        return None;
    }
    match (m.shift, m.control) {
        (true, false) => Some(InsertAction::Paste),
        (false, true) => Some(InsertAction::Copy),
        _ => None,
    }
}

const FONT_SIZE: f32 = 14.;
pub(super) fn cell_width(cx: &App) -> f32 {
    let fonts = cx.text_system();
    let id = fonts.resolve_font(&gpui::font(FONT));
    fonts
        .advance(id, px(FONT_SIZE), '0')
        .map(|s| f32::from(s.width))
        .unwrap_or(8.)
        .max(1.)
}
pub(super) const HEIGHT: f32 = 19.;
const BG: u32 = 0x101722;
const FG: u32 = 0xdce5f0;
fn paint_cursor(w: &mut Window, mut rect: Bounds<Pixels>, style: TerminalCursor) {
    let color = match style {
        TerminalCursor::Block => gpui::rgba(0xcbe2ffac),
        TerminalCursor::Bar => {
            rect.size.width = px(2.);
            gpui::rgba(0xe1edffff)
        }
        TerminalCursor::Underline => {
            rect.origin.y += rect.size.height - px(2.);
            rect.size.height = px(2.);
            gpui::rgba(0xe1edffff)
        }
    };
    w.paint_quad(gpui::fill(rect, color));
}

// 仅焦点所在的可见会话在绘制时续订定时器, 隐藏后不会持续刷新窗口
fn schedule_blink(
    owner: gpui::WeakEntity<Workspace>,
    id: usize,
    pending: Rc<Cell<bool>>,
    w: &Window,
    cx: &App,
) {
    let timer = cx
        .background_executor()
        .timer(std::time::Duration::from_millis(550));
    w.spawn(cx, async move |cx| {
        timer.await;
        pending.set(false);
        let _ = owner.update_in(cx, |this, w, cx| {
            if this.tools.visible
                && w.is_window_active()
                && this.desktop.terminal_blink
                && let Some(t) = this.console_mut()
                && t.id == id
                && t.direct
                && t.focus.is_focused(w)
            {
                t.cursor_on = !t.cursor_on;
                cx.notify();
            }
        });
    })
    .detach();
}
fn color(c: Color, default: u32) -> Hsla {
    const ANSI: [u32; 16] = [
        0x1b2230, 0xd9565b, 0x46b874, 0xe6b75a, 0x5189e8, 0xb586ed, 0x46bcc8, 0xc2cedd, 0x728399,
        0xff8389, 0x7be79c, 0xffda83, 0x82b3ff, 0xdbacff, 0x89edf2, 0xf6f8ff,
    ];
    let pack = |r: u8, g: u8, b: u8| u32::from_be_bytes([0, r, g, b]);
    rgb(match c {
        Color::Default => default,
        Color::Rgb(r, g, b) => pack(r, g, b),
        Color::Idx(i @ 0..=15) => ANSI[i as usize],
        Color::Idx(i @ 16..=231) => {
            let channel = |x: u8| if x == 0 { 0 } else { 55 + 40 * x };
            let n = i - 16;
            pack(channel(n / 36), channel(n / 6 % 6), channel(n % 6))
        }
        Color::Idx(i) => {
            let v = 8 + (i - 232) * 10;
            pack(v, v, v)
        }
    })
    .into()
}

impl Tab {
    fn selection(&self, rev: u64) -> Option<(Position, Position)> {
        self.selection
            .filter(|s| s.2 == rev && s.0 != s.1)
            .map(|(a, b, _)| (a.min(b), a.max(b)))
    }
    fn copy(&self, cx: &mut Context<Workspace>) {
        let Ok(s) = self.session.screen.lock() else {
            return;
        };
        let screen = s.parser.screen();
        let text = if let Some(((r, c), (y, x))) = self.selection(s.revision) {
            screen.contents_between(r, c, y, x + 1)
        } else {
            screen.contents()
        };
        drop(s);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
    fn select(&mut self, pos: Point<Pixels>, start: bool, cx: &mut Context<Workspace>) {
        let Some(bounds) = self.bounds.get() else {
            return;
        };
        let Ok(s) = self.session.screen.lock() else {
            return;
        };
        let (rows, cols) = s.parser.screen().size();
        let p = (
            ((f32::from(pos.y - bounds.origin.y) / HEIGHT) as u16).min(rows.get() - 1),
            ((f32::from(pos.x - bounds.origin.x) / self.cell_width) as u16).min(cols.get() - 1),
        );
        if start {
            self.selection = Some((p, p, s.revision));
        } else if let Some(prev) = &mut self.selection {
            prev.1 = p;
        }
        cx.notify()
    }
    fn snapshot(&self) -> (StyledText, String, bool, Option<usize>) {
        let Ok(state) = self.session.screen.lock() else {
            return (
                StyledText::new(""),
                xfm_core::tr("终端已停止").into(),
                true,
                None,
            );
        };
        let screen = state.parser.screen();
        let (rows, cols) = screen.size();
        let mut text = String::new();
        let mut runs: Vec<(Range<usize>, HighlightStyle)> = vec![];
        let selection = self.selection(state.revision);
        let mut caret = None;
        let cursor =
            self.direct && !state.ended && !screen.hide_cursor() && screen.scrollback() == 0;
        for y in 0..rows.get() {
            if y > 0 {
                text.push('\n');
            }
            for x in 0..cols.get() {
                let Some(cell) = screen.cell(y, x) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let start = text.len();
                if cell.contents().is_empty() {
                    text.push(' ')
                } else {
                    text.push_str(cell.contents())
                }
                let mut fg = color(cell.fgcolor(), FG);
                let mut bg = color(cell.bgcolor(), BG);
                if cursor && screen.cursor_position() == (y, x) {
                    caret = Some(start);
                }
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if selection.is_some_and(|(a, b)| a <= (y, x) && (y, x) <= b) {
                    bg = rgb(0x365885).into();
                    fg = rgb(0xffffff).into();
                }
                let style = HighlightStyle {
                    color: Some(fg),
                    background_color: (bg != rgb(BG).into()).then_some(bg),
                    font_weight: cell.bold().then_some(gpui::FontWeight::BOLD),
                    ..Default::default()
                };
                if let Some((range, last)) = runs.last_mut()
                    && *last == style
                    && range.end == start
                {
                    range.end = text.len();
                } else {
                    runs.push((start..text.len(), style))
                }
            }
        }
        let msg = if self.direct && !self.composition.is_empty() {
            self.composition.clone()
        } else if !state.status.is_empty() {
            state.status.clone()
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if screen.scrollback() > 0 {
            xfm_core::i18n::render(
                "回滚 {} / {} 行",
                &[
                    format!("{}", screen.scrollback()),
                    format!("{}", screen.scrollback_len()),
                ],
            )
        } else {
            String::new()
        };
        (
            StyledText::new(text).with_highlights(runs),
            msg,
            state.ended,
            caret,
        )
    }
    fn copy_or_interrupt(&mut self, cx: &mut Context<Workspace>) {
        if self.selection.is_some_and(|(a, b, r)| {
            a != b && self.session.screen.lock().is_ok_and(|s| s.revision == r)
        }) {
            self.copy(cx);
            self.selection = None;
        } else {
            self.send(vec![3]);
        }
    }
    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Workspace>) {
        let k = &event.keystroke;
        let m = k.modifiers;
        let key = k.key.as_str();
        // 只处理终端内部的 Insert 组合. Ctrl+Insert 无选区时也绝不发送中断信号.
        if let Some(action) = insert_action(k) {
            if action == InsertAction::Paste {
                self.paste(w, cx);
            } else if self.direct || self.input.read(cx).value().is_empty() {
                self.copy(cx);
            } else {
                w.dispatch_action(Box::new(gpui_component::input::Copy), cx);
            }
        } else if self.direct && m.platform && key == "c" {
            self.copy(cx);
        } else if self.direct && m.platform && key == "v" {
            self.paste(w, cx);
        } else if self.history_open && key == "escape" {
            self.history_open = false;
        } else if m.control && m.shift && key == "c" {
            self.copy(cx);
        } else if m.control
            && !m.shift
            && key == "c"
            && (self.direct || self.input.read(cx).value().is_empty())
        {
            self.copy_or_interrupt(cx);
        } else if self.direct {
            if m.shift && key == "enter" {
                self.notice = xfm_core::tr("请切换到输入栏, 用 Shift+Enter 编辑多行命令").into();
            } else if m.control && key == "v" {
                self.paste(w, cx);
            } else if key == "escape" {
                self.direct = false;
                self.focus(w, cx);
            } else if m.control && key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
                self.send(vec![key.as_bytes()[0] & 31]);
            } else if !m.control && !m.alt && key == "enter" {
                self.enter_direct();
            } else if !m.control && !m.alt {
                let data = match key {
                    "backspace" => "\x7f",
                    "tab" => "\t",
                    "up" => "\x1b[A",
                    "down" => "\x1b[B",
                    "left" => "\x1b[D",
                    "right" => "\x1b[C",
                    "home" => "\x1b[H",
                    "end" => "\x1b[F",
                    "delete" => "\x1b[3~",
                    // 可打印字符由 Windows WM_CHAR 和 IME 提交, 避免重复输入
                    _ => return,
                };
                self.send(data.as_bytes().to_vec());
            }
        } else if m.shift && key == "enter" {
            self.input.update(cx, |i, cx| i.replace("\n", w, cx));
            self.notice = xfm_core::tr("Ctrl+Enter 执行全部命令").into();
        } else if (m.control || m.platform) && key == "enter" {
            self.submit(w, cx);
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify()
    }
}

impl Workspace {
    fn recall_command(&mut self, up: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.console_mut()
            && !t.direct
            && !t.input.read(cx).value().contains('\n')
        {
            cx.stop_propagation();
            t.recall(up, w, cx);
        }
    }
    pub(super) fn terminal_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        let sessions = self
            .consoles
            .tabs
            .iter()
            .map(|t| (t.id, t.title(self.stacked)))
            .collect::<Vec<_>>();
        let current = self.tools.terminal();
        let alternate = self.desktop.alternate_shell;
        let opts = options::Options::new(self, cx);
        ToolbarMenuTrigger(
            tool("new-terminal", "plus", None).xsmall(),
            xfm_core::tr("新建终端和设置"),
        )
        .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, w, cx| {
            for kind in SHELLS {
                let view = owner.clone();
                menu = menu.item(
                    PopupMenuItem::new(xfm_core::i18n::render(
                        "新建 {}",
                        &[label(kind).to_string()],
                    ))
                    .on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| this.create_console(kind, w, cx));
                    }),
                );
            }
            let view = owner.clone();
            menu = menu.separator().item(
                PopupMenuItem::new(xfm_core::i18n::render(
                    "默认使用 {}",
                    &[label(SHELLS[1]).to_string()],
                ))
                .checked(alternate)
                .on_click(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.desktop.alternate_shell = !alternate;
                        this.remember(w);
                        cx.notify()
                    });
                }),
            );
            menu = opts.menu(menu, w, cx);
            if sessions.len() > 1 {
                let sessions = sessions.clone();
                let owner = owner.clone();
                menu = menu.separator().submenu(
                    xfm_core::tr("切换会话"),
                    w,
                    cx,
                    move |mut sub, _, _| {
                        for (id, title) in &sessions {
                            let id = *id;
                            let view = owner.clone();
                            sub = sub.item(
                                PopupMenuItem::new(title.clone())
                                    .checked(current == Some(id))
                                    .on_click(move |_, w, cx| {
                                        let _ = view
                                            .update(cx, |this, cx| this.switch_console(id, w, cx));
                                    }),
                            );
                        }
                        sub
                    },
                );
            }
            // gpui-component 的滚动菜单会裁掉嵌套子菜单
            menu
        })
    }

    pub(in crate::window) fn console_view(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let tab = self.console_tab()?;
        let (text, status, ended, caret) = tab.snapshot();
        let layout = text.layout().clone();
        let focus = tab.focus.clone();
        let marked = tab.composition.clone();
        let direct = tab.direct;
        let style = self.desktop.terminal_cursor;
        let blink = self.desktop.terminal_blink;
        let pending = tab.blink_pending.clone();
        let cursor_on = tab.cursor_on;
        let id = tab.id;
        let owner = cx.weak_entity();
        let bounds = tab.bounds.clone();
        let target = self.consoles.target.clone();
        let last = tab.size.get();
        let cell_width = tab.cell_width;
        let scroll = scroll::Scrollback {
            screen: tab.session.screen.clone(),
            bounds: bounds.clone(),
        };
        let output = div()
            .id(("console-output", id))
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&tab.focus)
            .font_family(FONT)
            .text_size(px(FONT_SIZE))
            .line_height(px(HEIGHT))
            .whitespace_nowrap()
            .text_color(rgb(FG))
            .child(text)
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, cx| {
                        bounds.set(Some(b));
                        if direct && !ended && focus.is_focused(w) {
                            let pos = caret.and_then(|ix| layout.position_for_index(ix));
                            let caret = Bounds::new(
                                pos.unwrap_or(b.origin),
                                gpui::size(px(cell_width), px(HEIGHT)),
                            );
                            w.handle_input(
                                &focus,
                                input::ConsoleInput {
                                    owner: owner.clone(),
                                    id,
                                    caret,
                                    marked,
                                },
                                cx,
                            );
                            if pos.is_some() {
                                if cursor_on || !blink {
                                    paint_cursor(w, caret, style);
                                }
                                if blink && w.is_window_active() && !pending.replace(true) {
                                    schedule_blink(owner.clone(), id, pending, w, cx);
                                }
                            }
                        }
                        let cols = ((f32::from(b.size.width) / cell_width) as u16).clamp(2, 320);
                        let rows = ((f32::from(b.size.height) / HEIGHT) as u16).clamp(2, 128);
                        if last != (cols, rows) && !ended {
                            w.on_next_frame(move |_, cx| {
                                let _ = owner.update(cx, |this, _| {
                                    if let Some(t) = this.console_tab().filter(|t| t.id == id)
                                        && t.session.resize(cols, rows)
                                    {
                                        t.size.set((cols, rows));
                                    }
                                });
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                if let Some(t) = this.console_mut()
                    && let Ok(mut state) = t.session.screen.lock()
                {
                    t.wheel += f32::from(e.delta.pixel_delta(px(HEIGHT)).y) / HEIGHT;
                    let delta = t.wheel.trunc() as isize;
                    t.wheel -= delta as f32;
                    let screen = state.parser.screen_mut();
                    screen.set_scrollback(screen.scrollback().saturating_add_signed(delta));
                    t.selection = None;
                    cx.notify()
                }
                cx.stop_propagation()
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    if let Some(t) = this.console_mut() {
                        t.history_open = false;
                        t.cursor_on = true;
                        t.select(e.position, true, cx);
                        t.focus(w, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left)
                    && this.file_drag.is_none()
                    && let Some(t) = this.console_mut()
                {
                    t.select(e.position, false, cx);
                }
            }));
        let history = tool(
            "console-history",
            "history",
            Some(xfm_core::tr("显示 / 隐藏命令历史")),
        )
        .xsmall()
        .selected(tab.history_open)
        .on_click(cx.listener(|this, _, w, cx| {
            if let Some(t) = this.console_mut() {
                t.history_open = !t.history_open;
                t.focus(w, cx);
                cx.notify();
            }
        }));
        let bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(2.))
            .py(px(3.))
            .px(px(4.))
            .bg(self.palette.header)
            .when(!ended, |b| {
                b.child(
                    tool(
                        "console-sync",
                        "refresh",
                        Some(xfm_core::tr("填入当前目录切换命令")),
                    )
                    .xsmall()
                    .on_click(cx.listener(|this, _, w, cx| this.sync_console(w, cx))),
                )
                .child(div().flex_1().min_w_0().overflow_hidden().when_else(
                    tab.direct,
                    |b| {
                        b.child(
                            div()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(self.palette.muted)
                                .child(xfm_core::tr("在光标处输入, Esc 切换到输入栏")),
                        )
                    },
                    |b| b.child(Input::new(&tab.input).small()),
                ))
                .when(!tab.direct, |b| {
                    b.child(
                        Button::new("console-run")
                            .ghost()
                            .xsmall()
                            .label(xfm_core::tr("执行"))
                            .tooltip(xfm_core::tr("执行输入栏全部命令 (Ctrl+Enter)"))
                            .on_click(cx.listener(|this, _, w, cx| {
                                if let Some(t) = this.console_mut()
                                    && !t.direct
                                {
                                    t.submit(w, cx)
                                }
                            })),
                    )
                })
                .child(history)
                .child(
                    Button::new("console-direct")
                        .ghost()
                        .xsmall()
                        .label(if tab.direct {
                            xfm_core::tr("输入栏")
                        } else {
                            xfm_core::tr("光标输入")
                        })
                        .on_click(cx.listener(|this, _, w, cx| {
                            if let Some(t) = this.console_mut() {
                                t.direct = !t.direct;
                                t.composition.clear();
                                t.focus(w, cx);
                                this.desktop.terminal_direct = t.direct;
                                this.remember(w);
                                cx.notify()
                            }
                        })),
                )
            })
            .child(
                tool(
                    "console-copy",
                    "copy",
                    Some(xfm_core::tr("复制选区或当前屏幕 (Ctrl+Shift+C)")),
                )
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(t) = this.console_tab() {
                        t.copy(cx)
                    }
                })),
            );
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .min_h_0()
                .flex_1()
                .overflow_hidden()
                .bg(rgb(BG))
                .key_context("XfmTerminal")
                .on_drop(
                    cx.listener(move |this, paths: &gpui::ExternalPaths, w, cx| {
                        if this.tools.visible
                            && this.tools.terminal() == Some(id)
                            && !w.has_active_dialog(cx)
                            && !paths.paths().is_empty()
                        {
                            this.insert_paths(paths.paths(), w, cx);
                        }
                    }),
                )
                .capture_action(cx.listener(|this, key: &Enter, w, cx| {
                    if let Some(t) = this.console_mut()
                        && !t.direct
                        && (key.secondary || !t.input.read(cx).value().contains(['\n', '\r']))
                    {
                        cx.stop_propagation();
                        t.submit(w, cx);
                    }
                }))
                .capture_action(
                    cx.listener(|this, _: &MoveUp, w, cx| this.recall_command(true, w, cx)),
                )
                .capture_action(
                    cx.listener(|this, _: &MoveDown, w, cx| this.recall_command(false, w, cx)),
                )
                .capture_action(cx.listener(|this, _: &gpui_component::input::Copy, _, cx| {
                    if let Some(t) = this.console_mut()
                        && t.input.read(cx).value().is_empty()
                    {
                        if cfg!(target_os = "macos") {
                            t.copy(cx)
                        } else {
                            t.copy_or_interrupt(cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if let Some(t) = this.console_mut() {
                        t.key(e, w, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .flex_1()
                        .relative()
                        .pl(px(6.))
                        .pr(px(12.))
                        .child(output)
                        .child(
                            div().absolute().inset_0().child(
                                Scrollbar::vertical(&scroll)
                                    .id(("terminal-scroll", id))
                                    .scrollbar_show(ScrollbarShow::Always),
                            ),
                        )
                        .when(tab.history_open, |body| {
                            body.child(tab.history_panel(width, self.palette, cx))
                        }),
                )
                .when(!status.is_empty() && !tab.history_open, |b| {
                    b.child(
                        div()
                            .absolute()
                            .bottom(px(34.))
                            .right(px(6.))
                            .bg(self.palette.chrome)
                            .text_color(self.palette.text)
                            .text_size(theme::SMALL_TEXT)
                            .px(px(6.))
                            .child(status),
                    )
                })
                .child(bar)
                .child(
                    canvas(|_, _, _| (), move |b, _, _, _| target.set(Some((id, b))))
                        .absolute()
                        .inset_0(),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn only_unambiguous_insert_shortcuts_use_terminal_clipboard() {
        let action = |s| insert_action(&gpui::Keystroke::parse(s).unwrap());
        assert_eq!(action("shift-insert"), Some(InsertAction::Paste));
        assert_eq!(action("ctrl-insert"), Some(InsertAction::Copy));
        for stroke in [
            "insert",
            "ctrl-shift-insert",
            "alt-insert",
            "alt-shift-insert",
            "ctrl-c",
            "ctrl-v",
            "ctrl-shift-v",
        ] {
            assert_eq!(action(stroke), None, "{stroke}");
        }
    }
    #[test]
    fn ansi_cube_grays_and_true_color() {
        for n in 0..=255 {
            let _ = color(Color::Idx(n), FG);
        }
        assert_eq!(color(Color::Idx(196), FG), Hsla::from(rgb(0xff0000)));
        assert_eq!(color(Color::Idx(255), FG), Hsla::from(rgb(0xeeeeee)));
        assert_eq!(color(Color::Rgb(1, 2, 3), FG), Hsla::from(rgb(0x010203)));
    }
    #[test]
    fn bounded_history_and_unicode() {
        let mut parser = vt100::Parser::new(session::dim(3), session::dim(12), 100);
        for n in 0..500 {
            parser.process(format!("line {n}\r\n").as_bytes());
        }
        parser.process("\x1b[38;5;196m中".as_bytes());
        let screen = parser.screen_mut();
        assert_eq!(screen.scrollback_len(), 100);
        assert_eq!(screen.cell(2, 0).unwrap().fgcolor(), Color::Idx(196));
        assert_eq!(screen.contents_between(2, 0, 2, 2), "中");
        screen.set_scrollback(500);
        assert_eq!(screen.scrollback(), 100);
        assert!(screen.contents().contains("line 398"));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_paths_stay_one_argument() {
        for shell in SHELLS {
            assert_eq!(
                quoted(shell, Path::new("/tmp/文 件/a'b $(x)")).unwrap(),
                r"'/tmp/文 件/a'\''b $(x)'"
            );
            assert!(quoted(shell, Path::new("/tmp/a\nb")).is_err());
        }
    }
    #[cfg(windows)]
    #[test]
    fn paths_are_arguments_not_input_events() {
        let path = Path::new(r"D:\文 件\a'b&c");
        assert_eq!(quoted(PowerShell, path).unwrap(), r"'D:\文 件\a''b&c'");
        assert_eq!(quoted(Cmd, path).unwrap(), "\"D:\\文 件\\a'b&c\"");
        assert!(quoted(Cmd, Path::new("%TEMP%")).is_err());
        assert!(quoted(PowerShell, Path::new("a\rb")).is_err());
    }
}
