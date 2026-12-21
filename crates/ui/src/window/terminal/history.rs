use super::*;

// 仅从默认提示符已经回显的命令行取值. 不收集原始按键, 密码输入或备用屏幕
fn echoed_command(screen: &vt100::Screen, kind: TerminalKind) -> Option<String> {
    if screen.alternate_screen() || screen.scrollback() != 0 || screen.hide_cursor() {
        return None;
    }
    let (row, _) = screen.cursor_position();
    let mut start = row;
    while start > 0 && screen.row_wrapped(start - 1) {
        start -= 1;
    }
    if row - start > 12 || screen.row_wrapped(row) {
        return None;
    }
    let line = screen.contents_between(start, 0, row, screen.size().1.get());
    let text = prompt_command(&line, kind)?;
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

#[cfg(target_os = "macos")]
fn prompt_command(line: &str, kind: TerminalKind) -> Option<&str> {
    let (prefix, delimiter) = match kind {
        Zsh => ("zsh ", " % "),
        Bash => ("bash ", " $ "),
    };
    let (dir, command) = line.strip_prefix(prefix)?.split_once(delimiter)?;
    (dir.starts_with('/') || dir.starts_with('~')).then_some(command)
}

#[cfg(windows)]
fn prompt_command(line: &str, kind: TerminalKind) -> Option<&str> {
    let line = match kind {
        Cmd => line,
        PowerShell => line.strip_prefix("PS ")?,
    };
    let (path, args) = line.split_once('>')?;
    if !Path::new(path).is_absolute() {
        return None;
    }
    if kind == PowerShell {
        args.strip_prefix(' ')
    } else {
        Some(args)
    }
}

impl Tab {
    pub(super) fn enter_direct(&mut self) {
        let command = self
            .session
            .screen
            .lock()
            .ok()
            .and_then(|s| echoed_command(s.parser.screen(), self.kind));
        if self.send(vec![b'\r'])
            && let Some(command) = command
        {
            self.record_command(command);
        }
    }
    pub(super) fn record_command(&mut self, command: String) {
        if !command.trim().is_empty()
            && !command.starts_with(' ')
            && command.len() <= 2048
            && self.history.back() != Some(&command)
        {
            self.history.push_back(command);
            if self.history.len() > 100 {
                self.history.pop_front();
            }
            self.previous = None;
            self.history_scroll.set_offset(Point::default());
        }
    }

    pub(super) fn history_panel(
        &self,
        width: f32,
        p: Palette,
        cx: &mut Context<Workspace>,
    ) -> impl IntoElement + use<> {
        let id = self.id;
        let mut list = div()
            .id(("history-list", id))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.history_scroll)
            .pr(px(11.));
        if self.history.is_empty() {
            list = list.child(
                div()
                    .p(px(8.))
                    .text_color(p.muted)
                    .child(xfm_core::tr("当前会话暂无命令")),
            );
        }
        for (i, cmd) in self.history.iter().rev().enumerate() {
            let value = cmd.clone();
            let tooltip = value.clone();
            list = list.child(
                div()
                    .id(("command", i))
                    .h(px(25.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .child(
                        div()
                            .truncate()
                            .font_family(view::FONT)
                            .child(value.replace(['\n', '\r'], " ")),
                    )
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(t) = this.console_mut().filter(|t| t.id == id) {
                            t.history_open = false;
                            t.previous = None;
                            t.notice.clear();
                            if t.input.read(cx).value().is_empty() {
                                t.fill(value.clone(), w, cx);
                            } else {
                                t.direct = false;
                                t.input.update(cx, |i, cx| i.insert(value.clone(), w, cx));
                                t.focus(w, cx);
                                cx.notify();
                            }
                        }
                    })),
            );
        }
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(12.))
            .w(px((width - 16.).clamp(0., 278.)))
            .occlude()
            .bg(p.sidebar)
            .text_color(p.text)
            .text_size(theme::SMALL_TEXT)
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(6.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .bg(p.chrome)
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().flex_1().truncate().child(xfm_core::i18n::render(
                        "命令历史 ({})",
                        &[format!("{}", self.history.len())],
                    )))
                    .child(
                        Button::new("clear-console-history")
                            .ghost()
                            .xsmall()
                            .label(xfm_core::tr("清空"))
                            .disabled(self.history.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(t) = this.console_mut() {
                                    t.history.clear();
                                    t.previous = None;
                                    t.draft.clear();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        tool(
                            "close-console-history",
                            "close",
                            Some(xfm_core::tr("收起历史")),
                        )
                        .xsmall()
                        .on_click(cx.listener(|this, _, w, cx| {
                            if let Some(t) = this.console_mut() {
                                t.history_open = false;
                                t.focus(w, cx);
                                cx.notify();
                            }
                        })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Scrollbar::vertical(&self.history_scroll)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn recognizes_only_mac_shell_prompts() {
        assert_eq!(
            prompt_command("zsh ~/中文 目录 % echo hi", Zsh),
            Some("echo hi")
        );
        assert_eq!(prompt_command("bash /tmp $ pwd", Bash), Some("pwd"));
        assert_eq!(prompt_command("Password: ", Bash), None);
        assert_eq!(prompt_command("zsh prompt % secret", Zsh), None);
    }
    #[cfg(windows)]
    #[test]
    fn reads_only_visible_default_prompts() {
        let read = |line: &str, kind| {
            let mut p = vt100::Parser::new(session::dim(4), session::dim(40), 128);
            p.process(line.as_bytes());
            echoed_command(p.screen(), kind)
        };
        assert_eq!(
            read(r"PS C:\目录> echo 成功", PowerShell).as_deref(),
            Some("echo 成功")
        );
        assert_eq!(
            read(r"D:\my dir>dir *.txt", Cmd).as_deref(),
            Some("dir *.txt")
        );
        assert_eq!(read("Password: ", Cmd), None);
        assert_eq!(read(r"C:\>", Cmd), None);
        assert_eq!(read("\x1b[?1049hC:\\>skip", Cmd), None);
    }
}
