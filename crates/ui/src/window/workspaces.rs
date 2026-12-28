//! 命名工作区只存浏览布局. 驿站,终端和文件任务归当前窗口持有
use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputState},
};
use xfm_core::{NamedWorkspace, WorkspaceLayout, Workspaces};

#[derive(Default)]
struct Recorder {
    active: Option<(usize, Subscription)>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum Edit {
    Save,
    Rename(usize),
    Update(usize),
    Remove(usize),
}

pub(super) fn description(layout: &WorkspaceLayout) -> String {
    let [left, right] = &layout.panes;
    if !layout.dual {
        return xfm_core::i18n::render(
            "单栏  |  {} 个标签",
            &[format!("{}", layout.panes[layout.active.min(1)].tabs.len())],
        );
    }
    xfm_core::i18n::render(
        "{}双栏  |  {} + {} 个标签",
        &[
            (if layout.stacked {
                xfm_core::tr("上下")
            } else {
                xfm_core::tr("左右")
            })
            .to_string(),
            format!("{}", left.tabs.len()),
            format!("{}", right.tabs.len()),
        ],
    )
}

// 工作区只保存双栏.独立结果不能携带上一个布局的来源,选区和回调标识
fn reset_results(tab: &mut DirectoryTab, next_id: usize) {
    tab.id = next_id;
    tab.listing = None;
    tab.preview = None;
    tab.selection.clear();
    tab.error = None;
    tab.scroll = gpui::UniformListScrollHandle::new();
}

impl Workspace {
    fn current_layout(&self) -> WorkspaceLayout {
        WorkspaceLayout {
            panes: self.panel_snapshot(),
            active: self.active.index(),
            dual: self.dual,
            stacked: self.stacked,
            split: self.split,
            stacked_split: self.stacked_split,
        }
    }

    pub(super) fn switch_workspace(
        &mut self,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active()
            || self.protect_tool_writes(cx)
            || !self.operations.can_switch_workspace(cx)
            || self.station_pending()
        {
            return;
        }
        let current = self.current_layout();
        // 连按同一个快捷键时保留真正的上次布局, 避免重复刷新目录
        if index
            .and_then(|i| self.workspaces.saved.get(i))
            .is_some_and(|item| item.layout == current)
        {
            return;
        }
        let Some(layout) = Arc::make_mut(&mut self.workspaces).switch(index, current) else {
            return;
        };
        self.close_tools(cx);
        self.close_preview(cx);
        self.reset_search(PaneId::Results, w, cx);
        self.tools.forget(tools::ToolPage::Results);
        let results = &mut self.panes[PaneId::Results.index()];
        let next_id = results.next_id;
        results.next_id += 1;
        reset_results(results.tab_mut(), next_id);
        self.tools.focused = false;
        self.tools.maximized = false;
        self.reset_dual_tools();
        self.dual = layout.dual;
        self.stacked = layout.stacked;
        self.split = layout.split.clamp(0.1, 0.9);
        self.stacked_split = layout.stacked_split.clamp(0.1, 0.9);
        self.active = if layout.active == 1 {
            PaneId::Right
        } else {
            PaneId::Left
        };
        let fallback = (!self.desktop.dashboard.enabled).then(|| self.home().to_owned());
        for (id, state) in [PaneId::Left, PaneId::Right].into_iter().zip(layout.panes) {
            let old: Vec<_> = self.pane(id).tabs.iter().map(|t| t.id).collect();
            for key in old {
                self.cancel_tab(id, key);
            }
            let state = state.prepare(self.home());
            let pane = &mut self.panes[id.index()];
            let first = pane.next_id;
            pane.tree_default = state.tree_default;
            pane.next_id += state.tabs.len();
            // 不复用旧标签 ID, 防止上一个布局的读目录任务回填. 离线标签保留原路径供 F5 重试
            pane.tabs = state
                .tabs
                .into_iter()
                .enumerate()
                .map(|(i, mut t)| {
                    if !t.group.is_empty() && !self.tab_groups.iter().any(|g| g.name == t.group) {
                        t.group.clear();
                        t.group_member = None;
                    }
                    if let Some(home) = &fallback
                        && xfm_core::is_dashboard(&t.path)
                    {
                        t.path = home.clone()
                    }
                    let path = t.path.clone();
                    DirectoryTab::restored(first + i, t, &path)
                })
                .collect();
            pane.current = state.current;
            pane.column_weights = state.columns;
            pane.collapsed_groups = state.collapsed_groups;
            pane.collapsed_groups
                .retain(|g| pane.tabs.iter().any(|t| &t.group == g));
            pane.reveal_search = false;
            pane.column_scroll = Default::default();
            pane.sync_address(w, cx);
            pane.sync_filter(w, cx);
            self.sync_watch(id, w, cx);
            self.request_directory(id, Intent::Refresh, w, cx);
        }
        self.bind_result_root();
        self.panes[PaneId::Results.index()].sync_filter(w, cx);
        self.pane(self.active).list_focus.focus(w);
        self.remember(w);
        cx.notify();
    }

