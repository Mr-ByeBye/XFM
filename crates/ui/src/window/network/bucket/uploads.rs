//! 只按需读取当前连接的本机回执. 用户点击操作后再复核源文件与云端会话.
use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{WindowExt, dialog::DialogButtonProps};
use object::{PendingList, PendingUpload};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
struct Target {
    id: PaneId,
    serial: usize,
    connection: Connection,
}
impl Target {
    fn current(&self, ws: &Workspace) -> bool {
        let t = ws.pane(self.id).tab();
        !ws.privacy.active()
            && self.connection.connected()
            && t.id == self.serial
            && t.network
                .bucket
                .as_ref()
                .is_some_and(|b| b.connection.profile().id == self.connection.profile().id)
    }
}

fn detail(item: &PendingUpload) -> String {
    let [a, b, c, ..] = item.token();
    format!(
        "{} / {}   |   {} {}   |   {}   |   #{a:02X}{b:02X}{c:02X}",
        xfm_core::format_size(item.confirmed),
        xfm_core::format_size(item.size),
        item.parts,
        tr("片"),
        file_list::modified_text(item.modified).unwrap_or_default()
    )
}

impl Workspace {
    pub(super) fn pending_uploads(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let tab = self.pane(id).tab();
        let Some(panel) = tab
            .network
            .bucket
            .as_ref()
            .filter(|b| b.ready() && !b.connection.is_bucket_list())
        else {
            return;
        };
        let target = Target {
            id,
            serial: tab.id,
            connection: panel.connection.clone(),
        };
        let c = target.connection.clone();
        let Some(p) = self.begin_upload_action(&c, tr("正在检查本机上传记录"), 0, 0, cx)
        else {
            return;
        };
        let task = cx.background_spawn(async move { c.pending_uploads(&c.profile().prefix, &p) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                if !ws.finish_upload_action(cx) || !target.current(ws) || w.has_active_dialog(cx) {
                    return;
                }
                match result {
                    Ok(list) => ws.show_uploads(target, list, w, cx),
                    Err(e) => ws.show_file_error(
                        format!("{} | {}", tr("无法读取本机上传记录"), failure(&e)),
                        cx,
                    ),
                }
            });
        })
        .detach()
    }

    fn show_uploads(
        &self,
        target: Target,
        list: PendingList,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const PAGE: usize = 5;
        let page = Rc::new(Cell::new(0usize));
        let pages = list.items.len().div_ceil(PAGE).max(1);
        let drag = DialogDrag::named("pending-uploads", true, cx);
        let owner = cx.weak_entity();
        let palette = self.palette;
        w.open_dialog(cx, move |d, w, _| {
            let profile = target.connection.profile();
            let mut location = profile.bucket.clone();
            if profile.label != profile.bucket {
                location = format!("{}  /  {location}", profile.label);
            }
            if !profile.prefix.is_empty() {
                location.push('/');
                location.push_str(&profile.prefix);
            }
            // 打开对话框时 Workspace 可能仍处于更新中, 只在事件回调中读取标签页.
            let live = target.connection.connected();
            let mut body = div()
                .flex()
                .flex_col()
                .gap_2()
                .text_size(theme::BODY_TEXT)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(palette.accent)
                                .child(location),
                        )
                        .child(format!("{} {}", list.items.len(), tr("项"))),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(palette.muted)
                        .child(tr("仅显示本机可验证的断点, 续传时请选回原文件")),
                );
            if !live {
                body = body.child(tr("连接已断开, 请重新打开"));
            } else if list.items.is_empty() {
                body = body.child(
                    div()
                        .h(px(64.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(palette.muted)
                        .child(tr("没有可管理的未完成上传")),
                );
            } else {
                let mut rows = div()
                    .id("pending-upload-list")
                    .max_h(px(292.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col();
                for (i, item) in list
                    .items
                    .iter()
                    .enumerate()
                    .skip(page.get() * PAGE)
                    .take(PAGE)
                {
                    let key = item.key.clone();
                    let dir = key.rfind('/').map_or("", |n| &key[..=n]);
                    let rights = target.connection.access(dir);
                    let meta = detail(item);
                    let actions = |abort: bool| {
                        let owner = owner.clone();
                        let target = target.clone();
                        let item = item.clone();
                        Button::new((
                            if abort {
                                "abort-upload"
                            } else {
                                "resume-upload"
                            },
                            i,
                        ))
                        .small()
                        .outline()
                        .label(tr(if abort { "放弃" } else { "继续上传..." }))
                        .disabled(if abort {
                            !rights.can_delete()
                        } else {
                            !rights.can_write()
                        })
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = owner.update(cx, |ws, cx| {
                                if !target.current(ws) {
                                    return;
                                }
                                if abort {
                                    ws.confirm_abort(target.clone(), item.clone(), w, cx)
                                } else {
                                    ws.pick_resume(target.clone(), item.clone(), w, cx)
                                }
                            });
                        })
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_none()
                            .gap_2()
                            .h(px(56.))
                            .border_t_1()
                            .border_color(palette.border)
                            .child(
                                div()
                                    .id(("part-row", i))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().truncate().child(key.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(theme::SMALL_TEXT)
                                            .text_color(palette.muted)
                                            .child(meta),
                                    )
                                    .tooltip(move |w, cx| Tooltip::new(key.clone()).build(w, cx)),
                            )
                            .child(actions(false))
                            .child(actions(true)),
                    );
                }
                body = body.child(rows);
            }
            if list.truncated {
                body = body.child(
                    div()
                        .text_color(palette.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(tr("仅显示部分记录, 处理后请刷新")),
                );
            }
            let refresh = owner.clone();
            let id = target.id;
            let nav = |forward: bool| {
                let page = page.clone();
                Button::new(if forward { "parts-next" } else { "parts-prev" })
                    .small()
                    .ghost()
                    .label(tr(if forward { "下一页" } else { "上一页" }))
                    .disabled(if forward {
                        page.get() + 1 >= pages
                    } else {
                        page.get() == 0
                    })
                    .on_click(move |_, w, _| {
                        page.set(if forward {
                            (page.get() + 1).min(pages - 1)
                        } else {
                            page.get().saturating_sub(1)
                        });
                        w.refresh()
                    })
            };
            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("pending-refresh")
                        .small()
                        .outline()
                        .disabled(!live)
                        .label(tr("刷新"))
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = refresh.update(cx, |ws, cx| ws.pending_uploads(id, w, cx));
                        }),
                )
                .child(div().flex_1())
                .when(pages > 1, |d| {
                    d.child(nav(false))
                        .child(format!("{} / {pages}", page.get() + 1))
                        .child(nav(true))
                })
                .child(
                    Button::new("pending-done")
                        .small()
                        .outline()
                        .label(tr("关闭"))
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                );
            drag.standard(
                d,
                w,
                tr("未完成上传"),
                622.,
                168. + 56. * (list.items.len().clamp(1, PAGE) as f32),
            )
            .child(body.child(footer))
        });
    }

    fn pick_resume(
        &self,
        target: Target,
        item: PendingUpload,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择原文件继续上传").into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let Some(src) = paths.into_iter().next() else {
                return;
            };
            let _ = weak.update_in(cx, |ws, w, cx| {
                ws.manage_upload(target, item, Some(src), w, cx)
            });
        })
        .detach()
    }

    fn confirm_abort(
        &self,
        target: Target,
        item: PendingUpload,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("abort-upload", true, cx);
        let p = self.palette;
        w.open_dialog(cx, move |d, w, _| {
            let target = target.clone();
            let item = item.clone();
            let owner = owner.clone();
            drag.standard(d, w, tr("放弃未完成上传"), 526., 262.)
                .confirm()
                .keyboard(false)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("放弃上传"))
                        .cancel_text(tr("取消"))
                        .ok_variant(gpui_component::button::ButtonVariant::Danger),
                )
                .child(
                    div()
                        .id("abort-object")
                        .max_h(px(78.))
                        .overflow_y_scroll()
                        .whitespace_normal()
                        .child(format!(
                            "{}/{}",
                            target.connection.profile().bucket,
                            item.key
                        )),
                )
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(detail(&item)),
                )
                .child(div().whitespace_normal().text_color(p.error).child(tr(
                    "将中止这次上传并移除本机断点, 已上传的分片将无法继续使用",
                )))
                .child(
                    div()
                        .whitespace_normal()
                        .child(tr("保留源文件和已完成的对象, 若会话已失效则仅清理断点")),
                )
                .on_ok(move |_, w, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        ws.manage_upload(target.clone(), item.clone(), None, w, cx)
                    });
                    true
                })
        });
    }

    fn manage_upload(
        &mut self,
        target: Target,
        item: PendingUpload,
        src: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !target.current(self) {
            return;
        }
        let resume = src.is_some();
        let (caption, size, confirmed) = if resume {
            (tr("继续上传"), item.size, item.confirmed)
        } else {
            (tr("正在放弃上传"), 0, 0)
        };
        let c = target.connection.clone();
        let Some(signal) = self.begin_upload_action(&c, caption, size, confirmed, cx) else {
            return;
        };
        let token = item.token();
        let task = cx.background_spawn(async move {
            if let Some(path) = src {
                c.resume_upload(&item, &path, &signal)
            } else {
                c.abort_upload(&item, &signal)
            }
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            // 只在操作成功后更新本窗口失败清单. 保留原顺序和同批其他文件.
            let mut stale = false;
            if result.is_ok()
                && let Ok(mut plans) = weak.update(cx, |ws, _| {
                    std::mem::take(&mut ws.browser.network.downloads.retry)
                })
                && !plans.is_empty()
            {
                let (mut plans, failed) = cx
                    .background_spawn(async move {
                        let mut failed = false;
                        for plan in &mut plans {
                            if plan.kind() == object::batch::Kind::Upload
                                && plan.resolve_upload(token).is_err()
                            {
                                failed = true;
                            }
                        }
                        plans.retain(|p| p.count() > 0);
                        (plans, failed)
                    })
                    .await;
                stale = failed;
                let _ = weak.update(cx, |ws, _| {
                    let queue = &mut ws.browser.network.downloads;
                    plans.append(&mut queue.retry);
                    queue.retry = plans;
                    queue.prune();
                });
            }
            let _ = weak.update_in(cx, |ws, w, cx| {
                if !ws.finish_upload_action(cx) {
                    return;
                }
                match result {
                    Ok(()) => {
                        ws.show_file_message(
                            tr(if resume {
                                "上传已完成"
                            } else {
                                "已清理未完成上传"
                            })
                            .into(),
                            cx,
                        );
                        if stale {
                            ws.show_file_error(tr("未能更新失败清单, 重试前请核对目标").into(), cx);
                        }
                        if resume {
                            let id = &target.connection.profile().id;
                            for pane in &mut ws.panes {
                                for tab in &mut pane.tabs {
                                    if let Some(b) = &mut tab.network.bucket
                                        && &b.connection.profile().id == id
                                    {
                                        b.dirty = true;
                                    }
                                }
                            }
                            for id in [PaneId::Left, PaneId::Right] {
                                ws.refresh_dirty_bucket(id, cx);
                            }
                        } else if target.current(ws) {
                            ws.pending_uploads(target.id, w, cx);
                        }
                    }
                    Err(e) => {
                        let text = match (resume, e.kind()) {
                            (true, io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData) => {
                                tr("原文件或断点不匹配, 请检查文件路径和内容")
                            }
                            (true, io::ErrorKind::NotFound) => {
                                tr("原文件或上传会话不存在, 请核对后重新上传")
                            }
                            _ => failure(&e),
                        };
                        ws.show_file_error(
                            format!(
                                "{} | {text}",
                                tr(if resume {
                                    "续传未完成"
                                } else {
                                    "未能确认清理结果, 请刷新后重试"
                                })
                            ),
                            cx,
                        );
                    }
                }
            });
        })
        .detach()
    }
}
