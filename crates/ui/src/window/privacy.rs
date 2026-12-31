use super::*;
use gpui_component::input::{Input, InputEvent, InputState};
use std::time::Duration;
use xfm_filesystem::app_lock::{AppLock, Failure};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Enable,
    Change,
    Disable,
    Unlock,
}

impl Mode {
    fn labels(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Enable => (
                xfm_core::tr("设置启动密码"),
                xfm_core::tr("密码至少 8 位, 请妥善保管, XFM 不提供密码找回"),
                xfm_core::tr("开启启动密码"),
            ),
            Self::Change => (
                xfm_core::tr("修改启动密码"),
                xfm_core::tr("先验证当前密码, 新密码至少 8 位"),
                xfm_core::tr("保存新密码"),
            ),
            Self::Disable => (
                xfm_core::tr("关闭启动密码"),
                xfm_core::tr("关闭后启动 XFM 将直接显示文件列表"),
                xfm_core::tr("验证并关闭"),
            ),
            Self::Unlock => (
                xfm_core::tr("XFM 已锁定"),
                xfm_core::tr("输入启动密码以继续"),
                xfm_core::tr("解锁"),
            ),
        }
    }
}

struct Form {
    mode: Mode,
    fields: Vec<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
    busy: bool,
    error: Option<&'static str>,
}

pub(crate) struct Privacy {
    #[cfg(windows)]
    pub(super) external_blocked: std::rc::Rc<std::cell::Cell<bool>>,
    access: Option<AppLock>,
    form: Option<Form>,
    notice: Option<(&'static str, gpui::Task<()>)>,
    start: Option<(Option<PathBuf>, bool)>,
    pending: Vec<xfm_platform::ExternalTarget>,
    failures: u8,
}

impl Privacy {
    pub(super) fn new(access: Option<AppLock>) -> Self {
        Self {
            #[cfg(windows)]
            external_blocked: std::rc::Rc::new(std::cell::Cell::new(
                access.as_ref().is_some_and(AppLock::enabled),
            )),
            access,
            form: None,
            notice: None,
            start: None,
            pending: vec![],
            failures: 0,
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.form.is_some()
    }
    pub(crate) fn enabled(&self) -> bool {
        self.access.as_ref().is_some_and(AppLock::enabled)
    }
    pub(crate) fn can_manage(&self) -> bool {
        self.access.as_ref().is_some_and(AppLock::primary)
    }
    pub(crate) fn starting(&self) -> bool {
        self.start.is_some()
    }
    pub(crate) fn busy(&self) -> bool {
        self.form.as_ref().is_some_and(|f| f.busy)
    }
    pub(crate) fn close_warning(&mut self) {
        if let Some(form) = &mut self.form {
            form.error = Some(xfm_core::tr("请等待任务完成或返回主界面后再退出"));
        }
    }
    pub(super) fn defer_start(&mut self, path: Option<PathBuf>, restore: bool) {
        self.start = Some((path, restore))
    }
    pub(super) fn queue(&mut self, path: xfm_platform::ExternalTarget) {
        if self.pending.len() < 32 && !self.pending.contains(&path) {
            self.pending.push(path)
        }
    }
}

fn focus(input: &Entity<InputState>, w: &mut Window, cx: &mut App) {
    input.update(cx, |field, cx| field.focus(w, cx));
}

impl Workspace {
    pub(super) fn privacy_footer(&self, cx: &Context<Self>) -> Option<Div> {
        let enabled = self.privacy.enabled();
        let notice = self.privacy.notice.as_ref().map(|(text, _)| *text);
        if !enabled && notice.is_none() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(theme::GAP)
                .when(enabled, |row| row.child(self.lock_button(cx)))
                .children(notice),
        )
    }

    fn lock_button(&self, cx: &Context<Self>) -> Button {
        Button::new("lock-xfm")
            .ghost()
            .xsmall()
            .when(self.desktop.view.color_icons, |button| {
                button.px_0().w(px(20.)).child(icon("lock").size(px(18.)))
            })
            .when(!self.desktop.view.color_icons, |button| {
                button.child(crate::icons::icon("lock"))
            })
            .tooltip(xfm_core::tr("立即锁定 XFM"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_password(Mode::Unlock, window, cx);
            }))
    }