    pub(crate) fn workspace_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) =
            shortcuts::workspace_target(&self.workspaces, event, cx.keyboard_mapper().as_ref())
        else {
            return;
        };
        if self.privacy.active()
            || w.has_active_dialog(cx)
            || self.file_drag.is_some()
            || self.tab_drag.is_some()
            || self.drag.is_some()
            || w.context_stack().iter().any(|k| {
                k.contains("XfmTerminal") || k.contains("XfmRename") || k.contains("XfmEditingList")
            })
        {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
        if !self.operations.can_switch_workspace(cx) || self.station_pending() {
            w.push_notification(
                xfm_core::tr("请先完成文件操作或关闭批量重命名窗口, 再切换工作区"),
                cx,
            );
            return;
        }
        self.switch_workspace(Some(index), w, cx);
    }

    fn record_workspace_key(
        &self,
        index: usize,
        recorder: &Entity<Recorder>,
        state: Entity<Arc<Workspaces>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cancel = recorder.update(cx, |r, _| {
            r.error = None;
            r.active.take().is_some_and(|(i, _)| i == index)
        });
        w.refresh();
        if cancel {
            return;
        }
        let owner = cx.weak_entity();
        let handle = w.window_handle();
        // 订阅由弹窗持有, 只弱引用录入状态, 关闭弹窗后不再截获按键
        let weak = recorder.downgrade();
        let sub = cx.intercept_keystrokes(move |ev, w, cx| {
            if w.window_handle() != handle || !w.has_active_dialog(cx) {
                return;
            }
            let Some(editor) = weak.upgrade() else { return };
            cx.stop_propagation();
            w.prevent_default();
            let stroke = &ev.keystroke;
            if matches!(
                stroke.key.as_str(),
                "" | "control" | "shift" | "alt" | "platform" | "function"
            ) {
                return;
            }
            let value = shortcuts::recorded(stroke, cx.keyboard_mapper().as_ref());
            let result = if value == "escape" {
                Ok(())
            } else {
                let value = match value.as_str() {
                    "backspace" | "delete" => String::new(),
                    _ => value,
                };
                owner
                    .update(cx, |this, cx| {
                        if !this.can_save_workspace()
                            || !Arc::ptr_eq(&this.workspaces, state.read(cx))
                        {
                            return Err(xfm_core::tr("当前无法保存工作区, 请重新打开").to_owned());
                        }
                        shortcuts::check_workspace_key(
                            &this.desktop,
                            &this.workspaces,
                            index,
                            &value,
                            cx.keyboard_mapper().as_ref(),
                        )?;
                        Arc::make_mut(&mut this.workspaces).saved[index].shortcut = value;
                        shortcuts::install(cx, &this.desktop, &this.workspaces);
                        state.update(cx, |s, _| *s = this.workspaces.clone());
                        this.remember(w);
                        cx.notify();
                        Ok(())
                    })
                    .unwrap_or_else(|_| Err(xfm_core::tr("工作区窗口已关闭").to_owned()))
            };
            editor.update(cx, |r, _| {
                r.error = result.err();
                if r.error.is_none() {
                    r.active = None;
                }
            });
            w.refresh();
        });
        recorder.update(cx, |r, _| r.active = Some((index, sub)));
    }

    pub(super) fn can_save_workspace(&self) -> bool {
        !self.privacy.active() && self.session_writer.is_some() && !self.session_save_failed
    }

    pub(super) fn new_workspace(&self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_save_workspace() || w.has_active_dialog(cx) {
            return;
        }
        let state = cx.new(|_| self.workspaces.clone());
        self.edit_workspace(Edit::Save, state, w, cx);
    }

