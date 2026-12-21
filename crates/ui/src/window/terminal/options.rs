use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{dialog::Dialog, menu::PopupMenu};

pub(super) fn prompt(
    drag: &Rc<DialogDrag>,
    dialog: Dialog,
    w: &Window,
    title: &'static str,
) -> Dialog {
    let header = div()
        .id("terminal-dialog-title")
        .h(px(21.))
        .flex()
        .items_center()
        .child(title);
    drag.place(dialog, w, header, px(450.), px(122.))
        .px(px(16.))
        .py(px(12.))
        .gap(px(9.))
        .confirm()
}

impl Workspace {
    pub(in crate::window) fn close_tool_panel(
        &mut self,
        page: tools::ToolPage,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(page, tools::ToolPage::Terminal(_)) {
            self.close_tool_tab(page, w, cx);
            return;
        }
        let Some(tab) = self.console_tab() else {
            self.close_tool_tab(page, w, cx);
            return;
        };
        let id = tab.id;
        match self.desktop.terminal_close {
            TerminalClose::Hide => return self.hide_terminal(id, false, w, cx),
            TerminalClose::EndCurrent => return self.hide_terminal(id, true, w, cx),
            TerminalClose::Ask if !tab.alive() => return self.hide_terminal(id, true, w, cx),
            TerminalClose::Ask => {}
        }
        let name = tab.title(self.stacked);
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("terminal-option", true, cx);
        w.open_dialog(cx, move |dialog, w, _| {
            let hide = owner.clone();
            let end = owner.clone();
            prompt(&drag, dialog, w, xfm_core::tr("关闭终端标签"))
                .child(xfm_core::i18n::render(
                    "结束 {name} 将中断该会话中运行的任务",
                    std::slice::from_ref(&name),
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(xfm_core::tr("仅隐藏"))
                        .cancel_text(xfm_core::tr("取消")),
                )
                .footer(move |ok, cancel, w, cx| {
                    let view = end.clone();
                    vec![
                        cancel(w, cx),
                        Button::new("end-current")
                            .label(xfm_core::tr("结束并关闭"))
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ =
                                    view.update(cx, |this, cx| this.hide_terminal(id, true, w, cx));
                            })
                            .into_any_element(),
                        ok(w, cx),
                    ]
                })
                .on_ok(move |_, w, cx| {
                    let view = hide.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = view.update(cx, |this, cx| this.hide_terminal(id, false, w, cx));
                    });
                    true
                })
        })
    }

    fn hide_terminal(&mut self, id: usize, end: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.tools.terminal() != Some(id) || !self.tools.visible {
            return;
        }
        if end {
            self.remove_console(id, w, cx);
        } else {
            self.close_tool_tab(tools::ToolPage::Terminal(id), w, cx);
        }
    }

    fn restore_cursor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.console_mut() {
            t.cursor_on = true;
            t.selection = None;
            if !t.direct {
                t.notice = xfm_core::tr("光标样式应用于光标输入模式").into();
            }
        }
        let view = cx.weak_entity();
        w.on_next_frame(move |w, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.tools.visible && !w.has_active_dialog(cx) {
                    this.focus_console(w, cx);
                    cx.notify();
                }
            });
        });
    }

    fn set_panel_close(&mut self, mode: TerminalClose, w: &mut Window, cx: &mut Context<Self>) {
        if mode == TerminalClose::EndCurrent && self.desktop.terminal_close != mode {
            let view = cx.weak_entity();
            let drag = DialogDrag::named("terminal-option", true, cx);
            w.open_dialog(cx, move |d, w, _| {
                let view = view.clone();
                prompt(&drag, d, w, xfm_core::tr("关闭终端标签时自动结束当前会话"))
                    .child(xfm_core::tr(
                        "点击终端右上角的 x 将直接结束当前任务, 隐藏面板快捷键仍保留会话",
                    ))
                    .button_props(
                        DialogButtonProps::default()
                            .ok_text(xfm_core::tr("启用"))
                            .cancel_text(xfm_core::tr("取消")),
                    )
                    .on_ok(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.desktop.terminal_close = mode;
                            this.remember(w);
                            cx.notify()
                        });
                        true
                    })
            })
        } else {
            self.desktop.terminal_close = mode;
            self.remember(w);
            cx.notify()
        }
    }
}

