mod batch;
mod creation;
mod delete_dialog;
pub(crate) mod dialog_drag;
mod dissolve;
mod history;
mod notice;
mod parallel_rename;
mod paste;
mod transfer;
use notice::{FileNotice, NoticeHistory};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{Context, Div, Entity, ScrollStrategy, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputEvent, InputState, SelectAll as SelectInput},
};
use xfm_core::{Entry, Intent, Kind, RenamePolicy};
use xfm_filesystem::{
    Answer, Conflict, ConflictItem, CreateKind, Decision, FileTask, Operation, OperationError,
    Report, preview_rename,
};
use xfm_platform::ObjectKind;

use crate::{
    file_list::{format_size, modified_text},
    theme,
    window::{PaneId, Workspace, tool},
};

#[derive(Clone, Copy)]
pub enum FileCommand {
    Create(bool),
    Rename,
    BatchRename,
    Copy,
    Paste,
    CopyOther,
    Cut,
    MoveOther,
    Delete(Option<xfm_core::DeleteMode>),
}

pub(crate) const COPY_FILES_LABEL: &str = "复制到系统文件剪贴板";

fn brief_reason(error: &OperationError) -> String {
    let reason = match error.kind() {
        #[cfg(windows)]
        _ if error.reason.raw_os_error() == Some(19) => {
            xfm_core::tr("设备受到写保护, 请检查读卡器或存储卡")
        }
        _ if error.in_use() => xfm_core::tr("项目正在使用, 请关闭相关程序后重试"),
        _ if error.access_denied() => xfm_core::tr("访问被拒绝"),
        io::ErrorKind::AlreadyExists => xfm_core::tr("名称已存在"),
        io::ErrorKind::NotFound => xfm_core::tr("找不到文件或路径"),
        io::ErrorKind::StorageFull => xfm_core::tr("磁盘空间不足"),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput | io::ErrorKind::Interrupted
            if error.reason.get_ref().is_some() =>
        {
            return error.reason.to_string();
        }
        _ => error.action,
    };
    reason.to_owned()
}

fn brief_error(error: &OperationError) -> String {
    let reason = brief_reason(error);
    match error.path.file_name() {
        Some(name) => format!("{} | {reason}", name.to_string_lossy()),
        None => reason,
    }
}

fn delete_details(title: &str, error: &OperationError, progress: &str) -> String {
    let path = xfm_filesystem::operation_display_path(&error.path);
    let hint = if error.in_use() {
        xfm_core::tr("项目正在使用, 请关闭相关程序后重试")
    } else if error.access_denied() {
        xfm_core::tr("没有删除权限或系统拒绝了操作, 请检查文件夹权限和只读属性")
    } else if error.kind() == io::ErrorKind::DirectoryNotEmpty {
        xfm_core::tr("文件夹中仍有内容, 请刷新后检查")
    } else {
        error.action
    };
    let mut text = format!("{title} | {hint}\n{path}\n{progress}");
    if let Some(code) = error.reason.raw_os_error() {
        text.push_str(&format!(
            "\n{} | {} {code}",
            error.action,
            xfm_core::tr("错误代码")
        ));
    } else {
        text.push_str(&format!("\n{} | {}", error.action, error.reason));
    }
    text
}

fn paste_to_entry(tree: bool, hit: Option<&Entry>) -> bool {
    tree || (cfg!(windows) && hit.is_some_and(|row| row.kind == Kind::Directory))
}

// 展开行的落点与右键粘贴保持一致.文件行归属于自身所在目录,链接不能作为目标.
pub(crate) fn transfer_directory<'a>(
    root: &'a Path,
    item: Option<&'a Entry>,
    tree: bool,
) -> Option<&'a Path> {
    match item {
        Some(entry)
            if entry.symlink
                || (tree
                    && (!entry.path.starts_with(root)
                        || entry.details.attributes.is_some_and(|attrs| attrs.link))) =>
        {
            None
        }
        Some(entry) if entry.kind == Kind::Directory => Some(&entry.path),
        Some(entry) if tree => entry.path.parent().filter(|p| p.starts_with(root)),
        _ => Some(root),
    }
}

pub(crate) fn common_parent(paths: &[PathBuf]) -> Option<&Path> {
    let parent = paths.first()?.parent()?;
    paths
        .iter()
        .skip(1)
        .all(|path| path.parent() == Some(parent))
        .then_some(parent)
}

// 已选目录会整体传输,选区内的子项不应再作为独立来源写入剪贴板或任务队列.
pub(crate) fn transfer_root<'a>(selection: &xfm_core::Selection, path: &'a Path) -> &'a Path {
    path.ancestors()
        .skip(1)
        .filter(|ancestor| selection.contains(ancestor))
        .last()
        .unwrap_or(path)
}

#[derive(Clone)]
struct CreationDraft {
    kind: CreateKind,
    source: String,
    targets: usize,
}
struct Running {
    pane: PaneId,
    began: std::time::Instant,
    progress_window: Option<gpui::WindowHandle<gpui_component::Root>>,
    id: u64,
    task: FileTask,
    affected: Option<PathBuf>,
    title: String,
    waiting: bool,
    deferred_conflict: Option<Conflict>,
    cancelling: bool,
    deleting: bool,
    recursive_delete: bool,
    dissolving: bool,
    recycling: bool,
    replay: Option<history::Replay>,
    creation_draft: Option<CreationDraft>,
    rename_editor: Option<Entity<InputState>>,
}

fn transfer_summary(title: &str, report: &Report, excluded: usize) -> String {
    let mut text = if excluded > 0 {
        xfm_core::i18n::render(
            "{title}部分完成 | 未入队 {excluded} 项",
            &[title.to_string(), format!("{}", excluded)],
        )
    } else {
        xfm_core::i18n::render("{title}完成", &[title.to_string()])
    };
    text.push_str(&xfm_core::i18n::render(
        " | {} 个文件 | {} 个文件夹",
        &[
            format!("{}", report.files),
            format!("{}", report.directories),
        ],
    ));
    if excluded == 0 || report.skipped > 0 {
        text.push_str(&xfm_core::i18n::render(
            " | 跳过 {} 项",
            &[format!("{}", report.skipped)],
        ));
    }
    text
}

impl FileNotice {
    fn needs_review(report: &Report, creation: Option<&CreationDraft>) -> bool {
        if !report.retained_backups.is_empty() {
            return true;
        }
        // 新建文件的 skipped 也包含复用的父目录, 只在目标文件被跳过时保留提示
        match creation {
            Some(draft) if draft.kind == CreateKind::File => report.files < draft.targets as u64,
            _ => report.skipped > 0,
        }
    }
}

// 取消覆盖后若未能还原原件, 必须让用户看到恢复路径, 并暂停后续队列
fn cancelled_cleanly(error: &OperationError) -> bool {
    error.is_cancelled() && error.recovery.is_none()
}

fn may_close_after_task(result: &Result<Report, OperationError>) -> bool {
    match result {
        Ok(report) => report.retained_backups.is_empty(),
        Err(error) => cancelled_cleanly(error),
    }
}

#[derive(Default)]
pub struct Operations {
    #[cfg(windows)]
    taskbar: xfm_platform::TaskProgress,
    #[cfg(windows)]
    sending_progress: bool,
    #[cfg(windows)]
    reading_clipboard: Option<(std::time::Instant, PaneId)>,
    #[cfg(windows)]
    cancel_read: std::sync::Arc<std::sync::atomic::AtomicBool>,
    new_folder: Option<(PaneId, usize, PathBuf)>,
    history: history::History,
    queue: transfer::Queue,
    running: Option<Running>,
    batch: Option<gpui::WindowHandle<gpui_component::Root>>,
    batch_running: bool,
    batch_dirs: std::collections::HashSet<PathBuf>,
    edit: Option<InlineRename>,
    message: Option<FileNotice>,
    notices: NoticeHistory,
    transfer_tips: [Option<(usize, std::time::Instant, gpui::SharedString)>; 3],
    pane_messages: [Option<(gpui::SharedString, gpui::Task<()>)>; 3],
    checking_delete: bool,
    close_after: bool,
    next_id: u64,
}

#[cfg(windows)]
impl Workspace {
    pub(crate) fn update_taskbar_progress(&mut self, w: &Window, cx: &mut Context<Self>) {
        use xfm_platform::TaskProgress::*;
        let ops = &mut self.operations;
        if ops.sending_progress {
            return;
        }
        let value = if ops.queue.failed.is_some() {
            Failed
        } else if let Some(run) = &ops.running {
            let p = run.task.progress();
            let percent = p
                .total_bytes
                .filter(|n| *n > 0)
                .map(|n| (p.copy_progress_bytes(), n))
                .or_else(|| {
                    p.total_files
                        .filter(|n| *n > 0)
                        .map(|n| (p.processed_files, n))
                })
                .map(|(v, n)| ((v as u128 * 100 / n as u128).min(100)) as u8);
            if run.waiting || ops.queue.paused || run.deferred_conflict.is_some() {
                Paused(percent.unwrap_or(100))
            } else {
                percent.map_or(Busy, Normal)
            }
        } else if ops.queue.preparing {
            Busy
        } else {
            Clear
        };
        if ops.taskbar == value {
            return;
        }
        let Some(hwnd) = crate::title_bar::native_handle(w) else {
            return;
        };
        ops.taskbar = value;
        ops.sending_progress = true;
        let api = self.browser.platform.clone();
        let task = cx.background_spawn(async move { api.taskbar_progress(hwnd, value) });
        cx.spawn(async move |weak, cx| {
            task.await;
            let _ = weak.update(cx, |v, cx| {
                v.operations.sending_progress = false;
                cx.notify()
            });
        })
        .detach();
    }
}
const STALLED_SECS: u64 = 5;

