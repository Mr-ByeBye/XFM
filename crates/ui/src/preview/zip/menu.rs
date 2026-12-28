//! 压缩包内容区只挂一个菜单. 行标记右键命中, 空白处添加始终指向根目录.
use super::*;
use gpui::Div;
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use std::{cell::Cell, rc::Rc};

fn item(action: Action, label: &'static str) -> PopupMenuItem {
    let (symbol, key) = match action {
        Extract => ("download", ""),
        CopyFiles => (
            "copy",
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
        ),
        CopyList => ("view-list", ""),
        Add => ("plus", ""),
        AddFolder => ("folder", ""),
        Rename => ("rename", "f2"),
        Replace => ("swap", ""),
        Remove => ("trash", "delete"),
        Undo => (
            "back",
            if cfg!(target_os = "macos") {
                "cmd-z"
            } else {
                "ctrl-z"
            },
        ),
        Save => (
            "archive",
            if cfg!(target_os = "macos") {
                "cmd-s"
            } else {
                "ctrl-s"
            },
        ),
        SaveCopy => (
            "archive",
            if cfg!(target_os = "macos") {
                "cmd-shift-s"
            } else {
                "ctrl-shift-s"
            },
        ),
        Cancel => ("close", "escape"),
    };
    PopupMenuItem::element(move |_, cx| {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(theme::GAP)
            .whitespace_nowrap()
            .child(crate::icons::icon(symbol).size(px(15.)))
            .child(tr(label))
            .when(!key.is_empty(), |row| {
                row.child(div().flex_1().min_w(theme::INSET)).child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(crate::commands::shortcuts::display(key)),
                )
            })
    })
}

impl Preview {
    pub(in crate::preview) fn archive_menu(
        body: Div,
        hit: Rc<Cell<Option<usize>>>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        body.context_menu(move |mut menu, w, cx| {
            let row = hit.take();
            let Ok(Some((serial, focus, actions))) = view.update(cx, |v, cx| {
                if v.zip_hidden || v.zip_locked() {
                    return None;
                }
                let a = v.archive.as_mut()?;
                if let Some(i) = row {
                    if !a.chosen(i) {
                        a.select(i, false, false);
                    }
                } else {
                    a.clear_selection();
                }
                let mut actions = vec![];
                let can = |op| v.zip_editor.as_ref().is_some_and(|z| z.enabled(op, a));
                if a.has_selection() {
                    actions.push((Extract, "提取到...", true));
                    actions.push((CopyFiles, "提取到剪贴板", true));
                }
                if can(Add) {
                    actions.push((Add, "添加文件", true));
                    actions.push((AddFolder, "添加文件夹", true));
                    if row.is_some() {
                        actions.extend([
                            (Rename, "重命名", can(Rename)),
                            (Replace, "替换", can(Replace)),
                            (Remove, "移除", can(Remove)),
                        ]);
                    }
                    if can(Undo) {
                        actions.push((Undo, "撤销上一次 ZIP 编辑", true));
                    }
                    if can(Save) {
                        actions.push((Save, "保存修改", true));
                    }
                    actions.push((SaveCopy, "另存副本...", true));
                }
                actions.push((CopyList, "复制清单", !a.listing.is_empty()));
                cx.notify();
                Some((v.serial, v.focus.clone(), actions))
            }) else {
                return menu;
            };
            menu.focus_handle(cx).focus(w);
            menu = menu.min_w(px(242.)).action_context(focus);
            for (op, label, enabled) in actions {
                if (op == Add && row.is_some()) || op == SaveCopy {
                    menu = menu.separator();
                }
                let target = view.clone();
                menu = menu.item(
                    item(op, label)
                        .disabled(!enabled)
                        .on_click(move |_, w, cx| {
                            let _ = target.update(cx, |v, cx| {
                                if v.serial == serial {
                                    v.zip_action(op, w, cx);
                                }
                            });
                        }),
                );
            }
            menu
        })
    }

    pub(super) fn extract_to_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.archive.as_ref().filter(|a| a.has_selection()) else {
            return;
        };
        let api = self.platform.clone();
        #[cfg(target_os = "macos")]
        let result = a
            .export(api.clone(), self.entry.clone())
            .and_then(|s| xfm_filesystem::promises::archive(api, s));
        #[cfg(windows)]
        let result = {
            let lease = self.device.active.clone();
            let entry = lease
                .as_ref()
                .map_or_else(|| self.entry.clone(), |l| l.entry.clone());
            a.export(api, entry, lease)
        };
        let Ok(source) = result else {
            return self.flash(tr("请检查名称冲突, 路径或选中内容是否超过 1 GiB"), cx);
        };
        let serial = self.serial;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("提取").into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let choice = picker.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                if v.serial != serial || v.zip_hidden {
                    return;
                }
                let folder = match choice {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.remove(0),
                    Ok(Ok(None)) => return,
                    _ => return v.flash(tr("无法打开文件选择器"), cx),
                };
                let owner = v.owner.clone();
                #[cfg(target_os = "macos")]
                {
                    if !owner
                        .read_with(cx, |ws, _| {
                            !ws.privacy.active() && ws.operations.can_transfer()
                        })
                        .unwrap_or(false)
                    {
                        return v.flash(tr("请等待当前文件操作结束"), cx);
                    }
                    v.flash(tr("正在提取..."), cx);
                    cx.spawn_in(w, async move |weak, cx| {
                        let result = cx
                            .background_spawn(async move {
                                xfm_filesystem::promises::stage_archive(source)
                            })
                            .await;
                        let _ = weak.update_in(cx, |v, w, cx| {
                            let Ok(files) = result else {
                                return v.flash(tr("无法导出选中项目"), cx);
                            };
                            if !owner
                                .read_with(cx, |ws, _| !ws.privacy.active())
                                .unwrap_or(false)
                            {
                                cx.background_spawn(async move { drop(files) }).detach();
                                return;
                            }
                            if v.pane.is_some() {
                                let _ = owner
                                    .update(cx, |ws, cx| ws.enqueue_staged(files, folder, w, cx));
                            } else {
                                let _ = v.parent.update(cx, |_, main, cx| {
                                    let _ = owner.update(cx, |ws, cx| {
                                        ws.enqueue_staged(files, folder, main, cx)
                                    });
                                });
                            }
                        });
                    })
                    .detach();
                }
                #[cfg(windows)]
                {
                    let job = xfm_filesystem::PortableCopy::virtual_files(source, folder);
                    // 与拖出到目录使用相同的队列和冲突处理. 停靠时避免嵌套借用主窗口.
                    if v.pane.is_some() {
                        let _ = owner.update(cx, |o, cx| o.queue_device(job, w, cx));
                    } else {
                        let _ = v.parent.update(cx, |_, main, cx| {
                            let _ = owner.update(cx, |o, cx| o.queue_device(job, main, cx));
                        });
                    }
                }
            });
        })
        .detach();
    }
}
