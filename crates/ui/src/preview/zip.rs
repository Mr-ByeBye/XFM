//! ZIP 的普通预览仅读目录, 首次编辑按需加载计划, 明确保存才写回.
use super::*;
use gpui::{Entity, Focusable, PathPromptOptions};
use gpui_component::input::{InputEvent, InputState};
use std::{collections::VecDeque, io, path::PathBuf};
use xfm_core::tr;
use xfm_filesystem::zip_edit::{Change, Phase, Plan, Progress};
use xfm_preview::archive::Archive;

mod menu;
mod pending;
mod progress;
pub(crate) use pending::Leave;
use pending::Prompt;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Add,
    AddFolder,
    Replace,
    Rename,
    Remove,
    Undo,
    Save,
    SaveCopy,
    Cancel,
    CopyFiles,
    CopyList,
    Extract,
}
use Action::*;

fn zip_shortcut(key: &str, modifiers: gpui::Modifiers) -> Option<Action> {
    let ctrl = gpui::Modifiers {
        control: true,
        ..Default::default()
    };
    let command = gpui::Modifiers {
        platform: true,
        ..Default::default()
    };
    let plain = gpui::Modifiers {
        shift: false,
        ..modifiers
    };
    if plain != ctrl && !(cfg!(target_os = "macos") && plain == command) {
        return None;
    }
    match (key, modifiers.shift) {
        ("s", false) => Some(Save),
        ("s", true) => Some(SaveCopy),
        ("z", false) => Some(Undo),
        _ => None,
    }
}

#[test]
fn zip_shortcuts_reject_redo_and_extra_modifiers() {
    let ctrl = gpui::Modifiers {
        control: true,
        ..Default::default()
    };
    let shift = gpui::Modifiers {
        shift: true,
        ..ctrl
    };
    assert!(matches!(zip_shortcut("s", ctrl), Some(Save)));
    assert!(matches!(zip_shortcut("z", ctrl), Some(Undo)));
    assert!(matches!(zip_shortcut("s", shift), Some(SaveCopy)));
    assert!(zip_shortcut("z", shift).is_none());
    assert!(zip_shortcut("z", gpui::Modifiers { alt: true, ..ctrl }).is_none());
}

pub(super) struct RenameField {
    pub index: usize,
    pub input: Entity<InputState>,
    confirmed: Option<String>,
    _sub: Subscription,
}
// 每份快照只记录成员来源及编辑元数据. 打开 ZIP 和切换选择时不提前读整包.
#[derive(Default)]
pub(super) struct Editor {
    plan: Option<Arc<Plan>>,
    base: Option<Arc<Plan>>,
    undo: VecDeque<(Arc<Plan>, usize)>,
    changes: Vec<String>,
    removed: usize,
    prompt: Option<Prompt>,
    after: Option<Leave>,
    pub rename: Option<RenameField>,
    busy: bool,
    readonly: bool,
    pub msg: String,
    job: Option<Arc<Progress>>,
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.cancel_task()
    }
}

impl Editor {
    pub(super) fn locked(&self) -> bool {
        self.busy || self.rename.is_some() || self.prompt.is_some()
    }
    fn dirty(&self) -> bool {
        !self.changes.is_empty()
    }

