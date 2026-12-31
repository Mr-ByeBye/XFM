use super::*;
use std::collections::VecDeque;
use xfm_filesystem::MovePlan;
mod notification;
mod panel;
#[cfg(windows)]
mod staging;

const MAX_WAITING: usize = 64;

#[derive(Clone, Copy)]
enum Request {
    Move(Option<u32>),
    Auto(Option<bool>),
}

impl Request {
    fn prepare(
        self,
        ops: &dyn xfm_platform::FileOps,
        sources: Vec<PathBuf>,
        parent: PathBuf,
    ) -> Result<Operation, String> {
        if let Self::Auto(hint) = self {
            // 不把已经显示给用户的复制改成移动.显示移动后卷发生变化则停止.
            if hint == Some(false) || !MovePlan::same_volume_hint(ops, &sources, &parent) {
                if hint == Some(true) {
                    return Err(xfm_core::tr("目标卷已改变, 请重新操作").into());
                }
                return Ok(Operation::Copy { sources, parent });
            }
            return MovePlan::prepare(ops, sources, &parent)
                .and_then(MovePlan::local_only)
                .map(Operation::Move)
                .map_err(|e| e.to_string());
        }
        MovePlan::prepare(ops, sources, &parent)
            .map(Operation::Move)
            .map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
fn move_confirmed(local: bool, same_volume: bool, ask: bool, ask_external: bool) -> bool {
    if local {
        !ask
    } else {
        same_volume && !ask_external
    }
}

#[cfg(windows)]
fn move_notes(local: bool, same: bool, cross: usize, count: usize) -> Vec<&'static str> {
    let mut notes = Vec::new();
    if !local {
        notes.push("剪切来自其他窗口或应用, 请核对移动目标");
    }
    if cross > 0 {
        if cross < count {
            notes.push("部分项目跨盘, 以下说明仅适用于跨盘项目");
        }
        notes.push("跨盘会校验副本并尝试回收原件, 无法回收时保留两份");
        notes.push("跨盘目标继承所在目录权限, 不复制自定义 ACL");
    } else if !same {
        notes.push("无法确认是否同盘, 如需跨盘将校验副本并尝试回收原件");
    }
    notes
}

#[derive(Clone)]
pub(super) struct Transfer {
    pub(super) pane: PaneId,
    id: usize,
    pub verify_copy: bool,
    pub operation: Operation,
    pub title: String,
    sequence: Option<u32>,
    expected: Option<Vec<xfm_platform::FileId>>,
    // 普通复制排队时核对源, 与文件驿站对已收集项目的追踪分开.
    #[cfg(target_os = "macos")]
    _staging: Option<async_channel::Sender<()>>,
    queued_sources: Option<Vec<xfm_platform::FileStamp>>,
    pub excluded: usize,
}

#[derive(Default)]
pub(super) struct Queue {
    notice: notification::Batch,
    next_id: usize,
    pub expanded: bool,
    local_cut: Option<u32>,
    #[cfg(windows)]
    publish_epoch: u64,
    cut_paths: Vec<PathBuf>,
    pub waiting: VecDeque<Transfer>,
    pub current: Option<Transfer>,
    pub failed: Option<Transfer>,
    pub failure_collapsed: bool,
    pub failure_notice: Option<FileNotice>,
    pub insufficient_space: bool,
    pub paused: bool,
    pub preparing: bool,
    source_check: Option<std::sync::Arc<()>>,
    #[cfg(windows)]
    upload_slots: std::sync::Arc<()>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExitState {
    pub failed: usize,
    pub waiting: usize,
    pub preparing: usize,
    current: Option<usize>,
    last_id: usize,
}

impl Queue {
    pub(super) fn exit_state(&self) -> Option<ExitState> {
        (self.failed.is_some() || !self.waiting.is_empty() || self.preparing).then_some(ExitState {
            failed: usize::from(self.failed.is_some()),
            waiting: self.waiting.len(),
            preparing: usize::from(self.preparing),
            current: self.current.as_ref().map(|job| job.id),
            last_id: self.next_id,
        })
    }
    pub(super) fn queued_sources(&self) -> Option<Vec<xfm_platform::FileStamp>> {
        self.current.as_ref()?.queued_sources.clone()
    }

    pub(super) fn expected_sources(&self) -> Option<Vec<xfm_platform::FileId>> {
        self.current.as_ref()?.expected.clone()
    }
    pub(super) fn cut_matches(&self, sequence: Option<u32>, paths: &[PathBuf]) -> bool {
        sequence.is_some() && self.local_cut == sequence && self.cut_paths == paths
    }

