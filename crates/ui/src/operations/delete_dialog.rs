use super::*;
use gpui::KeyDownEvent;
use std::{cell::Cell, rc::Rc};
use xfm_core::{DeleteMode, tr};
use xfm_filesystem::DeletePlan;

fn confirm_key(key: &str, held: bool, plain: bool) -> bool {
    key == "space" && !held && plain
}

pub(super) fn open(
    plan: DeletePlan,
    mode: DeleteMode,
    parent: PathBuf,
    summary: String,
    (count, cloud, removable): (usize, bool, bool),
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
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
    let height = height + if cloud { 30. } else { 0. } + if offer { 40. } else { 0. };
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
        // 只在此对话框持有焦点时接收独立按下的空格. 复用已核验的删除计划
        let header = div()
            .id("delete-title")
            .track_focus(&focus)
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                let key = &e.keystroke.key;
                if !window.is_window_active() || !window.has_active_dialog(cx) {
                    return;
                }
                if key == "escape" || key == "space" {
                    cx.stop_propagation();
                    window.prevent_default();
                    if key == "escape" {
                        window.close_dialog(cx);
                    } else if confirm_key(
                        key,
                        e.is_held,
                        e.keystroke.modifiers == Default::default(),
                    ) {
                        window.close_dialog(cx);
                        submit(window, cx);
                    }
                }
            })
            .child(title.clone());
        let label = if fast {
            tr("快速永久删除 (空格)").to_owned()
        } else {
            format!("{} ({})", mode.label(), tr("空格"))
        };
        let buttons = DialogButtonProps::default()
            .ok_text(label)
            .cancel_text(tr("取消 (Esc)"));
        let dialog = position
            .place(dialog, window, header, px(width), px(height))
            .confirm()
            // 仅回收站沿用组件的 Enter 确认, 永久删除仍需明确点击或单按空格.
            .keyboard(recycle)
            .button_props(if recycle {
                buttons
            } else {
                buttons.ok_variant(gpui_component::button::ButtonVariant::Danger)
            })
            .child(
                div()
                    .when(!recycle, |d| d.text_color(p.error))
                    .child(message),
            );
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
                                                (count, cloud, false),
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
    fn delete_only_accepts_fresh_unmodified_space() {
        assert!(confirm_key("space", false, true));
        assert!(!confirm_key("space", true, true));
        assert!(!confirm_key("space", false, false));
        assert!(!confirm_key("enter", false, true));
    }
}
