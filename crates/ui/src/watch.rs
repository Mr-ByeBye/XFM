use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::Sender;
use gpui::{BackgroundExecutor, Context, Window};
use xfm_core::Intent;
use xfm_filesystem::{ChangeSignal, WatchEpoch, watch_listing};

use crate::window::{PaneId, Workspace};

const MERGE_WINDOW: Duration = Duration::from_millis(200);

#[derive(Default)]
pub struct WatchSlot {
    epoch: WatchEpoch,
    target: Option<(usize, PathBuf)>,
    expanded: Vec<PathBuf>,
    signal: Option<ChangeSignal>,
    worker: Option<Worker>,
    checks: Option<Sender<(PathBuf, ChangeSignal)>>,
}

impl WatchSlot {
    pub(crate) fn verify_directory(&mut self, executor: &BackgroundExecutor) {
        let (Some((_, path)), Some(signal)) = (&self.target, &self.signal) else {
            return;
        };
        // NAS 元数据读取可能长时间阻塞. 与切换监听的任务分开, 只排队最新一次复核
        let checks = self.checks.get_or_insert_with(|| {
            let (tx, rx) = async_channel::bounded::<(PathBuf, ChangeSignal)>(1);
            executor
                .spawn(async move {
                    while let Ok((path, signal)) = rx.recv().await {
                        signal.verify_directory(&path);
                    }
                })
                .detach();
            tx
        });
        let _ = checks.force_send((path.clone(), signal.clone()));
    }
}

impl Drop for WatchSlot {
    fn drop(&mut self) {
        if let Some(signal) = &self.signal {
            signal.close();
        }
    }
}

struct Request {
    path: PathBuf,
    expanded: Vec<PathBuf>,
    signal: ChangeSignal,
    polling: bool,
}

struct Worker {
    next: Arc<Mutex<Option<WatchUpdate>>>,
    wake: Sender<()>,
}

enum WatchUpdate {
    Watch(Request),
    Stop,
}

impl Worker {
    fn spawn(executor: &BackgroundExecutor) -> Self {
        let next = Arc::new(Mutex::new(None::<WatchUpdate>));
        let requests = next.clone();
        let (wake, receiver) = async_channel::bounded(1);
        executor
            .spawn(async move {
                let mut current: Option<Box<dyn Send>> = None;
                while receiver.recv().await.is_ok() {
                    let request = requests.lock().ok().and_then(|mut request| request.take());
                    let Some(request) = request else { continue };
                    drop(current.take());
                    if let WatchUpdate::Watch(Request {
                        path,
                        expanded,
                        signal,
                        polling,
                    }) = request
                        && !signal.is_closed()
                    {
                        let watcher = watch_listing(&path, &expanded, signal.clone(), polling);
                        match watcher {
                            Ok(watcher) => {
                                current = Some(watcher);
                                // 补齐目录快照读取结束到监听注册之间的变更.
                                signal.changed();
                            }
                            Err(_) => signal.fail(),
                        }
                    }
                }
            })
            .detach();
        Self { next, wake }
    }

    fn set(&self, request: Option<Request>) {
        if let Ok(mut pending) = self.next.lock() {
            *pending = Some(request.map_or(WatchUpdate::Stop, WatchUpdate::Watch));
            let _ = self.wake.try_send(());
        }
    }
}

impl Workspace {
    pub fn sync_watch(&mut self, pane: PaneId, window: &Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        self.ensure_drive_label(pane, cx);
        let current = self.pane(pane).tab();
        let target = current
            .normal_listing()
            .map(|_| (current.id, current.path().to_path_buf()));
        let expanded: Vec<_> = current
            .normal_listing()
            .into_iter()
            .flat_map(|list| list.expanded_paths())
            .map(ToOwned::to_owned)
            .collect();
        let slot = &mut self.watches[pane.index()];
        if target == slot.target && slot.expanded == expanded {
            return;
        }
        slot.expanded = expanded;
        self.install_watch(pane, target, false, window, cx);
    }

    fn install_watch(
        &mut self,
        pane: PaneId,
        target: Option<(usize, PathBuf)>,
        polling: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let slot = &mut self.watches[pane.index()];
        if let Some(signal) = slot.signal.take() {
            signal.close();
        }
        let token = slot.epoch.advance();
        slot.target.clone_from(&target);
        self.panes[pane.index()].tab_mut().watch_dirty = false;
        let Some((id, path)) = target else {
            if let Some(worker) = &slot.worker {
                worker.set(None);
            }
            return;
        };
        let executor = cx.background_executor().clone();
        let (signal, receiver) = ChangeSignal::channel();
        slot.worker
            .get_or_insert_with(|| Worker::spawn(&executor))
            .set(Some(Request {
                path: path.clone(),
                expanded: slot.expanded.clone(),
                signal: signal.clone(),
                polling,
            }));
        slot.signal = Some(signal.clone());
        cx.spawn_in(window, async move |weak, cx| {
            while receiver.recv().await.is_ok() {
                executor.timer(MERGE_WINDOW).await;
                while receiver.try_recv().is_ok() {}
                if signal.is_closed() {
                    break;
                }
                let failed = signal.failed();
                weak.update_in(cx, |this, window, cx| {
                    if !this.watches[pane.index()].epoch.accepts(token) {
                        return;
                    }
                    let operation_active = this.operations.affects(&path)
                        || this.watches[pane.index()]
                            .expanded
                            .iter()
                            .any(|dir| this.operations.affects(dir));
                    let tab = this.panes[pane.index()].tab_mut();
                    if tab.id != id || tab.path() != path {
                        return;
                    }
                    if failed && !polling {
                        this.install_watch(pane, Some((id, path.clone())), true, window, cx);
                        return;
                    }
                    tab.watch_error = failed;
                    if failed {
                        let slot = &mut this.watches[pane.index()];
                        slot.target = None;
                        if let Some(worker) = &slot.worker {
                            worker.set(None);
                        }
                        cx.notify();
                    } else if operation_active {
                        // 操作完成时会统一刷新目标面板.
                    } else if tab.navigation.pending().is_some() || tab.search.recursive() {
                        tab.watch_dirty = true;
                    } else {
                        this.request_directory(pane, Intent::Refresh, window, cx);
                    }
                })
                .ok();
                if failed {
                    signal.close();
                    break;
                }
            }
        })
        .detach();
    }
}