    fn enabled(&self, op: Action, a: &Archive) -> bool {
        if self.busy || self.readonly || self.prompt.is_some() {
            return false;
        }
        if self.rename.is_some() {
            return op == Cancel;
        }
        match op {
            Rename | Replace => a.selected_member().is_some_and(|(i, n, size)| {
                self.plan.as_ref().is_none_or(|p| {
                    p.items
                        .get(i)
                        .is_some_and(|it| it.name == n && it.size == size)
                })
            }),
            Remove => {
                let indices = a.file_indices();
                !indices.is_empty()
                    && indices.len() == a.selection_count()
                    && self
                        .plan
                        .as_ref()
                        .is_none_or(|p| indices.iter().all(|i| *i < p.items.len()))
            }
            Undo => !self.undo.is_empty(),
            Save => self.dirty(),
            Add | AddFolder | SaveCopy => true,
            _ => false,
        }
    }
    fn reset(&mut self, plan: Arc<Plan>) {
        self.undo.clear();
        self.changes.clear();
        self.removed = 0;
        self.base = Some(plan.clone());
        self.plan = Some(plan);
        self.msg.clear();
    }
    fn record(&mut self, plan: Arc<Plan>, undo: bool, cost: usize, summary: (Vec<String>, usize)) {
        if undo {
            self.undo.pop_back();
        } else if let Some(old) = self.plan.take() {
            self.undo.push_back((old, cost));
            while self.undo.len() > 16 || self.undo.iter().map(|p| p.1).sum::<usize>() > 64 << 20 {
                self.undo.pop_front();
            }
        }
        (self.changes, self.removed) = summary;
        self.plan = Some(plan);
        if !self.dirty() {
            self.undo.clear();
        }
    }
    fn describe(plan: &Plan) -> (Vec<String>, usize) {
        let mut removed = 0;
        let changes = plan
            .changes()
            .into_iter()
            .map(|change| {
                let (op, path) = match change {
                    Change::Added(n) => ("添加", n.to_owned()),
                    Change::Removed(n) => {
                        removed += 1;
                        ("移除", n.to_owned())
                    }
                    Change::Renamed(from, to) => ("重命名", format!("{from} -> {to}")),
                    Change::Replaced(from, to) => (
                        "替换",
                        if from == to {
                            to.to_owned()
                        } else {
                            format!("{from} -> {to}")
                        },
                    ),
                };
                format!("{}  {path}", tr(op))
            })
            .collect();
        (changes, removed)
    }
}
impl Preview {
    pub(crate) fn zip_pending(&self) -> bool {
        self.zip_editor
            .as_ref()
            .is_some_and(|z| z.locked() || z.dirty())
    }
    pub(crate) fn zip_locked(&self) -> bool {
        self.zip_editor.as_ref().is_some_and(Editor::locked)
    }
    pub(crate) fn zip_ready(&self) -> bool {
        self.zip_editor
            .as_ref()
            .is_some_and(|z| !z.readonly && !z.locked())
    }
    pub(super) fn prepare_zip(&mut self, _w: &mut Window, _cx: &mut Context<Self>) {
        let path = &self.entry.path;
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            || !path.is_absolute()
            || self.device_file()
            || self.entry.symlink
        {
            return;
        }
        self.zip_editor = Some(Editor::default());
        #[cfg(windows)]
        if self.pane.is_none() {
            self.zip_receiver(_w, _cx);
        }
    }