    pub(super) fn manage_workspaces(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        if self.workspaces.saved.is_empty()
            && self.workspaces.previous.is_none()
            && self.can_save_workspace()
        {
            self.new_workspace(w, cx);
            return;
        }
        let owner = cx.weak_entity();
        let p = self.palette;
        let state = cx.new(|_| self.workspaces.clone());
        let recorder = cx.new(|_| Recorder::default());
        let writable = self.can_save_workspace();
        let ready = self.operations.can_switch_workspace(cx) && !self.station_pending();
        let summary = description(&self.current_layout());
        let drag = DialogDrag::named("workspaces", true, cx);
        w.open_dialog(cx, move |d, w, cx| {
            let current = state.read(cx);
            let recording = recorder.read(cx).active.as_ref().map(|(i, _)| *i);
            let writable = writable && recording.is_none();
            let ready = ready && recording.is_none();
            let height = (w.viewport_size().height - px(268.)).min(px(300.));
            let visible = height.min(px(52. * current.saved.len().max(1) as f32));
            let header = div().id("workspaces-title").child(xfm_core::tr("工作区"));
            let save = owner.clone();
            let snapshot = state.clone();
            let back = owner.clone();
            let tools = div()
                .flex()
                .items_center()
                .gap(theme::GAP)
                .child(
                    Button::new("save-workspace")
                        .primary()
                        .small()
                        .label(xfm_core::tr("保存当前工作区..."))
                        .disabled(!writable)
                        .on_click(move |_, w, cx| {
                            let _ = save.update(cx, |this, cx| {
                                this.edit_workspace(Edit::Save, snapshot.clone(), w, cx)
                            });
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(summary.clone()),
                )
                .when(current.previous.is_some(), |row| {
                    row.child(
                        Button::new("previous-layout")
                            .small()
                            .label(xfm_core::tr("返回上次布局"))
                            .disabled(!ready)
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ =
                                    back.update(cx, |this, cx| this.switch_workspace(None, w, cx));
                            }),
                    )
                });
            let mut rows = div()
                .id("workspaces-list")
                .my(theme::INSET)
                .overflow_y_scroll()
                .max_h(height)
                .flex()
                .flex_col()
                .border_1()
                .border_color(p.border)
                .rounded(theme::RADIUS);
            if current.saved.is_empty() {
                rows = rows.child(
                    div()
                        .p(theme::INSET)
                        .text_color(p.muted)
                        .child(xfm_core::tr("还没有工作区, 保存后可在这里打开")),
                );
            }
            for (i, item) in current.saved.iter().enumerate() {
                let open = owner.clone();
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .flex_shrink_0()
                    .px(theme::INSET)
                    .py(theme::GAP)
                    .when(i > 0, |r| r.border_t_1().border_color(p.border))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(item.name.clone()))
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .text_size(theme::SMALL_TEXT)
                                    .child(description(&item.layout)),
                            ),
                    );
                let view = owner.clone();
                let keys = recorder.clone();
                let snapshot = state.clone();
                let label = if recording == Some(i) {
                    xfm_core::tr("请按键...").to_owned()
                } else if item.shortcut.is_empty() {
                    xfm_core::tr("快捷键").to_owned()
                } else {
                    shortcuts::display(&item.shortcut).replace(" + ", "+")
                };
                row = row.child(
                    Button::new(("workspace-key", i))
                        .small()
                        .outline()
                        .label(label)
                        .disabled(!writable && recording != Some(i))
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.record_workspace_key(i, &keys, snapshot.clone(), w, cx)
                            });
                        }),
                );
                for (label, edit) in [
                    (xfm_core::tr("更新"), Edit::Update(i)),
                    (xfm_core::tr("改名"), Edit::Rename(i)),
                    (xfm_core::tr("删除"), Edit::Remove(i)),
                ] {
                    let view = owner.clone();
                    let snapshot = state.clone();
                    row = row.child(
                        Button::new((label, i))
                            .small()
                            .ghost()
                            .label(label)
                            .disabled(!writable)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.edit_workspace(edit, snapshot.clone(), w, cx)
                                });
                            }),
                    );
                }
                rows = rows.child(
                    row.child(
                        Button::new(("open-workspace", i))
                            .small()
                            .label(xfm_core::tr("打开"))
                            .disabled(!ready)
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = open
                                    .update(cx, |this, cx| this.switch_workspace(Some(i), w, cx));
                            }),
                    ),
                );
            }
            let error = recorder.read(cx).error.clone();
            let hint = if let Some(message) = error.as_deref() {
                message
            } else if recording.is_some() {
                xfm_core::tr("按组合键或 F1-F24, Backspace 清除, Esc 取消")
            } else if !ready {
                xfm_core::tr("请先完成文件操作或关闭批量重命名窗口, 再切换工作区")
            } else if writable {
                xfm_core::tr("在当前窗口切换, 保留驿站和终端. 浏览后需手动更新工作区")
            } else {
                xfm_core::tr("当前窗口无法写入配置, 仅可打开工作区")
            };
            let width = (w.viewport_size().width - px(24.)).min(px(640.));
            drag.place(d, w, header, width, visible + px(146.))
                .child(tools)
                .child(rows)
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(if error.is_some() { p.error } else { p.muted })
                        .child(hint.to_owned()),
                )
        });
    }

    fn edit_workspace(
        &self,
        edit: Edit,
        state: Entity<Arc<Workspaces>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = &state.read(cx).saved;
        let (title, initial, hint, ok) = match edit {
            Edit::Save => (
                xfm_core::tr("保存当前工作区"),
                Some(String::new()),
                xfm_core::tr("保存面板布局, 目录和标签页").to_owned(),
                xfm_core::tr("保存"),
            ),
            Edit::Rename(i) => (
                xfm_core::tr("重命名工作区"),
                Some(saved[i].name.clone()),
                xfm_core::tr("输入新名称").into(),
                xfm_core::tr("确定"),
            ),
            Edit::Update(i) => (
                xfm_core::tr("更新工作区"),
                None,
                xfm_core::i18n::render(
                    "用当前窗口的布局和标签页替换 \"{}\"?",
                    &[saved[i].name.to_string()],
                ),
                xfm_core::tr("更新"),
            ),
            Edit::Remove(i) => (
                xfm_core::tr("删除工作区"),
                None,
                xfm_core::i18n::render(
                    "删除工作区 \"{}\"? 已打开的标签和磁盘文件不受影响",
                    &[saved[i].name.to_string()],
                ),
                xfm_core::tr("删除"),
            ),
        };
        let input = initial.map(|name| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(xfm_core::tr("工作区名称"))
                    .default_value(name)
            })
        });
        let focus = input.clone();
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("workspace-edit", true, cx);
        let error = cx.new(|_| None::<&'static str>);
        let color = self.palette.error;
        w.open_dialog(cx, move |d, w, cx| {
            let owner = owner.clone();
            let state = state.clone();
            let input = input.clone();
            let error = error.clone();
            drag.place(
                d,
                w,
                div().id("workspace-edit-title").child(title),
                px(440.),
                px(220.),
            )
            .confirm()
            .button_props(
                DialogButtonProps::default()
                    .ok_text(ok)
                    .cancel_text(xfm_core::tr("取消")),
            )
            .child(hint.clone())
            .when_some(input.as_ref(), |d, i| d.child(Input::new(i)))
            .when_some(*error.read(cx), |d, e| {
                d.child(div().text_color(color).child(e))
            })
            .on_ok(move |_, w, cx| {
                let name = input
                    .as_ref()
                    .map(|i| i.read(cx).value().trim().to_owned())
                    .unwrap_or_default();
                let result = owner.update(cx, |this, cx| {
                    if !this.can_save_workspace() {
                        return Err(xfm_core::tr("当前无法保存工作区"));
                    }
                    if !Arc::ptr_eq(&this.workspaces, state.read(cx)) {
                        return Err(xfm_core::tr("工作区已变更, 请重新打开"));
                    }
                    let workspaces = &this.workspaces;
                    match edit {
                        Edit::Save => {
                            workspaces.validate_name(&name, None)?;
                            let layout = this.current_layout();
                            Arc::make_mut(&mut this.workspaces)
                                .saved
                                .push(NamedWorkspace {
                                    name,
                                    layout,
                                    shortcut: String::new(),
                                });
                        }
                        Edit::Rename(i) => {
                            workspaces.validate_name(&name, Some(i))?;
                            Arc::make_mut(&mut this.workspaces).saved[i].name = name;
                        }
                        Edit::Update(i) => {
                            let layout = this.current_layout();
                            Arc::make_mut(&mut this.workspaces).saved[i].layout = layout;
                        }
                        Edit::Remove(i) => {
                            Arc::make_mut(&mut this.workspaces).saved.remove(i);
                            shortcuts::install(cx, &this.desktop, &this.workspaces);
                        }
                    }
                    state.update(cx, |s, cx| {
                        *s = this.workspaces.clone();
                        cx.notify();
                    });
                    this.remember(w);
                    cx.notify();
                    Ok(())
                });
                if let Ok(Err(message)) = result {
                    error.update(cx, |e, _| *e = Some(message));
                    w.refresh();
                    return false;
                }
                true
            })
        });
        if let Some(input) = focus {
            w.on_next_frame(move |w, cx| input.update(cx, |i, cx| i.focus(w, cx)));
        }
    }
}

#[cfg(test)]
mod reset_tests {
    use super::*;

    #[test]
    fn workspace_detaches_previous_result_identity_and_listing() {
        let mut tab = DirectoryTab::new(5, "previous".into());
        tab.listing = Some(crate::tab::Listing::new(Default::default(), tab.sort));
        tab.preview = tab.listing.clone().map(Into::into);
        tab.search.scope = crate::search::Scope::Local;
        reset_results(&mut tab, 6);
        assert_eq!(tab.id, 6);
        assert!(tab.listing.is_none() && tab.preview.is_none());
        assert!(tab.search.scope == crate::search::Scope::Local);
    }
}
