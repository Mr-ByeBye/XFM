use super::*;
use gpui_component::{
    WindowExt,
    button::ButtonVariant,
    dialog::DialogButtonProps,
    input::{InputEvent, InputState, SelectAll},
    menu::PopupMenu,
};
use xfm_filesystem::{DeviceAction, Operation, PortableCopy};

pub(super) struct Editor {
    pub field: Entity<InputState>,
    pub row: Option<PortableEntry>,
    _sub: Subscription,
}
impl Workspace {
    pub(super) fn device_editor(
        &mut self,
        pane: PaneId,
        rename: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.pane(pane).tab().device() else {
            return;
        };
        let row = if rename { p.selected().cloned() } else { None };
        let mut value = row
            .as_ref()
            .map_or_else(|| tr("新建文件夹").to_owned(), |e| e.name.clone());
        if !rename {
            let names = p
                .rows
                .iter()
                .map(|e| e.name.to_lowercase())
                .collect::<std::collections::HashSet<_>>();
            for n in 2..=100002 {
                if !names.contains(&value.to_lowercase()) {
                    break;
                }
                value = format!("{} ({n})", tr("新建文件夹"));
            }
        }
        let field = cx.new(|cx| {
            let mut f = InputState::new(w, cx);
            f.set_value(value, w, cx);
            f
        });
        let sub = cx.subscribe_in(&field, w, move |this, input, event, w, cx| {
            let enter = matches!(event, InputEvent::PressEnter { .. });
            if !(enter || matches!(event, InputEvent::Blur)) {
                return;
            }
            let Some(page) = this.panes[pane.index()].tab_mut().device_mut() else {
                return;
            };
            if page.editor.as_ref().is_none_or(|edit| edit.field != *input) {
                return;
            }
            let name = input.read(cx).value().to_string();
            let Some(edit) = page.editor.take() else {
                return;
            };
            let device = page.id().to_owned();
            let parent = page.trail[page.depth - 1].id.clone();
            if edit.row.as_ref().is_some_and(|e| e.name == name) {
                if enter {
                    this.pane(pane).list_focus.focus(w)
                }
                cx.notify();
                return;
            }
            if xfm_filesystem::validate_component(name.as_ref()).is_err()
                || page.rows.iter().any(|e| {
                    edit.row.as_ref().is_none_or(|r| r.id != e.id)
                        && e.name.to_lowercase() == name.to_lowercase()
                })
            {
                page.editor = Some(edit);
                this.shell_menu_feedback(tr("名称无效或已存在"), cx);
                let field = input.clone();
                w.on_next_frame(move |w, cx| field.update(cx, |f, cx| f.focus(w, cx)));
                return;
            }
            let action = if let Some(item) = edit.row {
                DeviceAction::Rename { parent, item, name }
            } else {
                DeviceAction::Create { parent, name }
            };
            if enter {
                this.pane(pane).list_focus.focus(w)
            }
            this.queue_device(PortableCopy::Manage { device, action }, w, cx);
            cx.notify();
        });
        if let Some(page) = self.panes[pane.index()].tab_mut().device_mut() {
            page.editor = Some(Editor {
                field: field.clone(),
                row,
                _sub: sub,
            });
            w.on_next_frame(move |w, cx| {
                field.update(cx, |input, cx| input.focus(w, cx));
                w.on_next_frame(move |w, cx| {
                    if field.read(cx).focus_handle(cx).is_focused(w) {
                        w.dispatch_action(Box::new(SelectAll), cx)
                    }
                });
            });
            cx.notify()
        }
    }

