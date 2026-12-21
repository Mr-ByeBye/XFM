mod history;
mod input;
mod options;
mod scroll;
mod session;
mod tabs;
mod view;
use super::*;
#[cfg(target_os = "macos")]
use TerminalKind::{Bash, Zsh};
#[cfg(windows)]
use TerminalKind::{Cmd, PowerShell};
use gpui::{Bounds, KeyDownEvent, Point};
use gpui_component::{WindowExt, dialog::DialogButtonProps, input::InputState};
use session::Session;
use std::{cell::Cell, collections::VecDeque, path::Path, rc::Rc};
use xfm_core::{TerminalClose, TerminalCursor};
use xfm_platform::TerminalKind;
#[cfg(windows)]
const SHELLS: [TerminalKind; 2] = [PowerShell, Cmd];
#[cfg(target_os = "macos")]
const SHELLS: [TerminalKind; 2] = [Zsh, Bash];

type Position = (u16, u16);
type DropTarget = Rc<Cell<Option<(usize, Bounds<Pixels>)>>>;
#[derive(Default)]
pub(crate) struct Deck {
    tabs: Vec<Tab>,
    next: usize,
    sequence: usize,
    strip: ScrollHandle,
    pub target: DropTarget,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Origin {
    pane: PaneId,
    tab: usize,
    directory: PathBuf,
}

struct Tab {
    origin: Origin,
    last_used: usize,
    composition: String,
    blink_pending: Rc<Cell<bool>>,
    cursor_on: bool,
    id: usize,
    kind: TerminalKind,
    session: Session,
    input: Entity<InputState>,
    history_open: bool,
    history_scroll: ScrollHandle,
    history: VecDeque<String>,
    previous: Option<usize>,
    draft: String,
    notice: String,
    selection: Option<(Position, Position, u64)>,
    wheel: f32,
    cell_width: f32,
    direct: bool,
    focus: FocusHandle,
    _blur: Subscription,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    size: Cell<(u16, u16)>,
}
fn label(kind: TerminalKind) -> &'static str {
    match kind {
        #[cfg(windows)]
        Cmd => "CMD",
        #[cfg(windows)]
        PowerShell => "PowerShell",
        #[cfg(target_os = "macos")]
        Zsh => "zsh",
        #[cfg(target_os = "macos")]
        Bash => "Bash",
    }
}
fn quoted(kind: TerminalKind, path: &Path) -> Result<String, &'static str> {
    let name = path.to_str().ok_or(xfm_core::tr("路径含无法输入的字符"))?;
    if name.chars().any(char::is_control) {
        return Err(xfm_core::tr("路径含控制字符"));
    }
    #[cfg(target_os = "macos")]
    match kind {
        Zsh | Bash => Ok(format!("'{}'", name.replace('\'', r"'\''"))),
    }
    #[cfg(windows)]
    match kind {
        PowerShell if name.contains(['\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}']) => {
            Err(xfm_core::tr("路径含弯引号, 请手动输入"))
        }
        PowerShell => Ok(format!("'{}'", name.replace('\'', "''"))),
        Cmd if name.contains(['"', '%', '!']) => Err("此路径可能在 CMD 中展开, 请使用 PowerShell"),
        Cmd => Ok(format!("\"{name}\"")),
    }
}

impl Tab {
    fn focus(&self, w: &mut Window, cx: &mut Context<Workspace>) {
        if self.direct || !self.alive() {
            self.focus.focus(w);
        } else {
            self.input.update(cx, |field, cx| field.focus(w, cx));
        }
    }

