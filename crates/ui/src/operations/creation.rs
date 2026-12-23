use super::*;
use gpui::{App, WeakEntity};
use gpui_component::{Selectable, input::Enter};
use xfm_filesystem::CreationPlan;

struct Form {
    kind: CreateKind,
    batch: bool,
    message: Option<String>,
}

impl Workspace {
    fn batch_preference(&self, kind: CreateKind) -> bool {
        match kind {
            CreateKind::Folder => self.desktop.batch_folders,
            CreateKind::File => self.desktop.batch_files,
        }
    }
    pub(super) fn creation_dialog(
        &mut self,
        parent: PathBuf,
        kind: CreateKind,
        draft: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let batch = self.batch_preference(kind) || draft.contains('\n');
        // 两种模式都保留换行, 避免单行输入组件把粘贴的多条路径拼成同一个名字
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(1)
                .soft_wrap(false)
                .placeholder(xfm_core::tr("输入名称或相对路径"))
                .default_value(draft)
        });
        let form = cx.new(|_| Form {
            kind,
            batch,
            message: None,
        });
        let state = form.clone();
        let subscription = cx.subscribe_in(&input, window, move |_, input, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let multi = input.read(cx).value().contains('\n');
                state.update(cx, |s, cx| {
                    s.batch |= multi;
                    s.message = None;
                    cx.notify();
                });
                window.refresh();
            }
        });
        let palette = self.palette;
        let view = cx.weak_entity();
        let focus = input.clone();
        let drag = crate::operations::dialog_drag::DialogDrag::named("create", false, cx);
        window.open_dialog(cx, move |dialog, window, cx| {
            let _keep = &subscription;
            let state = form.read(cx);
            let batch = state.batch;
            let kind = state.kind;
            let folder = kind == CreateKind::Folder;
            let mut modes = div().flex().items_center().gap(theme::GAP);
            for (mode, label) in [
                (CreateKind::Folder, xfm_core::tr("文件夹")),
                (CreateKind::File, xfm_core::tr("文件")),
            ] {
                let state = form.clone();
                let input = input.clone();
                let owner = view.clone();
                modes = modes.child(
                    Button::new(label)
                        .small()
                        .ghost()
                        .selected(mode == kind)
                        .label(label)
                        .on_click(move |_, window, cx| {
                            let multi = input.read(cx).value().contains('\n');
                            let pref = owner
                                .upgrade()
                                .is_some_and(|v| v.read(cx).batch_preference(mode));
                            state.update(cx, |s, cx| {
                                s.kind = mode;
                                s.batch = pref || multi;
                                s.message = None;
                                cx.notify()
                            });
                            input.update(cx, |i, cx| i.focus(window, cx));
                            window.refresh();
                        }),
                );
            }
            let owner = view.clone();
            let toggle = form.clone();
            let editor = input.clone();
            let check = Checkbox::new("batch-creation")
                .label(xfm_core::tr("批量创建"))
                .checked(batch)
                .on_click(move |checked, window, cx| {
                    let multiline = editor.read(cx).value().contains('\n');
                    toggle.update(cx, |state, cx| {
                        if !checked && multiline {
                            state.message =
                                Some(xfm_core::tr("请先将路径整理为一行, 再关闭批量创建").into());
                        } else {
                            // 只记住显式勾选, 多行粘贴临时展开不改变个人偏好
                            let _ = owner.update(cx, |w, cx| {
                                match state.kind {
                                    CreateKind::File => w.desktop.batch_files = *checked,
                                    CreateKind::Folder => w.desktop.batch_folders = *checked,
                                }
                                w.remember(window);
                                cx.notify()
                            });
                            state.batch = *checked;
                            state.message = None;
                        }
                        cx.notify();
                    });
                    editor.update(cx, |i, cx| i.focus(window, cx));
                    window.refresh();
                });
            let info = if batch {
                let lines = input
                    .read(cx)
                    .value()
                    .lines()
                    .filter(|s| !s.trim().is_empty())
                    .count();
                let modifier = if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Ctrl"
                };
                xfm_core::i18n::render(
                    "{lines} 条路径 | Enter 换行, {modifier}+Enter 创建",
                    &[format!("{}", lines), modifier.to_string()],
                )
            } else {
                if folder {
                    xfm_core::tr("支持多级路径, 例如 项目/设计/原稿")
                } else {
                    xfm_core::tr("自动创建父目录, 例如 项目/src/main.rs")
                }
                .to_owned()
            };
            // 单行按一行文字 + 上下对称内边距 + 边框计算, 保留多行粘贴能力
            let padding = px(3.);
            let height = if batch {
                (window.viewport_size().height * 0.25).clamp(px(108.), px(206.))
            } else {
                window.rem_size() * 1.25 + (padding + px(1.)) * 2.
            };
            let view = view.clone();
            let dir = parent.clone();
            let field_input = input.clone();
            let input = input.clone();
            let form = form.clone();
            let confirm = move |window: &mut Window, cx: &mut App| {
                submit(&view, &input, &form, &dir, window, cx)
            };
            let by_key = confirm.clone();
            let field = div()
                .capture_action(move |key: &Enter, window, cx| {
                    if !batch || key.secondary {
                        cx.stop_propagation();
                        if by_key(window, cx) {
                            window.close_dialog(cx);
                        }
                    }
                })
                .child(
                    Input::new(&field_input)
                        .small()
                        .w_full()
                        .h(height)
                        .when(!batch, |field| field.py(padding)),
                );
            let position = div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(theme::GAP)
                .child(
                    div()
                        .text_color(palette.muted)
                        .flex_shrink_0()
                        .child(xfm_core::tr("位置")),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(parent.display().to_string()),
                );
            let options = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme::GAP)
                .child(check)
                .child(
                    div()
                        .text_color(palette.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(info),
                );
            let hint = if folder {
                xfm_core::tr(
                    "每行一条相对路径, 支持 / 和 \\ 分隔, 空行和重复路径会跳过, 已有文件夹会复用",
                )
            } else {
                xfm_core::tr("每行一个空文件, 自动创建父目录, 跳过已有文件和重复路径")
            };
            let contents = div()
                .flex()
                .flex_col()
                .gap(theme::INSET)
                .child(modes)
                .child(position)
                .child(field)
                .child(options)
                .when(batch, |body| {
                    body.child(
                        div()
                            .text_size(theme::BODY_TEXT)
                            .text_color(palette.muted)
                            .child(hint),
                    )
                })
                .when_some(state.message.clone(), |body, error| {
                    body.child(div().text_color(palette.error).child(error))
                });
            let header = div()
                .id("folder-dialog-title")
                .flex()
                .items_center()
                .gap(theme::GAP)
                .child(
                    crate::icons::icon(if folder { "folder-new" } else { "file" }).text_color(
                        if folder {
                            palette.folder
                        } else {
                            palette.accent
                        },
                    ),
                )
                .child(if folder {
                    xfm_core::tr("新建文件夹")
                } else {
                    xfm_core::tr("新建空文件")
                });
            let chrome = if batch { px(266.) } else { px(230.) };
            let warning = if state.message.is_some() {
                px(36.)
            } else {
                px(0.)
            };
            drag.place(dialog, window, header, px(554.), height + chrome + warning)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(if folder {
                            xfm_core::tr("创建文件夹")
                        } else {
                            xfm_core::tr("创建文件")
                        })
                        .cancel_text(xfm_core::tr("取消")),
                )
                .child(contents)
                .on_ok(move |_, window, cx| confirm(window, cx))
        });
        window
            .on_next_frame(move |window, cx| focus.update(cx, |input, cx| input.focus(window, cx)));
        cx.notify();
    }
}
fn submit(
    view: &WeakEntity<Workspace>,
    input: &Entity<InputState>,
    form: &Entity<Form>,
    parent: &Path,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let value = input.read(cx).value();
    let kind = form.read(cx).kind;
    let result = CreationPlan::parse(&value, kind)
        .map_err(|e| e.to_string())
        .and_then(|plan| {
            let title = match (kind, plan.targets() > 1) {
                (CreateKind::Folder, true) => xfm_core::tr("批量新建文件夹"),
                (CreateKind::Folder, false) => xfm_core::tr("新建文件夹"),
                (CreateKind::File, true) => xfm_core::tr("批量新建文件"),
                (CreateKind::File, false) => xfm_core::tr("新建文件"),
            };
            view.update(cx, |this, cx| {
                if !this.operations.can_drag() {
                    return Err(xfm_core::tr("请等待当前文件操作结束").to_owned());
                }
                this.start_file_task(
                    Operation::CreatePaths {
                        parent: parent.to_owned(),
                        plan,
                    },
                    title.into(),
                    window,
                    cx,
                );
                Ok(())
            })
            .map_err(|_| xfm_core::tr("当前窗口已关闭").to_owned())?
        });
    if let Err(error) = result {
        form.update(cx, |state, cx| {
            state.message = Some(error);
            cx.notify()
        });
        window.refresh();
        return false;
    }
    true
}