impl Operations {
    #[cfg(windows)]
    pub(crate) fn transfer_unresponsive(&self) -> bool {
        self.queue.failed.is_some()
            || self.running.as_ref().is_some_and(|running| {
                !self.queue.paused
                    && !running.waiting
                    && running
                        .task
                        .progress()
                        .updated
                        .is_some_and(|at| at.elapsed().as_secs() >= STALLED_SECS)
            })
    }

    pub(crate) fn can_switch_workspace(&self, cx: &gpui::App) -> bool {
        self.can_drag()
            && self.batch.is_none_or(|handle| handle.read(cx).is_err())
            && self.queue.current.is_none()
            && self.queue.waiting.is_empty()
            && !self.checking_delete
            && !self.close_after
    }

    pub fn can_drag(&self) -> bool {
        if self.queue.failed.is_some() || self.queue.preparing {
            return false;
        }
        self.running.is_none() && !self.batch_running && self.edit.is_none()
    }

    pub fn inline_rename(&self, pane: PaneId, tab: usize) -> Option<&InlineRename> {
        self.edit
            .as_ref()
            .filter(|edit| edit.pane == pane && edit.tab == tab)
    }

    pub(crate) fn rename_recognizes_click(&self) -> bool {
        cfg!(windows) && self.edit.is_some()
    }

    pub fn affects(&self, path: &Path) -> bool {
        self.batch_dirs.contains(path)
            || self
                .running
                .as_ref()
                .and_then(|running| running.affected.as_ref())
                .is_some_and(|p| path.starts_with(p))
    }
}

/// 编辑器消失会重建列表的上下文菜单, 改名还可能重新排序. 按下时记住路径,
/// 只在原标签仍显示该项目且改名成功或没有改动时兑现这次选择.
pub(crate) struct RenameTarget {
    pub pane: PaneId,
    pub tab: usize,
    pub path: PathBuf,
    pub mode: xfm_core::SelectionMode,
}

impl RenameTarget {
    fn select(&self, tab: &mut crate::tab::DirectoryTab) -> bool {
        if tab.id != self.tab || tab.preview.is_some() {
            return false;
        }
        let Some(list) = &tab.listing else {
            return false;
        };
        let Some(row) = list.row_for(&self.path) else {
            return false;
        };
        tab.selection.select(list.paths(), row, self.mode);
        true
    }
}

fn rename_context_matches(tab: &crate::tab::DirectoryTab, origin: usize, root: &Path) -> bool {
    tab.id == origin
        && tab.path() == root
        && tab
            .navigation
            .pending()
            .is_none_or(|pending| pending.path == root)
}

type AfterRename = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub struct InlineRename {
    pane: PaneId,
    tab: usize,
    pub path: PathBuf,
    original_name: OsString,
    original_extension: Option<OsString>,
    pub name: Entity<InputState>,
    pub extension: Option<Entity<InputState>>,
    // 改名或按 Esc 时丢弃尚未完成的预检, 避免旧结果提交到新的编辑内容
    checking: Option<gpui::Task<()>>,
    select_after: Option<RenameTarget>,
    after: Option<AfterRename>,
    error: Option<(usize, String)>,
    _subscriptions: Vec<Subscription>,
}

impl InlineRename {
    pub(crate) fn executing(&self, operations: &Operations) -> bool {
        operations.batch_running
            || operations
                .running
                .as_ref()
                .and_then(|running| running.rename_editor.as_ref())
                == Some(&self.name)
    }

    pub(crate) fn invalid(&self) -> bool {
        self.error.is_some()
    }

    pub(crate) fn hint(&self, operations: &Operations) -> Option<&str> {
        // 短原因与对应的底部提示一起消失, 红框保留到修改输入或重试
        let (id, reason) = self.error.as_ref()?;
        (*id == operations.message.as_ref()?.id).then_some(reason.as_str())
    }
}

// 导航过程中可能仍保留上次提交的路径和列表, 或暂时显示新目录的首批行
fn transfer_loading(tab: &crate::tab::DirectoryTab) -> bool {
    tab.navigation.pending().is_some() || tab.preview.is_some()
}

fn transfer_ready(source: &crate::tab::DirectoryTab, target: &crate::tab::DirectoryTab) -> bool {
    [source, target]
        .iter()
        .all(|tab| tab.listing.is_some() && !transfer_loading(tab))
}

impl Workspace {
    fn other_transfer_tab(&self, pane: PaneId) -> &crate::tab::DirectoryTab {
        self.pane(if pane == PaneId::Results {
            self.active
        } else {
            pane.other()
        })
        .tab()
    }

    pub fn can_file_command(
        &self,
        pane: PaneId,
        command: FileCommand,
        hit: Option<&Entry>,
    ) -> bool {
        if let Some(enabled) = self.bucket_command_enabled(pane, command) {
            return enabled;
        }
        let tab = self.pane(pane).tab();
        #[cfg(windows)]
        if let Some(page) = tab.device() {
            if self.operations.edit.is_some() || self.privacy.active() {
                return false;
            }
            return match command {
                FileCommand::Cut | FileCommand::Copy => page.can_copy(),
                FileCommand::Paste | FileCommand::Create(true) => {
                    page.writable_target() && self.operations.can_transfer()
                }
                FileCommand::Delete(_) => page.can_copy() && self.operations.can_transfer(),
                FileCommand::Rename => page.can_rename() && self.operations.can_transfer(),
                FileCommand::MoveOther | FileCommand::CopyOther => {
                    self.dual && page.can_copy() && self.operations.can_transfer() && {
                        let other = self.other_transfer_tab(pane);
                        other.device().is_some_and(|p| p.writable_target())
                            || (other.listing.is_some()
                                && other.preview.is_none()
                                && !other.virtual_location()
                                && other.navigation.pending().is_none())
                    }
                }
                _ => false,
            };
        }
        if pane == PaneId::Results && matches!(command, FileCommand::Paste | FileCommand::Create(_))
        {
            return false;
        }
        if tab.listing.is_none()
            || tab.preview.is_some()
            || self.browser.platform.file_ops().is_none()
            || self.operations.edit.is_some()
        {
            return false;
        }
        let count = if hit.is_some_and(|entry| !tab.selection.contains(&entry.path)) {
            1
        } else {
            tab.selection_count()
        };
        let idle = self.operations.running.is_none() && !self.operations.batch_running;
        let idle =
            idle && self.operations.queue.failed.is_none() && !self.operations.queue.preparing;
        let can_transfer = self.operations.can_transfer();
        #[cfg(windows)]
        if matches!(command, FileCommand::CopyOther | FileCommand::MoveOther)
            && (self.dual || pane == PaneId::Results)
            && let Some(page) = self.other_transfer_tab(pane).device()
        {
            return can_transfer
                && count > 0
                && page.writable_target()
                && tab.navigation.pending().is_none();
        }
        match command {
            FileCommand::Create(_) => idle,
            FileCommand::Rename => self.operations.can_rename() && count > 0,
            FileCommand::BatchRename => {
                self.operations.can_rename() && count > 0 && tab.navigation.pending().is_none()
            }
            FileCommand::Copy => count > 0,
            FileCommand::Delete(_) => {
                idle && count > 0
                    && !self.operations.checking_delete
                    && tab.navigation.pending().is_none()
            }
            FileCommand::Paste => {
                can_transfer
                    && tab.navigation.pending().is_none()
                    && (!paste_to_entry(tab.tree_active(), hit)
                        || transfer_directory(tab.path(), hit, true).is_some())
            }
            FileCommand::Cut => count > 0,
            FileCommand::MoveOther | FileCommand::CopyOther => {
                can_transfer
                    && count > 0
                    && (pane == PaneId::Results || self.dual)
                    && transfer_ready(tab, self.other_transfer_tab(pane))
            }
        }
    }