    fn send(&mut self, bytes: Vec<u8>) -> bool {
        if bytes.len() > 32768 || self.session.keys.try_send(bytes).is_err() {
            self.notice = xfm_core::tr("输入过长, 队列已满或会话已结束").into();
            return false;
        }
        self.cursor_on = true;
        self.notice.clear();
        self.selection = None;
        if let Ok(mut state) = self.session.screen.lock() {
            state.parser.screen_mut().set_scrollback(0);
        }
        true
    }
    fn fill(&mut self, text: String, w: &mut Window, cx: &mut Context<Workspace>) {
        self.direct = false;
        self.composition.clear();
        self.input.update(cx, |i, cx| {
            i.set_value("", w, cx);
            if !text.is_empty() {
                i.insert(text, w, cx);
            }
        });
        self.focus(w, cx);
        cx.notify()
    }
    fn submit(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        let command = self.input.read(cx).value().to_string();
        let Some(bytes) = input::command_bytes(&command) else {
            self.notice = xfm_core::tr("命令含不支持的控制字符").into();
            cx.notify();
            return;
        };
        if self.send(bytes) {
            self.record_command(command);
            self.previous = None;
            self.fill(String::new(), w, cx);
        }
        cx.notify();
    }
    fn recall(&mut self, up: bool, w: &mut Window, cx: &mut Context<Workspace>) {
        if self.history.is_empty() || (!up && self.previous.is_none()) {
            return;
        }
        if self.previous.is_none() {
            self.draft = self.input.read(cx).value().to_string();
        }
        let pos = self.previous.unwrap_or(self.history.len());
        let next = if up { pos.saturating_sub(1) } else { pos + 1 };
        self.previous = (next < self.history.len()).then_some(next);
        self.fill(self.history.get(next).unwrap_or(&self.draft).clone(), w, cx);
    }
    fn alive(&self) -> bool {
        self.session.screen.lock().is_ok_and(|s| !s.ended)
    }
}
impl Workspace {
    pub(crate) fn has_active_console(&self) -> bool {
        self.consoles.tabs.iter().any(Tab::alive)
    }
    fn console_tab(&self) -> Option<&Tab> {
        let id = self.tools.terminal()?;
        self.consoles.tabs.iter().find(|t| t.id == id)
    }
    fn console_mut(&mut self) -> Option<&mut Tab> {
        let id = self.tools.terminal()?;
        self.consoles.tabs.iter_mut().find(|t| t.id == id)
    }
    pub(super) fn focus_console(&self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(t) = self.console_tab() {
            t.focus(w, cx);
            return true;
        }
        false
    }
    fn console_origin(&self) -> Origin {
        let tab = self.pane(self.active).tab();
        Origin {
            pane: self.active,
            tab: tab.id,
            directory: if tab.computer() {
                self.home().to_owned()
            } else {
                tab.path().to_owned()
            },
        }
    }

