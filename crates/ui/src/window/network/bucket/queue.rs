use super::*;
use gpui_component::{WindowExt, dialog::DialogButtonProps};
use object::{
    Change,
    batch::{Kind, Meter, Plan, SftpUploadCheck},
};
use std::time::Instant;

fn operation_failure(kind: Kind, e: &io::Error) -> &'static str {
    if kind == Kind::Upload && e.kind() == io::ErrorKind::PermissionDenied {
        tr("上传权限不足, 请检查目标目录的写入权限")
    } else {
        failure(e)
    }
}
fn label(kind: Kind) -> &'static str {
    tr(match kind {
        Kind::Upload => "上传",
        Kind::Duplicate => "复制",
        Kind::Download => "下载",
        Kind::Delete => "删除远端文件",
        Kind::Rename => "重命名",
        Kind::Folder => "新建文件夹",
        Kind::Cleanup => "删除已复制的源对象",
    })
}
struct Download {
    connection: Connection,
    prefix: String,
    items: Vec<Object>,
    directory: PathBuf,
}
#[derive(Clone, Copy)]
pub(super) enum Activity {
    Count,
    Modes,
    Transfer(Kind),
    Managed {
        label: &'static str,
        size: u64,
        confirmed: u64,
    },
}
struct Active {
    connection: Connection,
    downloads: bool,
    activity: Activity,
    meter: Meter,
    started: Instant,
    _refresh: gpui::Task<()>,
}
#[derive(Default)]
pub(in crate::window::network) struct Downloads {
    pub(super) window: Option<gpui::AnyWindowHandle>,
    pub(super) closing: bool,
    active: Option<Active>,
    pub(super) checking: bool,
    pub(super) retry: VecDeque<Plan>,
    waiting: VecDeque<Download>,
    pub(super) clip: Option<super::clipboard::Clip>,
}
impl Downloads {
    pub(super) fn busy(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn pending_for(&self, id: &str) -> (usize, usize, usize) {
        (
            usize::from(
                self.active
                    .as_ref()
                    .is_some_and(|a| a.connection.login_profile().id == id),
            ),
            self.waiting
                .iter()
                .filter(|d| d.connection.login_profile().id == id)
                .count(),
            self.retry
                .iter()
                .filter(|p| p.connection().login_profile().id == id)
                .count(),
        )
    }
    pub(super) fn prune(&mut self) {
        self.waiting.retain(|d| d.connection.connected());
        self.retry.retain(|p| p.connection().connected());
        if let Some(a) = &self.active
            && !a.connection.connected()
        {
            a.meter.signal.cancel();
        }
        if self.clip.as_ref().is_some_and(|c| !c.source.connected()) {
            self.clip = None;
        }
    }
    fn cancel(&mut self) {
        self.waiting.clear();
        if let Some(a) = &self.active {
            a.meter.signal.cancel()
        }
    }
}
impl Drop for Downloads {
    fn drop(&mut self) {
        self.cancel()
    }
}
impl Workspace {
    pub(crate) fn network_busy_for_restart(&self) -> bool {
        let q = &self.browser.network.downloads;
        q.checking || q.busy()
    }
    pub(crate) fn confirm_bucket_exit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let q = &self.browser.network.downloads;
        if q.checking {
            self.show_file_error(tr("正在验证权限, 请稍后退出").into(), cx);
            return true;
        }
        if q.active.is_none() {
            return false;
        }
        if self.privacy.active() {
            self.privacy.close_warning();
            cx.notify();
            return true;
        }
        if q.closing || w.has_active_dialog(cx) {
            return true;
        }
        let view = cx.weak_entity();
        let drag = crate::operations::dialog_drag::DialogDrag::named("bucket-exit", true, cx);
        w.open_dialog(cx, move |d, w, _| {
            let owner = view.clone();
            drag.standard(d, w, tr("对象存储"), 470., 185.)
                .confirm()
                .keyboard(false)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("放弃队列并退出"))
                        .cancel_text(tr("返回")),
                )
                .child(tr("退出将放弃队列, 大文件上传可重选原文件尝试续传"))
                .on_ok(move |_, w, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        if ws.privacy.active() {
                            return;
                        }
                        let q = &mut ws.browser.network.downloads;
                        if q.active.is_some() || q.checking {
                            q.closing = true;
                            q.cancel();
                        }
                        // 等待下载任务退出并释放临时文件, 再走普通窗口关闭流程.
                        cx.spawn_in(w, async move |weak, cx| {
                            loop {
                                gpui::Timer::after(Duration::from_millis(100)).await;
                                let waiting = weak.update_in(cx, |ws, w, cx| {
                                    let q = &ws.browser.network.downloads;
                                    if q.active.is_some() || q.checking {
                                        return q.closing;
                                    }
                                    ws.browser.network.downloads.closing = false;
                                    if !ws.privacy.active() && ws.should_close(w, cx) {
                                        w.remove_window();
                                    }
                                    false
                                });
                                if waiting.ok() != Some(true) {
                                    break;
                                }
                            }
                        })
                        .detach();
                    });
                    true
                })
        });
        true
    }
    pub(super) fn choose_download(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let Some(panel) = &self.pane(id).tab().network.bucket else {
            return;
        };
        if panel.connection.is_bucket_list()
            || panel.failed
            || panel.loading.is_some()
            || panel.selected.is_empty()
        {
            return;
        }
        let items: Vec<_> = panel
            .selected
            .iter()
            .filter_map(|i| panel.rows.get(*i).cloned())
            .collect();
        if !items.iter().all(Object::actionable) {
            self.show_file_error(tr("名称或版本不支持安全下载").into(), cx);
            return;
        }
        let connection = panel.connection.clone();
        let prefix = panel.prefix.clone();
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择下载目录, 不覆盖同名文件").into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let Some(directory) = paths.into_iter().next() else {
                return;
            };
            let _ = weak.update(cx, |ws, cx| {
                if ws.privacy.active() {
                    return;
                }
                ws.enqueue_downloads(connection, prefix, items, directory, cx);
            });
        })
        .detach();
    }

    pub(crate) fn refresh_dirty_bucket(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self
            .pane(id)
            .tab()
            .network
            .bucket
            .as_ref()
            .is_some_and(|b| b.dirty)
        {
            self.refresh_network(id, cx);
        }
    }

    pub(super) fn begin_upload_action(
        &mut self,
        c: &Connection,
        caption: &'static str,
        size: u64,
        confirmed: u64,
        cx: &mut Context<Self>,
    ) -> Option<Progress> {
        let meter = self.begin_bucket(
            c,
            Activity::Managed {
                label: caption,
                size,
                confirmed,
            },
            cx,
        )?;
        Some(meter.signal)
    }

    pub(super) fn finish_upload_action(&mut self, cx: &mut Context<Self>) -> bool {
        let q = &mut self.browser.network.downloads;
        let Some(job) = q.active.take() else {
            return false;
        };
        cx.notify();
        !self.privacy.active()
            && !q.closing
            && job.connection.connected()
            && !job.meter.signal.is_cancelled()
    }

    pub(super) fn begin_bucket(
        &mut self,
        connection: &Connection,
        activity: Activity,
        cx: &mut Context<Self>,
    ) -> Option<Meter> {
        let q = &mut self.browser.network.downloads;
        if self.privacy.active() || q.closing || !connection.connected() {
            return None;
        }
        if q.active.is_some() || q.checking {
            self.show_file_error(tr("请等待当前操作完成").into(), cx);
            return None;
        }
        if !matches!(activity, Activity::Managed { .. }) && q.retry.len() >= 32 {
            self.show_file_error(tr("请先处理未完成的任务").into(), cx);
            return None;
        }
        let meter = Meter::default();
        let repaint = cx.spawn(async move |weak, cx| {
            loop {
                gpui::Timer::after(Duration::from_millis(250)).await;
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        q.active = Some(Active {
            connection: connection.clone(),
            downloads: false,
            activity,
            meter: meter.clone(),
            started: Instant::now(),
            _refresh: repaint,
        });
        cx.notify();
        Some(meter)
    }
    fn finish_scan(&mut self, result: io::Result<Plan>, cx: &mut Context<Self>) -> Option<Plan> {
        let q = &mut self.browser.network.downloads;
        let job = q.active.take()?;
        cx.notify();
        if !job.connection.connected()
            || job.meter.signal.is_cancelled()
            || self.privacy.active()
            || q.closing
        {
            return None;
        }
        match result {
            Ok(plan) => Some(plan),
            Err(e) => {
                let message = if let Some(blocked) = Plan::blocked_keys(&e) {
                    format!(
                        "{} | {}",
                        tr("以下路径的已知权限不足, 未执行整批操作"),
                        blocked.join(", ")
                    )
                } else if e.kind() == io::ErrorKind::DirectoryNotEmpty
                    && job.connection.profile().ftp.is_some()
                {
                    tr("FTP 只能删除空文件夹, 请先检查目录内容").into()
                } else if e.kind() == io::ErrorKind::AlreadyExists && e.get_ref().is_some() {
                    e.to_string()
                } else {
                    failure(&e).into()
                };
                self.show_file_error(message, cx);
                None
            }
        }
    }
    pub(super) fn save_object_as(&self, id: PaneId, cx: &mut Context<Self>) {
        let Some(b) = self
            .pane(id)
            .tab()
            .network
            .bucket
            .as_ref()
            .filter(|b| b.ready() && !self.privacy.active())
        else {
            return;
        };
        let Some(o) = b.selected_item().filter(|o| o.downloadable()).cloned() else {
            return;
        };
        let Ok(name) = o.download_name() else { return };
        let c = b.connection.clone();
        let prefix = b.prefix.clone();
        let picker = cx.prompt_for_new_path(self.home(), Some(&name));
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let _ = weak.update(cx, |ws, cx| {
                if !c.connected() || ws.privacy.active() {
                    return;
                }
                let Some(window) = ws.browser.network.downloads.window else {
                    return;
                };
                let Some(m) = ws.begin_bucket(&c, Activity::Count, cx) else {
                    return;
                };
                let task = cx
                    .background_spawn(async move { Plan::prepare_save_as(c, prefix, o, path, &m) });
                ws.review_download(task, window, cx);
            });
        })
        .detach()
    }
    pub(super) fn enqueue_downloads(
        &mut self,
        c: Connection,
        prefix: String,
        items: Vec<Object>,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !c.connected() {
            return;
        }
        let q = &mut self.browser.network.downloads;
        let Some(window) = q.window else { return };
        if !q.closing
            && !self.privacy.active()
            && q.active.as_ref().is_some_and(|a| a.downloads)
            && q.waiting.len() + q.retry.len() + 1 < 32
            && q.waiting.len() < 16
            && q.waiting.iter().map(|d| d.items.len()).sum::<usize>() + items.len() <= 1024
        {
            q.waiting.push_back(Download {
                connection: c,
                prefix,
                items,
                directory: dir,
            });
            cx.notify();
            return;
        }
        let Some(m) = self.begin_bucket(&c, Activity::Count, cx) else {
            return;
        };
        if let Some(a) = &mut self.browser.network.downloads.active {
            a.downloads = true;
        }
        let task =
            cx.background_spawn(async move { Plan::prepare_download(c, prefix, items, dir, &m) });
        self.review_download(task, window, cx);
    }
    fn review_download(
        &mut self,
        task: gpui::Task<io::Result<Plan>>,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = window.update(cx, |_, w, cx| {
                let _ = weak.update(cx, |ws, cx| {
                    if let Some(plan) = ws.finish_scan(result, cx) {
                        if plan.mapped_count() != 0
                            || !plan.origin_supported()
                            || plan.skipped_count() > 0
                        {
                            ws.confirm_plan(plan, false, w, cx);
                        } else {
                            ws.execute_plan(plan, cx)
                        }
                    } else {
                        ws.next_bucket_download(cx)
                    }
                });
            });
        })
        .detach()
    }
    fn next_bucket_download(&mut self, cx: &mut Context<Self>) {
        let q = &mut self.browser.network.downloads;
        if self.privacy.active() || q.closing {
            q.waiting.clear();
            return;
        }
        q.prune();
        if let Some(d) = q.waiting.pop_front() {
            self.enqueue_downloads(d.connection, d.prefix, d.items, d.directory, cx)
        }
    }
    pub(super) fn enqueue_changes(
        &mut self,
        c: Connection,
        prefix: String,
        changes: Vec<Change>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_generated(c, prefix, move || Ok((changes, false)), w, cx);
    }
    pub(super) fn enqueue_generated(
        &mut self,
        c: Connection,
        prefix: String,
        build: impl FnOnce() -> Result<(Vec<Change>, bool), String> + Send + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = self.begin_bucket(&c, Activity::Count, cx) else {
            return;
        };
        let task = cx.background_spawn(async move {
            let (changes, review) = build()?;
            let confirm = review
                || changes.iter().any(|item| match item {
                    Change::Rename(o, _) => o.folder,
                    Change::Folder(_) => false,
                    _ => true,
                });
            Ok::<_, String>((Plan::prepare(c, prefix, changes, None, &m), confirm))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                let (result, confirm) = match result {
                    Ok(data) => data,
                    Err(msg) => {
                        if let Some(job) = ws.browser.network.downloads.active.take()
                            && !ws.privacy.active()
                            && !job.meter.signal.is_cancelled()
                        {
                            ws.show_file_error(msg, cx);
                        }
                        cx.notify();
                        return;
                    }
                };
                if let Some(plan) = ws.finish_scan(result, cx) {
                    if confirm {
                        ws.confirm_plan(plan, false, w, cx)
                    } else {
                        ws.execute_plan(plan, cx)
                    }
                }
            });
        })
        .detach()
    }
    pub(super) fn refresh_remote_changes(
        &mut self,
        profile: &str,
        prefix: &str,
        cx: &mut Context<Self>,
    ) {
        self.refresh_matching_buckets(
            |panel| panel.connection.profile().id == profile && panel.prefix.starts_with(prefix),
            cx,
        );
    }

    pub(super) fn refresh_matching_buckets(
        &mut self,
        matches: impl Fn(&Panel) -> bool,
        cx: &mut Context<Self>,
    ) {
        for id in [PaneId::Left, PaneId::Right] {
            for tab in &mut self.panes[id.index()].tabs {
                if let Some(panel) = tab.network.bucket.as_mut()
                    && matches(panel)
                {
                    panel.dirty = true;
                }
            }
            self.refresh_dirty_bucket(id, cx);
        }
    }
    fn execute_plan(&mut self, plan: Plan, cx: &mut Context<Self>) {
        let op = plan.kind();
        let Some(m) = self.begin_bucket(plan.connection(), Activity::Transfer(op), cx) else {
            return;
        };
        if let Some(a) = &mut self.browser.network.downloads.active {
            a.downloads = op == Kind::Download;
        }
        let ftp_upload = plan.is_ftp_upload();
        let count = plan.count();
        let profile = plan.connection().profile().id.clone();
        let prefix = plan.prefix().to_string();
        let task = cx.background_spawn(async move {
            let result = plan.execute(&m);
            (result, m.stats())
        });
        cx.spawn(async move |weak, cx| {
            let (result, stats) = task.await;
            let _ = weak.update(cx, |ws, cx| {
                ws.browser.network.downloads.active = None;
                if op != Kind::Download {
                    ws.refresh_remote_changes(&profile, &prefix, cx)
                }
                if let Err(e) = &result
                    && let Some(state) = e
                        .get_ref()
                        .and_then(|v| v.downcast_ref::<SftpUploadCheck>())
                {
                    let note = tr(match state {
                        SftpUploadCheck::MetadataMatched => {
                            "SSH 退出异常, 远端目标类型和大小一致, 未校验内容, 请勿重复上传"
                        }
                        SftpUploadCheck::Unconfirmed => {
                            "SSH 退出异常, 上传结果不确定, 请核对远端文件后再操作"
                        }
                    });
                    ws.show_file_error(format!("{} | {note}", label(op)), cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(None) if ftp_upload && stats.0 < count => ws.show_file_message(
                        format!(
                            "{} | {} {}, {} {}",
                            label(op),
                            tr("已完成"),
                            stats.2,
                            tr("已跳过"),
                            count - stats.0
                        ),
                        cx,
                    ),
                    Ok(None) => ws
                        .show_file_message(format!("{} | {} {count}", label(op), tr("已完成")), cx),
                    Ok(Some(failed)) => {
                        let msg = format!(
                            "{} | {} {} | {}{} | {} {}",
                            label(failed.kind()),
                            tr("未完成"),
                            failed.count(),
                            failed
                                .dav_failure()
                                .map(|d| format!("{d} | "))
                                .unwrap_or_default(),
                            operation_failure(
                                op,
                                &failed.first_error().unwrap_or(io::ErrorKind::Other).into()
                            ),
                            tr("失败清单"),
                            failed.sample().first().cloned().unwrap_or_default()
                        );
                        if failed.connection().connected() {
                            ws.browser.network.downloads.retry.push_back(failed);
                        }
                        let msg = if ftp_upload {
                            format!(
                                "{msg} | {}",
                                tr("请核对远端文件, 可能留下 xfm-*.part 临时文件")
                            )
                        } else {
                            msg
                        };
                        ws.show_file_error(msg, cx)
                    }
                    Err(e) => ws.show_file_error(
                        format!(
                            "{} | {} {}/{} | {}{} | {}",
                            label(op),
                            tr("已处理"),
                            stats.2,
                            stats.0,
                            object::dav_failure(&e)
                                .map(|d| format!("{d} | "))
                                .unwrap_or_default(),
                            operation_failure(op, &e),
                            tr(if ftp_upload {
                                "请核对远端文件, 可能留下 xfm-*.part 临时文件"
                            } else {
                                "请刷新核对远端结果, 重命名中断可能保留两个副本"
                            })
                        ),
                        cx,
                    ),
                }
                if op == Kind::Download {
                    ws.next_bucket_download(cx)
                }
                cx.notify();
            });
        })
        .detach()
    }

    fn confirm_plan(&mut self, plan: Plan, retry: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !plan.connection().connected() {
            self.next_bucket_download(cx);
            return;
        }
        if self.privacy.active() || w.has_active_dialog(cx) {
            if retry || plan.kind() == Kind::Download {
                self.browser.network.downloads.retry.push_front(plan);
                self.next_bucket_download(cx)
            }
            return;
        }
        let kind = plan.kind();
        let remove = matches!(kind, Kind::Delete | Kind::Cleanup);
        let caption = label(kind);
        let ftp = plan.connection().profile().ftp.is_some();
        let conflicts = plan.ftp_conflicts().count();
        let replaceable = plan.ftp_conflicts().filter(|(_, allowed)| *allowed).count();
        let choice = std::rc::Rc::new(std::cell::Cell::new(false));
        let prompt = tr(match kind {
            Kind::Upload if ftp => "仅上传清单中的项目, 保留本地文件",
            Kind::Delete if ftp => "将永久删除清单中的远端文件和空文件夹, 不经过回收站",
            Kind::Delete | Kind::Cleanup => {
                "将直接删除清单中的远端对象, 不经过回收站, 可能无法恢复"
            }
            Kind::Rename if plan.connection().is_files() => "在服务器上重命名, 不覆盖同名项目",
            Kind::Rename => "全部复制并验证后才开始删除源对象, 中断时可能留下两个副本",
            Kind::Download => "下载到本地, 不覆盖同名文件",
            Kind::Duplicate => "在同一存储桶内复制, 不覆盖同名对象",
            Kind::Folder => "每行一条相对路径, 跳过空行和重复项, 已有目标不覆盖",
            _ => "仅上传清单中的项目, 保留本地文件, 不覆盖同名对象",
        });
        let mut prompt = prompt.to_owned();
        let risk = plan.unversioned_folders() > 0;
        if risk {
            prompt.push('\n');
            prompt.push_str(tr("部分目录没有可靠版本号, 检查后新增的内容也可能被删除"));
        }
        if plan.mapped_count() > 0 {
            prompt.push_str(&format!(
                "\n{} {}",
                tr("将转换不兼容的路径, 涉及项目数"),
                plan.mapped_count()
            ));
        }
        if !plan.origin_supported() {
            prompt.push_str(&format!(
                "\n{}",
                tr("目标卷无法保存 Internet 来源标记, 请谨慎打开下载文件")
            ));
        }
        if !plan.connection().is_files() && matches!(kind, Kind::Rename | Kind::Cleanup) {
            prompt.push_str(&format!(
                "\n{}",
                tr("兼容服务可能不保留 ACL, 标签或版本历史")
            ));
        }
        if kind == Kind::Upload {
            prompt.push_str(&format!(
                "\n{}",
                tr(if ftp {
                    "中断可能留下 xfm-*.part 临时文件, FTP 无法排除并发修改风险"
                } else if plan.connection().is_files() {
                    "遇到冲突停止, 中断可能留下 .xfm-*.part 临时文件"
                } else {
                    "大文件中断后可重选原文件续传, 未完成分片由桶的生命周期规则管理"
                })
            ));
        }
        let dest = plan.directory().map_or_else(
            || operation_target(plan.connection(), plan.prefix()),
            |d| d.display().to_string(),
        );
        let count = plan.count();
        let mut title = format!(
            "{} {}  |  {}",
            count,
            tr("项"),
            xfm_core::format_size(plan.size())
        );
        if kind == Kind::Delete && plan.connection().is_files() && plan.delete_folders() > 0 {
            let folders = plan.delete_folders();
            title.push_str(&format!(
                "  |  {} {}  |  {} {}",
                tr("文件"),
                count - folders,
                tr("文件夹"),
                folders
            ));
        }
        if count > plan.sample().len() as u64 {
            title.push_str("  |  ");
            title.push_str(tr("仅预览前 64 项"))
        }
        if plan.pending_cleanup() > 0 {
            title.push_str(&format!(
                "  |  {} {}",
                tr("重试成功后将清理的源对象总数"),
                plan.pending_cleanup() + count
            ));
        }
        let mut preview = Vec::new();
        if plan.skipped_count() > 0 {
            prompt.push_str(&format!(
                "\n{} {}",
                tr("仅下载无冲突项目, 将跳过"),
                plan.skipped_count()
            ));
            preview.extend(
                plan.skipped_sample()
                    .iter()
                    .map(|s| format!("[{}] {s}", tr("跳过"))),
            );
        }
        if conflicts > 0 {
            prompt.push_str(&format!(
                "\n{} {conflicts}  |  {} {replaceable}",
                tr("同名项目"),
                tr("可覆盖文件")
            ));
            if replaceable < conflicts {
                prompt.push_str(&format!("\n{}", tr("其他同名项将跳过, 同名文件夹不合并")));
            }
            for (key, can) in plan.ftp_conflicts().take(64) {
                preview.push(format!(
                    "[{}] {key}",
                    tr(if can { "同名文件" } else { "仅跳过" })
                ));
            }
        }
        preview.extend_from_slice(plan.sample());
        let holder = std::rc::Rc::new(std::cell::RefCell::new(Some(plan)));
        let owner = cx.weak_entity();
        let drag = crate::operations::dialog_drag::DialogDrag::named("bucket-manifest", true, cx);
        let p = self.palette;
        w.open_dialog(cx, move |d, w, _| {
            let mut rows = div()
                .id("bucket-manifest-list")
                .max_h(px(186.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .bg(p.header)
                .p_2();
            for key in &preview {
                rows = rows.child(div().flex_none().whitespace_normal().child(key.clone()))
            }
            let dest = dest.clone();
            let overwrite = choice.get();
            let allow = choice.clone();
            let buttons = DialogButtonProps::default()
                .ok_text(if overwrite {
                    format!("{} ({replaceable})", tr("覆盖同名文件"))
                } else if conflicts > 0 {
                    tr("跳过同名项并继续").into()
                } else {
                    format!("{} ({count})", if retry { tr("重试") } else { caption })
                })
                .cancel_text(tr("取消"));
            let weak = owner.clone();
            let weak2 = owner.clone();
            let plan = holder.clone();
            let restore = holder.clone();
            drag.standard(
                d,
                w,
                caption,
                598.,
                424. + if replaceable > 0 { 36. } else { 0. }
                    + (prompt.lines().count() - 1) as f32 * 24.,
            )
            .confirm()
            .keyboard(false)
            .button_props(if remove || overwrite {
                buttons.ok_variant(gpui_component::button::ButtonVariant::Danger)
            } else {
                buttons
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("bucket-full-target")
                            .truncate()
                            .text_color(p.accent)
                            .child(dest.clone())
                            .tooltip(move |w, cx| Tooltip::new(dest.clone()).build(w, cx)),
                    )
                    .child(title.clone())
                    .child(
                        div()
                            .text_color(if remove { p.error } else { p.muted })
                            .whitespace_normal()
                            .child(prompt.clone()),
                    )
                    .when(replaceable > 0, |d| {
                        let option = choice.clone();
                        d.child(
                            gpui_component::radio::RadioGroup::horizontal("ftp-conflicts")
                                .children([tr("跳过同名项"), tr("覆盖同名文件")])
                                .selected_index(Some(usize::from(overwrite)))
                                .on_click(move |index, w, _| {
                                    option.set(*index == 1);
                                    w.refresh()
                                }),
                        )
                    })
                    .child(rows),
            )
            .on_cancel(move |_, _, cx| {
                let _ = weak2.update(cx, |ws, cx| {
                    if retry
                        && let Some(plan) = restore.borrow_mut().take()
                        && plan.connection().connected()
                    {
                        ws.browser.network.downloads.retry.push_front(plan);
                    }
                    if kind == Kind::Download && !retry {
                        ws.next_bucket_download(cx);
                    }
                    cx.notify();
                });
                true
            })
            .on_ok(move |_, _, cx| {
                let _ = weak.update(cx, |ws, cx| {
                    if let Some(mut plan) = plan.borrow_mut().take() {
                        if plan.connection().connected() {
                            if conflicts > 0 {
                                plan.choose_ftp_overwrite(allow.get())
                            }
                            if risk {
                                plan.confirm_unversioned_folders();
                            }
                            ws.execute_plan(plan, cx)
                        } else {
                            ws.next_bucket_download(cx)
                        }
                    }
                });
                true
            })
        });
    }
    // 已经发布的目录不视为本次任务拥有, 重试仅检查未完成项并重新选择目标.
    fn retry_plan(&mut self, mut plan: Plan, w: &mut Window, cx: &mut Context<Self>) {
        if plan.is_ftp_upload() {
            let Some(meter) = self.begin_bucket(plan.connection(), Activity::Count, cx) else {
                if plan.connection().connected() {
                    self.browser.network.downloads.retry.push_front(plan);
                }
                return;
            };
            // 重试只处理未完成项, 总是向服务器重新查询冲突, 不复用上次的覆盖授权
            let task = cx.background_spawn(async move {
                let r = plan.scan_ftp_conflicts(&meter.signal);
                (plan, r)
            });
            cx.spawn_in(w, async move |weak, cx| {
                let (plan, result) = task.await;
                let _ = weak.update_in(cx, |ws, w, cx| {
                    let active = ws.finish_upload_action(cx);
                    ws.review_retry(plan, active.then_some(result), w, cx);
                });
            })
            .detach();
            return;
        }
        if !plan.retry_directory() {
            return self.confirm_plan(plan, true, w, cx);
        }
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择重试目录, 不合并同名文件夹").into()),
        });
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let target = picker
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|v| v.into_iter().next());
            let (plan, result) = if let Some(dir) = target
                && plan.connection().connected()
            {
                cx.background_spawn(async move {
                    let r = plan.retarget_download(&dir, &Progress::default());
                    (plan, Some(r))
                })
                .await
            } else {
                (plan, None)
            };
            let _ = weak.update_in(cx, |ws, w, cx| {
                ws.review_retry(plan, result, w, cx);
            });
        })
        .detach()
    }

    fn review_retry(
        &mut self,
        plan: Plan,
        result: Option<io::Result<()>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !plan.connection().connected() || self.browser.network.downloads.closing {
            return;
        }
        if let Some(Ok(())) = result
            && !self.privacy.active()
            && !w.has_active_dialog(cx)
        {
            self.confirm_plan(plan, true, w, cx)
        } else {
            self.browser.network.downloads.retry.push_front(plan);
            if let Some(Err(e)) = result
                && !self.privacy.active()
            {
                self.show_file_error(failure(&e).into(), cx);
            }
            cx.notify();
        }
    }
    fn export_failures(&mut self, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        // 选择保存位置期间其他窗口可能断开连接, 必须固定用户点选的那一份清单.
        let Some(mut plan) = self.browser.network.downloads.retry.pop_front() else {
            return;
        };
        cx.notify();
        let picker = cx.prompt_for_new_path(self.home(), Some("XFM-failed.txt"));
        cx.spawn(async move |weak, cx| {
            let path = picker.await;
            let Some(path) = path.ok().and_then(Result::ok).flatten().filter(|_| {
                weak.update(cx, |ws, _| !ws.privacy.active())
                    .unwrap_or(false)
            }) else {
                let _ = weak.update(cx, |ws, cx| {
                    if plan.connection().connected() {
                        ws.browser.network.downloads.retry.push_front(plan);
                    }
                    cx.notify();
                });
                return;
            };
            let (plan, res) = cx
                .background_spawn(async move {
                    let r = plan.write_list(&path);
                    (plan, r)
                })
                .await;
            let _ = weak.update(cx, |ws, cx| {
                if plan.connection().connected() {
                    ws.browser.network.downloads.retry.push_front(plan);
                }
                if let Err(e) = res {
                    ws.show_file_error(failure(&e).into(), cx)
                }
                cx.notify()
            });
        })
        .detach()
    }
    pub(in crate::window::network) fn bucket_progress(
        &self,
        id: PaneId,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let q = &self.browser.network.downloads;
        let bar = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(theme::GAP)
            .bg(self.palette.header)
            .h(theme::ADDRESS)
            .px(theme::INSET);
        if q.checking {
            return Some(bar.child(tr("正在验证权限")));
        }
        let Some(job) = &q.active else {
            let plan = q.retry.front()?;
            return Some(
                bar.child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(self.palette.error)
                        .child(format!(
                            "{} | {} {}  |  {}/{}  (+{})",
                            label(plan.kind()),
                            tr("未完成"),
                            plan.count(),
                            plan.connection().profile().bucket,
                            plan.prefix(),
                            q.retry.len() - 1
                        )),
                )
                .child(
                    Button::new(("export-bucket", id.index()))
                        .small()
                        .outline()
                        .label(tr("导出失败清单"))
                        .on_click(cx.listener(|ws, _, _, cx| ws.export_failures(cx))),
                )
                .child(
                    Button::new(("retry-bucket", id.index()))
                        .small()
                        .outline()
                        .label(tr("查看并重试"))
                        .on_click(cx.listener(|ws, _, w, cx| {
                            if let Some(plan) = ws.browser.network.downloads.retry.pop_front() {
                                ws.retry_plan(plan, w, cx)
                            }
                        })),
                )
                .child(
                    Button::new(("discard-bucket", id.index()))
                        .small()
                        .outline()
                        .label(tr("关闭"))
                        .on_click(cx.listener(|ws, _, _, cx| {
                            ws.browser.network.downloads.retry.pop_front();
                            cx.notify()
                        })),
                ),
            );
        };
        let (count, size, done, bytes, cleanup) = job.meter.stats();
        let secs = job.started.elapsed().as_secs_f64().max(0.1);
        let (size, bytes, sent) = if let Activity::Managed {
            size, confirmed, ..
        } = job.activity
        {
            let at = job.meter.signal.bytes().max(confirmed);
            (size, at, at.saturating_sub(confirmed))
        } else {
            (size, bytes, bytes)
        };
        let speed = (sent as f64 / secs) as u64;
        let name = if cleanup {
            label(Kind::Cleanup)
        } else {
            match job.activity {
                Activity::Modes => tr("设置权限"),
                Activity::Count => tr("正在统计"),
                Activity::Transfer(op) => label(op),
                Activity::Managed { label, .. } => label,
            }
        };
        let size_text = xfm_core::format_size(size);
        let mut text = if matches!(job.activity, Activity::Modes) {
            format!("{name}  {done}/{count}")
        } else if matches!(job.activity, Activity::Managed { .. }) {
            if size == 0 {
                name.to_owned()
            } else {
                let status = if job.meter.signal.bytes() == 0 {
                    tr("正在核对原文件和上传记录")
                } else {
                    name
                };
                format!("{status}  {} / {size_text}", xfm_core::format_size(bytes))
            }
        } else if matches!(job.activity, Activity::Count) {
            format!("{name}  {count}  |  {size_text}")
        } else {
            format!("{name}  {done}/{count}  |  {size_text}")
        };
        if !q.waiting.is_empty() {
            text.push_str(&format!("  (+{})", q.waiting.len()))
        }
        if speed > 0 && !cleanup {
            text.push_str(&format!(
                "  |  {}/s  |  {} {}s",
                xfm_core::format_size(speed),
                tr("剩余"),
                size.saturating_sub(bytes).div_ceil(speed)
            ));
        } else if done > 0 && done < count {
            text.push_str(&format!(
                "  |  {:.1}/s  |  {} {:.0}s",
                done as f64 / secs,
                tr("剩余"),
                (count - done) as f64 * secs / done as f64
            ));
        }
        Some(
            bar.child(icon("database").text_color(self.palette.accent))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    Button::new(("stop-objects", id.index()))
                        .small()
                        .outline()
                        .label(tr("取消队列"))
                        .on_click(cx.listener(|ws, _, _, cx| {
                            ws.browser.network.downloads.cancel();
                            cx.notify()
                        })),
                ),
        )
    }
}
