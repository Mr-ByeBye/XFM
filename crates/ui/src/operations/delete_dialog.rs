use super::*;
use gpui::KeyDownEvent;
use std::{cell::Cell, rc::Rc};
use xfm_core::{DeleteMode, tr};
use xfm_filesystem::{DeletePlan, DeleteProtection};

#[derive(Clone, Copy)]
pub(super) struct Options {
    pub count: usize,
    pub cloud: bool,
    pub removable: bool,
    pub reason: Option<&'static str>,
    pub enter: bool,
}

pub(super) fn reason_label(
    mode: DeleteMode,
    local: bool,
    cloud: bool,
    reason: Option<DeleteProtection>,
) -> Option<&'static str> {
    if cloud {
        return Some(tr("云盘中的删除始终需要确认"));
    }
    if !local {
        return Some(tr("此位置不支持免确认删除"));
    }
    Some(match reason? {
        DeleteProtection::UnverifiedLocation => tr("此位置不支持免确认删除"),
        DeleteProtection::UnreadableFolder => tr("无法判断文件夹是否为空, 需要确认"),
        DeleteProtection::NonemptyFolder if mode == DeleteMode::Recycle => {
            tr("已开启回收非空文件夹时确认")
        }
        DeleteProtection::NonemptyFolder => tr("永久或快速删除非空文件夹始终需要确认"),
        DeleteProtection::BatchWithFolders => tr("多选包含文件夹, 需要确认"),
    })
}

fn confirm_key(key: &str, enter: bool, held: bool, plain: bool) -> bool {
    !held && plain && key == if enter { "enter" } else { "space" }
}

pub(super) fn open(
    plan: DeletePlan,
    mode: DeleteMode,
    parent: PathBuf,
    summary: String,
    options: Options,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Options {
        count,
        cloud,
        removable,
        reason,
        enter,
    } = options;
    let view = cx.weak_entity();
    let focus = cx.focus_handle();
    let initial = focus.clone();
    let title =
        xfm_core::i18n::render("{} ({} 项)", &[mode.label().to_string(), count.to_string()]);
    let fast = mode == DeleteMode::Fast;
    let recycle = mode == DeleteMode::Recycle;
    let (key, width, height) = if fast {
        ("fast-delete", 440., 264.)
    } else {
        ("delete", 520., 210.)
    };
    let offer = recycle && removable;
    let height = height
        + if cloud { 30. } else { 0. }
        + if offer { 40. } else { 0. }
        + if reason.is_some() { 30. } else { 0. };
    let position = dialog_drag::DialogDrag::named(key, !fast, cx);
    let message = match (recycle, cfg!(target_os = "macos")) {
        (true, true) => tr("将所选项目移到废纸篓, 无法移入时停止"),
        (true, false) => tr("将所选项目移入 Windows 回收站, 无法回收时停止"),
        (false, true) => tr("将永久删除所选项目及其内容, 无法从废纸篓恢复"),
        (false, false) => tr("将永久删除所选项目及其内容, 无法从回收站恢复"),
    };
    // 鼠标和键盘只允许取走一次已经核验的计划, 不再按当前选区重新生成.
    let pending = Rc::new(Cell::new(Some(plan)));
    #[cfg(windows)]
    let alternate = (pending.clone(), view.clone());
    let confirm = move |window: &mut Window, cx: &mut gpui::App| {
        if let Some(plan) = pending.take() {
            let _ = view.update(cx, |this, cx| {
                this.start_file_task(Operation::Delete(plan), mode.label().into(), window, cx);
            });
        }
    };
    window.open_dialog(cx, move |dialog, window, cx| {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let submit = confirm.clone();
        let click = confirm.clone();
        // 只在此对话框持有焦点时接收独立按下的确认键. 复用已核验的删除计划
        let header = div()
            .id("delete-title")
            .track_focus(&focus)
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                let key = &e.keystroke.key;
                if !window.is_window_active() || !window.has_active_dialog(cx) {
                    return;
                }
                if matches!(key.as_str(), "escape" | "space" | "enter") {
                    cx.stop_propagation();
                    window.prevent_default();
                    if key == "escape" {
                        window.close_dialog(cx);
                    } else if confirm_key(
                        key,
                        enter,
                        e.is_held,
                        e.keystroke.modifiers == Default::default(),
                    ) {
                        window.close_dialog(cx);
                        submit(window, cx);
                    }
                }
            })
            .child(title.clone());
        let action = if fast {
            tr("快速永久删除")
        } else {
            mode.label()
        };
        let label = format!("{} ({})", action, tr(if enter { "回车" } else { "空格" }));
        let buttons = DialogButtonProps::default()
            .ok_text(label)
            .cancel_text(tr("取消 (Esc)"));
        let dialog = position
            .place(dialog, window, header, px(width), px(height))
            .confirm()
            // 统一由上面的按键处理器确认, 避免组件额外响应回车
            .keyboard(false)
            .button_props(if recycle {
                buttons
            } else {
                buttons.ok_variant(gpui_component::button::ButtonVariant::Danger)
            })
            .child(
                div()
                    .when(!recycle, |d| d.text_color(p.error))
                    .child(message),
            )
            .when_some(reason, |d, reason| {
                d.child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .whitespace_normal()
                        .child(reason),
                )
            });
        #[cfg(windows)]
        let dialog = if offer {
            let (pending, owner) = alternate.clone();
            let parent = parent.clone();
            let summary = summary.clone();
            dialog.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme::SMALL_TEXT)
                            .child(tr("存储卡或移动盘可能不支持回收站")),
                    )
                    .child(
                        Button::new("review-permanent")
                            .small()
                            .outline()
                            .label(tr("选择永久删除..."))
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                if let Some(plan) = pending.take() {
                                    w.close_dialog(cx);
                                    let _ = owner.update(cx, |this, cx| {
                                        if !this.privacy.active() && this.operations.can_drag() {
                                            open(
                                                plan.for_permanent_confirmation(),
                                                DeleteMode::Permanent,
                                                parent.clone(),
                                                summary.clone(),
                                                Options {
                                                    removable: false,
                                                    reason: None,
                                                    ..options
                                                },
                                                w,
                                                cx,
                                            );
                                        }
                                    });
                                }
                            }),
                    ),
            )
        } else {
            dialog
        };
        let dialog = if cloud {
            dialog.child(
                div()
                    .text_color(p.error)
                    .child(tr("删除可能同步到其他设备, 云端恢复取决于服务商")),
            )
        } else {
            dialog
        };
        let dialog = if fast {
            dialog.child(tr("取消可能需要等待当前目录处理完毕, 已删除的内容不会恢复"))
        } else {
            dialog
        };
        dialog
            .child(delete_fields(p, &parent, &summary, count))
            .on_ok(move |_, window, cx| {
                click(window, cx);
                true
            })
    });
    initial.focus(window);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delete_only_accepts_one_fresh_unmodified_key() {
        for (enter, expected, other) in [(false, "space", "enter"), (true, "enter", "space")] {
            assert!(confirm_key(expected, enter, false, true));
            assert!(!confirm_key(expected, enter, true, true));
            assert!(!confirm_key(expected, enter, false, false));
            assert!(!confirm_key(other, enter, false, true));
            assert!(!confirm_key("escape", enter, false, true));
        }
    }
}