pub(super) fn folder_name<'a>(
    base: &str,
    names: impl Iterator<Item = &'a std::ffi::OsStr>,
) -> OsString {
    let mut used = std::collections::HashSet::new();
    for name in names.filter_map(std::ffi::OsStr::to_str) {
        let Some(prefix) = name.get(..base.len()) else {
            continue;
        };
        if !prefix.eq_ignore_ascii_case(base) {
            continue;
        }
        let tail = &name[base.len()..];
        if tail.is_empty() {
            used.insert(1usize);
        } else if let Some(n) = tail
            .strip_prefix(" (")
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.parse::<usize>().ok())
        {
            used.insert(n);
        }
    }
    let mut n = 1;
    while used.contains(&n) {
        n += 1;
    }
    if n == 1 {
        base.into()
    } else {
        format!("{base} ({n})").into()
    }
}

impl Workspace {
    // 仅在创建完成并刷新原标签后进入编辑, 不跟随其他面板的监听刷新
    pub(crate) fn rename_new_folder(
        &mut self,
        pane: PaneId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operations.running.is_some()
            || self
                .operations
                .new_folder
                .as_ref()
                .is_none_or(|t| t.0 != pane)
        {
            return;
        }
        let Some((_, id, path)) = self.operations.new_folder.take() else {
            return;
        };
        if self.active != pane || self.operations.edit.is_some() || w.has_active_dialog(cx) {
            return;
        }
        let tab = self.panes[pane.index()].tab_mut();
        if tab.id != id
            || path.parent() != Some(tab.path())
            || tab.error.is_some()
            || tab.search.active()
            || !tab.select_revealed(path.clone())
        {
            return;
        }
        if let Some(entry) = tab
            .listing
            .as_ref()
            .and_then(|l| l.entry(l.row_for(&path)?))
            .cloned()
            && entry.kind == Kind::Directory
            && !entry.symlink
        {
            self.start_inline_rename(pane, entry, w, cx);
        }
    }
}
#[test]
fn folder_name_reuses_gaps_without_matching_unrelated_names() {
    use std::ffi::OsStr;
    let names = ["New Folder (3)", "NEW FOLDER", "文件", "New Folder (4)"];
    assert_eq!(
        folder_name("New Folder", names.into_iter().map(OsStr::new)),
        "New Folder (2)"
    );
    assert_eq!(
        folder_name("新建文件夹", names.into_iter().map(OsStr::new)),
        "新建文件夹"
    );
}
