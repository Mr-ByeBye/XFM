//! 由用户主动弹出的当前任务窗口.沿用队列的通知, 不另建进度轮询器.
use super::*;
use gpui::{AnyWindowHandle, Render, TitlebarOptions, WeakEntity, WindowOptions, size};
use gpui_component::Root;

struct Detached {
    owner: WeakEntity<Workspace>,
    parent: AnyWindowHandle,
    id: u64,
    _watch: Subscription,
    _release: Subscription,
}

impl Workspace {
    pub(super) fn show_transfer_progress(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(id) = self.operations.running.as_ref().map(|task| task.id) else {
            return;
        };
        let owner = cx.weak_entity();
        let parent = window.window_handle();
        cx.defer(move |cx| {
            let Some(main) = owner.upgrade() else { return };
            let state = main.read(cx);
            let Some(task) = state
                .operations
                .running
                .as_ref()
                .filter(|task| task.id == id)
            else {
                return;
            };
            if state.privacy.active() {
                return;
            }
            if let Some(h) = task.progress_window
                && h.update(cx, |_, w, _| w.activate_window()).is_ok()
            {
                return;
            }
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(format!("{} - XFM", xfm_core::tr("传输进度")).into()),
                    ..Default::default()
                }),
                window_bounds: Some(crate::session::child_bounds(
                    main.read(cx),
                    "transfer",
                    size(px(552.), px(175.)),
                    cx,
                )),
                window_min_size: Some(size(px(460.), px(170.))),
                ..Default::default()
            };
            let observed = main.clone();
            let result = cx.open_window(options, move |w, cx| {
                let view = cx.new(|cx| {
                    let watch =
                        cx.observe_in(&observed, w, move |_: &mut Detached, main, w, cx| {
                            let state = main.read(cx);
                            if state.privacy.active()
                                || state
                                    .operations
                                    .running
                                    .as_ref()
                                    .is_none_or(|task| task.id != id)
                            {
                                w.remove_window();
                            } else {
                                cx.notify()
                            }
                        });
                    Detached {
                        owner,
                        parent,
                        id,
                        _watch: watch,
                        _release: cx
                            .observe_release_in(&observed, w, |_, _, w, _| w.remove_window()),
                    }
                });
                cx.new(|cx| Root::new(view, w, cx))
            });
            main.update(cx, |this, cx| match result {
                Ok(h) => {
                    if let Some(task) = this.operations.running.as_mut().filter(|r| r.id == id) {
                        task.progress_window = Some(h)
                    }
                }
                Err(err) => this.shell_menu_feedback(&err.to_string(), cx),
            });
        });
    }
}

impl Detached {
    fn act(&self, cancel: bool, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        let id = self.id;
        let parent = self.parent;
        cx.defer(move |cx| {
            let _ = parent.update(cx, |_, w, cx| {
                let _ = owner.update(cx, |main, cx| {
                    let Some(task) = main.operations.running.as_ref().filter(|t| t.id == id) else {
                        return;
                    };
                    if main.privacy.active()
                        || task.cancelling
                        || task.task.progress().phase == TransferPhase::Recycling
                    {
                        return;
                    }
                    if cancel {
                        main.cancel_file_task(w, cx);
                    } else if !task.waiting {
                        let paused = !main.operations.queue.paused;
                        main.operations.queue.paused = paused;
                        task.task.pause(paused);
                        cx.notify();
                    }
                });
            });
        });
    }
}
impl Render for Detached {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let Some(task) = main.operations.running.as_ref().filter(|t| t.id == self.id) else {
            return div();
        };
        if main.privacy.active() {
            return div();
        }
        let q = &main.operations.queue;
        let p = main.palette;
        let mut data = task.task.progress();
        let current = data.current.take().map_or_else(String::new, |path| {
            let name = path.to_string_lossy();
            if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{unc}")
            } else {
                name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned()
            }
        });
        let summary = status_text(&data, q.moving(), q.paused, task.waiting, task.cancelling);
        let progress = fraction(&data, q.moving());
        let disabled = task.cancelling || data.phase == TransferPhase::Recycling;

        div()
            .size_full()
            .bg(p.canvas)
            .text_color(p.text)
            .text_size(theme::BODY_TEXT)
            .p(theme::INSET)
            .flex()
            .flex_col()
            .gap(theme::GAP)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(task.title.clone()),
                    )
                    .children(progress.map(|v| {
                        div()
                            .font(theme::numeric_font())
                            .child(format!("{}%", (v * 100.).floor().min(99.) as u32))
                    })),
            )
            .child(div().truncate().text_color(p.muted).child(current))
            .child(
                div()
                    .w_full()
                    .h(theme::GAP)
                    .rounded(theme::RADIUS)
                    .bg(p.border)
                    .child(
                        div()
                            .h_full()
                            .rounded(theme::RADIUS)
                            .w(gpui::relative(progress.unwrap_or_default() as f32))
                            .bg(if q.paused { p.folder } else { p.accent }),
                    ),
            )
            .child(div().truncate().font(theme::numeric_font()).child(summary))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .flex_1()
                            .text_color(p.muted)
                            .text_size(theme::SMALL_TEXT)
                            .child(xfm_core::tr("关闭此窗口不影响传输")),
                    )
                    .child(
                        Button::new("pause")
                            .small()
                            .disabled(disabled || task.waiting)
                            .label(xfm_core::tr(if q.paused { "继续" } else { "暂停" }))
                            .on_click(cx.listener(|this, _, _, cx| this.act(false, cx))),
                    )
                    .child(
                        Button::new("cancel")
                            .small()
                            .disabled(disabled)
                            .label(xfm_core::tr("取消当前"))
                            .on_click(cx.listener(|this, _, _, cx| this.act(true, cx))),
                    ),
            )
    }
}
