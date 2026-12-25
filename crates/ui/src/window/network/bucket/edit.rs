use super::*;
use crate::operations::{FileCommand, dialog_drag::DialogDrag};
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputEvent, InputState},
};
use object::Change;
use xfm_core::rename::{Mode, Rule, Source};

enum Edit {
    Add(Vec<PathBuf>),
    Folder,
    Folders,
    Rename(Vec<Object>),
}
impl Edit {
    fn label(&self) -> &'static str {
        tr(match self {
            Self::Add(_) => "上传",
            Self::Folder => "新建文件夹",
            Self::Folders => "批量新建文件夹",
            Self::Rename(v) if v.len() > 1 => "批量重命名",
            Self::Rename(_) => "重命名",
        })
    }
    fn plan(&self, text: &str, prefix: &str) -> Result<Vec<Change>, String> {
        self.generate(text, prefix, usize::MAX, std::time::SystemTime::now())
    }

    fn generate(
        &self,
        text: &str,
        prefix: &str,
        limit: usize,
        now: std::time::SystemTime,
    ) -> Result<Vec<Change>, String> {
        let changes: Vec<Change> = match self {
            Self::Folder => vec![Change::Folder(text.into())],
            Self::Folders => {
                let mut seen = BTreeSet::new();
                let mut list = Vec::new();
                for item in text
                    .lines()
                    .take(limit)
                    .filter(|line| !line.trim().is_empty())
                {
                    let name = item.replace('\\', "/");
                    if name.len() + 1 + prefix.len() > 1024 || !object::folder_path(&name) {
                        return Err(tr("文件名或路径无效").into());
                    }
                    if seen.insert(name.clone()) {
                        list.push(Change::Folder(name));
                    }
                }
                return if list.is_empty() {
                    Err(tr("请输入文件夹名称").into())
                } else {
                    Ok(list)
                };
            }
            Self::Add(paths) => paths.iter().cloned().map(Change::Upload).collect(),
            Self::Rename(items) => {
                if text.len() > 1024 || text.trim().is_empty() {
                    return Err(tr("文件名或路径无效").into());
                }
                let rule = Rule {
                    mode: Mode::Template,
                    template: text.into(),
                    ..Default::default()
                };
                let generator = if items.len() > 1 {
                    Some(rule.compile("", items.len(), now)?)
                } else {
                    None
                };
                let existing: BTreeSet<_> =
                    items.iter().take(limit).map(|o| o.name.as_str()).collect();
                let mut changes = Vec::new();
                for (i, item) in items.iter().take(limit).enumerate() {
                    let name = if let Some(g) = &generator {
                        g.generate(
                            Source {
                                name: &item.name,
                                directory: item.folder,
                                parent: prefix.trim_end_matches('/').rsplit('/').next(),
                                created: None,
                                modified: item.modified,
                            },
                            i,
                        )?
                    } else {
                        text.to_owned()
                    };
                    if name != item.name {
                        if existing.contains(name.as_str()) {
                            return Err(tr("目标已存在, 未覆盖").into());
                        }
                        changes.push(Change::Rename(item.clone(), name))
                    }
                }
                changes
            }
        };
        let mut seen = BTreeSet::new();
        for change in &changes {
            let name = change.name();
            if prefix.len() + name.len() + usize::from(matches!(change, Change::Folder(_))) > 1024
                || xfm_filesystem::validate_component(name.as_ref()).is_err()
            {
                return Err(tr("文件名或路径无效").into());
            }
            if !seen.insert(name) {
                return Err(tr("目标名称重复").into());
            }
        }
        Ok(changes)
    }
}
impl Workspace {
    pub(crate) fn bucket_command_enabled(&self, id: PaneId, command: FileCommand) -> Option<bool> {
        let b = self.pane(id).tab().network.bucket.as_ref()?;
        let access = b.connection.access(&b.prefix);
        Some(
            !self.privacy.active()
                && b.ready()
                && match command {
                    FileCommand::Create(true) => access.can_create(),
                    FileCommand::Paste => access.can_write(),
                    FileCommand::Copy => b.actionable_selection(),
                    FileCommand::Delete(_) => {
                        access.can_delete() && b.actionable_with(|o| o.rights.deletable())
                    }
                    FileCommand::Rename | FileCommand::BatchRename => {
                        access.can_delete() && b.actionable_with(|o| o.rights.renamable())
                    }
                    _ => false,
                },
        )
    }

    pub(crate) fn bucket_command(
        &mut self,
        id: PaneId,
        cmd: FileCommand,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bucket_command_enabled(id, cmd) != Some(true) {
            return;
        }
        if matches!(cmd, FileCommand::Create(true)) {
            return self.review(id, Edit::Folder, w, cx);
        }
        if matches!(cmd, FileCommand::Copy | FileCommand::Paste) {
            return self.bucket_clip(id, cmd, w, cx);
        }
        let Some(b) = self.pane(id).tab().network.bucket.as_ref() else {
            return;
        };
        let items: Vec<_> = b.selected.iter().map(|&i| b.rows[i].clone()).collect();
        if matches!(cmd, FileCommand::Delete(_)) {
            self.enqueue_changes(
                b.connection.clone(),
                b.prefix.clone(),
                items.into_iter().map(Change::Delete).collect(),
                w,
                cx,
            )
        } else {
            self.review(id, Edit::Rename(items), w, cx)
        }
    }