    fn cancel_waiting(&mut self, id: usize) -> Option<Transfer> {
        // 使用任务 ID, 防止点击时队列刚好前进而取消下一项
        let index = self.waiting.iter().position(|job| job.id == id)?;
        self.waiting.remove(index)
    }
    pub(super) fn showing_failure(&self) -> bool {
        self.failed.is_some() && !self.failure_collapsed
    }
    fn fail(
        &mut self,
        mut job: Transfer,
        progress: &xfm_filesystem::Progress,
        notice: Option<FileNotice>,
    ) {
        self.failure_collapsed = false;
        match &mut job.operation {
            #[cfg(windows)]
            Operation::Portable(portable) => {
                portable.remaining(progress.completed_roots);
                if let Some(stamps) = &mut job.queued_sources {
                    stamps.drain(..progress.completed_roots.min(stamps.len()));
                }
            }
            Operation::Copy { sources, .. } => {
                let completed = progress.completed_roots.min(sources.len());
                sources.drain(..completed);
                if let Some(ids) = &mut job.expected {
                    ids.drain(..completed);
                }
                if let Some(stamps) = &mut job.queued_sources {
                    stamps.drain(..completed);
                }
            }
            Operation::Move(plan) => {
                // 前一轮可能跳过了部分剪切项, 重试成功也不清空它们
                if progress.processed_files > 0 {
                    job.sequence = None;
                }
                plan.remaining(progress.processed_files as usize);
            }
            _ => return,
        }
        self.failure_notice = notice;
        self.failed = Some(job);
    }
    pub(super) fn collapse_failure(&mut self) {
        if self.failed.is_some() {
            self.failure_collapsed = true;
            self.expanded = false;
        }
    }
    fn resolve_failure(&mut self, retry: bool) {
        self.failure_collapsed = false;
        self.failure_notice = None;
        if let Some(job) = self.failed.take()
            && retry
        {
            self.waiting.push_front(job)
        }
    }
    pub fn moving(&self) -> bool {
        matches!(
            self.current.as_ref().map(|job| &job.operation),
            Some(Operation::Move(_))
        )
    }
    pub fn moved_from(&self, tab: &crate::tab::DirectoryTab) -> bool {
        let Some(Transfer {
            operation: Operation::Move(plan),
            ..
        }) = &self.current
        else {
            return false;
        };
        plan.paths().any(|path| shows_parent(tab, path))
    }
}
impl Operations {
    pub(crate) fn collection_failed(&self) -> bool {
        self.queue
            .failed
            .as_ref()
            .is_some_and(|job| job.expected.is_some())
    }
    pub(crate) fn collecting(&self) -> bool {
        self.queue
            .current
            .iter()
            .chain(&self.queue.failed)
            .chain(&self.queue.waiting)
            .any(|t| t.expected.is_some())
    }
    pub(crate) fn can_transfer(&self) -> bool {
        !self.batch_running
            && self.edit.is_none()
            && !self.checking_delete
            && !self.close_after
            && !self.queue.preparing
            && self.queue.failed.is_none()
            && (self.running.is_none() || self.queue.current.is_some())
            && self.queue.waiting.len() < MAX_WAITING
    }
}

impl Workspace {
    #[cfg(target_os = "macos")]
    pub(super) fn set_mac_files(&mut self, paths: Vec<PathBuf>, cut: bool, cx: &mut Context<Self>) {
        if let Err(e) = self.browser.platform.mac_copy_files(&paths) {
            self.shell_menu_feedback(&e.to_string(), cx);
            return;
        }
        // Finder 只接收文件 URL. 移动意图仅在本窗口有效, 剪贴板变化后普通粘贴仍然复制
        let q = &mut self.operations.queue;
        q.local_cut = self
            .browser
            .platform
            .mac_clipboard_sequence()
            .filter(|_| cut);
        let count = paths.len();
        q.cut_paths = if q.local_cut.is_some() {
            paths
        } else {
            Vec::new()
        };
        if q.failed.is_none() {
            let text = if q.local_cut.is_some() {
                xfm_core::i18n::render(
                    "已剪切 {count} 项, 在本窗口粘贴可移动, Finder 中粘贴为复制",
                    &[format!("{}", count)],
                )
            } else {
                xfm_core::i18n::render("已将 {count} 项放入系统文件剪贴板", &[format!("{}", count)])
            };
            self.publish_file_notice(FileNotice::finished(text), cx);
        }
        cx.notify();
    }
    #[cfg(windows)]
    pub(super) fn set_windows_files(
        &mut self,
        pane: PaneId,
        paths: Vec<PathBuf>,
        cut: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let queue = &mut self.operations.queue;
        queue.publish_epoch = queue.publish_epoch.wrapping_add(1);
        let seq = self
            .browser
            .platform
            .clipboard_sequence()
            .filter(|s| *s != 0);
        self.publish_windows_files(paths, (pane, cut), seq, true, w, cx)
    }
    #[cfg(windows)]
    fn publish_windows_files(
        &mut self,
        paths: Vec<PathBuf>,
        (pane, cut): (PaneId, bool),
        sequence: Option<u32>,
        retry: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let result = crate::title_bar::native_handle(w)
            .ok_or_else(|| io::Error::other(xfm_core::tr("无法获取窗口")))
            .and_then(|h| {
                self.browser
                    .platform
                    .set_clipboard_files(h, &paths, cut, sequence)
            });
        match result {
            // 远程剪贴板同步期间可能暂时无法独占. 只允许尚未发布的最新请求重试一次.
            Err(e) if retry && sequence.is_some() && e.kind() == io::ErrorKind::WouldBlock => {
                let epoch = self.operations.queue.publish_epoch;
                let timer = cx.background_executor().timer(Duration::from_millis(65));
                cx.spawn_in(w, async move |weak, cx| {
                    timer.await;
                    let _ = weak.update_in(cx, move |v, w, cx| {
                        if v.operations.queue.publish_epoch == epoch
                            && !v.privacy.active()
                            && w.is_window_active()
                        {
                            v.publish_windows_files(paths, (pane, cut), sequence, false, w, cx)
                        }
                    });
                })
                .detach();
            }
            Ok(sequence) => {
                let queue = &mut self.operations.queue;
                queue.local_cut = (cut && sequence != 0).then_some(sequence);
                let count = paths.len();
                queue.cut_paths = if queue.local_cut.is_some() {
                    paths
                } else {
                    Vec::new()
                };
                if self.operations.queue.failed.is_none() {
                    let verb = if cut {
                        xfm_core::tr("剪切")
                    } else {
                        xfm_core::tr("复制")
                    };
                    self.pane_feedback(
                        pane,
                        FileNotice::finished(xfm_core::i18n::render(
                            "已{verb} {} 项到系统剪贴板",
                            &[verb.to_string(), count.to_string()],
                        )),
                        cx,
                    );
                }
            }
            Err(e) => self.shell_menu_feedback(
                &xfm_core::i18n::render("无法写入系统剪贴板: {e}", &[format!("{}", e)]),
                cx,
            ),
        }
        cx.notify();
    }
    pub(crate) fn confirm_move(
        &mut self,
        sources: Vec<PathBuf>,
        parent: PathBuf,
        sequence: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_transfer(sources, parent, Request::Move(sequence), window, cx);
    }

