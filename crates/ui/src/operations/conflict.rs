use super::*;
use crate::icons::{file, icon};
use gpui_component::radio::Radio;
use xfm_core::tr;
use xfm_filesystem::{ConflictKind, operation_display_path};

#[derive(Clone, Copy, Default)]
struct Choices {
    repeat: bool,
    files: Option<Decision>,
}

impl Choices {
    fn answer(self, decision: Decision) -> Answer {
        Answer {
            decision,
            repeat: self.repeat && decision != Decision::Cancel,
            merge_files: if decision == Decision::Merge {
                self.files
            } else {
                None
            },
        }
    }
}

impl Workspace {
    pub(super) fn show_conflict(
        &mut self,
        conflict: Conflict,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moving = self.operations.queue.moving();

        let cloud = self.cloud_path(&conflict.target.path)
            || (moving && self.cloud_path(&conflict.source.path));

        let Some(running) = &mut self.operations.running else {
            return;
        };
        if running.cancelling {
            return;
        }
        // 锁定期间不在密码页上方展示源文件和目标路径
        if self.privacy.active() {
            running.deferred_conflict = Some(conflict);
            return;
        }
        running.waiting = true;
        #[cfg(target_os = "macos")]
        {
            let title = xfm_core::tr(if moving {
                "移动冲突"
            } else {
                "复制冲突"
            });
            let name = conflict
                .target
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            self.browser
                .platform
                .mac_announce(&format!("{title}, {name}"), true);
        }

        let choices = cx.new(|_| Choices::default());
        let view = cx.weak_entity();
        let placement = dialog_drag::DialogDrag::named("conflict", true, cx);
        let merging = !moving && conflict.kind == ConflictKind::Directories;
        let name = conflict
            .target
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let repeat_label = match conflict.kind {
            ConflictKind::Directories => tr("应用于本任务后续同名目录"),
            ConflictKind::Files => tr("应用于本任务后续同名文件"),
            ConflictKind::Different => tr("应用于后续同类冲突"),
        };
        window.open_dialog(cx, move |dialog, popup, cx| {
            let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
            let dismiss = view.clone();
            let check = choices.clone();
            let state = *choices.read(cx);
            let buttons = [
                (tr("覆盖文件"), Decision::Replace),
                (tr("合并目录"), Decision::Merge),
                (tr("跳过"), Decision::Skip),
                (tr("保留两者"), Decision::KeepBoth),
                (tr("取消任务"), Decision::Cancel),
            ]
            .into_iter()
            .enumerate()
            .filter(|(_, (_, decision))| {
                conflict.kind.allows(*decision)
                    && !(moving && matches!(decision, Decision::Replace | Decision::Merge))
            })
            .map(|(id, (label, decision))| {
                let view = view.clone();
                let choices = choices.clone();
                Button::new(("conflict-choice", id))
                    .label(label)
                    .small()
                    .min_w(px(76.))
                    .map(|button| match decision {
                        Decision::Merge if state.files == Some(Decision::Replace) => {
                            button.danger()
                        }
                        Decision::Merge => button.primary(),
                        Decision::Replace => button.danger(),
                        Decision::Cancel => button.ghost(),
                        _ => button,
                    })
                    .on_click(move |_, window, cx| {
                        let answer = choices.read(cx).answer(decision);
                        if view
                            .update(cx, |this, cx| this.answer_conflict(answer, cx))
                            .unwrap_or(false)
                        {
                            window.close_dialog(cx);
                        }
                    })
            });
            let glyph = match conflict.target.kind {
                ObjectKind::Directory => icon("folder").text_color(p.folder),
                _ => file::named(&conflict.target.path, p),
            };
            let title = div()
                .id("conflict-title")
                .gap_2()
                .child(if moving {
                    tr("移动冲突")
                } else {
                    tr("复制冲突")
                })
                .child(div().h(px(15.)).w(px(1.)).bg(p.border))
                .child(glyph.size(px(16.)).flex_none())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::BODY_TEXT)
                        .child(name.clone()),
                );
            let height = 282. + if merging { 46. } else { 0. } + if cloud { 32. } else { 0. };
            let room = (popup.viewport_size().height - px(height - 68.)).clamp(px(74.), px(246.));
            placement
                .place(dialog, popup, title, px(640.), px(height))
                .overlay_closable(false)
                .close_button(false)
                .on_cancel(move |_, _, cx| {
                    let _ = dismiss.update(cx, |this, cx| {
                        this.answer_conflict(Answer::once(Decision::Cancel), cx)
                    });
                    true
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::INSET)
                        .child(
                            div()
                                .id("conflict-compare")
                                .max_h(room)
                                .overflow_y_scroll()
                                .border_1()
                                .border_color(p.border)
                                .rounded(theme::RADIUS)
                                .child(item_row(tr("源项目"), &conflict.source, p.accent, p))
                                .child(div().h(px(1.)).bg(p.border))
                                .child(item_row(tr("目标项目"), &conflict.target, p.muted, p)),
                        )
                        .when(cloud, |body| {
                            body.child(
                                div()
                                    .text_color(p.error)
                                    .child(tr("文件更改可能同步到其他设备")),
                            )
                        })
                        .when(merging, |body| {
                            body.child(file_choices(&choices, state.files, p))
                        })
                        .child(
                            Checkbox::new("repeat-conflict")
                                .label(repeat_label)
                                .checked(state.repeat)
                                .on_click(move |checked, _, cx| {
                                    check.update(cx, |value, cx| {
                                        value.repeat = *checked;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap(theme::GAP)
                                .pt_2()
                                .border_t_1()
                                .border_color(p.border)
                                .children(buttons),
                        ),
                )
        });
        cx.notify();
    }

    fn answer_conflict(&mut self, answer: Answer, cx: &mut Context<Self>) -> bool {
        let Some(running) = &mut self.operations.running else {
            return false;
        };
        if !running.waiting || !running.task.answer(answer) {
            return false;
        }
        running.waiting = false;
        running.cancelling = answer.decision == Decision::Cancel;
        cx.notify();
        true
    }
}

fn file_choices(choices: &Entity<Choices>, selected: Option<Decision>, p: theme::Palette) -> Div {
    let options = [
        (tr("覆盖文件"), Some(Decision::Replace)),
        (tr("按文件规则或询问"), None),
        (tr("跳过"), Some(Decision::Skip)),
        (tr("保留两者"), Some(Decision::KeepBoth)),
    ];
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(tr("合并时的同名文件")),
        )
        .children(options.into_iter().map(|(label, action)| {
            let choices = choices.clone();
            Radio::new(label)
                .small()
                .label(label)
                .checked(selected == action)
                .when(action == Some(Decision::Replace), |radio| {
                    radio.text_color(p.error)
                })
                .on_click(move |_, _, cx| {
                    choices.update(cx, |value, cx| {
                        value.files = action;
                        cx.notify();
                    });
                })
        }))
}

fn item_row(label: &'static str, item: &ConflictItem, tint: gpui::Hsla, p: theme::Palette) -> Div {
    let modified = item
        .modified
        .and_then(modified_text)
        .unwrap_or_else(|| tr("未知").into());
    let kind = match item.kind {
        ObjectKind::Directory => tr("目录"),
        ObjectKind::File => tr("文件"),
        ObjectKind::Link(_) => tr("符号链接"),
        ObjectKind::Unsupported => tr("特殊项目"),
    };
    div()
        .flex()
        .items_start()
        .gap_3()
        .px_3()
        .py_2()
        .bg(p.alternate)
        .child(
            div()
                .flex_none()
                .min_w(px(88.))
                .text_center()
                .text_color(tint)
                .bg(tint.opacity(0.10))
                .px_1()
                .rounded(theme::RADIUS)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().child(operation_display_path(&item.path).into_owned()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .text_color(p.muted)
                        .text_size(px(12.))
                        .child(kind)
                        .when_some(item.bytes, |d, bytes| {
                            d.child(div().text_color(p.text).child(format_size(bytes)))
                        })
                        .child(format!("{}  {modified}", tr("修改时间"))),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_replacement_is_only_authorized_by_explicit_selection_and_merge() {
        let choices = Choices {
            repeat: true,
            files: Some(Decision::Replace),
        };
        assert_eq!(Choices::default().answer(Decision::Merge).merge_files, None);
        assert_eq!(
            choices.answer(Decision::Merge).merge_files,
            Some(Decision::Replace)
        );
        for other in [
            Decision::Skip,
            Decision::KeepBoth,
            Decision::Cancel,
            Decision::Replace,
        ] {
            assert_eq!(choices.answer(other).merge_files, None);
        }
        assert!(!choices.answer(Decision::Cancel).repeat);
    }
}
