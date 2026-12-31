use super::*;
use std::{sync::Weak, time::Duration};
use xfm_filesystem::git_status::{Report, State};

pub(super) struct Slot {
    source: Weak<()>,
    token: Arc<()>,
    root: PathBuf,
    files: bool,
    report: Option<Arc<Report>>,
}

struct Request {
    id: PaneId,
    token: Weak<()>,
    root: PathBuf,
    files: bool,
}

pub(super) struct Worker {
    executable: Option<PathBuf>,
    queue: async_channel::Sender<Vec<Request>>,
}

impl Cache {
    pub(crate) fn stop_git(&mut self) {
        // 释放两个分栏的请求令牌, 关闭唯一的发送端, 唤醒监听任务并丢弃迟到的结果
        self.git = Default::default();
        self.git_worker = None;
        for job in &mut self.jobs {
            if let Some(active) = job.as_mut().filter(|j| j.uses_git) {
                if active.manual {
                    // 保留手动计算的校验值, 完成后按当前设置重排
                    active.resort = true;
                } else {
                    *job = None;
                }
            }
        }
    }

    pub(in crate::file_list) fn git_state(&self, id: PaneId, entry: &Entry) -> Option<State> {
        let slot = self.git[id.index()].as_ref()?;
        if !slot.files || entry.path.parent() != Some(slot.root.as_path()) {
            return None;
        }
        slot.report
            .as_ref()?
            .states
            .as_ref()
            .ok()?
            .get(entry.name())
            .copied()
    }
    pub(super) fn git_report(&self, id: PaneId, path: &std::path::Path) -> Option<Arc<Report>> {
        let slot = self.git[id.index()].as_ref()?;
        (slot.files && slot.root == path)
            .then(|| slot.report.clone())
            .flatten()
    }
}

fn sorted(tab: &crate::tab::DirectoryTab) -> bool {
    !tab.sort.extra.manual && tab.sort.rank(SortKey::GitStatus).is_some()
}