    pub(crate) fn auto_drop(
        &mut self,
        sources: Vec<PathBuf>,
        parent: PathBuf,
        hint: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_transfer(sources, parent, Request::Auto(hint), window, cx);
    }

    fn request_transfer(
        &mut self,
        sources: Vec<PathBuf>,
        parent: PathBuf,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.operations.can_transfer() {
            self.shell_menu_feedback(xfm_core::tr("请先处理当前文件任务"), cx);
            return;
        }
        let platform = self.browser.platform.clone();
        let target = self.notice_target(Some(&parent));
        let sequence = match request {
            Request::Move(sequence) => sequence,
            Request::Auto(_) => None,
        };
        let sources = if matches!(request, Request::Move(_)) {
            let remaining: Vec<_> = sources
                .into_iter()
                .filter(|p| p.parent() != Some(parent.as_path()))
                .collect();
            if remaining.is_empty() {
                self.shell_menu_feedback(xfm_core::tr("项目已在目标目录"), cx);
                return;
            }
            remaining
        } else {
            sources
        };
        let queue = &self.operations.queue;
        let local = sequence.is_none() || queue.cut_matches(sequence, &sources);
        self.operations.queue.preparing = true;
        let prepare = cx.background_spawn(async move {
            let ops = platform
                .file_ops()
                .ok_or_else(|| xfm_core::tr("文件操作不可用").to_string())?;
            request.prepare(ops, sources, parent)
        });
        cx.spawn_in(window, async move |weak, cx| {
            let prepared = prepare.await;
            let _ = weak.update_in(cx, move |this, w, cx| {
                this.operations.queue.preparing = false;
                cx.notify();
                let operation = match prepared {
                    Ok(operation) => operation,
                    Err(e) => {
                        this.shell_menu_feedback(&e, cx);
                        return;
                    }
                };
                if this.privacy.active()
                    || w.has_active_dialog(cx)
                    || !this.operations.can_transfer()
                {
                    this.shell_menu_feedback(xfm_core::tr("当前操作已改变, 请重新发起移动"), cx);
                    return;
                }
                let Operation::Move(plan) = operation else {
                    this.enqueue_to(target, operation, xfm_core::tr("复制").into(), None, w, cx);
                    return;
                };
                #[cfg(windows)]
                let same = plan.same_local_volume();
                #[cfg(windows)]
                let can_skip = local || (same && sequence.is_some_and(|v| v != 0));
                #[cfg(not(windows))]
                let can_skip = local;
                #[cfg(windows)]
                let direct = can_skip
                    && move_confirmed(
                        local,
                        same,
                        this.desktop.confirm_move,
                        this.desktop.confirm_external_same_volume,
                    );
                #[cfg(not(windows))]
                let direct = local && !this.desktop.confirm_move;
                #[cfg(windows)]
                if sequence.is_some_and(|v| {
                    v != 0 && this.browser.platform.clipboard_sequence() != Some(v)
                }) {
                    this.shell_menu_feedback(xfm_core::tr("剪贴板已改变, 请重新粘贴"), cx);
                    return;
                }
                #[cfg(target_os = "macos")]
                if sequence.is_some() && sequence != this.browser.platform.mac_clipboard_sequence()
                {
                    this.shell_menu_feedback(xfm_core::tr("剪贴板已改变, 请重新粘贴"), cx);
                    return;
                }
                if direct {
                    #[cfg(windows)]
                    let plan = if !local {
                        match plan.local_only() {
                            Ok(plan) => plan,
                            Err(e) => {
                                this.shell_menu_feedback(&e.to_string(), cx);
                                return;
                            }
                        }
                    } else {
                        plan
                    };
                    this.enqueue_to(
                        target,
                        Operation::Move(plan),
                        xfm_core::tr("移动").into(),
                        sequence,
                        w,
                        cx,
                    );
                    return;
                }
                let skip = cx.new(|_| false);
                let view = cx.weak_entity();
                let drag = dialog_drag::DialogDrag::named("move", true, cx);
                let plan = std::rc::Rc::new(plan);
                let count = plan.paths().len();
                let rows = count.min(5) as f32;
                #[cfg(windows)]
                let notes = move_notes(local, same, plan.cross_volume_count(), count);
                #[cfg(not(windows))]
                let notes = [
                    "跨盘会校验副本并尝试回收原件, 无法回收时保留两份",
                    "跨卷尝试保留扩展属性和 ACL, 文件所有者可能变化",
                ];
                let height =
                    168. + (rows + notes.len() as f32) * 22. + if can_skip { 26. } else { 0. };
                w.open_dialog(cx, move |dialog, w, cx| {
                    let skip = skip.clone();
                    let check = skip.clone();
                    let view = view.clone();
                    let plan = plan.clone();
                    let items = plan.clone();
                    let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
                    let header = div().id("move-title").child(xfm_core::i18n::render(
                        "确认移动 {count} 项",
                        &[format!("{}", count)],
                    ));
                    let list = gpui::uniform_list("move-items", count, move |range, _, _| {
                        range
                            .filter_map(|i| {
                                let source = items.source(i)?;
                                Some(
                                    div()
                                        .h(px(22.))
                                        .w_full()
                                        .px_2()
                                        .when(i % 2 == 0, |d| d.bg(p.alternate))
                                        .truncate()
                                        .child(
                                            xfm_filesystem::operation_display_path(source)
                                                .into_owned(),
                                        ),
                                )
                            })
                            .collect()
                    })
                    .h(px(rows * 22.))
                    .w_full();
                    drag.place(dialog, w, header, px(560.), px(height))
                        .confirm()
                        .child(operation_field(
                            p,
                            "目标",
                            xfm_filesystem::operation_display_path(&plan.parent).into_owned(),
                        ))
                        .child(
                            div()
                                .my_2()
                                .rounded_sm()
                                .border_1()
                                .border_color(p.border)
                                .child(list),
                        )
                        .children(
                            notes
                                .iter()
                                .map(|&note| div().text_color(p.muted).child(xfm_core::tr(note))),
                        )
                        .when(can_skip, |d| {
                            d.child(
                                Checkbox::new("skip-move-confirm")
                                    .label(xfm_core::tr(if local {
                                        "以后直接移动, 同名冲突仍提示"
                                    } else {
                                        "以后外部剪切到本机同盘时不再确认"
                                    }))
                                    .checked(*skip.read(cx))
                                    .on_click(move |checked, _, cx| {
                                        check.update(cx, |flag, cx| {
                                            *flag = *checked;
                                            cx.notify();
                                        })
                                    }),
                            )
                        })
                        .button_props(
                            DialogButtonProps::default()
                                .ok_text(xfm_core::tr("移动"))
                                .cancel_text(xfm_core::tr("取消")),
                        )
                        .on_ok(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                #[cfg(windows)]
                                if sequence.is_some_and(|v| {
                                    v != 0 && this.browser.platform.clipboard_sequence() != Some(v)
                                }) {
                                    this.shell_menu_feedback(
                                        xfm_core::tr("剪贴板已改变, 请重新粘贴"),
                                        cx,
                                    );
                                    return;
                                }
                                #[cfg(target_os = "macos")]
                                if sequence.is_some()
                                    && sequence != this.browser.platform.mac_clipboard_sequence()
                                {
                                    this.shell_menu_feedback(
                                        xfm_core::tr("剪贴板已改变, 请重新粘贴"),
                                        cx,
                                    );
                                    return;
                                }
                                if can_skip && *skip.read(cx) {
                                    if local {
                                        this.desktop.confirm_move = false;
                                    } else {
                                        #[cfg(windows)]
                                        {
                                            this.desktop.confirm_external_same_volume = false;
                                        }
                                    }
                                    this.remember(w);
                                }
                                this.enqueue_to(
                                    target,
                                    Operation::Move((*plan).clone()),
                                    xfm_core::tr("移动").into(),
                                    sequence,
                                    w,
                                    cx,
                                );
                            });
                            true
                        })
                });
            });
        })
        .detach();
    }
    pub(crate) fn enqueue_transfer(
        &mut self,
        operation: Operation,
        title: String,
        sequence: Option<u32>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_to(
            self.notice_target(operation.affected_directory()),
            operation,
            title,
            sequence,
            w,
            cx,
        )
    }
    pub(super) fn enqueue_to(
        &mut self,
        pane: PaneId,
        operation: Operation,
        title: String,
        sequence: Option<u32>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.queue_transfer(
            Transfer {
                pane,
                id: 0,
                verify_copy: self.desktop.verify_copy
                    && matches!(operation, Operation::Copy { .. }),
                operation,
                title,
                sequence,
                expected: None,
                #[cfg(target_os = "macos")]
                _staging: None,
                queued_sources: None,
                excluded: 0,
            },
            w,
            cx,
        );
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn enqueue_staged(
        &mut self,
        files: xfm_filesystem::promises::Staged,
        parent: PathBuf,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        // 仅在队列结束后由后台释放原件, 队列暂停和重试时仍保留临时文件
        let (release, wait) = async_channel::bounded(1);
        let sources = files.paths.clone();
        cx.background_spawn(async move {
            let _ = wait.recv().await;
            drop(files);
        })
        .detach();
        self.queue_transfer(
            Transfer {
                pane: self.notice_target(Some(&parent)),
                id: 0,
                verify_copy: self.desktop.verify_copy,
                operation: Operation::Copy { sources, parent },
                title: xfm_core::tr("复制").into(),
                sequence: None,
                expected: None,
                queued_sources: None,
                excluded: 0,
                _staging: Some(release),
            },
            w,
            cx,
        )
    }
    pub(crate) fn enqueue_collection(
        &mut self,
        sources: Vec<PathBuf>,
        parent: PathBuf,
        ids: Vec<xfm_platform::FileId>,
        excluded: usize,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.queue_transfer(
            Transfer {
                pane: self.notice_target(Some(&parent)),
                id: 0,
                verify_copy: self.desktop.verify_copy,
                operation: Operation::Copy { sources, parent },
                title: xfm_core::tr("复制文件驿站").into(),
                sequence: None,
                expected: Some(ids),
                #[cfg(target_os = "macos")]
                _staging: None,
                queued_sources: None,
                excluded,
            },
            w,
            cx,
        );
    }
    pub(super) fn confirm_queue_exit(
        &mut self,
        state: ExitState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.activate(true);
        window.activate_window();
        if window.has_active_dialog(cx) {
            return;
        }
        let owner = cx.weak_entity();
        let terminal = self.has_active_console();
        let counts = xfm_core::i18n::render(
            "传输队列中失败 {} 项, 等待 {} 项, 准备中 {} 项",
            &[
                state.failed.to_string(),
                state.waiting.to_string(),
                state.preparing.to_string(),
            ],
        );
        let placement = dialog_drag::DialogDrag::named("quit-queue", true, cx);
        window.open_dialog(cx, move |dialog, popup, _| {
            let owner = owner.clone();
            placement
                .place(
                    dialog,
                    popup,
                    div().id("quit-queue-title").child(xfm_core::tr("退出 XFM")),
                    px(470.),
                    px(if terminal { 285. } else { 240. }),
                )
                .alert()
                .button_props(DialogButtonProps::default().ok_text(xfm_core::tr("返回")))
                .child(counts.clone())
                .child(xfm_core::tr(
                    "退出将取消当前传输并放弃队列, 下次启动不会续传",
                ))
                .when(terminal, |d| {
                    d.child(xfm_core::tr(
                        "将结束所有终端会话及其中运行的任务, 未保存的内容可能丢失",
                    ))
                })
                .child(
                    Button::new("discard-transfer-queue")
                        .small()
                        .label(xfm_core::tr("放弃队列并退出"))
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = owner.update(cx, |this, cx| {
                                if this.privacy.active()
                                    || this.operations.queue.exit_state() != Some(state)
                                    || this.operations.batch_running
                                    || this.has_active_console() != terminal
                                {
                                    this.shell_menu_feedback(
                                        xfm_core::tr("任务状态已改变, 请重新确认退出"),
                                        cx,
                                    );
                                    return;
                                }
                                if this.finish_close_request(w, cx) {
                                    w.remove_window();
                                }
                            });
                        }),
                )
        });
    }

    fn queue_transfer(&mut self, mut job: Transfer, w: &Window, cx: &mut Context<Self>) {
        if !self.operations.can_transfer() {
            self.shell_menu_feedback(
                xfm_core::tr("无法加入队列, 请先处理当前任务或等待队列空位"),
                cx,
            );
            return;
        }
        let sources = match &job.operation {
            Operation::Copy { sources, .. } if self.operations.running.is_some() => {
                Some(sources.clone())
            }
            #[cfg(windows)]
            Operation::Portable(
                xfm_filesystem::PortableCopy::Upload { sources, .. }
                | xfm_filesystem::PortableCopy::Manage {
                    action: xfm_filesystem::DeviceAction::Push { sources, .. },
                    ..
                },
            ) => Some(sources.clone()),
            _ => None,
        };
        if let Some(sources) = sources
            && job.expected.is_none()
            && job.queued_sources.is_none()
        {
            // 在后台取得所有根项目快照后才允许入队. 窗口关闭时停止继续检查.
            let platform = self.browser.platform.clone();
            let keep_alive = std::sync::Arc::new(());
            let cancel = std::sync::Arc::downgrade(&keep_alive);
            self.operations.queue.preparing = true;
            self.operations.queue.source_check = Some(keep_alive);
            cx.notify();
            let prepare = cx.background_spawn(async move {
                let ops = platform
                    .file_ops()
                    .ok_or_else(|| xfm_core::tr("文件操作不可用").to_string())?;
                {
                    job.queued_sources = Some(
                        xfm_filesystem::queued_copy_sources(ops, &sources, || {
                            cancel.strong_count() == 0
                        })
                        .map_err(|err| err.to_string())?,
                    );
                }
                Ok::<_, String>(job)
            });
            cx.spawn_in(w, async move |weak, cx| {
                let prepared = prepare.await;

                let _ = weak.update_in(cx, move |this, w, cx| {
                    this.operations.queue.source_check = None;
                    this.operations.queue.preparing = false;
                    cx.notify();
                    match prepared {
                        Ok(job) if !this.privacy.active() && !w.has_active_dialog(cx) => {
                            this.queue_transfer(job, w, cx)
                        }
                        Ok(_) => this.shell_menu_feedback(
                            xfm_core::tr("当前操作已改变, 请重新发起复制"),
                            cx,
                        ),
                        Err(err) => this.shell_menu_feedback(&err, cx),
                    }
                });
            })
            .detach();
            return;
        }
        let q = &mut self.operations.queue;
        q.next_id = q.next_id.wrapping_add(1);
        job.id = q.next_id;
        q.waiting.push_back(job);
        self.next_transfer(w, cx);
        cx.notify();
    }
    pub(super) fn next_transfer(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.operations.running.is_some()
            || self.operations.batch_running
            || self.operations.queue.failed.is_some()
            || self.operations.close_after
        {
            return;
        }
        if let Some(job) = self.operations.queue.waiting.pop_front() {
            self.operations.queue.current = Some(job.clone());
            self.run_file_task(job.operation, job.title, w, cx);
        } else {
            self.operations.queue.expanded = false;
        }
    }
    pub(super) fn finish_transfer(
        &mut self,
        running: &Running,
        result: &Result<Report, OperationError>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let queue = &mut self.operations.queue;
        queue.paused = false;
        let Some(job) = queue.current.take() else {
            return;
        };
        self.notify_background_transfer(&job, running, result, w, cx);
        #[cfg(windows)]
        if let Operation::Portable(portable) = &job.operation {
            self.after_device_job(portable, result.is_ok(), job.sequence, cx);
        }
        let queue = &mut self.operations.queue;
        let progress = running.task.progress();
        if job.expected.is_some()
            && let Operation::Copy { sources, .. } = &job.operation
        {
            self.collection.finish(
                sources,
                progress.completed_roots,
                &running.task.take_skipped_roots(),
                result.as_ref().is_err_and(|e| !cancelled_cleanly(e)),
            );
        }
        queue.insufficient_space = result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::StorageFull);
        if result.as_ref().is_err_and(|e| !cancelled_cleanly(e)) {
            if self.operations.message.is_none() {
                self.show_file_error(
                    xfm_core::i18n::render("{}失败, 请处理队列", std::slice::from_ref(&job.title)),
                    cx,
                );
            }
            // 设备内容可能已变动, 删除和移动必须重新选择并确认.
            #[cfg(windows)]
            if matches!(&job.operation, Operation::Portable(xfm_filesystem::PortableCopy::Manage { action, .. }) if action.moving() || matches!(action, xfm_filesystem::DeviceAction::Delete{..}))
            {
                self.next_transfer(w, cx);
                return;
            }
            self.operations
                .queue
                .fail(job, &progress, self.operations.message.take());
        } else if result.as_ref().is_ok_and(|report| report.skipped == 0)
            && let Some(sequence) = job.sequence
        {
            if queue.local_cut == Some(sequence) {
                queue.local_cut = None;
                queue.cut_paths.clear();
            }
            #[cfg(windows)]
            if !matches!(
                job.operation,
                Operation::Portable(xfm_filesystem::PortableCopy::Manage {
                    action: xfm_filesystem::DeviceAction::Pull { .. }
                        | xfm_filesystem::DeviceAction::Between { .. },
                    ..
                })
            ) && let Some(hwnd) = crate::title_bar::native_handle(w)
                && let Err(e) = self.browser.platform.clear_clipboard_cut(hwnd, sequence)
            {
                self.show_file_error(
                    xfm_core::i18n::render("移动完成, 剪贴板清理失败: {e}", &[format!("{}", e)]),
                    cx,
                );
            }
        }
        self.next_transfer(w, cx);
    }

    pub(super) fn change_destination(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.operations.queue.failed.as_ref() else {
            return;
        };
        let id = job.id;
        let operation = job.operation.clone();
        let platform = self.browser.platform.clone();
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(xfm_core::tr("选择新的目标文件夹").into()),
        });
        let background = cx.background_executor().clone();
        cx.spawn_in(w, async move |weak, cx| {
            let result = match prompt.await {
                Ok(Ok(Some(paths))) => {
                    let Some(dest) = paths.into_iter().next() else {
                        return;
                    };
                    background
                        .spawn(async move {
                            match operation {
                                Operation::Copy { sources, .. } => Ok(Operation::Copy {
                                    sources,
                                    parent: dest,
                                }),
                                #[cfg(windows)]
                                Operation::Portable(xfm_filesystem::PortableCopy::Download {
                                    device,
                                    items,
                                    ..
                                }) => Ok(Operation::Portable(
                                    xfm_filesystem::PortableCopy::Download {
                                        device,
                                        items,
                                        parent: dest,
                                    },
                                )),
                                #[cfg(windows)]
                                Operation::Portable(xfm_filesystem::PortableCopy::Virtual {
                                    batch,
                                    ..
                                }) => {
                                    Ok(Operation::Portable(xfm_filesystem::PortableCopy::Virtual {
                                        batch,
                                        parent: dest,
                                    }))
                                }
                                Operation::Move(plan) => platform
                                    .file_ops()
                                    .ok_or_else(|| xfm_core::tr("文件操作不可用").to_string())
                                    .and_then(|ops| {
                                        plan.retarget(ops, &dest)
                                            .map(Operation::Move)
                                            .map_err(|e| e.to_string())
                                    }),
                                _ => Err(xfm_core::tr("此任务不能更换目标").to_string()),
                            }
                        })
                        .await
                }
                Ok(Ok(None)) => return,
                _ => Err(xfm_core::tr("无法选择目标文件夹").into()),
            };
            let _ = weak.update_in(cx, |this, w, cx| {
                if this.privacy.active() {
                    return;
                }
                let Some(job) = this
                    .operations
                    .queue
                    .failed
                    .as_mut()
                    .filter(|job| job.id == id)
                else {
                    return;
                };
                match result {
                    Ok(op) => {
                        job.title = if job.expected.is_some() {
                            xfm_core::tr("复制文件驿站").into()
                        } else if matches!(op, Operation::Move(_)) {
                            xfm_core::tr("移动").into()
                        } else {
                            xfm_core::tr("复制").into()
                        };
                        job.operation = op;
                        this.advance_queue(true, w, cx);
                    }
                    Err(e) => {
                        this.show_file_error(e, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn advance_queue(&mut self, retry: bool, w: &Window, cx: &mut Context<Self>) {
        self.operations.queue.resolve_failure(retry);
        self.operations.message = None;
        self.next_transfer(w, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn external_move_opt_out_is_local_only_and_does_not_hide_cross_volume_notes() {
        assert!(move_notes(true, true, 0, 1).is_empty());
        assert_eq!(move_notes(false, true, 0, 1).len(), 1);
        assert_eq!(move_notes(false, false, 1, 1).len(), 3);
        assert_eq!(move_notes(false, false, 1, 2).len(), 4);
        assert!(move_confirmed(true, true, false, true));
        assert!(!move_confirmed(true, true, true, false));
        assert!(move_confirmed(false, true, true, false));
        assert!(!move_confirmed(false, true, false, true));
        assert!(!move_confirmed(false, false, false, false));
    }
    #[test]
    fn ordinary_copy_allows_an_independent_rename() {
        let mut ops = Operations::default();
        let operation = Operation::Copy {
            sources: vec!["source/folder".into()],
            parent: "out".into(),
        };
        let (task, _job) = FileTask::new(operation.clone());
        ops.running = Some(Running {
            pane: PaneId::Left,
            began: std::time::Instant::now(),
            id: 1,
            title: String::new(),
            task,
            progress_window: None,
            affected: Some("out".into()),
            waiting: false,
            deferred_conflict: None,
            cancelling: false,
            deleting: false,
            recursive_delete: false,
            dissolving: false,
            recycling: false,
            replay: None,
            creation_draft: None,
            rename_editor: None,
        });
        assert!(!ops.can_rename());
        ops.queue.current = Some(Transfer {
            pane: PaneId::Left,
            id: 1,
            verify_copy: false,
            title: String::new(),
            operation,
            sequence: None,
            expected: None,
            #[cfg(target_os = "macos")]
            _staging: None,
            queued_sources: None,
            excluded: 0,
        });
        assert!(
            ops.can_rename(),
            "a running copy must not lock unrelated files"
        );
        assert!(!ops.can_drag());
        ops.batch_running = true;
        assert!(!ops.can_rename());
    }

    #[test]
    fn cut_requires_unchanged_clipboard_and_exact_paths() {
        let q = Queue {
            local_cut: Some(17),
            cut_paths: vec!["/A".into()],
            ..Default::default()
        };
        assert!(q.cut_matches(Some(17), &["/A".into()]));
        assert!(!q.cut_matches(Some(18), &["/A".into()]));
        assert!(!q.cut_matches(Some(17), &["/B".into()]));
        assert!(!q.cut_matches(None, &["/A".into()]));
    }
    #[test]
    fn queue_exit_warns_during_preparation_and_while_waiting() {
        let mut queue = Queue::default();
        assert_eq!(queue.exit_state(), None);
        queue.preparing = true;
        let state = queue.exit_state().unwrap();
        assert_eq!((state.failed, state.waiting, state.preparing), (0, 0, 1));
    }
    #[test]
    fn cancellation_targets_only_the_requested_waiting_job() {
        let mut q = Queue::default();
        for id in 1..=3 {
            q.waiting.push_back(Transfer {
                pane: PaneId::Left,
                id,
                verify_copy: false,
                title: id.to_string(),
                operation: Operation::Copy {
                    sources: vec![],
                    parent: "out".into(),
                },
                sequence: None,
                expected: None,
                #[cfg(target_os = "macos")]
                _staging: None,
                queued_sources: None,
                excluded: 0,
            });
        }
        q.current = q.waiting.pop_front();
        let _ = q.cancel_waiting(1);
        let _ = q.cancel_waiting(2);
        assert_eq!(q.current.as_ref().unwrap().id, 1);
        assert_eq!(q.waiting.len(), 1);
        assert_eq!(q.waiting.front().unwrap().id, 3);
    }
    #[test]
    fn ordinary_retry_keeps_unfinished_stamps_without_linking_the_station() {
        let stamp = |id| xfm_platform::FileStamp {
            id: xfm_platform::FileId(0, id),
            kind: ObjectKind::File,
            bytes: 0,
            modified: None,
            changed: 0,
            attributes: 0,
        };
        let job = Transfer {
            pane: PaneId::Left,
            id: 1,
            verify_copy: true,
            title: "copy".into(),
            operation: Operation::Copy {
                sources: vec!["a".into(), "b".into()],
                parent: "out".into(),
            },
            sequence: None,
            excluded: 0,
            expected: None,
            #[cfg(target_os = "macos")]
            _staging: None,
            queued_sources: Some(vec![stamp(1), stamp(2)]),
        };
        let mut q = Queue::default();
        q.fail(
            job,
            &xfm_filesystem::Progress {
                completed_roots: 1,
                ..Default::default()
            },
            None,
        );
        q.resolve_failure(true);
        assert_eq!(q.exit_state().unwrap().waiting, 1);
        q.current = q.waiting.pop_front();
        assert_eq!(q.exit_state(), None);
        assert_eq!(q.queued_sources(), Some(vec![stamp(2)]));
        assert!(q.current.as_ref().unwrap().verify_copy);
        assert_eq!(q.expected_sources(), None);
    }

    #[test]
    fn retry_precedes_waiting_jobs_and_skips_completed_roots() {
        let copy = |title: &str| Transfer {
            pane: PaneId::Left,
            id: 1,
            verify_copy: false,
            title: title.into(),
            operation: Operation::Copy {
                sources: vec!["a".into(), "b".into()],
                parent: "out".into(),
            },
            sequence: None,
            excluded: 1,
            expected: Some(vec![xfm_platform::FileId(0, 1), xfm_platform::FileId(0, 2)]),
            #[cfg(target_os = "macos")]
            _staging: None,
            queued_sources: None,
        };
        let mut q = Queue::default();
        q.waiting.push_back(copy("next"));
        q.fail(
            copy("retry"),
            &xfm_filesystem::Progress {
                completed_roots: 1,
                ..Default::default()
            },
            Some(FileNotice::error("文件被占用".into(), "原始错误".into())),
        );
        let mut operations = Operations {
            queue: q,
            ..Default::default()
        };
        operations.queue.expanded = true;
        let id = operations.notice().unwrap().id;
        assert!(operations.dismiss_notice(id, None));
        let q = &operations.queue;
        assert!(q.failure_collapsed && !q.expanded);
        let exit = q.exit_state().unwrap();
        assert_eq!((exit.failed, exit.waiting, exit.preparing), (1, 1, 0));
        assert_eq!(q.failed.as_ref().unwrap().title, "retry");
        assert_eq!(q.waiting.front().unwrap().title, "next");
        assert!(!q.showing_failure());
        operations.record_notice(FileNotice::warning("请等待文件驿站复制结束".into()));
        assert_eq!(
            operations.notice().unwrap().text.as_ref(),
            "请等待文件驿站复制结束"
        );
        operations.queue.failure_collapsed = false;
        assert_eq!(operations.notice().unwrap().text.as_ref(), "文件被占用");
        let mut q = operations.queue;
        q.resolve_failure(true);
        assert!(q.failure_notice.is_none());
        assert!(!q.failure_collapsed);
        let job = q.waiting.pop_front().unwrap();
        assert_eq!(job.title, "retry");
        assert_eq!(job.excluded, 1);
        assert_eq!(
            job.expected.as_deref(),
            Some([xfm_platform::FileId(0, 2)].as_slice())
        );
        assert!(
            matches!(job.operation,Operation::Copy{ref sources,..} if sources==&[PathBuf::from("b")])
        );
        q.fail(job, &Default::default(), None);
        q.resolve_failure(false);
        assert_eq!(q.waiting.pop_front().unwrap().title, "next");
        assert!(q.waiting.is_empty() && q.failed.is_none());
    }
}
