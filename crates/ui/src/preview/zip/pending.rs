//! 待保存清单和离开保护. 保存失败时留在当前 ZIP, 不自动重试离开操作.
use super::*;
use gpui::{Div, uniform_list};
use xfm_core::i18n::render;

type OwnerAction = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
pub(crate) enum Leave {
    Close,
    Browse(isize, bool),
    FolderBack(bool),
    Dock,
    Follow,
    Owner(OwnerAction),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Prompt {
    Review,
    Leave,
    Space,
}

impl Preview {
    pub(crate) fn guard_zip(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.guard_leave(Leave::Close, w, cx)
    }

    pub(crate) fn guard_leave(
        &mut self,
        next: Leave,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.zip_pending() {
            return false;
        }
        if self.zip_hidden {
            return true;
        }
        let Some(z) = &mut self.zip_editor else {
            return false;
        };
        if let Some(field) = &z.rename {
            z.msg = tr("请先确认或取消重命名").into();
            field.input.read(cx).focus_handle(cx).focus(w);
        } else if !z.busy && z.dirty() && z.prompt.is_none() {
            z.prompt = Some(Prompt::Leave);
            z.after = Some(next);
            self.focus.focus(w);
        }
        w.activate_window();
        cx.notify();
        true
    }

    pub(super) fn resume_zip(&mut self, next: Leave, w: &mut Window, cx: &mut Context<Self>) {
        match next {
            Leave::Close => w.remove_window(),
            Leave::FolderBack(root) => self.folder_back(root, w, cx),
            Leave::Browse(delta, images) => self.browse(delta, images, w, cx),
            Leave::Dock => self.dock(w, cx),
            Leave::Follow => w.refresh(),
            Leave::Owner(action) => {
                // 等预览实体退出 update, 主窗口才可以再次检查该实体的状态.
                let owner = self.owner.clone();
                let parent = self.parent;
                cx.defer(move |cx| {
                    let _ = parent.update(cx, |_, main, cx| {
                        let _ = owner.update(cx, |o, cx| action(o, main, cx));
                    });
                });
            }
        }
    }

    pub(super) fn cancel_prompt(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(z) = &mut self.zip_editor {
            z.prompt = None;
            z.after = None;
        }
        self.focus.focus(w);
        cx.notify();
    }
    fn discard_zip(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(z) = &mut self.zip_editor else {
            return;
        };
        let Some(base) = z.base.clone() else { return };
        let Some(next) = z.after.take() else { return };
        z.prompt = None;
        z.reset(base);
        // 可能仅取消了停靠, 或外部程序改过文件, 重新读取实际目录再继续.
        self.load(false, w, cx);
        self.resume_zip(next, w, cx);
        cx.notify()
    }

    pub(in crate::preview) fn changes_bar(
        &self,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let z = self.zip_editor.as_ref()?;
        if let Some(job) = &z.job {
            return Some(progress::bar(job, p, cx));
        }
        if !z.dirty() {
            return None;
        }
        let count = render("{} 项待保存", &[z.changes.len().to_string()]);
        let summary = if z.removed == 0 {
            count
        } else {
            format!(
                "{count}, {}",
                render("移除 {} 项", &[z.removed.to_string()])
            )
        };
        let button = |id: &'static str, name: &'static str, op: Action| {
            div()
                .id(id)
                .flex_none()
                .px(px(7.))
                .py(px(3.))
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .hover(move |d| d.bg(p.hover))
                .when(op == Save, |d| d.bg(p.selected).text_color(p.accent))
                .when(z.locked() || op == Undo && z.undo.is_empty(), |d| {
                    d.opacity(0.5)
                })
                .child(tr(name))
                .on_click(cx.listener(move |v, _, w, cx| v.zip_action(op, w, cx)))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .h(px(34.))
                .items_center()
                .px(px(8.))
                .gap(px(4.))
                .border_t_1()
                .border_color(p.border)
                .bg(p.chrome)
                .whitespace_nowrap()
                .child(
                    div()
                        .id("zip-review")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .text_color(if z.removed > 0 { p.error } else { p.accent })
                        .child(div().truncate().child(summary))
                        .child(icon("chevron").size(px(13.)))
                        .tooltip(|w, cx| {
                            gpui_component::tooltip::Tooltip::new(tr("查看待保存清单")).build(w, cx)
                        })
                        .on_click(cx.listener(|v, _, w, cx| {
                            if let Some(z) = &mut v.zip_editor
                                && !z.locked()
                            {
                                z.prompt = Some(Prompt::Review);
                                v.focus.focus(w);
                                cx.notify();
                            }
                        })),
                )
                .child(button("zip-undo", "撤销", Undo))
                .child(button("zip-save", "保存", Save)),
        )
    }