    pub fn file_command(
        &mut self,
        pane: PaneId,
        command: FileCommand,
        hit: Option<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bucket_command_enabled(pane, command).is_some() {
            self.bucket_command(pane, command, window, cx);
            return;
        }
        #[cfg(windows)]
        if self.pane(pane).tab().device().is_some() {
            if self.can_file_command(pane, command, hit.as_ref()) {
                self.device_command(pane, command, window, cx)
            } else if matches!(command, FileCommand::Cut | FileCommand::MoveOther) {
                self.shell_menu_feedback(xfm_core::tr("请先处理当前文件任务"), cx)
            }
            return;
        }
        if !self.can_file_command(pane, command, hit.as_ref()) {
            if matches!(command, FileCommand::MoveOther | FileCommand::CopyOther)
                && (pane == PaneId::Results || self.dual)
                && (transfer_loading(self.pane(pane).tab())
                    || transfer_loading(self.other_transfer_tab(pane)))
            {
                self.open_wait_feedback(xfm_core::tr("正在读取目录"), cx);
                return;
            }
            // 收起传输错误后, 再按 F2 或 Delete 也要能看到被拦截的原因
            if self.operations.queue.failed.is_some()
                && self.operations.queue.failure_collapsed
                && matches!(
                    command,
                    FileCommand::Rename
                        | FileCommand::BatchRename
                        | FileCommand::Delete(_)
                        | FileCommand::Create(_)
                )
            {
                self.reopen_transfer_notice(cx);
            }
            return;
        }
        let tab = self.pane(pane).tab();
        let parent = tab.path().to_path_buf();
        match command {
            FileCommand::Create(true)
                if self.desktop.direct_folder && tab.navigation.pending().is_none() =>
            {
                let Some(list) = tab.listing.as_ref() else {
                    return;
                };
                let name = creation::folder_name(
                    xfm_core::tr("新建文件夹"),
                    list.directory
                        .entries
                        .iter()
                        .filter(|e| e.path.parent() == Some(parent.as_path()))
                        .map(|e| e.name.as_os_str()),
                );
                let target = (pane, tab.id, parent.join(&name));
                self.start_file_task(
                    Operation::Create {
                        parent,
                        name,
                        directory: true,
                    },
                    xfm_core::tr("新建文件夹").into(),
                    window,
                    cx,
                );
                self.operations.new_folder = Some(target);
            }
            FileCommand::Create(directory) => {
                let kind = if directory {
                    CreateKind::Folder
                } else {
                    CreateKind::File
                };
                self.creation_dialog(parent, kind, String::new(), window, cx);
            }
            FileCommand::BatchRename | FileCommand::Rename
                if matches!(command, FileCommand::BatchRename)
                    || (tab.selection_count() > 1
                        && hit.as_ref().is_none_or(|e| tab.selection.contains(&e.path))) =>
            {
                if tab.navigation.pending().is_some() {
                    return;
                }
                let Some(list) = &tab.listing else { return };
                let paths = if let Some(e) = hit.filter(|e| !tab.selection.contains(&e.path)) {
                    vec![e.path]
                } else {
                    list.paths()
                        .filter(|p| tab.selection.contains(p))
                        .map(Path::to_owned)
                        .collect()
                };
                self.open_batch(paths, matches!(command, FileCommand::Rename), window, cx);
            }
            FileCommand::BatchRename => {}
            FileCommand::Rename => {
                let entry = hit.or_else(|| {
                    let list = tab.listing.as_ref()?;
                    list.entry(list.row_for(tab.selection.single_path()?)?)
                        .cloned()
                });
                if let Some(entry) = entry {
                    self.start_inline_rename(pane, entry, window, cx);
                }
            }
            FileCommand::Delete(mode) => {
                let paths = if hit.is_some() {
                    self.menu_paths(pane, hit.as_ref())
                } else {
                    tab.selection.paths().map(Path::to_owned).collect()
                };
                self.confirm_delete(
                    pane,
                    paths,
                    mode.unwrap_or(self.desktop.delete_mode),
                    window,
                    cx,
                );
            }
            FileCommand::Cut | FileCommand::MoveOther => {
                let sources = transfer_sources(tab, hit);
                if matches!(command, FileCommand::Cut) {
                    #[cfg(target_os = "macos")]
                    self.set_mac_files(sources, true, cx);
                    #[cfg(windows)]
                    self.set_windows_files(pane, sources, true, window, cx);
                } else {
                    #[cfg(windows)]
                    if let Some(page) = self.other_transfer_tab(pane).device() {
                        if let Some(target) = page.destination(None) {
                            self.device_push(target, sources, None, window, cx)
                        }
                        return;
                    }
                    let dest = self.other_transfer_tab(pane).path().to_owned();
                    self.confirm_move(sources, dest, None, window, cx);
                }
            }
            FileCommand::Copy | FileCommand::CopyOther => {
                let sources = transfer_sources(tab, hit);
                if matches!(command, FileCommand::Copy) {
                    #[cfg(target_os = "macos")]
                    self.set_mac_files(sources, false, cx);
                    #[cfg(windows)]
                    self.set_windows_files(pane, sources, false, window, cx);
                    cx.notify();
                } else {
                    #[cfg(windows)]
                    if let Some(page) = self.other_transfer_tab(pane).device() {
                        if let Some(target) = page.destination(None) {
                            self.device_upload(target, sources, window, cx)
                        }
                        return;
                    }
                    let destination = self.other_transfer_tab(pane).path().to_path_buf();
                    self.confirm_copy(pane, sources, destination, window, cx);
                }
            }
            FileCommand::Paste => {
                // 键盘和工具栏仍粘贴到地址栏目录, 右键明确选定文件夹时重新核验该行.
                let parent = if paste_to_entry(tab.tree_active(), hit.as_ref())
                    && let Some(entry) = hit.as_ref()
                {
                    let Some(item) = tab
                        .listing
                        .as_ref()
                        .and_then(|list| list.entry(list.row_for(&entry.path)?))
                        .filter(|item| item.kind == entry.kind && item.symlink == entry.symlink)
                        .and_then(|item| transfer_directory(tab.path(), Some(item), true))
                    else {
                        self.shell_menu_feedback(xfm_core::tr("目标目录已改变"), cx);
                        return;
                    };
                    item.to_owned()
                } else {
                    parent
                };
                #[cfg(windows)]
                self.paste_windows(pane, parent, window, cx);
                #[cfg(target_os = "macos")]
                self.paste_mac_files(pane, parent, false, window, cx);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn can_paste_move(&self, pane: PaneId) -> bool {
        let tab = self.pane(pane).tab();
        !self.privacy.active()
            && !tab.virtual_location()
            && !tab.search.active()
            && self
                .bucket_command_enabled(pane, FileCommand::Paste)
                .is_none()
            && self.can_file_command(pane, FileCommand::Paste, None)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn paste_mac_files(
        &mut self,
        pane: PaneId,
        parent: PathBuf,
        move_here: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sources = {
            if !move_here && self.paste_bucket_files(&parent, cx) {
                return;
            }
            let sequence = self.browser.platform.mac_clipboard_sequence();
            let sources = self.browser.platform.mac_paste_files();
            if sequence.is_none() || sequence != self.browser.platform.mac_clipboard_sequence() {
                self.shell_menu_feedback(xfm_core::tr("剪贴板已更改, 请重新粘贴"), cx);
                return;
            }
            if sources.is_empty() {
                if !move_here && matches!(self.desktop.paste_content, 1 | 2) {
                    self.paste_content(parent, sequence, window, cx);
                    return;
                }
                self.shell_menu_feedback(xfm_core::tr("系统剪贴板中没有可粘贴的文件"), cx);
                return;
            }
            if move_here || self.operations.queue.cut_matches(sequence, &sources) {
                self.confirm_move(sources, parent, sequence, window, cx);
                return;
            }
            sources
        };
        let operation = Operation::Copy { sources, parent };
        self.start_file_task(
            operation,
            xfm_core::i18n::render(
                "复制到{}",
                &[pane.label(self.dual && self.stacked).to_string()],
            ),
            window,
            cx,
        );
    }

    pub(crate) fn confirm_delete(
        &mut self,
        pane: PaneId,
        mut paths: Vec<PathBuf>,
        mode: xfm_core::DeleteMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operations.checking_delete
            || !self.operations.can_drag()
            || window.has_active_dialog(cx)
            || paths.is_empty()
        {
            return;
        }
        let tab = self.pane(pane).tab();
        if tab.navigation.pending().is_some() || tab.preview.is_some() {
            return;
        }
        let id = tab.id;
        let original = tab.path().to_owned();
        // 树形列表和递归搜索均可能跨层选中,仍只允许同一实际父目录中的直接子项.
        let parent = if tab.search.recursive() || tab.tree_active() {
            let Some(dir) = common_parent(&paths)
                .filter(|dir| !tab.tree_active() || dir.starts_with(&original))
            else {
                self.shell_menu_feedback(xfm_core::tr("请选择同一文件夹中的项目进行删除"), cx);
                return;
            };
            dir.to_owned()
        } else {
            original.clone()
        };
        let platform = self.browser.platform.clone();
        let protect = !self.desktop.allow_nonempty_without_prompt;
        let skip = self.desktop.skip_delete_prompt[mode as usize];
        self.operations.checking_delete = true;
        let prepare = cx.background_spawn(async move {
            paths.sort_unstable();
            let mut result = platform
                .file_ops()
                .ok_or_else(|| {
                    OperationError::at(
                        xfm_core::tr("删除不可用"),
                        &parent,
                        io::ErrorKind::Unsupported.into(),
                    )
                })
                .and_then(|ops| xfm_filesystem::prepare_delete(ops, &parent, &paths, mode));
            let reason = if skip {
                result.as_mut().ok().and_then(|p| p.prompt_reason(protect))
            } else {
                None
            };
            (result, parent, paths, reason)
        });
        cx.spawn_in(window, async move |weak, cx| {
            let (result, parent, paths, reason) = prepare.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.operations.checking_delete = false;
                let tab = this.pane(pane).tab();
                if tab.id != id
                    || tab.path() != original
                    || window.has_active_dialog(cx)
                    || !this.operations.can_drag()
                {
                    return;
                }
                let mut plan = match result {
                    Ok(plan) => plan,
                    Err(error) => {
                        this.show_file_error_details(
                            format!("{} | {}", mode.label(), brief_error(&error)),
                            error.to_string(),
                            cx,
                        );
                        return;
                    }
                };
                let summary = paths
                    .iter()
                    .take(4)
                    .filter_map(|path| path.file_name())
                    .map(|name| name.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(", ");

                let cloud = paths.iter().any(|p| this.cloud_path(p));

                let removable = cfg!(windows)
                    && matches!(
                        crate::browser::drive_for(&this.browser.places, &parent),
                        Some(xfm_platform::DriveKind::Removable)
                    );
                let local = matches!(
                    crate::browser::drive_for(&this.browser.places, &parent),
                    Some(xfm_platform::DriveKind::Fixed | xfm_platform::DriveKind::Removable)
                );
                let skip_requested = skip && this.desktop.skip_delete_prompt[mode as usize];
                if local
                    && !cloud
                    && skip_requested
                    && reason.is_none()
                    && (protect || this.desktop.allow_nonempty_without_prompt)
                {
                    this.start_file_task(Operation::Delete(plan), mode.label().into(), window, cx);
                    return;
                }
                plan.require_confirmation();
                delete_dialog::open(
                    plan,
                    mode,
                    parent,
                    summary,
                    delete_dialog::Options {
                        count: paths.len(),
                        cloud,
                        removable,
                        reason: if skip_requested {
                            delete_dialog::reason_label(mode, local, cloud, reason)
                        } else {
                            None
                        },
                        enter: this.desktop.delete_with_enter,
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn confirm_copy(
        &mut self,
        from: PaneId,
        sources: Vec<PathBuf>,
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!(
            "{} -> {}",
            from.label(self.stacked),
            if from == PaneId::Results {
                self.active
            } else {
                from.other()
            }
            .label(self.stacked)
        );
        let count = sources.len();
        let destination = parent.display().to_string();
        let names = sources
            .iter()
            .take(4)
            .map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy())
            .collect::<Vec<_>>()
            .join(", ");
        let summary = format!(
            "{}{}",
            names,
            if count > 4 { xfm_core::tr(" 等") } else { "" }
        );
        let operation = Operation::Copy { sources, parent };
        let view = cx.weak_entity();
        let placement = crate::operations::dialog_drag::DialogDrag::named("copy", true, cx);
        window.open_dialog(cx, move |dialog, popup, cx| {
            let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
            let operation = operation.clone();
            let title_on_confirm = title.clone();
            let view = view.clone();
            placement
                .place(
                    dialog,
                    popup,
                    gpui::div().id("copy-title").child(format!(
                        "{} ({} {})   {title}",
                        xfm_core::tr("复制"),
                        count,
                        xfm_core::tr("项")
                    )),
                    gpui::px(500.),
                    gpui::px(205.),
                )
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(xfm_core::tr("复制"))
                        .cancel_text(xfm_core::tr("取消")),
                )
                .child(operation_field(p, "项目", summary.clone()))
                .child(operation_field(p, "目标", destination.clone()))
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.enqueue_to(
                            if from == PaneId::Results {
                                this.active
                            } else {
                                from.other()
                            },
                            operation.clone(),
                            title_on_confirm.clone(),
                            None,
                            window,
                            cx,
                        )
                    });
                    true
                })
        });
        cx.notify();
    }

    fn start_inline_rename(
        &mut self,
        pane: PaneId,
        entry: Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        {
            // F2 可能在上一个鼠标手势未收到抬起时到达, 编辑期间不能让旧框选继续滚动或提交.
            self.marquee = None;
            self.cancel_file_drag(cx);
        }
        self.activate_pane(pane, window, cx);
        let tab = self.pane(pane).tab();
        let Some(row) = tab
            .listing
            .as_ref()
            .and_then(|list| list.row_for(&entry.path))
        else {
            return;
        };
        tab.scroll
            .scroll_to_item(tab.line_for(row), ScrollStrategy::Center);
        let tab = tab.id;
        let ext = (self.desktop.separate_extension && entry.kind != Kind::Directory)
            .then(|| entry.path.extension())
            .flatten();
        let base = if ext.is_some() {
            entry.path.file_stem().unwrap_or(&entry.name).to_owned()
        } else {
            entry.name
        };
        let name = make_input(&base, xfm_core::tr("名称"), window, cx);
        let extension = ext.map(|value| make_input(value, xfm_core::tr("扩展名"), window, cx));
        let original_extension = ext.map(ToOwned::to_owned);
        let sub =
            |input: &Entity<InputState>, cx: &mut Context<Self>| {
                cx.subscribe_in(input, window, |this, field, event, window, cx| {
                    let Some(edit) = this.operations.edit.as_mut().filter(|edit| {
                        &edit.name == field || edit.extension.as_ref() == Some(field)
                    }) else {
                        return;
                    };
                    match event {
                        InputEvent::PressEnter { .. } => this.commit_inline_rename(window, cx),
                        InputEvent::Change => {
                            edit.checking = None;
                            edit.select_after = None;
                            edit.after = None;
                            if edit.error.take().is_some() {
                                cx.notify();
                            }
                        }
                        _ => {}
                    }
                })
            };
        let mut subscriptions = vec![sub(&name, cx)];
        if let Some(extension) = &extension {
            subscriptions.push(sub(extension, cx));
        }
        self.operations.edit = Some(InlineRename {
            pane,
            tab,
            path: entry.path,
            original_name: base,
            original_extension,
            name: name.clone(),
            extension,
            checking: None,
            select_after: None,
            after: None,
            error: None,
            _subscriptions: subscriptions,
        });
        self.operations.message = None;
        let view = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            if !view.upgrade().is_some_and(|view| {
                view.read(cx)
                    .operations
                    .inline_rename(pane, tab)
                    .is_some_and(|edit| edit.name == name)
            }) {
                return;
            }
            name.update(cx, |input, cx| input.focus(window, cx));
            window.on_next_frame(move |window, cx| {
                use gpui::Focusable;
                if name.read(cx).focus_handle(cx).is_focused(window) {
                    window.dispatch_action(Box::new(SelectInput), cx);
                }
            });
        });
        cx.notify();
    }

    pub fn cancel_inline_rename(&mut self, cx: &mut Context<Self>) {
        if self.operations.edit.take().is_some() {
            cx.notify();
        }
    }

    pub fn dismiss_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.operations.edit.take() {
            self.pane(edit.pane).list_focus.focus(window);
            cx.notify();
        }
    }

    // 离开编辑框必须等改名真正成功. 校验失败保留草稿, 修改输入或按 Esc 则丢弃后续动作.
    pub(crate) fn leave_rename_before(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        if !self.operations.rename_recognizes_click() {
            return false;
        }
        if window.has_active_dialog(cx) || self.privacy.active() {
            return true;
        }
        if let Some(edit) = self.operations.edit.as_mut() {
            edit.select_after = None;
            edit.after = Some(Box::new(after));
        }
        self.commit_rename_to(None, window, cx);
        true
    }

    fn complete_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.operations.edit.take() else {
            return;
        };
        if let Some(after) = edit.after {
            self.pane(edit.pane).list_focus.focus(window);
            // 先让现有任务把刷新请求交给原标签, 再在仍匹配的上下文中切换.
            let owner = cx.weak_entity();
            let (pane, tab) = (edit.pane, edit.tab);
            let root = self.pane(pane).tab().path().to_owned();
            window.defer(cx, move |w, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if !this.privacy.active()
                        && this.operations.edit.is_none()
                        && !w.has_active_dialog(cx)
                        && rename_context_matches(this.pane(pane).tab(), tab, &root)
                    {
                        after(this, w, cx);
                    }
                });
            });
            cx.notify();
            return;
        }
        let pane = match edit.select_after {
            Some(next) if next.select(self.panes[next.pane.index()].tab_mut()) => {
                self.activate_pane(next.pane, window, cx);
                next.pane
            }
            _ => edit.pane,
        };
        self.pane(pane).list_focus.focus(window);
        cx.notify();
    }

    pub fn check_inline_rename(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let tab = self.pane(pane).tab();
        if self.operations.edit.as_ref().is_some_and(|edit| {
            edit.pane == pane
                && (edit.tab != tab.id
                    // 监听器可能先于成功回调看到旧名称消失, 保留编辑任务的后续动作.
                    || !edit.executing(&self.operations) && !tab
                        .listing
                        .as_ref()
                        .is_some_and(|list| list.row_for(&edit.path).is_some()))
        }) {
            self.cancel_inline_rename(cx);
        }
    }

    fn inline_rename_failed(
        &mut self,
        editor: &Entity<InputState>,
        error: &OperationError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self
            .operations
            .edit
            .as_mut()
            .filter(|edit| &edit.name == editor)
        else {
            return;
        };
        edit.select_after = None;
        edit.after = None;
        edit.error = self
            .operations
            .message
            .as_ref()
            .map(|notice| (notice.id, brief_reason(error)));
        let pane = edit.pane;
        // 保留光标和扩展名焦点, 不从已打开的弹窗或其他输入框抢焦点
        if !window.has_active_dialog(cx)
            && (window.focused(cx).is_none() || self.pane(pane).list_focus.is_focused(window))
        {
            editor.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(crate) fn commit_inline_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = &mut self.operations.edit {
            edit.after = None;
        }
        self.commit_rename_to(None, window, cx);
    }

    pub(crate) fn commit_rename_to(
        &mut self,
        next: Option<RenameTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ready = self.operations.can_rename();
        let Some(edit) = &mut self.operations.edit else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        if next.is_some() {
            edit.after = None;
        }
        if edit.checking.is_some() || !ready {
            if next.is_some() {
                edit.select_after = next;
            }
            return;
        }
        edit.select_after = next;
        let value = edit.name.read(cx).value();
        let stem = edited_name(&edit.original_name, &value);
        let extension = edit
            .original_extension
            .as_ref()
            .zip(edit.extension.as_ref());
        let extension_value = extension.map(|(_, field)| field.read(cx).value());
        if stem == edit.original_name
            && extension
                .zip(extension_value.as_ref())
                .is_none_or(|((prior, _), text)| prior.to_string_lossy() == text.as_str())
        {
            self.complete_inline_rename(window, cx);
            return;
        }
        let suffix = extension
            .zip(extension_value.as_ref())
            .and_then(|((prior, _), text)| (!text.is_empty()).then(|| edited_name(prior, text)));
        let source = edit.path.clone();
        let editor = edit.name.clone();
        let platform = self.browser.platform.clone();
        let clean = self.rename_policy == RenamePolicy::RemoveUnsupported;
        if edit.error.take().is_some() {
            cx.notify();
        }
        let checked_source = source.clone();
        let task = cx.background_spawn(async move {
            let ops = platform.file_ops().ok_or_else(|| {
                OperationError::at(
                    xfm_core::tr("文件操作不可用"),
                    &checked_source,
                    io::ErrorKind::Unsupported.into(),
                )
            })?;
            preview_rename(ops, &checked_source, &stem, suffix.as_deref(), clean)
        });
        edit.checking = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                let Some(edit) = this
                    .operations
                    .edit
                    .as_mut()
                    .filter(|edit| edit.name == editor)
                else {
                    return;
                };
                edit.checking = None;
                if edit.name.read(cx).value() != value
                    || edit.extension.as_ref().map(|field| field.read(cx).value())
                        != extension_value
                {
                    return;
                }
                match result {
                    Ok(preview) if preview.cleaned => {
                        let name = preview.name;
                        let stamp = preview.source_stamp;
                        let label = name.to_string_lossy().into_owned();
                        let view = cx.weak_entity();
                        let placement = crate::operations::dialog_drag::DialogDrag::named(
                            "name-cleanup",
                            true,
                            cx,
                        );
                        window.open_dialog(cx, move |dialog, popup, _| {
                            let view = view.clone();
                            let source = source.clone();
                            let name = name.clone();
                            let editor = editor.clone();
                            placement
                                .place(
                                    dialog,
                                    popup,
                                    gpui::div()
                                        .id("name-cleanup-title")
                                        .child(xfm_core::tr("确认清理后的文件名")),
                                    gpui::px(460.),
                                    gpui::px(238.),
                                )
                                .confirm()
                                .button_props(
                                    DialogButtonProps::default()
                                        .ok_text(xfm_core::tr("重命名"))
                                        .cancel_text(xfm_core::tr("取消")),
                                )
                                .overlay_closable(false)
                                .child(
                                    div()
                                        .child(xfm_core::tr("将使用以下名称"))
                                        .child(div().child(label.clone())),
                                )
                                .on_ok(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if this
                                            .operations
                                            .edit
                                            .as_ref()
                                            .is_some_and(|edit| edit.name == editor)
                                        {
                                            this.start_rename(
                                                source.clone(),
                                                name.clone(),
                                                stamp,
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                    true
                                })
                        });
                    }
                    Ok(preview) => {
                        this.start_rename(source, preview.name, preview.source_stamp, window, cx)
                    }
                    Err(error) => {
                        this.show_file_error_details(brief_error(&error), error.to_string(), cx);
                        this.inline_rename_failed(&editor, &error, window, cx);
                    }
                }
            });
        }));
    }

    fn start_rename(
        &mut self,
        source: PathBuf,
        name: OsString,
        stamp: xfm_platform::FileStamp,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.operations.can_rename() || self.privacy.active() {
            self.show_file_error(xfm_core::tr("请等待当前文件操作结束").into(), cx);
            return;
        }
        if self.operations.running.is_some() {
            self.rename_during_copy(source, name, stamp, window, cx);
            return;
        }
        self.start_file_task(
            Operation::Rename {
                source,
                name,
                expected: Some(stamp),
            },
            xfm_core::tr("重命名").into(),
            window,
            cx,
        );
    }

    pub(crate) fn start_file_task(
        &mut self,
        operation: Operation,
        title: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        if matches!(operation, Operation::Portable(_)) {
            self.enqueue_transfer(operation, title, None, window, cx);
            return;
        }
        if matches!(operation, Operation::Copy { .. } | Operation::Move(_)) {
            self.enqueue_transfer(operation, title, None, window, cx);
            return;
        }
        self.run_file_task(operation, title, window, cx)
    }

    fn run_file_task(
        &mut self,
        operation: Operation,
        title: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.operations.running.is_some() || self.operations.batch_running {
            if matches!(operation, Operation::Rename { .. }) {
                self.show_file_error(xfm_core::tr("请等待当前文件操作结束").into(), cx);
            }
            return;
        }
        // 设备上传只刷新 WPD 页面, 没有可用于刷新本地目录的路径.
        let affected = operation.affected_directory().map(Path::to_path_buf);
        let platform = self.browser.platform.clone();
        let rename_editor = if matches!(operation, Operation::Rename { .. }) {
            self.operations.edit.as_ref().map(|edit| edit.name.clone())
        } else {
            None
        };
        let deleting = matches!(operation, Operation::Delete(_));
        let dissolving = matches!(operation, Operation::Dissolve(_));
        let recursive_delete =
            matches!(&operation,Operation::Delete(plan) if plan.recursive_delete());
        let recycling = matches!(&operation, Operation::Delete(plan) if plan.recycling());
        let creation_draft = match &operation {
            Operation::CreatePaths { plan, .. } => Some(CreationDraft {
                kind: plan.kind(),
                source: plan.source().to_owned(),
                targets: plan.targets(),
            }),
            _ => None,
        };
        let duplicate = matches!(operation, Operation::Copy { .. })
            && self.operations.queue.expected_sources().is_none();
        self.operations.new_folder = None;
        let (task, job) = FileTask::new(operation);
        if self
            .operations
            .queue
            .current
            .as_ref()
            .is_some_and(|t| t.verify_copy)
        {
            task.enable_copy_verification();
        }
        if duplicate {
            task.allow_same_directory_copy();
        }
        if let Some(ids) = self.operations.queue.expected_sources() {
            task.expect_sources(ids);
        }
        if let Some(stamps) = self.operations.queue.queued_sources() {
            task.expect_queued_sources(stamps);
        }
        task.watch_paths(self.marks.paths());
        let conflicts = task.conflicts();
        let id = self.operations.next_id;
        self.operations.next_id += 1;
        self.operations.message = None;
        self.operations.running = Some(Running {
            pane: self
                .operations
                .queue
                .current
                .as_ref()
                .map_or_else(|| self.notice_target(affected.as_deref()), |job| job.pane),
            began: std::time::Instant::now(),
            progress_window: None,
            id,
            task,
            title,
            affected,
            waiting: false,
            deferred_conflict: None,
            cancelling: false,
            deleting,
            recursive_delete,
            dissolving,
            recycling,
            replay: None,
            creation_draft,
            rename_editor,
        });
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(conflict) = conflicts.recv().await {
                if weak
                    .update_in(cx, |this, window, cx| {
                        if this
                            .operations
                            .running
                            .as_ref()
                            .is_some_and(|running| running.id == id)
                        {
                            this.show_conflict(conflict, window, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self::watch_file_progress(id, window, cx);
        let work = cx.background_spawn(async move {
            match platform.file_ops() {
                Some(ops) => job.run(ops),
                None => Err(OperationError::at(
                    xfm_core::tr("文件操作不可用"),
                    Path::new(""),
                    io::ErrorKind::Unsupported.into(),
                )),
            }
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.finish_file_task(result, window, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn watch_file_progress(id: u64, window: &Window, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(150)).await;
                if !weak
                    .update_in(cx, |this, _, cx| {
                        let running = this
                            .operations
                            .running
                            .as_ref()
                            .is_some_and(|running| running.id == id);
                        if running {
                            cx.notify();
                        }
                        running
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn resume_conflict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(conflict) = self
            .operations
            .running
            .as_mut()
            .and_then(|r| r.deferred_conflict.take())
        {
            self.show_conflict(conflict, window, cx);
        }
    }

    fn show_conflict(&mut self, conflict: Conflict, window: &mut Window, cx: &mut Context<Self>) {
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
        let repeat = cx.new(|_| false);
        let view = cx.weak_entity();
        let placement = crate::operations::dialog_drag::DialogDrag::named("conflict", true, cx);
        window.open_dialog(cx, move |dialog, popup, cx| {
            let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
            let dismiss = view.clone();
            let check = repeat.clone();
            let buttons = [
                (xfm_core::tr("覆盖文件"), Decision::Replace),
                (xfm_core::tr("合并目录"), Decision::Merge),
                (xfm_core::tr("跳过"), Decision::Skip),
                (xfm_core::tr("保留两者"), Decision::KeepBoth),
                (xfm_core::tr("取消任务"), Decision::Cancel),
            ]
            .into_iter()
            .enumerate()
            .filter(|(_, (_, decision))| {
                conflict.kind.allows(*decision)
                    && !(moving && matches!(decision, Decision::Replace | Decision::Merge))
            })
            .map(|(id, (label, decision))| {
                let view = view.clone();
                let repeat = repeat.clone();
                Button::new(("conflict-choice", id))
                    .label(label)
                    .small()
                    .on_click(move |_, window, cx| {
                        let repeat = *repeat.read(cx);
                        let answered = view
                            .update(cx, |this, cx| {
                                this.answer_conflict(Answer { decision, repeat }, cx)
                            })
                            .unwrap_or(false);
                        if answered {
                            window.close_dialog(cx);
                        }
                    })
            });
            placement
                .place(
                    dialog,
                    popup,
                    div().id("conflict-title").child(if moving {
                        xfm_core::tr("移动冲突")
                    } else {
                        xfm_core::tr("复制冲突")
                    }),
                    px(620.),
                    px(if cloud { 379. } else { 345. }),
                )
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
                        .child(conflict_item(xfm_core::tr("源项目"), &conflict.source, p))
                        .child(div().h(px(1.)).bg(p.border))
                        .child(conflict_item(xfm_core::tr("目标项目"), &conflict.target, p))
                        .when(cloud, |body| {
                            body.child(
                                div()
                                    .text_color(p.error)
                                    .child(xfm_core::tr("文件更改可能同步到其他设备")),
                            )
                        })
                        .when(!moving && conflict.kind.allows(Decision::Merge), |body| {
                            body.child(xfm_core::tr("合并目录时, 内部同名文件会按文件冲突规则处理"))
                        })
                        .child(
                            Checkbox::new("repeat-conflict")
                                .label(xfm_core::tr("应用于后续同类冲突"))
                                .checked(*repeat.read(cx))
                                .on_click(move |checked, _, cx| {
                                    check.update(cx, |value, cx| {
                                        *value = *checked;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(div().flex().gap(theme::GAP).children(buttons)),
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

    fn cancel_file_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(running) = &mut self.operations.running {
            running.task.cancel();
            running.cancelling = true;
            if std::mem::take(&mut running.waiting) {
                window.close_dialog(cx);
            }
            cx.notify();
        }
    }

    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.operations.saving_files() {
            self.shell_menu_feedback(xfm_core::tr("请等待当前文件操作结束"), cx);
            return false;
        }
        if self.confirm_bucket_exit(window, cx) {
            return false;
        }
        if self.protect_zip(true, window, cx, |ws, w, cx| {
            if ws.should_close(w, cx) {
                w.remove_window();
            }
        }) {
            return false;
        }
        if self.protect_settings_drafts(window, cx) {
            return false;
        }
        if self.privacy.active()
            && (self.privacy.busy()
                || self.has_active_console()
                || self.operations.batch_running
                || self.operations.running.is_some()
                || self.operations.queue.exit_state().is_some())
        {
            self.privacy.close_warning();
            cx.notify();
            return false;
        }
        if self.operations.batch_running {
            if let Some(h) = self.operations.batch {
                let _ = h.update(cx, |_, w, _| w.activate_window());
            }
            return false;
        }
        if let Some(state) = self.operations.queue.exit_state() {
            self.confirm_queue_exit(state, window, cx);
            return false;
        }
        if self.confirm_consoles(None, window, cx) {
            return false;
        }
        self.finish_close_request(window, cx)
    }

    fn finish_close_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.protect_tool_writes(cx) {
            return false;
        }
        if let Some(h) = self.operations.batch.take() {
            let _ = h.update(cx, |_, w, _| w.remove_window());
        }
        self.close_tools(cx);
        self.close_preview(cx);
        self.remember(window);
        if self.operations.running.is_none() {
            self.close_settings(cx);
            true
        } else {
            self.operations.close_after = true;
            self.cancel_file_task(window, cx);
            false
        }
    }

    fn finish_file_task(
        &mut self,
        result: Result<Report, OperationError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(running) = self.operations.running.take() else {
            return;
        };
        if result.is_err() {
            self.operations.new_folder = None;
        }
        let batch = running.task.take_undo();
        let committed = batch.committed;
        let warning = self
            .operations
            .history
            .record(running.title.clone(), batch, committed);
        self.update_marks(running.task.take_changes(), window, cx);
        if running.waiting {
            window.close_dialog(cx);
        }
        // 关窗请求发出时系统 I/O 可能仍在等待, 失败或留下恢复路径时保持窗口可操作
        if std::mem::take(&mut self.operations.close_after)
            && warning.is_none()
            && may_close_after_task(&result)
        {
            self.remember(window);
            self.close_settings(cx);
            window.remove_window();
            return;
        }
        let moving = self.operations.queue.moving();
        let progress = running.task.progress();
        let done = if running.dissolving {
            progress.completed_roots as u64
        } else {
            progress.processed_files
        };
        if result.is_ok()
            && running.rename_editor.as_ref().is_some_and(|editor| {
                self.operations
                    .edit
                    .as_ref()
                    .is_some_and(|edit| &edit.name == editor)
            })
        {
            self.complete_inline_rename(window, cx);
        }
        let completed = || {
            if running.creation_draft.is_some() {
                xfm_core::i18n::render(
                    "已处理 {done} 项, 已创建的项目会保留",
                    &[format!("{}", done)],
                )
            } else if running.dissolving {
                xfm_core::i18n::render(
                    "解散已完成 {done} 项, 已提交的操作会保留",
                    &[done.to_string()],
                )
            } else if moving {
                xfm_core::i18n::render(
                    "已处理 {done} 项, 已提交的移动会保留",
                    &[format!("{}", done)],
                )
            } else if running.recycling {
                xfm_core::i18n::render("已回收 {done} 项, 未自动转为永久删除", &[done.to_string()])
            } else if running.recursive_delete {
                xfm_core::i18n::render(
                    "已完成 {done} 个所选项, 未完成的文件夹可能已删除部分内容",
                    &[format!("{}", done)],
                )
            } else if running.deleting {
                xfm_core::i18n::render("已删除 {done} 项", &[done.to_string()])
            } else {
                xfm_core::i18n::render("已提交 {done} 个文件", &[format!("{}", done)])
            }
        };
        let excluded = self
            .operations
            .queue
            .current
            .as_ref()
            .map_or(0, |job| job.excluded);
        let notice = match &result {
            Ok(report) => {
                let mut text = if let Some(draft) = &running.creation_draft {
                    match draft.kind {
                        CreateKind::Folder => xfm_core::i18n::render(
                            "{}完成 | 新建 {} 个文件夹 | 已存在 {} 个",
                            &[
                                running.title.to_string(),
                                format!("{}", report.directories),
                                format!("{}", report.skipped),
                            ],
                        ),
                        CreateKind::File => xfm_core::i18n::render(
                            "{}完成 | 新建 {} 个文件 | 跳过已有文件 {} 个 | 新建 {} 个文件夹",
                            &[
                                running.title.to_string(),
                                format!("{}", report.files),
                                format!("{}", (draft.targets as u64).saturating_sub(report.files)),
                                format!("{}", report.directories),
                            ],
                        ),
                    }
                } else {
                    transfer_summary(&running.title, report, excluded)
                };
                if !report.retained_backups.is_empty() {
                    let summary = format!("{} | {text}", xfm_core::tr("已保留备份, 请查看详情"));
                    for backup in &report.retained_backups {
                        text.push_str(&xfm_core::i18n::render(
                            " | 原文件保留于 {}",
                            &[format!("{}", backup.display())],
                        ));
                    }
                    FileNotice::error(summary, text)
                } else if excluded > 0
                    || FileNotice::needs_review(report, running.creation_draft.as_ref())
                {
                    FileNotice::warning(text)
                } else {
                    FileNotice::finished(text)
                }
            }
            Err(error) if cancelled_cleanly(error) && self.operations.queue.current.is_some() => {
                let action = if moving {
                    xfm_core::tr("移动")
                } else {
                    xfm_core::tr("复制")
                };
                let mut text = xfm_core::i18n::render("{action}已取消", &[action.to_string()]);
                if done > 0 {
                    text.push_str(&format!(" | {}", completed()));
                    FileNotice::warning(text)
                } else {
                    FileNotice::finished(text)
                }
            }
            Err(error) if cancelled_cleanly(error) => FileNotice::warning(xfm_core::i18n::render(
                "{}已取消 | {}",
                &[running.title.to_string(), completed().to_string()],
            )),
            Err(error) => {
                let reason = brief_error(error);
                let title = &running.title;
                let mut summary = format!("{title} | {reason}");
                let details = if running.rename_editor.is_some() {
                    format!("{title} | {error}")
                } else {
                    let progress = completed();
                    // 部分删除与恢复风险放在长文件名之前, 防止窄窗口省略警告
                    if running.deleting
                        && (running.recursive_delete || running.recycling || done > 0)
                    {
                        summary = format!("{title} | {progress} | {reason}");
                    } else if done > 0 {
                        summary.push_str(&format!(" | {progress}"));
                    }
                    if running.deleting && error.recovery.is_none() {
                        delete_details(title, error, &progress)
                    } else {
                        xfm_core::i18n::render(
                            "{}未全部完成 | {error} | {}",
                            &[title.clone(), error.to_string(), progress],
                        )
                    }
                };
                if error.recovery.is_some() {
                    summary = format!("{} | {summary}", xfm_core::tr("需要恢复原文件, 请查看详情"));
                }
                FileNotice::error(summary, details)
            }
        };
        let notice = if result.is_err()
            && let (Some(draft), Some(parent)) = (&running.creation_draft, &running.affected)
        {
            notice.with_creation_retry(parent.clone(), draft.clone())
        } else {
            notice
        };
        let notice = notice.with_history_warning(warning);
        let pane = running.pane;
        let tab = self.pane(pane).tab();
        if result.is_ok()
            && !notice.failed
            && notice.review.is_none()
            && (self.operations.queue.current.is_none()
                || running.began.elapsed() < Duration::from_millis(350))
            && pane != PaneId::Results
            && !tab.virtual_location()
            && !tab.search.active()
            && !tab.search.instant_open()
            && tab.visible().is_some()
            && (self.dual_visible() || pane == self.active)
        {
            self.operations.transfer_tips[pane.index()] =
                Some((tab.id, std::time::Instant::now(), notice.text));
        } else if self.operations.queue.current.is_none()
            && (notice.failed || notice.review.is_some())
        {
            self.local_review(pane, notice, cx);
        } else {
            self.pane_feedback(pane, notice, cx);
        }
        if let (Err(error), Some(editor)) = (&result, &running.rename_editor) {
            self.inline_rename_failed(editor, error, window, cx);
        }
        if let Some(affected) = &running.affected {
            for id in [PaneId::Left, PaneId::Right, PaneId::Results] {
                let tab = self.panes[id.index()].tab_mut();
                if id == PaneId::Results && !tab.search.active() {
                    continue;
                }
                let source_changed =
                    moving && (tab.search.active() || self.operations.queue.moved_from(tab));
                if source_changed
                    || tab.path().starts_with(affected)
                    || (tab.tree_active() && tab.tree.expanded.contains(affected))
                    || (tab.search.recursive()
                        && (tab.search.scope == crate::search::Scope::Local
                            || affected.starts_with(tab.path())))
                {
                    if tab.navigation.pending().is_some() {
                        tab.watch_dirty = true;
                    } else {
                        self.request_directory(id, Intent::Refresh, window, cx);
                    }
                }
            }
        }
        self.finish_transfer(&running, &result, window, cx);
        cx.notify();
    }
}

fn shows_parent(tab: &crate::tab::DirectoryTab, path: &Path) -> bool {
    path.parent().is_some_and(|dir| {
        dir == tab.path() || (tab.tree_active() && tab.tree.expanded.contains(dir))
    })
}

fn transfer_sources(tab: &crate::tab::DirectoryTab, hit: Option<Entry>) -> Vec<PathBuf> {
    let mut sources = if let Some(hit) = hit.filter(|entry| !tab.selection.contains(&entry.path)) {
        vec![hit.path]
    } else {
        let tree = tab.tree_active() && tab.selection.len() > 1;
        tab.selection
            .paths()
            .filter(|path| !tree || transfer_root(&tab.selection, path) == *path)
            .map(Path::to_owned)
            .collect()
    };
    sources.sort_unstable();
    sources
}

fn make_input(
    value: &std::ffi::OsStr,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> gpui::Entity<InputState> {
    cx.new(|cx| {
        let mut input = InputState::new(window, cx).placeholder(placeholder);
        input.set_value(value.to_string_lossy().into_owned(), window, cx);
        input
    })
}

fn edited_name(prior: &std::ffi::OsStr, text: &str) -> OsString {
    if prior.to_string_lossy() == text {
        prior.to_owned()
    } else {
        text.into()
    }
}

pub(crate) fn operation_field(p: theme::Palette, label: &'static str, text: String) -> Div {
    div()
        .flex()
        .gap_2()
        .py_1()
        .child(
            div()
                .w(px(78.))
                .flex_none()
                .text_color(p.muted)
                .child(xfm_core::tr(label)),
        )
        .child(div().min_w_0().flex_1().child(text))
}

fn delete_fields(p: theme::Palette, directory: &Path, summary: &str, count: usize) -> Div {
    let suffix = if count > 4 { xfm_core::tr(" 等") } else { "" };
    div().pt_2().child(
        div()
            .id("delete-items")
            .max_h(px(146.))
            .overflow_y_scroll()
            .px_2()
            .py_1()
            .bg(p.alternate)
            .rounded_sm()
            .border_1()
            .border_color(p.border)
            .child(operation_field(p, "项目", format!("{summary}{suffix}")))
            .child(operation_field(p, "位置", directory.display().to_string())),
    )
}

fn conflict_item(label: &'static str, item: &ConflictItem, p: theme::Palette) -> Div {
    let size = item
        .bytes
        .map_or_else(|| xfm_core::tr("不适用").into(), format_size);
    let modified = item
        .modified
        .and_then(modified_text)
        .unwrap_or_else(|| xfm_core::tr("未知").into());
    let kind = match item.kind {
        ObjectKind::Directory => xfm_core::tr("目录"),
        ObjectKind::File => xfm_core::tr("文件"),
        ObjectKind::Link(_) => xfm_core::tr("符号链接"),
        ObjectKind::Unsupported => xfm_core::tr("特殊项目"),
    };
    let name = item
        .path
        .file_name()
        .unwrap_or(item.path.as_os_str())
        .to_string_lossy();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().text_color(p.accent).child(label))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(name.into_owned()),
                ),
        )
        .child(
            div()
                .text_color(p.muted)
                .child(item.path.display().to_string()),
        )
        .child(
            div()
                .flex()
                .gap_3()
                .child(kind)
                .child(size)
                .child(format!("{}  {modified}", xfm_core::tr("修改时间"))),
        )
}

#[cfg(any(windows, target_os = "macos"))]
impl Workspace {
    pub(crate) fn shell_menu_feedback(&mut self, text: &str, cx: &mut Context<Self>) {
        self.show_file_error(text.to_owned(), cx);
    }
}

impl Workspace {
    pub(crate) fn status_pane(&self, id: PaneId) -> Option<PaneId> {
        let tab = self.pane(id).tab();
        (id != PaneId::Results
            && !tab.virtual_location()
            && !tab.search.instant_open()
            && tab.analysis.is_none()
            && !(self.tools.visible && self.tools.maximized)
            && (self.dual_visible() || id == self.active))
            .then_some(id)
    }
}

fn progress_target(queued: bool, replay: bool, visible: Option<PaneId>) -> Option<PaneId> {
    if queued || replay { None } else { visible }
}

pub(crate) fn task_status(
    workspace: &Workspace,
    slot: Option<PaneId>,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let row = || {
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(theme::GAP)
            .text_color(workspace.palette.text)
            .text_size(theme::SMALL_TEXT)
    };
    #[cfg(windows)]
    if workspace.operations.running.is_none()
        && workspace
            .operations
            .reading_clipboard
            .is_some_and(|(t, pane)| {
                t.elapsed() >= Duration::from_millis(500) && workspace.status_pane(pane) == slot
            })
    {
        return Some(
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(xfm_core::tr("正在等待其他程序提供剪贴板数据...")),
                )
                .child(
                    div()
                        .ml(theme::GAP)
                        .cursor_pointer()
                        .text_color(workspace.palette.text)
                        .child(xfm_core::tr("取消"))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                v.operations
                                    .cancel_read
                                    .store(true, std::sync::atomic::Ordering::Release);
                                v.operations.reading_clipboard = None;
                                cx.notify();
                            }),
                        ),
                ),
        );
    }
    let running = workspace.operations.running.as_ref()?;
    if progress_target(
        workspace.operations.queue.current.is_some(),
        running.replay.is_some(),
        workspace.status_pane(running.pane),
    ) != slot
    {
        return None;
    }
    // 短任务保持统计稳定, 冲突和排队控制立即出现
    if running.began.elapsed() < Duration::from_millis(350)
        && !running.waiting
        && !running.cancelling
        && workspace.operations.queue.waiting.is_empty()
        && !workspace.operations.queue.expanded
    {
        return None;
    }
    let row = row();
    let task_id = running.id;
    let progress = running.task.progress();
    let unknown = || xfm_core::tr("未知").to_owned();
    if workspace.operations.queue.current.is_some() {
        return Some(workspace.transfer_status(row, running, progress, compact, cx));
    }
    #[cfg(windows)]
    let recycling = workspace.browser.platform.recycle_slow();
    #[cfg(not(windows))]
    let recycling = false;
    let state = if recycling {
        xfm_core::tr("正在等待 Windows 回收站响应, 请勿重复操作")
    } else if running.cancelling {
        xfm_core::tr("正在取消")
    } else if running.waiting {
        xfm_core::tr("等待处理冲突")
    } else if running.replay.is_none() && progress.total_bytes.is_some() {
        xfm_core::tr("正在复制")
    } else {
        xfm_core::tr("正在处理")
    };
    let bytes_per_second = progress
        .started
        .map(|start| start.elapsed().as_secs_f64())
        .filter(|&elapsed| elapsed > 0.1 && progress.processed_bytes > 0)
        .map(|elapsed| progress.processed_bytes as f64 / elapsed);
    let rate =
        bytes_per_second.map_or_else(unknown, |rate| format!("{}/s", format_size(rate as u64)));
    let eta = progress
        .total_bytes
        .zip(bytes_per_second)
        .map_or_else(unknown, |(total, rate)| {
            let seconds =
                (total.saturating_sub(progress.processed_bytes) as f64 / rate).ceil() as u64;
            xfm_core::i18n::render("{seconds} 秒", &[format!("{}", seconds)])
        });
    let name = progress.current.as_ref().map_or_else(String::new, |file| {
        format!(
            " | {}",
            file.file_name()
                .unwrap_or(file.as_os_str())
                .to_string_lossy()
        )
    });
    let summary = if let Some(replay) = &running.replay {
        if replay.renaming && progress.processed_files > 0 && !running.cancelling {
            // 批量换名含暂存和提交两轮, 失败时仍有可能回滚, 这里只显示实际步骤
            format!(
                "{} | {}",
                running.title,
                xfm_core::i18n::render(
                    "正在重命名 {} / {total}",
                    &[
                        progress.processed_files.to_string(),
                        progress.total_files.map_or_else(unknown, |n| n.to_string())
                    ],
                )
            )
        } else {
            xfm_core::i18n::render(
                "{} | {state}{name} | 项目 {}/{}",
                &[
                    running.title.clone(),
                    state.to_owned(),
                    name,
                    progress.completed_roots.to_string(),
                    replay.total.to_string(),
                ],
            )
        }
    } else if running.creation_draft.is_some() {
        xfm_core::i18n::render(
            "{} | {state}{name} | 项目 {}/{}",
            &[
                running.title.to_string(),
                state.to_string(),
                name.to_string(),
                format!("{}", progress.processed_files),
                progress
                    .total_files
                    .map_or_else(unknown, |n| n.to_string())
                    .to_string(),
            ],
        )
    } else if running.deleting {
        xfm_core::i18n::render(
            "{} | {state}{name} | 已完成所选项 {}/{}",
            &[
                running.title.to_string(),
                state.to_string(),
                name.to_string(),
                format!("{}", progress.processed_files),
                progress
                    .total_files
                    .map_or_else(unknown, |n| n.to_string())
                    .to_string(),
            ],
        )
    } else {
        xfm_core::i18n::render(
            "{} | {state}{name} | 文件 {}/{} | 字节 {}/{} | {rate} | 剩余 {eta}",
            &[
                running.title.to_string(),
                state.to_string(),
                name.to_string(),
                format!("{}", progress.processed_files),
                progress
                    .total_files
                    .map_or_else(unknown, |files| files.to_string())
                    .to_string(),
                format_size(progress.processed_bytes).to_string(),
                progress
                    .total_bytes
                    .map_or_else(unknown, format_size)
                    .to_string(),
                rate.to_string(),
                eta.to_string(),
            ],
        )
    };
    Some(
        row.child(
            div()
                .id("task-summary")
                .flex_1()
                .min_w_0()
                .truncate()
                .child(summary.clone())
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(summary.clone()).build(w, cx)
                }),
        )
        .child(
            Button::new("cancel-file-task")
                .ghost()
                .xsmall()
                .label(xfm_core::tr("取消"))
                .disabled(running.cancelling)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this
                        .operations
                        .running
                        .as_ref()
                        .is_some_and(|r| r.id == task_id)
                    {
                        this.cancel_file_task(window, cx);
                    }
                })),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_controls_have_one_visible_owner() {
        for pane in [PaneId::Left, PaneId::Right] {
            assert_eq!(progress_target(false, false, Some(pane)), Some(pane));
            assert_eq!(progress_target(true, false, Some(pane)), None);
            assert_eq!(progress_target(false, true, Some(pane)), None);
        }
        assert_eq!(progress_target(false, false, None), None);
    }

    fn rename_tab() -> crate::tab::DirectoryTab {
        let mut tab = crate::tab::DirectoryTab::new(7, "folder".into());
        let directory = xfm_core::Directory {
            entries: ["A", "B", "C"]
                .map(|name| Entry {
                    path: Path::new("folder").join(name),
                    name: name.into(),
                    extension: None,
                    kind: Kind::File,
                    hidden: false,
                    symlink: false,
                    size: None,
                    modified: None,
                    details: Default::default(),
                })
                .into(),
            skipped: 0,
        };
        let list = crate::tab::Listing::new(directory, tab.sort);
        tab.selection
            .select(list.paths(), 0, xfm_core::SelectionMode::Replace);
        tab.listing = Some(list);
        tab
    }

    #[test]
    fn cross_pane_transfer_needs_committed_lists_on_both_sides() {
        let stable = rename_tab();
        let mut other = rename_tab();
        assert!(transfer_ready(&stable, &other));
        let blocked = |tab: &crate::tab::DirectoryTab| {
            assert!(!transfer_ready(&stable, tab));
            assert!(!transfer_ready(tab, &stable));
        };
        other.preview = other.listing.clone().map(Into::into);
        blocked(&other);
        other.preview = None;
        other.navigation.begin(Intent::Open("new".into())).unwrap();
        assert_eq!(other.path(), Path::new("folder"));
        blocked(&other);
        other = rename_tab();
        other.listing = None;
        blocked(&other);
    }

    #[test]
    #[cfg(windows)]
    fn paste_only_targets_a_live_explicit_folder_or_tree_row() {
        let tab = rename_tab();
        let mut entry = tab.listing.as_ref().unwrap().entry(0).unwrap().clone();
        assert!(!paste_to_entry(false, None));
        assert!(!paste_to_entry(false, Some(&entry)));
        assert!(paste_to_entry(true, Some(&entry)));
        entry.kind = Kind::Directory;
        assert!(paste_to_entry(false, Some(&entry)));
        assert_eq!(
            transfer_directory(tab.path(), Some(&entry), true),
            Some(entry.path.as_path())
        );
        entry.symlink = true;
        assert!(transfer_directory(tab.path(), Some(&entry), true).is_none());
    }

    #[test]
    fn after_rename_click_tracks_path_through_refresh_and_sort() {
        let mut tab = rename_tab();
        let click = RenameTarget {
            pane: PaneId::Left,
            tab: tab.id,
            path: "folder/C".into(),
            mode: xfm_core::SelectionMode::Replace,
        };
        let mut list = tab.listing.take().unwrap();
        list.order = [2, 1, 0].into();
        tab.install(list, true);
        assert!(click.select(&mut tab));
        tab.install(rename_tab().listing.unwrap(), true);
        assert_eq!(tab.selection.single_path(), Some(click.path.as_path()));
        assert_eq!(tab.selection.cursor(), Some(click.path.as_path()));
    }

    #[test]
    fn successful_rename_can_leave_on_refresh_but_not_after_navigation_or_tab_replacement() {
        let mut tab = rename_tab();
        let root = tab.path().to_owned();
        assert!(rename_context_matches(&tab, tab.id, &root));
        assert!(!rename_context_matches(&tab, tab.id + 1, &root));
        tab.navigation.begin(Intent::Refresh).unwrap();
        assert!(rename_context_matches(&tab, tab.id, &root));
        tab.navigation
            .begin(Intent::Open("new-directory".into()))
            .unwrap();
        assert!(!rename_context_matches(&tab, tab.id, &root));
    }

    #[test]
    fn rename_click_never_selects_a_reused_row_or_another_tab() {
        let mut tab = rename_tab();
        let mut click = RenameTarget {
            pane: PaneId::Right,
            tab: tab.id + 1,
            path: "folder/C".into(),
            mode: xfm_core::SelectionMode::Toggle,
        };
        assert!(!click.select(&mut tab));
        click.tab = tab.id;
        tab.preview = tab.listing.clone().map(Into::into);
        assert!(!click.select(&mut tab));
        tab.preview = None;
        assert_eq!(tab.selection.single_path(), Some(Path::new("folder/A")));
        assert!(click.select(&mut tab));
        assert_eq!(tab.selection.len(), 2);
        click.path = "folder/missing".into();
        assert!(!click.select(&mut tab));
        assert_eq!(tab.selection.single_path(), None);
        assert_eq!(tab.selection.cursor(), Some(Path::new("folder/C")));
    }

    #[test]
    fn tree_transfers_skip_covered_items_but_deletion_needs_one_real_parent() {
        let paths = [
            "from/a",
            "from/a/b",
            "from/a/b/item",
            "from/ab",
            "from/c/name",
        ]
        .map(PathBuf::from);
        let mut selection = xfm_core::Selection::default();
        selection.add(paths.iter().map(PathBuf::as_path));
        assert_eq!(transfer_root(&selection, &paths[2]), paths[0]);
        let roots = paths
            .iter()
            .filter(|path| transfer_root(&selection, path) == **path)
            .collect::<Vec<_>>();
        assert_eq!(roots, [&paths[0], &paths[3], &paths[4]]);
        assert_eq!(common_parent(&paths[..2]), None);
        assert_eq!(common_parent(&paths[3..]), None);
        assert_eq!(
            common_parent(&[paths[2].clone(), "from/a/b/item2".into()]),
            Some(Path::new("from/a/b"))
        );
    }

    #[test]
    fn station_preflight_exclusions_are_distinct_from_skips() {
        let mut report = Report {
            files: 2,
            ..Default::default()
        };
        let text = transfer_summary("复制文件驿站", &report, 1);
        assert!(text.contains("部分完成 | 未入队 1 项 | 2 个文件"));
        assert!(!text.contains("跳过 0 项"));
        report.skipped = 1;
        assert!(transfer_summary("复制文件驿站", &report, 1).ends_with("跳过 1 项"));
        assert!(!transfer_summary("复制", &report, 0).contains("未入队"));
    }

    #[test]
    fn delayed_close_keeps_failures_and_recovery_paths_visible() {
        assert!(may_close_after_task(&Ok(Report::default())));
        let mut cancelled = Err(OperationError::cancelled(Path::new("a")));
        assert!(may_close_after_task(&cancelled));
        cancelled.as_mut().unwrap_err().recovery = Some("backup".into());
        assert!(!may_close_after_task(&cancelled));
        assert!(!may_close_after_task(&Err(OperationError::at(
            "无法读取源文件",
            Path::new("a"),
            io::ErrorKind::ConnectionReset.into()
        ))));
        assert!(!may_close_after_task(&Ok(Report {
            retained_backups: vec!["backup".into()],
            ..Default::default()
        })));
    }

    #[test]
    fn cancellation_with_recovery_path_requires_attention() {
        let mut error = OperationError::cancelled(Path::new("a"));
        assert!(cancelled_cleanly(&error));
        error.recovery = Some("backup".into());
        assert!(!cancelled_cleanly(&error));
        assert!(error.to_string().contains("backup"));
    }

    #[test]
    fn auto_dismiss_clean_deletion_but_keep_skips_and_backups() {
        let mut report = Report {
            directories: 1,
            ..Default::default()
        };
        assert!(!FileNotice::needs_review(&report, None));
        report.skipped = 1;
        assert!(FileNotice::needs_review(&report, None));
        report.skipped = 0;
        report.retained_backups.push("backup".into());
        assert!(FileNotice::needs_review(&report, None));
    }

    #[test]
    fn reused_parent_does_not_pin_successful_creation() {
        let draft = CreationDraft {
            kind: CreateKind::File,
            source: "src/a".into(),
            targets: 1,
        };
        let mut report = Report {
            files: 1,
            skipped: 1,
            ..Default::default()
        };
        assert!(!FileNotice::needs_review(&report, Some(&draft)));
        report.files = 0;
        assert!(FileNotice::needs_review(&report, Some(&draft)));
    }
}