    fn password_notice(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let text = match mode {
            Mode::Enable => xfm_core::tr("点击锁图标即可锁定 XFM"),
            Mode::Change => xfm_core::tr("启动密码已修改"),
            Mode::Disable => xfm_core::tr("启动密码已关闭"),
            Mode::Unlock => return,
        };
        // 提示独立于文件操作状态, 重新锁定时丢弃任务即可取消计时
        let timer = cx.background_executor().timer(Duration::from_secs(3));
        let dismiss = cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                this.privacy.notice = None;
                cx.notify();
            });
        });
        self.privacy.notice = Some((text, dismiss));
        cx.notify();
    }

    pub(crate) fn show_password(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active()
            || !self.privacy.can_manage()
            || (mode != Mode::Unlock && self.session_writer.is_none())
            || self.privacy.enabled() != (mode != Mode::Enable)
        {
            return;
        }
        if self.protect_tool_writes(cx) {
            self.shell_menu_feedback(
                xfm_core::tr("正在写入文件属性, 请等待任务完成后再锁定或修改密码"),
                cx,
            );
            return;
        }
        self.privacy.notice = None;
        #[cfg(windows)]
        {
            self.release_menu_host();
            self.cancel_sidebar_empty(w, cx);
        }
        self.close_tools(cx);
        self.close_settings(cx);
        if !self.mask_zip(true, cx) {
            self.close_preview(cx);
        }
        if mode == Mode::Unlock {
            for pane in &mut self.panes {
                pane.closed_batch = None;
                for tab in &mut pane.tabs {
                    tab.navigation.clear_ghost();
                }
            }
        }
        #[cfg(windows)]
        self.sync_drop_state(w, false);
        #[cfg(target_os = "macos")]
        {
            self.mac_caption = None;
            let platform = self.browser.platform.clone();
            w.defer(cx, move |window, _| {
                if let Some(view) = crate::context_menu::macos::appkit_view(window) {
                    // 在主线程清除当前窗口表示的目录, 避免标题和代理图标泄露路径
                    unsafe {
                        platform.mac_window_directory(view, None);
                    }
                }
                window.set_window_title("XFM");
            });
        }
        let mut labels = vec![];
        if mode != Mode::Enable {
            labels.push(if mode == Mode::Unlock {
                xfm_core::tr("启动密码")
            } else {
                xfm_core::tr("当前密码")
            })
        }
        if matches!(mode, Mode::Enable | Mode::Change) {
            labels.extend([xfm_core::tr("新密码"), xfm_core::tr("再次输入新密码")])
        }
        let fields = labels
            .into_iter()
            .map(|label| cx.new(|cx| InputState::new(w, cx).placeholder(label).masked(true)))
            .collect::<Vec<_>>();
        let subscriptions = fields
            .iter()
            .enumerate()
            .map(|(i, field)| {
                cx.subscribe_in(field, w, move |this, _, event, w, cx| {
                    if matches!(event, InputEvent::PressEnter { .. })
                        && let Some(form) = &this.privacy.form
                        && !form.busy
                    {
                        if let Some(next) = form.fields.get(i + 1) {
                            focus(next, w, cx)
                        } else {
                            this.submit_password(w, cx)
                        }
                    }
                })
            })
            .collect();
        focus(&fields[0], w, cx);
        #[cfg(windows)]
        self.privacy.external_blocked.set(true);
        self.privacy.form = Some(Form {
            mode,
            fields,
            _subscriptions: subscriptions,
            busy: false,
            error: None,
        });
        cx.refresh_windows();
        cx.notify();
    }

    fn finish_password(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.privacy.form = None;
        #[cfg(windows)]
        {
            self.privacy.external_blocked.set(false);
            self.browser
                .platform
                .menu_window_active(w.is_window_active());
        }
        self.mask_zip(false, cx);
        if let Some((initial, restore)) = self.privacy.start.take() {
            #[cfg(not(windows))]
            {
                let _ = restore;
                self.start_browser(initial, w, cx);
            }
            #[cfg(windows)]
            if restore && let Some(path) = initial {
                self.start_browser(None, w, cx);
                self.open_external(path, w, cx);
            } else {
                self.start_browser(initial, w, cx)
            }
        }
        for path in std::mem::take(&mut self.privacy.pending) {
            self.open_target(path, w, cx)
        }
        self.pane(self.active).list_focus.focus(w);
        self.resume_conflict(w, cx);
        cx.refresh_windows();
        cx.notify();
    }

    fn submit_password(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.privacy.form else {
            return;
        };
        let Some(access) = self.privacy.access.clone() else {
            return;
        };
        if form.busy {
            return;
        }
        let mode = form.mode;
        let value = |i: usize| form.fields[i].read(cx).value().to_string();
        let current = if mode != Mode::Enable {
            value(0)
        } else {
            String::new()
        };
        let new = if matches!(mode, Mode::Enable | Mode::Change) {
            let idx = usize::from(mode == Mode::Change);
            let password = value(idx);
            if password.len() > 1024 {
                form.error = Some(xfm_core::tr("新密码过长, 最多支持 1024 字节"));
                cx.notify();
                return;
            }
            if password.trim().chars().count() < 8 || password != value(idx + 1) {
                form.error = Some(if password.trim().chars().count() < 8 {
                    xfm_core::tr("新密码至少需要 8 位, 首尾空格不计入长度")
                } else {
                    xfm_core::tr("两次输入的新密码不一致")
                });
                cx.notify();
                return;
            }
            Some(password)
        } else {
            None
        };
        if mode != Mode::Enable && current.is_empty() {
            form.error = Some(xfm_core::tr("请输入密码"));
            cx.notify();
            return;
        }
        form.busy = true;
        form.error = None;
        let failures = self.privacy.failures;
        let task = cx.background_spawn(async move {
            if mode == Mode::Unlock {
                access.verify(&current).map(|()| access)
            } else {
                access.update(&current, new.as_deref())
            }
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            if matches!(result, Err(Failure::Incorrect)) && failures >= 2 {
                cx.background_executor()
                    .timer(Duration::from_secs(1 << (failures - 2).min(3)))
                    .await;
            }
            let _ = weak.update_in(cx, |this, w, cx| match result {
                Ok(access) => {
                    this.privacy.access = Some(access);
                    this.privacy.failures = 0;
                    this.finish_password(w, cx);
                    this.password_notice(mode, cx);
                }
                Err(e) => {
                    let Some(form) = &mut this.privacy.form else {
                        return;
                    };
                    form.busy = false;
                    form.error = Some(match e {
                        Failure::Incorrect => {
                            this.privacy.failures = failures.saturating_add(1);
                            xfm_core::tr("密码不正确, 请重试")
                        }
                        Failure::Storage => {
                            xfm_core::tr("无法读取或保存密码记录, 请检查配置目录和权限")
                        }
                        Failure::OtherWindow => {
                            xfm_core::tr("请先退出其他独立的 XFM 窗口再设置密码")
                        }
                        Failure::Length => xfm_core::tr("新密码长度不符合要求"),
                    });
                    for field in &form.fields {
                        field.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                    focus(&form.fields[0], w, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn password_view(&mut self, _window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        #[cfg(not(windows))]
        let title = div();
        #[cfg(windows)]
        let title = crate::title_bar::render(self, self.menu.clone(), _window, cx);
        let Some(form) = &self.privacy.form else {
            return div();
        };
        let (heading, hint, action) = form.mode.labels();
        let busy = form.busy;
        let manage = form.mode != Mode::Unlock;
        let body = div()
            .flex()
            .flex_col()
            .w(px(340.))
            .gap(theme::INSET)
            .capture_action(|_: &gpui_component::input::Copy, _, cx| cx.stop_propagation())
            .capture_action(|_: &gpui_component::input::Cut, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(icon("lock").size(px(20.)).text_color(p.accent))
                    .child(
                        div()
                            .text_size(theme::SETTINGS_TITLE)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(heading),
                    ),
            )
            .child(div().text_color(p.muted).child(hint))
            .children(
                form.fields
                    .iter()
                    .map(|field| Input::new(field).disabled(busy)),
            )
            .children(form.error.map(|msg| div().text_color(p.error).child(msg)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        Button::new("password-confirm")
                            .primary()
                            .flex_1()
                            .label(if busy {
                                xfm_core::tr("正在验证...")
                            } else {
                                action
                            })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, w, cx| this.submit_password(w, cx))),
                    )
                    .when(manage, |row| {
                        row.child(
                            Button::new("password-cancel")
                                .label(xfm_core::tr("取消"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, w, cx| {
                                    if this
                                        .privacy
                                        .form
                                        .as_ref()
                                        .is_some_and(|f| !f.busy && f.mode != Mode::Unlock)
                                    {
                                        this.finish_password(w, cx)
                                    }
                                })),
                        )
                    }),
            )
            .when(manage, |body| {
                body.child(
                    div()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(xfm_core::tr("仅保护 XFM 界面, 不加密文件和配置")),
                )
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.text)
            .font_family(theme::FONT)
            .text_size(theme::BODY_TEXT)
            .child(title)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(body),
            )
    }
}
