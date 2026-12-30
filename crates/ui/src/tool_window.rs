//! 工具窗口由主窗口追踪. 回到主界面的操作必须显式使用原窗口句柄
use crate::{theme, window::Workspace};
use gpui::{prelude::*, *};
use gpui_component::{Root, WindowExt};
use xfm_core::tr;

struct Frame {
    key: &'static str,
    body: AnyView,
    focus: FocusHandle,
    _track: Subscription,
}

impl Render for Frame {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        div()
            .size_full()
            .track_focus(&self.focus)
            .bg(p.chrome)
            .text_color(p.text)
            .text_size(theme::BODY_TEXT)
            .font_family(theme::FONT)
            .p(px(14.))
            .child(
                div()
                    .id("tool-content")
                    .size_full()
                    .overflow_y_scroll()
                    .child(self.body.clone()),
            )
            .children(Root::render_dialog_layer(w, cx))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape"
                    && !e.is_held
                    && !w.has_active_dialog(cx)
                    && crate::inspector::can_close(&this.body, cx)
                {
                    w.remove_window();
                    cx.stop_propagation();
                }
            }))
    }
}

pub(crate) fn with_main<R>(
    parent: AnyWindowHandle,
    owner: &WeakEntity<Workspace>,
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> Option<R> {
    parent
        .update(cx, |_, w, cx| {
            if w.has_active_dialog(cx) {
                return None;
            }
            owner
                .update(cx, |ws, cx| (!ws.privacy.active()).then(|| f(ws, w, cx)))
                .ok()
                .flatten()
        })
        .ok()
        .flatten()
}

pub(crate) fn open<T: Render>(
    key: &'static str,
    title: &'static str,
    initial: [f32; 2],
    minimum: [f32; 2],
    w: &Window,
    cx: &mut Context<Workspace>,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<T> + 'static,
) {
    let parent = w.window_handle();
    let owner = cx.weak_entity();
    #[cfg(windows)]
    let hwnd = crate::title_bar::native_handle(w);
    cx.defer(move |cx| {
        let Some(main) = owner.upgrade() else {
            return;
        };
        if main.read(cx).privacy.active() {
            return;
        }
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(format!("{} - XFM", tr(title)).into()),
                ..Default::default()
            }),
            window_bounds: Some(crate::session::child_bounds(
                main.read(cx),
                key,
                size(px(initial[0]), px(initial[1])),
                cx,
            )),
            window_min_size: Some(size(px(minimum[0]), px(minimum[1]))),
            ..Default::default()
        };
        #[cfg(windows)]
        let platform = main.read(cx).browser.platform.clone();
        let opened = cx.open_window(options, move |win, cx| {
            #[cfg(windows)]
            if let (Some(main), Some(target)) = (hwnd, crate::title_bar::native_handle(win)) {
                platform.present_settings(main, target);
            }
            let focus = cx.focus_handle();
            focus.focus(win);
            let body = build(win, cx).into();
            let frame = cx.new(|cx| Frame {
                key,
                body,
                focus,
                _track: crate::session::track_child(key, owner, parent, win, cx),
            });
            cx.new(|cx| Root::new(frame, win, cx))
        });
        main.update(cx, |ws, cx| match opened {
            Ok(handle) => {
                ws.tool_windows.retain(|h| h.read(cx).is_ok());
                ws.tool_windows.push(handle);
            }
            Err(e) => ws.shell_menu_feedback(&format!("{} - {e}", tr(title)), cx),
        });
    });
}

impl Workspace {
    // 仅底栏按钮再次点击时收起同一主窗口的对应工具, 不影响其他入口和工具
    pub(crate) fn close_footer_tool(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let mut handled = false;
        self.tool_windows.retain(|handle| {
            let Ok(root) = handle.read(cx) else {
                return false;
            };
            let Ok(frame) = root.view().clone().downcast::<Frame>() else {
                return true;
            };
            if frame.read(cx).key != key {
                return true;
            }
            handled = true;
            // 对话框检查会读取 Root, 通过无类型句柄更新窗口以免重复借用根视图
            AnyWindowHandle::from(*handle)
                .update(cx, |_, win, cx| {
                    if win.has_active_dialog(cx)
                        || !crate::inspector::can_close(&frame.read(cx).body, cx)
                    {
                        win.activate_window();
                        true
                    } else {
                        win.remove_window();
                        false
                    }
                })
                .unwrap_or(false)
        });
        handled
    }

    pub(crate) fn protect_tool_writes(&self, cx: &mut Context<Self>) -> bool {
        for handle in &self.tool_windows {
            if let Ok(root) = handle.read(cx)
                && let Ok(frame) = root.view().clone().downcast::<Frame>()
                && !crate::inspector::can_close(&frame.read(cx).body, cx)
            {
                let _ = handle.update(cx, |_, w, _| w.activate_window());
                return true;
            }
        }
        false
    }

    pub(crate) fn close_tools(&mut self, cx: &mut Context<Self>) {
        for h in self.tool_windows.drain(..) {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
    }
}

pub(crate) fn content<F: Fn(&mut Window, &mut App) -> Div + 'static>(
    build: F,
    cx: &mut App,
) -> Entity<impl Render + use<F>> {
    struct Body<F>(F);
    impl<F: Fn(&mut Window, &mut App) -> Div + 'static> Render for Body<F> {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            (self.0)(w, cx)
        }
    }
    cx.new(|_| Body(build))
}