    pub(in crate::preview) fn zip_prompt(
        &self,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let z = self.zip_editor.as_ref()?;
        let prompt = z.prompt?;
        let leaving = prompt == Prompt::Leave;
        let button = |id: &'static str, name: &'static str| {
            div()
                .id(id)
                .flex_none()
                .rounded(theme::RADIUS)
                .px(px(8.))
                .py(px(4.))
                .cursor_pointer()
                .hover(move |d| d.bg(p.hover))
                .child(tr(name))
        };
        if prompt == Prompt::Space {
            return Some(
                div()
                    .absolute()
                    .size_full()
                    .top_0()
                    .left_0()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(p.canvas.opacity(0.85))
                    .child(
                        div()
                            .max_w_full()
                            .p(px(12.))
                            .rounded(theme::RADIUS)
                            .bg(p.chrome)
                            .border_1()
                            .border_color(p.border)
                            .child(div().text_color(p.error).child(z.msg.clone()))
                            .child(
                                div()
                                    .flex()
                                    .mt(px(10.))
                                    .gap(px(6.))
                                    .justify_end()
                                    .child(button("zip-space-cancel", "取消").on_click(
                                        cx.listener(|v, _, w, cx| v.cancel_prompt(w, cx)),
                                    ))
                                    .child(
                                        button("zip-space-copy", "另存副本")
                                            .bg(p.selected)
                                            .text_color(p.accent)
                                            .on_click(cx.listener(|v, _, w, cx| {
                                                v.cancel_prompt(w, cx);
                                                v.save_copy(w, cx)
                                            })),
                                    ),
                            ),
                    ),
            );
        }
        let title = if leaving {
            tr("保存对压缩包的修改?")
        } else {
            tr("待保存清单")
        };
        let mut summary = render("{} 项待保存", &[z.changes.len().to_string()]);
        if z.removed > 0 {
            summary.push_str(", ");
            summary.push_str(&render("将移除 {} 项", &[z.removed.to_string()]));
        }
        let file = self.entry.name().to_string_lossy().into_owned();
        let list = uniform_list(
            "zip-pending-list",
            z.changes.len(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, _| {
                let Some(editor) = &v.zip_editor else {
                    return Vec::new();
                };
                range
                    .filter_map(|idx| {
                        let label = editor.changes.get(idx)?.clone();
                        Some(
                            div()
                                .id(("zip-change", idx))
                                .w_full()
                                .h(px(25.))
                                .flex()
                                .items_center()
                                .bg(if idx % 2 == 0 { p.canvas } else { p.alternate })
                                .px(px(6.))
                                .child(div().truncate().child(label.clone()))
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(label.clone())
                                        .build(w, cx)
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        let panel = div()
            .flex()
            .flex_col()
            .w(px(472.))
            .max_w_full()
            .max_h_full()
            .bg(p.chrome)
            .border_1()
            .border_color(p.border)
            .rounded(theme::RADIUS)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .px(px(10.))
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_none().child(title))
                    .child(div().min_w_0().truncate().text_color(p.muted).child(file)),
            )
            .child(
                div()
                    .px(px(10.))
                    .pb(px(5.))
                    .flex_none()
                    .text_color(if z.removed > 0 { p.error } else { p.accent })
                    .child(summary),
            )
            .child(
                div()
                    .min_h_0()
                    .h(px(z.changes.len().min(9) as f32 * 25.))
                    .child(list),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .p(px(6.))
                    .gap(px(5.))
                    .when(leaving, |d| {
                        d.child(
                            button("zip-discard", "放弃修改")
                                .text_color(p.error)
                                .on_click(cx.listener(|v, _, w, cx| v.discard_zip(w, cx))),
                        )
                    })
                    .child(
                        button("zip-cancel", "取消")
                            .on_click(cx.listener(|v, _, w, cx| v.cancel_prompt(w, cx))),
                    )
                    .child(
                        button("zip-confirm", "保存")
                            .bg(p.selected)
                            .text_color(p.accent)
                            .on_click(cx.listener(|v, _, w, cx| v.save_zip(w, cx))),
                    ),
            );
        Some(
            div()
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(p.canvas.opacity(0.85))
                .child(panel),
        )
    }
}