    pub(super) fn device_confirm(
        &mut self,
        device: String,
        action: DeviceAction,
        seq: Option<u32>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let name = |device: &str, parent: &str| {
            for p in &self.panes {
                if let Some(page) = p.tab().device().filter(|p| p.id() == device) {
                    if page.trail[page.depth - 1].id == parent {
                        return page.breadcrumb();
                    }
                    if let Some(child) = page.rows.iter().find(|e| e.id == parent) {
                        return format!("{} > {}", page.breadcrumb(), child.name);
                    }
                }
            }
            self.browser
                .portable
                .iter()
                .find(|d| d.id == device)
                .map_or_else(|| tr("便携设备").into(), |d| d.name.clone())
        };
        let (message, location) = match &action {
            DeviceAction::Delete { parent, .. } => (
                tr("永久删除设备项目及其内容, 无法从 Windows 回收站恢复"),
                name(&device, parent),
            ),
            DeviceAction::Push { parent, .. } => (
                tr("校验设备副本后将电脑原件移入回收站, 不保留自定义 ACL"),
                name(&device, parent),
            ),
            DeviceAction::Pull { parent, .. } => (
                tr("校验电脑副本后永久删除设备原件, 无法从回收站恢复"),
                parent.display().to_string(),
            ),
            DeviceAction::Between { target, parent, .. } => (
                tr("优先使用设备内移动, 不支持时暂存到电脑, 校验副本后永久删除设备原件"),
                name(target, parent),
            ),
            _ => return,
        };
        let summary = match &action {
            DeviceAction::Push { sources, .. } => sources
                .iter()
                .take(3)
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
            DeviceAction::Delete { items, .. }
            | DeviceAction::Pull { items, .. }
            | DeviceAction::Between { items, .. } => {
                items.iter().take(3).map(|e| e.name.clone()).collect()
            }
            _ => return,
        }
        .join(", ");
        let label = action.title();
        let title = xfm_core::i18n::render(
            "{} ({} 项)",
            &[label.to_owned(), action.count().to_string()],
        );
        let owner = cx.weak_entity();
        let placement =
            crate::operations::dialog_drag::DialogDrag::named("device-action", true, cx);
        let job = Arc::new(Operation::Portable(PortableCopy::Manage { device, action }));
        w.open_dialog(cx, move |dialog, popup, _| {
            let view = owner.clone();
            let job = job.clone();
            placement
                .place(
                    dialog,
                    popup,
                    div().id("device-action-title").child(title.clone()),
                    px(540.),
                    px(265.),
                )
                .confirm()
                .keyboard(false)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(label)
                        .cancel_text(tr("取消"))
                        .ok_variant(ButtonVariant::Danger),
                )
                .child(div().truncate().child(location.clone()))
                .child(div().truncate().child(summary.clone()))
                .child(message)
                .on_ok(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if this.privacy.active() {
                            return;
                        }
                        if seq.is_some() && this.browser.platform.clipboard_sequence() != seq {
                            this.shell_menu_feedback(tr("当前操作已改变, 请重新发起移动"), cx);
                            return;
                        }
                        this.enqueue_transfer((*job).clone(), label.into(), seq, w, cx)
                    });
                    true
                })
        });
    }

    pub(super) fn device_menu(
        owner: gpui::WeakEntity<Self>,
        pane: PaneId,
        tab: usize,
        mut menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Ok(Some((row, folder, enabled))) = owner.update(cx, |this, cx| {
            if this.privacy.active() {
                return None;
            }
            let rect = this.list_bounds[pane.index()].get()?;
            let pos = w.mouse_position();
            if !rect.contains(&pos) {
                return None;
            }
            this.activate_pane(pane, w, cx);
            this.pane(pane).list_focus.focus(w);
            let current = this.panes[pane.index()].tab_mut();
            if current.id != tab {
                return None;
            }
            let page = current.device_mut()?;
            let index = (f32::from(pos.y - rect.top() - page.device_offset())
                / f32::from(theme::ROW))
            .floor() as usize;
            let row = page.rows.get(index).cloned();
            if row.is_none() {
                page.clear_selection()
            } else if !page.marked.contains(&index) {
                page.select(index, false, false)
            }
            cx.notify();
            Some((
                row.map(|e| (index, e)),
                page.trail[page.depth - 1].id.clone(),
                page.writable_target(),
            ))
        }) else {
            return menu;
        };
        for (label, command) in [
            ("打开", None),
            ("复制", Some(FileCommand::Copy)),
            ("剪切", Some(FileCommand::Cut)),
            ("粘贴", Some(FileCommand::Paste)),
            ("新建文件夹", Some(FileCommand::Create(true))),
            ("重命名", Some(FileCommand::Rename)),
            ("永久删除", Some(FileCommand::Delete(None))),
        ] {
            if !enabled && command.is_some() {
                continue;
            }
            if row.is_none()
                && !matches!(command, Some(FileCommand::Create(_) | FileCommand::Paste))
            {
                continue;
            }
            let view = owner.clone();
            let row = row.clone();
            let folder = folder.clone();
            let label = if command.is_none() && row.as_ref().is_some_and(|(_, r)| !r.folder) {
                "另存到电脑..."
            } else {
                label
            };
            let available = command.is_none_or(|cmd| {
                owner
                    .read_with(cx, |this, _| this.can_file_command(pane, cmd, None))
                    .unwrap_or(false)
            });
            menu = menu.item(PopupMenuItem::new(tr(label)).disabled(!available).on_click(
                move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let t = this.pane(pane).tab();
                        let Some(page) = t.device() else { return };
                        if this.privacy.active()
                            || t.id != tab
                            || page.trail[page.depth - 1].id != folder
                            || row
                                .as_ref()
                                .is_some_and(|(i, e)| page.rows.get(*i) != Some(e))
                        {
                            return;
                        }
                        match command {
                            Some(FileCommand::Paste) => {
                                this.device_paste_at(pane, row.as_ref().map(|(i, _)| *i), w, cx)
                            }
                            Some(cmd) => this.file_command(pane, cmd, None, w, cx),
                            None => this.open_device_selection(pane, false, w, cx),
                        }
                    });
                },
            ));
        }
        menu
    }
}