    // 只由首次编辑 / 另存触发. 预检期间锁定原选区, 验证目录一致后重放请求.
    fn begin_zip(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(z) = &mut self.zip_editor else {
            return;
        };
        if z.locked() || z.readonly {
            return;
        }
        if z.plan.is_some() {
            return then(self, w, cx);
        }
        z.busy = true;
        z.msg.clear();
        let stop = z.start_task(w, cx);
        let api = self.platform.clone();
        let serial = self.serial;
        let entry = self.entry.clone();
        let job = cx.background_spawn(async move {
            let path = &entry.path;
            if api.preview_summary_access(path) != xfm_platform::PreviewAccess::Local {
                return Err(io::ErrorKind::Unsupported.into());
            }
            let plan = Plan::open_checked(path.clone(), &stop)?;
            let info = xfm_filesystem::inspect::info(&*api, path)?;
            if entry.size != info.bytes
                || entry.modified.is_some() && entry.modified != info.modified
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok::<_, io::Error>(plan)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                if serial != v.serial {
                    return;
                }
                let Some(z) = &mut v.zip_editor else { return };
                z.busy = false;
                let cancelled = z.job.take().is_some_and(|job| job.snapshot().cancelled);
                if cancelled
                    || result
                        .as_ref()
                        .is_err_and(|e| e.kind() == io::ErrorKind::Interrupted)
                {
                    if z.rename.take().is_some() {
                        v.focus.focus(w);
                    }
                    z.msg = tr("已取消").into();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(plan) if v.archive.as_ref().is_some_and(|a| a.matches_plan(&plan)) => {
                        z.reset(Arc::new(plan));
                        then(v, w, cx);
                        cx.notify();
                        return;
                    }
                    Ok(_) => z.msg = tr("只读, ZIP 目录已变化, 请重新打开预览").into(),
                    Err(e) if e.kind() == io::ErrorKind::Other => z.msg = e.to_string(),
                    Err(e) => {
                        z.msg = tr(match e.kind() {
                            io::ErrorKind::FileTooLarge => "只读, ZIP 或成员超出编辑大小限制",
                            io::ErrorKind::AlreadyExists => "只读, 压缩包内存在同名或冲突路径",
                            _ => "只读, 仅支持本地未加密的普通 ZIP",
                        })
                        .into()
                    }
                }
                if z.rename.take().is_some() {
                    v.focus.focus(w);
                }
                z.readonly = true;
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    pub(super) fn zip_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(z) = &self.zip_editor else {
            return false;
        };
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if z.job.is_some() && key == "escape" {
            if !e.is_held {
                z.cancel_task();
                cx.notify();
            }
            cx.stop_propagation();
            return true;
        }
        if z.prompt.is_some() {
            if key == "escape" && !e.is_held {
                self.cancel_prompt(w, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if z.rename.is_some() {
            if key == "escape" {
                self.zip_action(Cancel, w, cx);
                cx.stop_propagation();
                return true;
            }
            return true;
        }
        let op = match key {
            "f2" if m == Default::default() => Rename,
            "delete" if m == Default::default() => Remove,
            "escape" | "space"
                if self.pane.is_none() && !self.inside_folder() && self.zip_pending() =>
            {
                self.guard_zip(w, cx);
                cx.stop_propagation();
                return true;
            }
            _ => match zip_shortcut(key, m) {
                Some(action) => action,
                None => return false,
            },
        };
        if !e.is_held {
            self.zip_action(op, w, cx)
        }
        cx.stop_propagation();
        true
    }
    pub(super) fn zip_action(&mut self, op: Action, w: &mut Window, cx: &mut Context<Self>) {
        if self.zip_hidden {
            return;
        }
        let Some(a) = &self.archive else { return };
        if !self.zip_locked() {
            match op {
                CopyList => return a.copy(cx),
                CopyFiles => return self.archive_files(None, false, w, cx),
                Extract => return self.extract_to_folder(w, cx),
                _ => {}
            }
        }
        let Some(z) = &mut self.zip_editor else {
            return;
        };
        if op == Cancel && z.rename.is_some() && z.plan.is_none() {
            z.cancel_task();
            z.rename = None;
            self.focus.focus(w);
            cx.notify();
            return;
        }
        if !z.enabled(op, a) {
            return;
        }
        if z.plan.is_none() && op != Rename {
            return self.begin_zip(w, cx, move |v, w, cx| v.zip_action(op, w, cx));
        }
        self.focus.focus(w);
        match op {
            Cancel => {
                z.rename = None;
                z.msg.clear();
            }
            Save if z.removed > 0 => z.prompt = Some(Prompt::Review),
            Save => self.save_zip(w, cx),
            SaveCopy => self.save_copy(w, cx),
            Rename => {
                let Some((index, path, _)) = a.selected_member() else {
                    return;
                };
                let name = path.rsplit('/').next().unwrap_or_default().to_string();
                // F2 只需当前选中的文件名. 目录复核和不支持监视时的整包校验在
                // 后台继续, 按回车只提交当时确认且之后没有再改动的名字.
                if z.plan.is_none() {
                    self.begin_zip(w, cx, |v, w, cx| {
                        if let Some(field) = v.zip_editor.as_mut().and_then(|z| z.rename.as_mut())
                            && let Some(name) = field.confirmed.take()
                            && field.input.read(cx).value().as_str() == name
                        {
                            v.rename_zip(w, cx);
                        }
                    });
                }
                let Some(z) = &mut self.zip_editor else {
                    return;
                };
                let input = cx.new(|cx| InputState::new(w, cx).default_value(name));
                let sub = cx.subscribe_in(&input, w, |v, _, e: &InputEvent, w, cx| {
                    if matches!(e, InputEvent::PressEnter { .. }) {
                        v.rename_zip(w, cx)
                    }
                });
                let field = input.clone();
                w.on_next_frame(move |w, cx| {
                    field.update(cx, |f, cx| f.focus(w, cx));
                    w.on_next_frame(move |w, cx| {
                        if field.read(cx).focus_handle(cx).is_focused(w) {
                            w.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
                        }
                    });
                });
                z.rename = Some(RenameField {
                    index,
                    input,
                    confirmed: None,
                    _sub: sub,
                });
                z.msg.clear()
            }
            Undo => self.edit_members(Edit::Undo, w, cx),
            Remove => self.edit_members(Edit::Remove(a.file_indices()), w, cx),
            Add | AddFolder | Replace => {
                let serial = self.serial;
                let replace = if op == Replace {
                    a.selected_member().map(|x| x.0)
                } else {
                    None
                };
                let folder = a.anchor_folder();
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: op != AddFolder,
                    directories: op == AddFolder,
                    multiple: op != Replace,
                    prompt: Some(
                        tr(if op == AddFolder {
                            "选择文件夹"
                        } else {
                            "选择文件"
                        })
                        .into(),
                    ),
                });
                z.busy = true;
                cx.spawn_in(w, async move |weak, cx| {
                    let r = picker.await;
                    let _ = weak.update_in(cx, |v, w, cx| {
                        if v.serial != serial {
                            return;
                        }
                        if let Some(z) = &mut v.zip_editor {
                            z.busy = false;
                            z.job = None;
                            match r {
                                Ok(Ok(Some(paths))) => {
                                    v.edit_members(Edit::Import(folder, replace, paths), w, cx)
                                }
                                Ok(Ok(None)) => (),
                                _ => z.msg = tr("无法打开文件选择器").into(),
                            }
                        }
                        cx.notify()
                    });
                })
                .detach()
            }
            _ => (),
        }
        cx.notify()
    }
    pub(super) fn rename_zip(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(z) = &mut self.zip_editor else {
            return;
        };
        if z.busy {
            if z.plan.is_none()
                && let Some(field) = z.rename.as_mut()
            {
                field.confirmed = Some(field.input.read(cx).value().to_string());
            }
            return;
        }
        let Some(r) = z.rename.as_ref() else { return };
        let s = r.input.read(cx).value().to_string();
        if s.contains(['/', '\\']) || xfm_filesystem::validate_component(s.as_ref()).is_err() {
            z.msg = tr("请输入有效的文件名").into();
            cx.notify();
            return;
        }
        let i = r.index;
        if z.plan
            .as_ref()
            .and_then(|p| p.items.get(i))
            .and_then(|item| item.name.rsplit('/').next())
            == Some(s.as_str())
        {
            self.zip_action(Cancel, w, cx);
            return;
        }
        self.focus.focus(w);
        self.edit_members(Edit::Rename(i, s), w, cx)
    }
    pub(crate) fn import_zip(
        &mut self,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.zip_ready() {
            self.begin_zip(w, cx, move |v, w, cx| {
                if let Some(a) = &v.archive {
                    v.edit_members(Edit::Import(a.anchor_folder(), None, paths), w, cx);
                }
            });
        }
    }

    fn edit_members(&mut self, edit: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(z), Some(a)) = (&mut self.zip_editor, &self.archive) else {
            return;
        };
        if z.busy {
            return;
        }
        let undo = matches!(edit, Edit::Undo);
        let Some(plan) = (if undo {
            z.undo.back().map(|p| &p.0)
        } else {
            z.plan.as_ref()
        })
        .cloned() else {
            return;
        };
        let api = self.platform.clone();
        let opened = a.opened_paths();
        let stop = z.start_task(w, cx);
        let serial = self.serial;
        z.busy = true;
        z.msg.clear();
        let job = cx.background_spawn(async move {
            let cost = if undo { 0 } else { plan.history_bytes() };
            let (next, focus) = if undo {
                (plan, None)
            } else {
                if let Edit::Import(_, _, paths) = &edit
                    && paths.iter().any(|p| {
                        api.preview_summary_access(p) != xfm_platform::PreviewAccess::Local
                    })
                {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                let mut draft = (*plan).clone();
                let focus = edit.apply(&mut draft, &stop, api.as_ref())?;
                (Arc::new(draft), focus)
            };
            let tree =
                Archive::staged(next.clone(), opened, focus).ok_or(io::ErrorKind::InvalidInput)?;
            let summary = Editor::describe(&next);
            Ok::<_, io::Error>((next, tree, cost, summary))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                if v.serial != serial {
                    return;
                }
                let Some(z) = &mut v.zip_editor else { return };
                z.busy = false;
                z.job = None;
                match result {
                    Ok((next, tree, cost, summary)) => {
                        z.rename = None;
                        z.record(next, undo, cost, summary);
                        v.archive = Some(tree);
                        v.serial = v.serial.wrapping_add(1);
                        v.focus.focus(w);
                    }
                    Err(e) => {
                        z.msg = match e.kind() {
                            io::ErrorKind::Interrupted => tr("已取消").into(),
                            io::ErrorKind::AlreadyExists => tr("包内已有同名项目").into(),
                            io::ErrorKind::FileTooLarge => tr("超出 ZIP 编辑大小限制").into(),
                            io::ErrorKind::Unsupported => tr("仅支持本地普通文件").into(),
                            _ => e.to_string(),
                        };
                        if let Some(field) = &z.rename {
                            field.input.read(cx).focus_handle(cx).focus(w);
                        }
                    }
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }

    fn save_zip(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(z), Some(a)) = (&mut self.zip_editor, &self.archive) else {
            return;
        };
        if z.busy || !z.dirty() || z.rename.is_some() {
            return;
        }
        let Some(plan) = z.plan.clone() else { return };
        let api = self.platform.clone();
        let path = self.entry.path.clone();
        let opened = a.opened_paths();
        let focus = a.selected_member().map(|s| s.0);
        let serial = self.serial;
        let stop = z.start_task(w, cx);
        z.busy = true;
        z.prompt = None;
        z.msg.clear();
        let (profile, mode) = self
            .owner
            .read_with(cx, |o, _| (o.zip_profile.clone(), o.desktop.zip_save_mode))
            .unwrap_or_default();
        let job = cx.background_spawn(async move {
            check_locations(&*api, &path, &plan)?;
            let next = Arc::new(plan.save_task(
                None,
                &*api,
                profile.as_deref().ok_or_else(no_profile)?,
                mode,
                &stop,
            )?);
            let tree = Archive::staged(next.clone(), opened, focus);
            let info = xfm_filesystem::inspect::info(&*api, &path).ok();
            Ok::<_, io::Error>((next, tree, info))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                if v.serial != serial {
                    return;
                }
                let Some(z) = &mut v.zip_editor else { return };
                z.busy = false;
                let progress = z.job.take();
                let after = z.after.take();
                match result {
                    Ok((next, tree, info)) => {
                        z.reset(next);
                        if let Some(info) = info {
                            v.entry.size = info.bytes;
                            v.entry.modified = info.modified;
                        }
                        if let Some(tree) = tree {
                            v.archive = Some(tree);
                            v.serial = v.serial.wrapping_add(1);
                        } else {
                            v.load(false, w, cx);
                        }
                        v.flash(tr("已保存"), cx);
                        if let Some(next) = after {
                            v.resume_zip(next, w, cx);
                        }
                    }
                    Err(e) => {
                        z.msg = z.save_failure(e, progress.as_deref());
                        v.focus.focus(w);
                    }
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }

    fn save_copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(z) = &mut self.zip_editor else {
            return;
        };
        let Some(plan) = z.plan.clone() else { return };
        let path = self.entry.path.clone();
        let Some(parent) = path.parent() else { return };
        let name = format!(
            "{}-edited.zip",
            path.file_stem().unwrap_or_default().to_string_lossy()
        );
        let picker = cx.prompt_for_new_path(parent, Some(&name));
        let serial = self.serial;
        let (profile, mode) = self
            .owner
            .read_with(cx, |o, _| (o.zip_profile.clone(), o.desktop.zip_save_mode))
            .unwrap_or_default();
        z.busy = true;
        z.msg = tr("正在选择...").into();
        cx.notify();

        let api = self.platform.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let result = match picker.await {
                Ok(Ok(Some(dest))) if dest != path => {
                    let active = weak.update_in(cx, |v, w, cx| {
                        if v.serial != serial {
                            return None;
                        }
                        let z = v.zip_editor.as_mut()?;
                        z.msg.clear();
                        cx.notify();
                        Some(z.start_task(w, cx))
                    });
                    let Ok(Some(stop)) = active else {
                        return;
                    };
                    cx.background_spawn(async move {
                        check_locations(&*api, &path, &plan)?;
                        plan.save_task(
                            Some(&dest),
                            &*api,
                            profile.as_deref().ok_or_else(no_profile)?,
                            mode,
                            &stop,
                        )
                        .map(|_| Some(dest))
                    })
                    .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(io::ErrorKind::InvalidInput.into()),
            };
            let _ = weak.update_in(cx, |v, _, cx| {
                if v.serial != serial {
                    return;
                }
                let Some(z) = &mut v.zip_editor else { return };
                z.busy = false;
                let progress = z.job.take();
                z.msg = match result {
                    Ok(Some(saved)) => format!("{}  {}", tr("已另存副本"), saved.display()),
                    Ok(None) => String::new(),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        tr("文件已存在, 请使用新名称").into()
                    }
                    Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                        tr("请输入新的 ZIP 文件名").into()
                    }
                    Err(e) => z.save_failure(e, progress.as_deref()),
                };
                cx.notify()
            });
        })
        .detach();
    }
}
fn check_locations(
    api: &dyn xfm_platform::Platform,
    path: &std::path::Path,
    plan: &Plan,
) -> io::Result<()> {
    if std::iter::once(path)
        .chain(plan.local_sources())
        .any(|p| api.preview_summary_access(p) != xfm_platform::PreviewAccess::Local)
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

fn no_profile() -> io::Error {
    io::Error::other(tr("无法创建 ZIP 恢复记录"))
}

fn save_error(e: io::Error) -> String {
    if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) {
        return tr("文件被占用, 请关闭其他程序后重试").into();
    }
    match e.kind() {
        io::ErrorKind::Interrupted => tr("已取消").into(),
        io::ErrorKind::InvalidData | io::ErrorKind::NotFound | io::ErrorKind::Unsupported => {
            tr("保存失败, 请检查原包和源文件是否已更改或不可用").into()
        }
        io::ErrorKind::FileTooLarge => tr("超出 ZIP 编辑大小限制").into(),
        _ => e.to_string(),
    }
}

enum Edit {
    Import(String, Option<usize>, Vec<PathBuf>),
    Remove(Vec<usize>),
    Rename(usize, String),
    Undo,
}
impl Edit {
    fn apply(
        self,
        plan: &mut Plan,
        stop: &Progress,
        api: &dyn xfm_platform::Platform,
    ) -> io::Result<Option<usize>> {
        use io::ErrorKind::InvalidInput;
        match self {
            Self::Undo => Err(InvalidInput.into()),
            Self::Remove(indices) => {
                plan.remove(&indices)?;
                Ok(None)
            }
            Self::Rename(i, name) => {
                let old = &plan.items.get(i).ok_or(InvalidInput)?.name;
                let next = if let Some((prefix, _)) = old.rsplit_once('/') {
                    format!("{prefix}/{name}")
                } else {
                    name
                };
                plan.change(Some(i), next, None)?;
                Ok(Some(i))
            }
            Self::Import(folder, replace, paths) => {
                if paths.is_empty() || paths.len() > 10000 || replace.is_some() && paths.len() != 1
                {
                    return Err(InvalidInput.into());
                }
                if let Some(i) = replace {
                    let name = plan.items.get(i).ok_or(InvalidInput)?.name.clone();
                    plan.change_checked(Some(i), name, paths.into_iter().next(), stop)?;
                    Ok(Some(i))
                } else {
                    plan.import_local(api, &folder, paths, stop)?;
                    Ok(plan.items.len().checked_sub(1))
                }
            }
        }
    }
}

#[cfg(windows)]
impl Preview {
    fn zip_receiver(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.zip_drop.is_some() {
            return;
        }
        let Some(hwnd) = crate::title_bar::native_handle(w) else {
            return;
        };
        let api = self.platform.clone();
        let (tx, rx) = async_channel::bounded(1);
        let target = std::rc::Rc::new(std::cell::Cell::new(None));
        let active = target.clone();
        let receive = Box::new(move |_, _, e: xfm_platform::DropEvent| {
            let Some(serial) = active.get() else {
                return false;
            };
            match e {
                xfm_platform::DropEvent::Hover(k) => k == xfm_platform::DropKind::Paths,
                xfm_platform::DropEvent::Drop(xfm_platform::DropFiles::Paths(p)) => {
                    tx.try_send((serial, p)).is_ok()
                }
                _ => false,
            }
        });
        crate::file_drag::setup_window(w, &*api);
        if let Err(err) = api.receive_files(hwnd, receive) {
            eprintln!("无法注册 ZIP 拖入: {err}");
            return;
        }
        self.zip_drop = Some(target);
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok((serial, paths)) = rx.recv().await {
                if weak
                    .update_in(cx, |v, w, cx| {
                        if v.serial == serial && !v.zip_hidden {
                            v.import_zip(paths, w, cx)
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}
