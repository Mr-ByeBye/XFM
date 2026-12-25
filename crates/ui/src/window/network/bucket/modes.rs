//! 只在打开权限窗口时获取列表里缺少的权限, 不创建探测文件
use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    WindowExt,
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputEvent, InputState},
};
use object::{ModeChanges, ModePatch};
use std::{cell::Cell, rc::Rc};
mod editor;
use editor::Editor;

struct Target {
    connection: Connection,
    directory: String,
    items: Vec<Object>,
}

impl Workspace {
    pub(super) fn edit_remote_modes(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let tab = self.pane(id).tab();
        let Some(b) = tab.network.bucket.as_ref().filter(|b| {
            b.ready()
                && b.actionable_selection()
                && b.connection.supports_modes()
                && !b.connection.is_read_only()
        }) else {
            return;
        };
        let serial = tab.id;
        let mut target = Target {
            connection: b.connection.clone(),
            directory: b.prefix.clone(),
            items: b.selected.iter().map(|&i| b.rows[i].clone()).collect(),
        };
        if target.items.iter().all(|v| v.rights.mode.is_some()) {
            return self.show_remote_modes(target, w, cx);
        }
        let Some(p) = self.begin_upload_action(&target.connection, tr("正在读取权限"), 0, 0, cx)
        else {
            return;
        };
        let work = cx.background_spawn(async move {
            let result = target
                .connection
                .supply_modes(&target.directory, &mut target.items, &p);
            (target, result)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (target, result) = work.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                if !ws.finish_upload_action(cx)
                    || ws.pane(id).tab().id != serial
                    || w.has_active_dialog(cx)
                {
                    return;
                }
                let Some(b) = ws.pane(id).tab().network.bucket.as_ref() else {
                    return;
                };
                if !b.ready()
                    || b.connection.profile().id != target.connection.profile().id
                    || b.prefix != target.directory
                    || !b
                        .selected
                        .iter()
                        .map(|&i| b.rows[i].identity())
                        .eq(target.items.iter().map(Object::identity))
                {
                    return;
                }
                if let Err(e) = result {
                    ws.show_file_error(failure(&e).into(), cx);
                    return;
                }
                ws.show_remote_modes(target, w, cx);
            });
        })
        .detach()
    }

    fn show_remote_modes(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        let files = Editor::new(false, &target.items, w, cx);
        let dirs = Editor::new(true, &target.items, w, cx);
        let has_folders = dirs.count > 0;
        let ftp = target.connection.profile().ftp.is_some();
        let recurse = Rc::new(Cell::new(false));
        let invalid = Rc::new(Cell::new(false));
        let caption = if let [item] = target.items.as_slice() {
            item.name.clone()
        } else {
            format!(
                "{} {}  |  {}",
                target.items.len(),
                tr("项"),
                operation_target(&target.connection, &target.directory)
            )
        };
        let holder = Rc::new(std::cell::RefCell::new(Some(target)));
        let drag = DialogDrag::named("network-unix-modes", true, cx);
        let owner = cx.weak_entity();
        let p = self.palette;
        w.open_dialog(cx, move |d, w, _| {
            let recursive = recurse.get();
            let show_files = files.count > 0 || recursive;
            let mut content = div()
                .id("network-modes-content")
                .max_h(px((f32::from(w.viewport_size().height) - 190.).max(160.)))
                .overflow_y_scroll()
                .child(div().truncate().text_color(p.accent).child(caption.clone()));
            if has_folders {
                let toggle = recurse.clone();
                content = content.child(
                    div().mt_2().child(
                        Checkbox::new("remote-recursive")
                            .checked(recursive)
                            .label(tr("应用到子文件和子文件夹"))
                            .on_click(move |v, w, _| {
                                toggle.set(*v);
                                w.refresh()
                            }),
                    ),
                );
                content = content.child(dirs.render(p));
            }
            if show_files {
                content = content.child(files.render(p))
            }
            let bad = dirs.invalid() || show_files && files.invalid();
            let changes = ModeChanges {
                files: if show_files {
                    files.change()
                } else {
                    ModePatch::default()
                },
                folders: dirs.change(),
                recursive,
            };
            let ready = !bad && (changes.files.changed() || changes.folders.changed());
            let hint = if bad {
                "请输入 0000 到 0777 的八进制权限值"
            } else if !ready && invalid.get() {
                "请先选择要修改的权限"
            } else if recursive && ftp {
                "递归修改无法撤销, 不跟随链接. 无法读取原权限时, 设置完整数值可能清除特殊位"
            } else if recursive {
                "递归修改无法撤销, 不跟随链接. 未修改的权限保持原样"
            } else if dirs.unknown || files.unknown {
                "服务器未提供原权限, 设置完整数值可能清除特殊位"
            } else if dirs.mixed() || files.mixed() {
                "横线表示权限不同, 未修改的权限保持原样"
            } else {
                "可输入 644 或 0644, 也可勾选权限"
            };
            content = content.child(
                div()
                    .mt_2()
                    .text_size(theme::SMALL_TEXT)
                    .whitespace_normal()
                    .text_color(if bad || recursive || !ready && invalid.get() {
                        p.error
                    } else {
                        p.muted
                    })
                    .child(tr(hint)),
            );
            let owner = owner.clone();
            let holder = holder.clone();
            let warn = invalid.clone();
            drag.standard(
                d,
                w,
                tr("设置权限"),
                514.,
                if show_files && has_folders {
                    616.
                } else {
                    403.
                },
            )
            .confirm()
            .keyboard(false)
            .button_props(
                DialogButtonProps::default()
                    .ok_text(tr(if recursive { "递归应用" } else { "应用" }))
                    .cancel_text(tr("取消")),
            )
            .child(content)
            .on_ok(move |_, w, cx| {
                if !ready {
                    warn.set(true);
                    w.refresh();
                    return false;
                }
                let _ = owner.update(cx, |ws, cx| {
                    if let Some(target) = holder.borrow_mut().take() {
                        ws.apply_remote_modes(target, changes, cx)
                    }
                });
                true
            })
        })
    }

    fn apply_remote_modes(&mut self, target: Target, changes: ModeChanges, cx: &mut Context<Self>) {
        let Target {
            connection,
            directory,
            items,
        } = target;
        let Some(meter) = self.begin_bucket(&connection, queue::Activity::Modes, cx) else {
            return;
        };
        let profile = connection.profile().id.clone();
        let task = cx.background_spawn(async move {
            let result = connection.change_modes(&directory, items, changes, &meter);
            (result, meter.stats(), directory)
        });
        cx.spawn(async move |weak, cx| {
            let (result, stats, prefix) = task.await;
            let _ = weak.update(cx, |ws, cx| {
                let active = ws.finish_upload_action(cx);
                if ws.privacy.active() || ws.browser.network.downloads.closing {
                    return;
                }
                ws.refresh_remote_changes(&profile, &prefix, cx);
                let status = format!(
                    "{} | {} {}/{}",
                    tr("设置权限"),
                    tr("已处理"),
                    stats.2,
                    stats.0
                );
                match result {
                    Ok(0) if active => ws.show_file_message(status, cx),
                    Ok(n) if active => ws.show_file_message(
                        format!("{status} | {} {n}", tr("服务器已接受但无法回读")),
                        cx,
                    ),
                    other => {
                        let cause = match other.err().map(|e| e.kind()) {
                            None | Some(io::ErrorKind::Interrupted) => tr("已取消"),
                            Some(io::ErrorKind::Unsupported) => {
                                tr("服务器不支持修改权限或未提供所需的权限信息")
                            }
                            Some(io::ErrorKind::PermissionDenied) => tr("没有权限修改此项目"),
                            Some(kind) => failure(&kind.into()),
                        };
                        ws.show_file_error(
                            format!("{status} | {cause} | {}", tr("已停止, 请刷新核对远端结果")),
                            cx,
                        )
                    }
                }
            });
        })
        .detach()
    }
}
