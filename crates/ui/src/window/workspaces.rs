//! 命名工作区只存浏览布局. 驿站,终端和文件任务归当前窗口持有
use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputState},
};
use xfm_core::{NamedWorkspace, TabLayout, WorkspaceLayout, Workspaces, tr};
mod layout;
use layout::{preview, shortcut_row};

#[derive(Default)]
struct Recorder {
    draft: String,
    selected: usize,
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
            let mut state = state.prepare(self.home());
            let pane = &mut self.panes[id.index()];
            let first = pane.next_id;
            pane.line = crate::tab_strip::line::State::from_pane(&mut state, first);
            pane.closed_batch = None;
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
            pane.sync_line(&self.desktop.view);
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
                        // 保存表单中的快捷键随新记录一起提交, 取消时不影响现有绑定
                        if index == this.workspaces.saved.len() {
                            editor.update(cx, |r, _| r.draft = value);
                            return Ok(());
                        }
                        let Some(item) = Arc::make_mut(&mut this.workspaces).saved.get_mut(index)
                        else {
                            return Err(tr("工作区已变更, 请重新打开").to_owned());
                        };
                        item.shortcut = value;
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
        let owner = cx.weak_entity();
        let p = self.palette;
        let state = cx.new(|_| self.workspaces.clone());
        let recorder = cx.new(|_| Recorder::default());
        let mode = self.desktop.view.tab_layout();
        let drag = DialogDrag::layout("workspaces", "workspaces-side", mode, cx);
        let focus = cx.focus_handle();
        let keys = focus.clone();
        let scroll = ScrollHandle::new();
        // 弹窗随 Workspace 一起绘制, 绘制中不能再次借用宿主. 提交和打开时仍复核条件
        let writable = self.can_save_workspace();
        let can_switch = self.operations.can_switch_workspace(cx) && !self.station_pending();
        w.open_dialog(cx, move |d, w, cx| {
            let current = state.read(cx);
            let rec = recorder.read(cx);
            let count = current.saved.len();
            let selected = rec.selected.min(count.saturating_sub(1));
            let recording = rec.active.is_some();
            let ready = !recording && can_switch;
            let side = mode == TabLayout::Levels;
            let compact = mode == TabLayout::Tree;
            let stacked = mode != TabLayout::Line || w.viewport_size().width < px(670.);
            let width = if side {
                440.
            } else if compact {
                594.
            } else {
                694.
            };
            let size = if stacked {
                if compact { 33. } else { 46. }
            } else {
                50.
            };
            let list_height = if stacked {
                (count.clamp(1, 4) as f32 * size + 2.)
                    .min((f32::from(w.viewport_size().height) - 358.).max(66.))
            } else {
                222.
            };
            let back = owner.clone();
            let save = owner.clone();
            let snapshot = state.clone();
            let tools = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .when(writable, |r| {
                    r.child(
                        Button::new("save-workspace")
                            .small()
                            .ghost()
                            .child(icon("plus").size(px(14.)))
                            .child(tr("新建工作区"))
                            .disabled(recording)
                            .on_click(move |_, w, cx| {
                                let _ = save.update(cx, |this, cx| {
                                    this.edit_workspace(Edit::Save, snapshot.clone(), w, cx)
                                });
                            }),
                    )
                })
                .child(
                    Button::new("previous-layout")
                        .small()
                        .ghost()
                        .label(tr("返回上次布局"))
                        .disabled(!ready || current.previous.is_none())
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = back.update(cx, |this, cx| this.switch_workspace(None, w, cx));
                        }),
                );
            let select = recorder.clone();
            let navigate = scroll.clone();
            let mut rows = div()
                .id("workspaces-list")
                .track_focus(&keys)
                .track_scroll(&scroll)
                .overflow_y_scroll()
                .flex_none()
                .h(px(list_height))
                .flex()
                .flex_col()
                .bg(p.chrome)
                .border_1()
                .border_color(p.border)
                .rounded(theme::RADIUS)
                .map(|r| if stacked { r.w_full() } else { r.w(px(204.)) })
                .on_key_down(move |e, w, cx| {
                    if recording || count == 0 {
                        return;
                    }
                    let next = match e.keystroke.key.as_str() {
                        "up" => selected.saturating_sub(1),
                        "down" => (selected + 1).min(count - 1),
                        "home" => 0,
                        "end" => count - 1,
                        _ => return,
                    };
                    select.update(cx, |r, _| r.selected = next);
                    navigate.scroll_to_item(next);
                    cx.stop_propagation();
                    w.refresh();
                });
            for (i, item) in current.saved.iter().enumerate() {
                let open = owner.clone();
                let select = recorder.clone();
                let key = keys.clone();
                let name = item.name.clone();
                let row = div()
                    .id(("workspace", i))
                    .flex_none()
                    .h(px(size))
                    .flex()
                    .gap(px(if compact { 10. } else { 2. }))
                    .px(px(10.))
                    .justify_center()
                    .when(!compact, |d| d.flex_col())
                    .when(compact, |d| d.items_center())
                    .cursor_default()
                    .when(i == selected, |d| d.bg(p.selected).text_color(p.accent))
                    .when(i != selected, |d| d.hover(move |s| s.bg(p.hover)))
                    .child(
                        div()
                            .when(compact, |d| d.flex_1())
                            .min_w_0()
                            .truncate()
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .truncate()
                            .child(description(&item.layout)),
                    )
                    .when(compact, |d| {
                        d.child(
                            div()
                                .text_color(p.muted)
                                .text_size(theme::SMALL_TEXT)
                                .min_w(px(80.))
                                .child(shortcuts::display(&item.shortcut).replace(" + ", "+")),
                        )
                    })
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                    })
                    .on_click(move |e, w, cx| {
                        if recording {
                            return;
                        }
                        if e.click_count() == 2 && ready {
                            w.close_dialog(cx);
                            let _ =
                                open.update(cx, |this, cx| this.switch_workspace(Some(i), w, cx));
                        } else {
                            key.focus(w);
                            select.update(cx, |r, _| {
                                r.selected = i;
                                r.error = None
                            });
                            w.refresh();
                        }
                    });
                rows = rows.child(row);
            }
            let mut content = div()
                .flex()
                .w_full()
                .gap(px(12.))
                .when(stacked, |d| d.flex_col());
            if let Some(item) = current.saved.get(selected) {
                let mut detail = div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .when(!stacked, |d| d.flex_1())
                    .gap(px(10.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(item.name.clone()),
                    )
                    .child(preview(&item.layout, p));
                if writable {
                    let mut actions = div().flex().flex_wrap().items_center().gap(px(6.));
                    for (label, edit) in [
                        (tr("改名"), Edit::Rename(selected)),
                        (tr("更新布局"), Edit::Update(selected)),
                        (tr("删除"), Edit::Remove(selected)),
                    ] {
                        let view = owner.clone();
                        let copy = state.clone();
                        actions = actions.child(
                            Button::new(label)
                                .ghost()
                                .small()
                                .label(label)
                                .disabled(recording)
                                .when(matches!(edit, Edit::Remove(_)), |b| b.text_color(p.error))
                                .on_click(move |_, w, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.edit_workspace(edit, copy.clone(), w, cx)
                                    });
                                }),
                        );
                    }
                    detail = detail
                        .child(shortcut_row(selected, &recorder, &state, &owner, p, cx))
                        .child(actions);
                } else if !item.shortcut.is_empty() {
                    detail = detail.child(shortcuts::display(&item.shortcut));
                }
                content = content.child(rows).child(detail);
            } else {
                content = content.child(
                    div()
                        .p(px(16.))
                        .text_color(p.muted)
                        .child(tr("还没有工作区, 保存后可在这里打开")),
                );
            }
            let hint = if !ready && !recording {
                tr("请先完成文件操作或关闭批量重命名窗口, 再切换工作区")
            } else if !writable {
                tr("当前窗口无法写入配置, 仅可打开工作区")
            } else {
                tr("在当前窗口切换, 保留驿站和终端. 浏览后需手动更新工作区")
            };
            let open = owner.clone();
            let footer = div()
                .flex()
                .gap(px(10.))
                .border_t_1()
                .border_color(p.border)
                .pt(px(10.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(hint),
                )
                .when(count > 0, |r| {
                    r.child(
                        Button::new("open-workspace")
                            .primary()
                            .label(tr("打开工作区"))
                            .disabled(!ready)
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = open.update(cx, |this, cx| {
                                    this.switch_workspace(Some(selected), w, cx)
                                });
                            }),
                    )
                });
            let estimate = if count == 0 {
                220.
            } else if stacked {
                362. + list_height
            } else {
                393.
            };
            let view = owner.clone();
            drag.standard(d, w, tr("工作区管理"), width, estimate)
                .child(tools)
                .child(content)
                .child(footer)
                .on_ok(move |_, w, cx| {
                    if !ready || count == 0 {
                        return false;
                    }
                    let _ =
                        view.update(cx, |this, cx| this.switch_workspace(Some(selected), w, cx));
                    true
                })
        });
        if !self.workspaces.saved.is_empty() {
            w.on_next_frame(move |w, _| focus.focus(w));
        }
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
                tr("新建工作区"),
                Some(String::new()),
                tr("仅保存浏览布局, 不含文件任务, 驿站和终端").to_owned(),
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
        let mode = self.desktop.view.tab_layout();
        let drag = if matches!(edit, Edit::Save) {
            DialogDrag::layout("workspace-edit", "workspace-side", mode, cx)
        } else {
            DialogDrag::named("workspace-change", true, cx)
        };
        let error = cx.new(|_| None::<&'static str>);
        let p = self.palette;
        let recorder = cx.new(|_| Recorder::default());
        let current =
            matches!(edit, Edit::Save | Edit::Update(_)).then(|| Arc::new(self.current_layout()));
        let changes = input.as_ref().map(|field| {
            let error = error.clone();
            cx.subscribe(
                field,
                move |_, _, event: &gpui_component::input::InputEvent, cx| {
                    if !matches!(event, gpui_component::input::InputEvent::Change) {
                        return;
                    }
                    if error.read(cx).is_some() {
                        error.update(cx, |e, _| *e = None)
                    }
                    cx.notify();
                },
            )
        });
        w.open_dialog(cx, move |d, w, cx| {
            let _keep = &changes;
            let owner = owner.clone();
            let state = state.clone();
            let input = input.clone();
            let error = error.clone();
            let rec = recorder.clone();
            let save = matches!(edit, Edit::Save);
            let compare = matches!(edit, Edit::Update(_));
            let estimate = if save {
                356.
            } else if compare {
                410.
            } else {
                214.
            };
            let width = if compare {
                516.
            } else if save && mode == TabLayout::Levels {
                410.
            } else {
                458.
            };
            let mut body = div().flex().flex_col().gap(px(10.));
            if let Edit::Update(i) = edit {
                body = body
                    .child(hint.clone())
                    .child(div().text_color(p.muted).child(tr("原布局")))
                    .child(
                        div()
                            .id("workspace-before")
                            .child(preview(&state.read(cx).saved[i].layout, p)),
                    )
                    .child(div().text_color(p.muted).child(tr("当前布局")));
            }
            if let Some(layout) = &current
                && (compare || mode == TabLayout::Tree)
            {
                body = body.child(preview(layout, p))
            }
            if let Some(input) = &input {
                let len = input.read(cx).value().trim().chars().count();
                body = body
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(tr("工作区名称"))
                            .child(
                                div()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(if len > 48 { p.error } else { p.muted })
                                    .child(format!("{len} / 48")),
                            ),
                    )
                    .child(Input::new(input));
            }
            if let Some(layout) = &current
                && save
                && mode != TabLayout::Tree
            {
                body = body.child(preview(layout, p))
            }
            if save {
                body = body
                    .child(shortcut_row(
                        state.read(cx).saved.len(),
                        &rec,
                        &state,
                        &owner,
                        p,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(hint.clone()),
                    );
            } else if matches!(edit, Edit::Remove(_)) {
                body = body.child(hint.clone())
            }
            drag.standard(d, w, title, width, estimate)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(ok)
                        .cancel_text(tr("取消")),
                )
                .child(body)
                .when_some(*error.read(cx), |d, e| {
                    d.child(div().text_color(p.error).child(e))
                })
                .on_ok(move |_, w, cx| {
                    if rec.read(cx).active.is_some()
                        || input.as_ref().is_some_and(|i| i.read(cx).is_composing())
                    {
                        return false;
                    }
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
                                let shortcut = rec.read(cx).draft.clone();
                                if let Err(message) = shortcuts::check_workspace_key(
                                    &this.desktop,
                                    workspaces,
                                    workspaces.saved.len(),
                                    &shortcut,
                                    cx.keyboard_mapper().as_ref(),
                                ) {
                                    rec.update(cx, |r, _| r.error = Some(message));
                                    return Err(tr("请重新设置快捷键"));
                                }
                                let layout = this.current_layout();
                                Arc::make_mut(&mut this.workspaces)
                                    .saved
                                    .push(NamedWorkspace {
                                        name,
                                        layout,
                                        shortcut,
                                    });
                                shortcuts::install(cx, &this.desktop, &this.workspaces);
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