    pub(super) fn batch_folders(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.bucket_command_enabled(id, FileCommand::Create(true)) == Some(true) {
            self.review(id, Edit::Folders, w, cx);
        }
    }
    pub(super) fn pick_upload(
        &mut self,
        id: PaneId,
        folders: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let tab = self.pane(id).tab();
        let Some(b) = tab.network.bucket.as_ref().filter(|b| b.writable()) else {
            return;
        };
        let target = (tab.id, b.connection.profile().id.clone(), b.prefix.clone());
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: true,
            prompt: Some(
                tr(if folders {
                    "上传文件夹"
                } else {
                    "选择上传文件"
                })
                .into(),
            ),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let _ = weak.update_in(cx, |ws, w, cx| {
                let tab = ws.pane(id).tab();
                if tab.id == target.0
                    && tab.network.bucket.as_ref().is_some_and(|b| {
                        b.connection.profile().id == target.1 && b.prefix == target.2
                    })
                {
                    ws.upload_objects(id, paths, w, cx)
                }
            });
        })
        .detach()
    }
    pub(crate) fn upload_objects(
        &mut self,
        id: PaneId,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some(b) = self
            .pane(id)
            .tab()
            .network
            .bucket
            .as_ref()
            .filter(|b| b.writable())
        else {
            return;
        };
        let prefix = b.prefix.clone();
        let c = b.connection.clone();
        match Edit::Add(paths).plan("", &prefix) {
            Ok(changes) => self.enqueue_changes(c, prefix, changes, w, cx),
            Err(msg) => self.show_file_error(msg, cx),
        }
    }
    fn review(&mut self, id: PaneId, edit: Edit, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let tab = self.pane(id).tab();
        let Some(b) = tab.network.bucket.as_ref().filter(|b| b.ready()) else {
            return;
        };
        let access = b.connection.access(&b.prefix);
        if !match &edit {
            Edit::Rename(_) => access.can_delete(),
            Edit::Folder | Edit::Folders => access.can_create(),
            Edit::Add(_) => access.can_write(),
        } {
            return;
        }
        let prefix = b.prefix.clone();
        let connection = b.connection.clone();
        let serial = tab.id;
        let caption = edit.label();

        let folders = matches!(&edit, Edit::Folders);
        let multi = matches!(&edit, Edit::Rename(v) if v.len() > 1);
        let field = if !matches!(edit, Edit::Add(_)) {
            let initial = if multi {
                "{name}_{n:3}".to_owned()
            } else {
                match &edit {
                    Edit::Rename(v) => v[0].name.clone(),
                    Edit::Folders => String::new(),
                    _ => tr("新建文件夹").to_owned(),
                }
            };
            let input = cx.new(|cx| {
                let s = InputState::new(w, cx).default_value(initial);
                if folders {
                    s.multi_line(true)
                        .soft_wrap(false)
                        .rows(4)
                        .placeholder(tr("每行一个文件夹名称或相对路径"))
                } else {
                    s
                }
            });
            let focus = input.clone();
            w.on_next_frame(move |w, cx| focus.update(cx, |s, cx| s.focus(w, cx)));
            Some(input)
        } else {
            None
        };
        let subscription = field.as_ref().map(|input| {
            cx.subscribe_in(input, w, |_, _, e: &InputEvent, w, _| {
                if matches!(e, InputEvent::Change) {
                    w.refresh()
                }
            })
        });
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("object-edit", true, cx);
        let edit = Arc::new(edit);
        let now = std::time::SystemTime::now();
        w.open_dialog(cx, move |d, w, cx| {
            let _ = &subscription;
            let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
            let read = |cx: &gpui::App| {
                field
                    .as_ref()
                    .map(|i| i.read(cx).value().to_string())
                    .unwrap_or_default()
            };
            let value = read(cx);
            // 大批量只在 UI 生成样例. 全量去重和检查在后台完成后再确认.
            let large = matches!(edit.as_ref(),Edit::Rename(v) if v.len()>64)
                || folders && value.lines().nth(64).is_some();
            let plan = edit.generate(&value, &prefix, 64, now);
            let mut body = div().flex().flex_col().gap_2().child({
                let target = operation_target(&connection, &prefix);
                div()
                    .id("object-destination")
                    .truncate()
                    .text_color(p.accent)
                    .child(target.clone())
                    .tooltip(move |w, cx| Tooltip::new(target.clone()).build(w, cx))
            });
            if let Some(input) = &field {
                body = body.child(Input::new(input).when(folders, |i| i.h(px(105.)).w_full()));
                if multi {
                    body = body.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .child(tr("{name} 原名, {n:3} 三位编号, 自动保留扩展名")),
                    )
                }
            }
            let hint = match edit.as_ref() {
                Edit::Folder => "在当前目录创建空文件夹",
                Edit::Folders => "每行一条相对路径, 跳过空行和重复项, 已有目标不覆盖",
                Edit::Rename(_) if connection.is_files() => "在服务器上重命名, 不覆盖同名项目",
                Edit::Rename(v) if v.iter().any(|o| o.folder) => "下一步统计目录内容, 确认后执行",
                Edit::Rename(_) => "验证副本后删除原对象, 兼容服务可能不保留 ACL, 标签或版本历史",
                Edit::Add(_) if connection.profile().ftp.is_some() => {
                    "仅上传清单中的项目, 保留本地文件"
                }
                Edit::Add(_) => "只上传普通文件, 不覆盖同名对象, 不删除本地文件",
            };
            body = body.child(div().text_color(p.muted).child(tr(hint)));
            let mut rows = div()
                .id("change-rows")
                .max_h(px(if folders { 112. } else { 190. }))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .bg(p.header)
                .p_2();
            if let Ok(list) = &plan {
                for item in list.iter().take(64) {
                    let label = match item {
                        Change::Rename(o, n) => format!("{}  ->  {n}", o.name),
                        Change::Upload(path) => path.display().to_string(),
                        _ => item.name().to_owned(),
                    };
                    rows = rows.child(div().flex_none().whitespace_normal().child(label));
                }
            }
            if large {
                body = body.child(tr("仅预览前 64 项"));
            }
            let valid = plan.as_ref().is_ok_and(|v| large || !v.is_empty())
                || (large && folders && value.lines().take(64).all(|s| s.trim().is_empty()));
            let count = plan.as_ref().map_or(0, Vec::len);
            if !valid {
                rows = rows.child(
                    div().text_color(p.error).child(
                        plan.as_ref()
                            .err()
                            .cloned()
                            .unwrap_or_else(|| tr("名称未变化").into()),
                    ),
                )
            }
            let owner = owner.clone();
            let prefix = prefix.clone();
            let connection = connection.clone();
            let field = field.clone();
            let buttons = DialogButtonProps::default()
                .ok_text(if large {
                    tr("下一步").to_owned()
                } else {
                    format!("{caption} ({count})")
                })
                .cancel_text(tr("取消"));
            let edit = edit.clone();
            drag.standard(
                d,
                w,
                caption,
                560.,
                if folders {
                    442.
                } else if multi {
                    410.
                } else {
                    365.
                },
            )
            .confirm()
            .keyboard(false)
            .button_props(buttons)
            .child(body.child(rows))
            .on_ok(move |_, w, cx| {
                if !valid
                    || field
                        .as_ref()
                        .is_some_and(|i| i.read(cx).value().as_ref() != value)
                {
                    return false;
                }

                let _ = owner.update(cx, |ws, cx| {
                    let tab = ws.pane(id).tab();
                    if ws.privacy.active()
                        || tab.id != serial
                        || !tab.network.bucket.as_ref().is_some_and(|b| {
                            b.ready()
                                && b.connection.profile().id == connection.profile().id
                                && b.prefix == prefix
                        })
                    {
                        return;
                    }
                    if large {
                        let edit = edit.clone();
                        let dest = prefix.clone();
                        let value = value.clone();
                        ws.enqueue_generated(
                            connection.clone(),
                            prefix.clone(),
                            move || {
                                let changes = edit.generate(&value, &dest, usize::MAX, now)?;
                                if changes.is_empty() {
                                    return Err(tr("名称未变化").to_owned());
                                }
                                Ok((changes, true))
                            },
                            w,
                            cx,
                        )
                    } else if let Ok(changes) = &plan {
                        ws.enqueue_changes(
                            connection.clone(),
                            prefix.clone(),
                            changes.clone(),
                            w,
                            cx,
                        )
                    }
                });
                true
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_folders_keep_relative_names_and_check_prefix() {
        let items = Edit::Folders
            .plan("中文\\图\r\n\n中文/图\nA\nB", "root/")
            .unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].name(), "中文/图");
        for bad in [
            "",
            "/ab",
            "foo/../out",
            "foo//bar",
            "a/./b",
            "a/",
            " /b",
            "a\\..\\b",
        ] {
            assert!(Edit::Folders.plan(bad, "").is_err(), "{bad}");
        }
        assert!(Edit::Folders.plan("abc", &"a/".repeat(511)).is_err());
    }
    #[test]
    fn upload_plan_rejects_duplicates_and_oversized_keys() {
        let add = Edit::Add(vec!["one/pic.webp".into(), "two/pic.webp".into()]);
        assert!(add.plan("", "photos/").is_err());
        let add = Edit::Add(vec!["one/pic.webp".into(), "two/新图.png".into()]);
        assert!(add.plan("", &"a/".repeat(510)).is_err());
        let changes = add.plan("", "photos/").unwrap();
        assert_eq!(changes[0].name(), "pic.webp");
        assert_eq!(changes[1].name(), "新图.png");
    }
}