impl Workspace {
    fn git_worker(&self, executable: Option<PathBuf>, cx: &mut Context<Self>) -> Worker {
        let (queue, rx) = async_channel::bounded::<Vec<Request>>(1);
        let (tx, results) = async_channel::bounded(2);
        let platform = self.browser.platform.clone();
        let configured = executable.clone();
        let executor = cx.background_executor().clone();
        cx.background_spawn(async move {
            let mut cache = xfm_filesystem::git_status::Cache::default();
            let mut current = Vec::new();
            loop {
                let pause = if cache.watching() {
                    Duration::from_millis(350)
                } else {
                    Duration::from_secs(3)
                };
                let request = if current.is_empty() {
                    Some(rx.recv().await)
                } else {
                    futures_lite::future::race(async { Some(rx.recv().await) }, async {
                        executor.timer(pause).await;
                        None
                    })
                    .await
                };
                let refresh = request.is_some();
                if let Some(next) = request {
                    let Ok(next) = next else { break };
                    current = next;
                    // 合并快速导航, 同目录刷新保留当前正在进行的查询
                    executor.timer(Duration::from_millis(18)).await;
                    if let Ok(next) = rx.try_recv() {
                        current = next;
                    }
                }
                if rx.is_closed() {
                    break;
                }
                if refresh {
                    let active = current
                        .iter()
                        .map(|r| (r.root.as_path(), r.files))
                        .collect::<Vec<_>>();
                    cache.retain(&active);
                }
                cache.poll(refresh);
                if refresh {
                    current.sort_by_key(|r| !cache.ready(&r.root, r.files));
                }
                let mut queried = false;
                for (i, r) in current.iter().enumerate() {
                    if current[..i].iter().any(|prev| {
                        prev.root == r.root
                            && prev.files == r.files
                            && prev.token.strong_count() != 0
                    }) {
                        continue;
                    }
                    let stopped = || r.token.strong_count() == 0 || rx.is_closed();
                    if stopped() || (!refresh && !cache.needs_update(&r.root, r.files)) {
                        continue;
                    }
                    queried = true;
                    let result = cache
                        .get(
                            platform.as_ref(),
                            &r.root,
                            r.files,
                            configured.as_deref(),
                            &stopped,
                        )
                        .ok();
                    if stopped() {
                        continue;
                    }
                    // 两个分栏打开同一路径时共享结果, 异步返回时逐栏检查目标
                    for target in current
                        .iter()
                        .filter(|v| v.root == r.root && v.files == r.files)
                    {
                        if tx
                            .send((target.id, target.token.clone(), result.clone()))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if queried {
                    cache.retain(
                        &current
                            .iter()
                            .map(|r| (r.root.as_path(), r.files))
                            .collect::<Vec<_>>(),
                    );
                }
            }
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            while let Ok((id, token, report)) = results.recv().await {
                if weak
                    .update(cx, |ws, cx| {
                        let Some(slot) = &mut ws.metadata.git[id.index()] else {
                            return;
                        };
                        if !token.ptr_eq(&Arc::downgrade(&slot.token)) {
                            return;
                        }
                        match (&slot.report, &report) {
                            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => return,
                            (None, None) => return,
                            _ => {}
                        }
                        let changed = !matches!((&slot.report,&report),(Some(a),Some(b)) if Arc::ptr_eq(&a.row_version,&b.row_version));
                        slot.report = report;
                        if changed && sorted(ws.pane(id).tab()) {
                            if let Some(job)=ws.metadata.jobs[id.index()].as_mut().filter(|job|job.manual){
                                job.resort=true;
                            }else{
                                ws.sort_metadata(id, cx);
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Worker { executable, queue }
    }

    pub(crate) fn sync_git(&mut self, dual: bool, cx: &mut Context<Self>) {
        if !self.desktop.git_enabled() {
            if self.metadata.git_worker.is_some() {
                self.metadata.stop_git();
            }
            return;
        }
        let executable = self.desktop.git_executable.as_deref();
        if self.privacy.active()
            || self
                .metadata
                .git_worker
                .as_ref()
                .is_some_and(|w| w.executable.as_deref() != executable || w.queue.is_closed())
        {
            self.metadata.stop_git();
            if self.privacy.active() {
                return;
            }
        }
        let mut changed = false;
        for id in [PaneId::Left, PaneId::Right] {
            let idx = id.index();
            let tab = self.pane(id).tab();
            // 切换标签时新目录的首屏可能尚未就绪. 保留监听直到确定新目标,
            // 行和分栏底栏仍按完整目录路径匹配, 避免短暂空列表销毁整个缓存
            if (dual || id == self.active) && tab.navigation.pending().is_some() {
                continue;
            }
            let Some(list) = tab
                .visible()
                .filter(|_| (dual || id == self.active) && self.folder_eligible(id))
            else {
                changed |= self.metadata.git[idx].take().is_some();
                continue;
            };
            let files = sorted(tab)
                || (tab.display.details()
                    && self
                        .saved_column_keys(id)
                        .iter()
                        .any(|c| c.key == SortKey::GitStatus));
            let source = Arc::downgrade(&list.snapshot);
            if self.metadata.git[idx]
                .as_ref()
                .is_some_and(|s| s.root == tab.path() && s.files == files)
            {
                if let Some(slot) = self.metadata.git[idx].as_mut()
                    && !source.ptr_eq(&slot.source)
                {
                    // 列表快照更换时保留同目录的行和底栏, 后台确认变化后一次替换
                    slot.source = source;
                    changed = true;
                }
                continue;
            }
            changed = true;
            let root = tab.path().to_owned();
            self.metadata.git[idx] = Some(Slot {
                source,
                token: Arc::new(()),
                root,
                files,
                report: None,
            });
        }
        if !changed {
            return;
        }
        let mut targets: Vec<_> = [PaneId::Left, PaneId::Right]
            .into_iter()
            .filter_map(|id| {
                let slot = self.metadata.git[id.index()].as_ref()?;
                Some(Request {
                    id,
                    token: Arc::downgrade(&slot.token),
                    root: slot.root.clone(),
                    files: slot.files,
                })
            })
            .collect();
        if let [left, right] = targets.as_mut_slice()
            && left.root == right.root
        {
            // 仅显示分支的分栏也能直接使用另一栏取得的仓库信息
            left.files |= right.files;
            right.files = left.files;
        }
        if targets.is_empty() {
            self.metadata.git_worker = None;
            return;
        }
        if self.metadata.git_worker.is_none() {
            self.metadata.git_worker = Some(self.git_worker(executable.map(ToOwned::to_owned), cx));
        }
        if let Some(worker) = &self.metadata.git_worker {
            let _ = worker.queue.force_send(targets);
        }
    }

    pub(crate) fn git_footer(&self, id: PaneId, width: f32) -> Option<gpui::Stateful<Div>> {
        use xfm_core::{TabColor, i18n::render, tr};
        use xfm_filesystem::git_status::SyncState::*;
        let slot = self.metadata.git[id.index()].as_ref()?;
        let tab = self.pane(id).tab();
        if slot.root != tab.path() || tab.visible().is_none() {
            return None;
        }
        let repo = &slot.report.as_ref()?.repository;
        let p = self.palette;
        let (status, color) = match repo.sync {
            NoCommits => (tr("尚无提交").to_owned(), p.muted),
            Detached => (tr("分离头指针").to_owned(), p.muted),
            NoUpstream => (tr("未设置上游").to_owned(), p.muted),
            Unknown => (tr("同步状态未知").to_owned(), p.muted),
            Counts {
                ahead: 0,
                behind: 0,
            } => (tr("已同步").to_owned(), p.tab_color(TabColor::Green)),
            Counts { ahead, behind: 0 } => (
                render("{} 个提交待推送", &[ahead.to_string()]),
                p.tab_color(TabColor::Orange),
            ),
            Counts { ahead: 0, behind } => {
                (render("{} 个提交待拉取", &[behind.to_string()]), p.accent)
            }
            Counts { ahead, behind } => (
                render(
                    "领先 {} / 落后 {}",
                    &[ahead.to_string(), behind.to_string()],
                ),
                p.tab_color(TabColor::Orange),
            ),
        };
        let mut detail = format!("Git   {}", repo.branch);
        if let Some(remote) = &repo.upstream {
            detail.push_str(&format!("  /  {remote}"));
        }
        let tip = format!(
            "{detail}\n{status}\n{}",
            tr("只比较本地记录的提交, 不含未提交的修改, 不联网查询")
        );
        Some(
            div()
                .id(("git-repository", id.index()))
                .flex()
                .min_w_0()
                .max_w(px((width * 0.42).min(375.)))
                .overflow_hidden()
                .items_center()
                .gap_1()
                .px_1()
                .child(icon("git-branch").size(px(15.)))
                .child(
                    div()
                        .min_w_0()
                        .max_w(px((width * 0.16).min(170.)))
                        .truncate()
                        .text_color(p.text)
                        .child(repo.branch.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .border_l_1()
                        .border_color(p.border)
                        .pl_1()
                        .text_color(color)
                        .child(status),
                )
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone())
                        .max_w(px(480.))
                        .build(w, cx)
                }),
        )
    }
}
