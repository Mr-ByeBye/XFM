use super::*;
use std::collections::VecDeque;
use xfm_filesystem::folder_size::{SizeChanges, watch_sizes};

const MAX_WATCHES: usize = 8;

struct Watch {
    parent: PathBuf,
    ready: Option<bool>,
    _stop: async_channel::Sender<()>,
    _task: gpui::Task<()>,
}

#[derive(Default)]
pub(crate) struct Watches(
    VecDeque<Watch>,
    Option<(std::time::Instant, gpui::Task<()>)>,
);

impl Workspace {
    // 首次计算前先装好递归监听, 防止边统计边写入的变更丢失
    pub(super) fn ensure_size_watch(
        &mut self,
        parent: &Path,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let watches = &mut self.size_watches.0;
        if let Some(pos) = watches.iter().position(|w| w.parent == parent) {
            let watch = watches.remove(pos)?;
            let ready = watch.ready;
            watches.push_back(watch);
            return ready;
        }
        if watches.len() >= MAX_WATCHES
            && let Some(old) = watches.pop_front()
        {
            for (pane, slot) in self.panes.iter().zip(&mut self.folder_sizes) {
                if pane.tab().path().starts_with(&old.parent)
                    || old.parent.starts_with(pane.tab().path())
                {
                    slot.clear();
                }
            }
            self.folder_sizes[0].recent.changed(
                &old.parent,
                &SizeChanges {
                    all: true,
                    ..Default::default()
                },
            );
        }
        let root = parent.to_owned();
        let path = root.clone();
        let platform = self.browser.platform.clone();
        let (stop, stopped) = async_channel::bounded::<()>(1);
        let (tx, rx) = async_channel::bounded(1);
        let executor = cx.background_executor().clone();
        cx.background_spawn(async move {
            // 创建和释放原生句柄都在后台
            executor.timer(Duration::from_millis(60)).await;
            if stopped.is_closed() {
                return;
            }
            if let Some((watch, events)) = watch_sizes(platform.as_ref(), &path) {
                if tx.send(events).await.is_ok() {
                    let _ = stopped.recv().await;
                }
                drop(watch);
            }
        })
        .detach();
        let timer = cx.background_executor().clone();
        let task = cx.spawn(async move |weak, cx| {
            let events = rx.recv().await.ok();
            let _ = weak.update(cx, |this, cx| {
                if let Some(watch) = this.size_watches.0.iter_mut().find(|w| w.parent == root) {
                    watch.ready = Some(events.is_some());
                    cx.notify();
                }
            });
            let Some(events) = events else { return };
            while events.changed().await {
                timer.timer(Duration::from_millis(100)).await;
                let batch = events.take();
                let failed = batch.failed;
                if weak
                    .update(cx, |this, cx| this.apply_size_changes(&root, &batch, cx))
                    .is_err()
                    || failed
                {
                    break;
                }
            }
        });
        watches.push_back(Watch {
            parent: parent.to_owned(),
            ready: None,
            _stop: stop,
            _task: task,
        });
        None
    }

    fn apply_size_changes(&mut self, parent: &Path, batch: &SizeChanges, cx: &mut Context<Self>) {
        if batch.failed
            && let Some(watch) = self.size_watches.0.iter_mut().find(|w| w.parent == parent)
        {
            watch.ready = Some(false);
            watch._stop.close();
        }
        let recent = self.folder_sizes[0].recent.clone();
        if !recent.changed(parent, batch) {
            return;
        }
        if batch.all || !batch.replaced.is_empty() {
            for (pane, slot) in self.panes.iter().zip(&mut self.folder_sizes) {
                let current = pane.tab().path();
                if current == parent
                    || parent.parent() == Some(current)
                    || (batch.all && (current.starts_with(parent) || parent.starts_with(current)))
                {
                    if slot.running && !batch.all {
                        slot.refresh_pending = true;
                    } else {
                        slot.clear();
                    }
                }
            }
            cx.notify();
        }
        self.arm_size_timer(cx);
    }

    // 一个窗口只有一个唤醒任务. 事件推迟期限时, 允许已有计时器醒来再检查一次.
    fn arm_size_timer(&mut self, cx: &mut Context<Self>) {
        let recent = self.folder_sizes[0].recent.clone();
        let Some(next) = recent.next() else { return };
        if self
            .size_watches
            .1
            .as_ref()
            .is_some_and(|(time, _)| *time <= next)
        {
            return;
        }
        let timer = cx
            .background_executor()
            .timer(next.saturating_duration_since(std::time::Instant::now()));
        let task = cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                this.size_watches.1 = None;
                let due = recent.due(std::time::Instant::now());
                for (pane, slot) in this.panes.iter().zip(&mut this.folder_sizes) {
                    let tab = pane.tab();
                    if slot.entries.is_none() || !due.iter().any(|p| p.parent() == Some(tab.path()))
                    {
                        continue;
                    }
                    if slot.running {
                        slot.refresh_pending = true;
                    } else {
                        slot.clear();
                        cx.notify();
                    }
                }
                this.arm_size_timer(cx);
            });
        });
        self.size_watches.1 = Some((next, task));
    }
}
