//! 虚拟文件上传时, 中转目录的最后一个持有者可能是 UI 队列中的任意副本
use super::*;
use async_channel::{Receiver, Sender, bounded};
use std::sync::Arc;
use xfm_platform::{ExportFiles, StagedFiles};

// 真实租约始终留在创建它的后台任务. 只把释放信号随路径交给 UI, 等待期间不占工作线程
async fn hand_off(result: io::Result<StagedFiles>, ready: Sender<io::Result<StagedFiles>>) {
    let (release, released) = bounded::<()>(1);
    let mut held = None;
    let output = result.map(|mut files| {
        held = Some(std::mem::replace(&mut files.lease, Box::new(release)));
        files
    });
    let sent = ready.try_send(output).is_ok();
    // 窗口也可能在取走消息前关闭. 发送端不能在等待时继续持有队列里的释放信号
    drop(ready);
    if sent && held.is_some() {
        let _ = released.recv().await;
    }
    drop(held);
}

impl Workspace {
    pub(crate) fn stage_for_upload(
        &self,
        source: Arc<dyn ExportFiles>,
        cx: &mut Context<Self>,
    ) -> Option<Receiver<io::Result<StagedFiles>>> {
        // 申请只在窗口线程发生. 包含准备中和待回收的批次, 另留当前传输的一个位置
        let slots = &self.operations.queue.upload_slots;
        if !self.operations.can_transfer() || Arc::strong_count(slots) > MAX_WAITING + 1 {
            return None;
        }
        let slot = slots.clone();
        let (send, ready) = bounded(1);
        let (done, finished) = bounded::<()>(1);
        let worker = cx.background_spawn(async move {
            let result = source
                .manifest()
                .and_then(|items| match source.stage(&items) {
                    Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                        xfm_filesystem::virtual_file::stage_export(source.as_ref(), &items)
                    }
                    result => result,
                });
            drop(source);
            hand_off(result, send).await;
            drop(slot);
            drop(done);
        });
        // 退出时由 GPUI 在其关机时限内等待清理. 正常结束即注销监听, 不累积回调
        let quit = gpui::App::on_app_quit(cx, move |_| {
            let finished = finished.clone();
            async move {
                let _ = finished.recv().await;
            }
        });
        cx.spawn(async move |_, _| {
            worker.await;
            drop(quit);
        })
        .detach();
        Some(ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};
    use xfm_filesystem::PortableCopy;

    struct Probe(mpsc::Sender<thread::ThreadId>);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
        }
    }

    fn check_drop(run: impl FnOnce(StagedFiles, &mpsc::Receiver<thread::ThreadId>)) {
        let (send, ready) = bounded(1);
        let (report, dropped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let files = StagedFiles {
                paths: vec!["a".into(), "b".into()],
                lease: Box::new(Probe(report)),
            };
            futures_lite::future::block_on(hand_off(Ok(files), send));
        });
        let files = ready.recv_blocking().unwrap().unwrap();
        run(files, &dropped);
        assert_eq!(
            dropped.recv_timeout(Duration::from_secs(5)).unwrap(),
            worker.thread().id()
        );
        worker.join().unwrap();
    }

    fn transfer(files: StagedFiles) -> Transfer {
        Transfer {
            pane: PaneId::Left,
            id: 1,
            verify_copy: false,
            title: "upload".into(),
            operation: Operation::Portable(PortableCopy::virtual_upload(
                ("device".into(), "root".into()),
                files,
            )),
            sequence: None,
            expected: None,
            queued_sources: None,
            excluded: 0,
        }
    }

    #[test]
    fn queue_finish_waits_for_last_lease_and_drops_off_ui() {
        check_drop(|files, dropped| {
            let job = transfer(files);
            let running = job.clone();
            let mut queue = Queue {
                current: Some(job),
                ..Default::default()
            };
            drop(running);
            assert!(dropped.try_recv().is_err());
            drop(queue.current.take());
        });
    }

    #[test]
    fn cancel_waiting_drops_off_ui() {
        check_drop(|files, _| {
            let mut queue = Queue::default();
            queue.waiting.push_back(transfer(files));
            drop(queue.cancel_waiting(1));
        });
    }

    #[test]
    fn stale_device_target_drops_off_ui_before_enqueue() {
        check_drop(|files, _| drop(files));
    }

    #[test]
    fn closing_window_before_receiving_staged_files_releases_lease() {
        let (send, ready) = bounded(1);
        let (report, dropped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let files = StagedFiles {
                paths: vec![],
                lease: Box::new(Probe(report)),
            };
            futures_lite::future::block_on(hand_off(Ok(files), send));
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ready.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        drop(ready);
        assert_eq!(
            dropped.recv_timeout(Duration::from_secs(5)).unwrap(),
            worker.thread().id()
        );
        worker.join().unwrap();
    }

    #[test]
    fn retry_keeps_lease_until_remaining_files_finish() {
        check_drop(|files, dropped| {
            let mut queue = Queue::default();
            queue.fail(
                transfer(files),
                &xfm_filesystem::Progress {
                    completed_roots: 1,
                    ..Default::default()
                },
                None,
            );
            queue.resolve_failure(true);
            let retry = queue.waiting.pop_front().unwrap();
            assert!(
                matches!(&retry.operation, Operation::Portable(PortableCopy::Upload { sources, .. }) if sources == &[PathBuf::from("b")])
            );
            assert!(dropped.try_recv().is_err());
            drop(retry);
        });
    }
}