impl Tab {
    pub(super) fn title(&self, stacked: bool) -> String {
        format!(
            "{} {} | {}",
            label(self.kind),
            self.id,
            self.origin.pane.label(stacked)
        )
    }
}

// 菜单在 Workspace 渲染结束后才会打开, 只捕获所需设置和弱引用
#[derive(Clone)]
pub(super) struct Options {
    owner: gpui::WeakEntity<Workspace>,
    close: TerminalClose,
    cursor: TerminalCursor,
    blink: bool,
    lines: usize,
    direct: bool,
}

impl Options {
    pub(super) fn new(view: &Workspace, cx: &Context<Workspace>) -> Self {
        let d = &view.desktop;
        Self {
            owner: cx.weak_entity(),
            close: d.terminal_close,
            cursor: d.terminal_cursor,
            blink: d.terminal_blink,
            lines: d.terminal_lines,
            direct: d.terminal_direct,
        }
    }
    pub(super) fn menu(
        &self,
        menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let a = self.clone();
        let b = self.clone();
        let c = self.clone();
        let d = self.clone();
        menu.item(
            PopupMenuItem::new(xfm_core::tr("新会话默认在光标处输入"))
                .checked(a.direct)
                .on_click(move |_, w, cx| {
                    let _ = a.owner.update(cx, |this, cx| {
                        this.desktop.terminal_direct = !a.direct;
                        this.remember(w);
                        cx.notify()
                    });
                }),
        )
        .submenu(
            xfm_core::tr("光标样式"),
            w,
            cx,
            move |mut menu, _, _| {
                for (value, name) in [
                    (TerminalCursor::Block, xfm_core::tr("块状")),
                    (TerminalCursor::Bar, xfm_core::tr("竖线")),
                    (TerminalCursor::Underline, xfm_core::tr("下划线")),
                ] {
                    let view = b.owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(b.cursor == value)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.desktop.terminal_cursor = value;
                                    this.restore_cursor(w, cx);
                                    this.remember(w);
                                    cx.notify()
                                });
                            }),
                    );
                }
                let view = b.owner.clone();
                let blink = b.blink;
                menu.separator().item(
                    PopupMenuItem::new(xfm_core::tr("闪烁"))
                        .checked(blink)
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.desktop.terminal_blink = !blink;
                                this.restore_cursor(w, cx);
                                this.remember(w);
                                cx.notify()
                            });
                        }),
                )
            },
        )
        .submenu(
            xfm_core::tr("点击终端右上角 x 时"),
            w,
            cx,
            move |mut menu, _, _| {
                for (mode, name) in [
                    (TerminalClose::Ask, xfm_core::tr("每次询问")),
                    (TerminalClose::Hide, xfm_core::tr("仅隐藏")),
                    (TerminalClose::EndCurrent, xfm_core::tr("结束当前会话")),
                ] {
                    let view = c.owner.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(c.close == mode).on_click(
                        move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| this.set_panel_close(mode, w, cx));
                        },
                    ));
                }
                menu
            },
        )
        .submenu(
            xfm_core::tr("新会话回滚上限"),
            w,
            cx,
            move |mut menu, _, _| {
                for n in [100, 500, 2000, 5000, 10000] {
                    let view = d.owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(xfm_core::i18n::render("{n} 行", &[format!("{}", n)]))
                            .checked(d.lines == n)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.desktop.terminal_lines = n;
                                    this.remember(w);
                                    cx.notify()
                                });
                            }),
                    );
                }
                menu
            },
        )
    }
}