    pub(super) fn open_console(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let origin = self.console_origin();
        let id = self
            .consoles
            .tabs
            .iter()
            .filter(|t| t.origin == origin && t.alive())
            .max_by_key(|t| t.last_used)
            .map(|t| t.id);
        if let Some(id) = id {
            self.switch_console(id, w, cx);
        } else {
            self.create_console(SHELLS[usize::from(self.desktop.alternate_shell)], w, cx);
        }
    }
    fn switch_console(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.consoles.tabs.iter_mut().find(|t| t.id == id) {
            self.consoles.sequence += 1;
            tab.last_used = self.consoles.sequence;
            self.tools.show(tools::ToolPage::Terminal(id));
            self.focus_console(w, cx);
            cx.notify();
        }
    }
    fn create_console(&mut self, kind: TerminalKind, w: &mut Window, cx: &mut Context<Self>) {
        if self.consoles.tabs.len() >= 8 {
            // 仅隐藏的会话也占用名额, 全部隐藏时必须能重新进入会话菜单
            if (!self.tools.visible || self.tools.terminal().is_none())
                && let Some(tab) = self.consoles.tabs.iter().max_by_key(|t| t.last_used)
            {
                self.tools.show(tools::ToolPage::Terminal(tab.id));
                self.pane(self.active).list_focus.focus(w);
                self.shell_menu_feedback(
                    xfm_core::tr("已达 8 个终端上限, 已显示最近使用的会话"),
                    cx,
                );
                return;
            }
            self.shell_menu_feedback(xfm_core::tr("最多同时打开 8 个终端, 请先关闭一个"), cx);
            return;
        }
        self.cancel_inline_rename(cx);
        let origin = self.console_origin();
        let (session, rx) = match Session::spawn(
            self.browser.platform.clone(),
            origin.directory.clone(),
            kind,
            self.desktop.terminal_lines,
        ) {
            Ok(pair) => pair,
            Err(e) => {
                self.shell_menu_feedback(
                    &xfm_core::i18n::render("无法启动终端: {e}", &[format!("{}", e)]),
                    cx,
                );
                return;
            }
        };
        self.consoles
            .strip
            .set_offset(gpui::point(px(-4096.), px(0.)));
        self.consoles.next += 1;
        let id = self.consoles.next;
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .auto_grow(1, 4)
                .placeholder(xfm_core::tr(
                    "Enter 执行, Shift+Enter 换行, 多行用 Ctrl+Enter 执行",
                ))
        });
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, w, move |this, _, cx| {
            if let Some(t) = this.consoles.tabs.iter_mut().find(|t| t.id == id) {
                t.composition.clear();
                t.cursor_on = true;
                cx.notify()
            }
        });
        self.consoles.tabs.push(Tab {
            origin,
            last_used: 0,
            composition: String::new(),
            blink_pending: Default::default(),
            cursor_on: true,
            id,
            kind,
            session,
            input,
            history_open: false,
            history_scroll: ScrollHandle::new(),
            history: VecDeque::new(),
            previous: None,
            draft: String::new(),
            notice: String::new(),
            selection: None,
            wheel: 0.,
            cell_width: view::cell_width(cx),
            direct: self.desktop.terminal_direct,
            focus,
            _blur: blur,
            bounds: Default::default(),
            size: Cell::new((90, 16)),
        });
        self.switch_console(id, w, cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            while rx.recv().await.is_ok() {
                executor.timer(std::time::Duration::from_millis(16)).await;
                if weak
                    .update(cx, |this, cx| {
                        if this.tools.visible && this.tools.terminal() == Some(id) {
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn remove_console(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.consoles.tabs.retain(|t| t.id != id);
        self.close_tool_tab(tools::ToolPage::Terminal(id), w, cx);
    }

    pub(crate) fn confirm_consoles(
        &mut self,
        id: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .consoles
            .tabs
            .iter()
            .any(|t| id.is_none_or(|i| i == t.id) && t.alive())
        {
            if let Some(id) = id {
                self.remove_console(id, w, cx);
            }
            return false;
        }
        if w.has_active_dialog(cx) {
            return true;
        }
        let owner = cx.weak_entity();
        let drag = crate::operations::dialog_drag::DialogDrag::named("close-terminal", true, cx);
        w.open_dialog(cx, move |dialog, w, _| {
            let owner = owner.clone();
            options::prompt(
                &drag,
                dialog,
                w,
                if id.is_some() {
                    xfm_core::tr("关闭终端")
                } else {
                    xfm_core::tr("退出 XFM")
                },
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text(xfm_core::tr("结束并关闭"))
                    .cancel_text(xfm_core::tr("取消")),
            )
            .child(if id.is_some() {
                xfm_core::tr("将结束该会话及其中运行的任务, 未保存的内容可能丢失")
            } else {
                xfm_core::tr("将结束所有终端会话及其中运行的任务, 未保存的内容可能丢失")
            })
            .on_ok(move |_, w, cx| {
                w.defer(cx, {
                    let owner = owner.clone();
                    move |w, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if let Some(id) = id {
                                this.remove_console(id, w, cx);
                            } else {
                                this.consoles.tabs.clear();
                                this.tools.clear_terminals();
                                if this.should_close(w, cx) {
                                    w.remove_window();
                                }
                            }
                        });
                    }
                });
                true
            })
        });
        true
    }
    pub(crate) fn insert_paths(
        &mut self,
        paths: &[PathBuf],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.console_mut() else { return };
        let result = paths
            .iter()
            .map(|p| quoted(t.kind, p))
            .collect::<Result<Vec<_>, _>>();
        match result {
            Ok(parts) if parts.iter().map(String::len).sum::<usize>() + parts.len() <= 30000 => {
                t.direct = false;
                let lead = if t.input.read(cx).value().is_empty() {
                    ""
                } else {
                    " "
                };
                t.input.update(cx, |i, cx| {
                    i.insert(format!("{lead}{}", parts.join(" ")), w, cx)
                });
                t.focus(w, cx);
                t.notice.clear()
            }
            Ok(_) => t.notice = xfm_core::tr("路径过长, 请分批拖入").into(),
            Err(e) => t.notice = e.into(),
        }
        cx.notify()
    }
    fn sync_console(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.pane(self.active).tab().computer() {
            self.shell_menu_feedback(xfm_core::tr("请先进入磁盘或目录"), cx);
            return;
        }
        let dir = self.pane(self.active).tab().path().to_owned();
        let Some(t) = self.console_mut() else { return };
        if !t.input.read(cx).value().is_empty() {
            t.notice = xfm_core::tr("请先处理当前输入").into();
        } else {
            match quoted(t.kind, &dir) {
                Ok(path) => {
                    let prefix = match t.kind {
                        #[cfg(windows)]
                        Cmd if dir.to_string_lossy().starts_with(r"\\") => {
                            t.notice = xfm_core::tr("CMD 不支持共享目录, 请使用 PowerShell").into();
                            cx.notify();
                            return;
                        }
                        #[cfg(windows)]
                        Cmd => "cd /d",
                        #[cfg(windows)]
                        PowerShell => "Set-Location -LiteralPath",
                        #[cfg(target_os = "macos")]
                        Zsh | Bash => "cd --",
                    };
                    t.fill(format!("{prefix} {path}"), w, cx);
                    t.notice = xfm_core::tr("Enter 切换目录").into()
                }
                Err(e) => t.notice = e.into(),
            }
        }
        cx.notify()
    }
}
