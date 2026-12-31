//! 与窗口初始化重叠的单次目录读取.仅在首个匹配请求中交接, 不跨刷新缓存.
use super::{ChangeSignal, Directory, Platform, watch_directory};
#[cfg(windows)]
use std::path::Prefix;
use std::{
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use xfm_platform::{FileStamp, ObjectKind, PreviewAccess};

enum Update<T> {
    First(Directory),
    Done(T),
}

pub struct StartupRead<T> {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    scanned: Arc<AtomicBool>,
    claim: mpsc::Sender<()>,
    ready: async_channel::Receiver<Update<T>>,
}

fn version(platform: &dyn Platform, path: &Path) -> Option<FileStamp> {
    // 检查所有父路径, 不沿 junction 提前访问共享或召回云文件.
    if platform.preview_summary_access(path) != PreviewAccess::Local {
        return None;
    }
    let stamp = platform.file_ops()?.inspect(path).ok()?.stamp;
    (stamp.kind == ObjectKind::Directory).then_some(stamp)
}

impl<T: Send + 'static> StartupRead<T> {
    pub fn begin(
        platform: Arc<dyn Platform>,
        path: &Path,
        prepare: impl FnOnce(Directory) -> T + Send + 'static,
    ) -> Option<Self> {
        #[cfg(windows)]
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            return None;
        }
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        let (claim, claimed) = mpsc::channel();
        let (send, ready) = async_channel::bounded(2);
        let task = Self {
            path: path.to_owned(),
            stop: Arc::default(),
            scanned: Arc::default(),
            claim,
            ready,
        };
        let path = task.path.clone();
        let stop = task.stop.clone();
        let scanned = task.scanned.clone();
        // 此时 GPUI 的执行器还未创建.每个可见主窗口最多一次, 关闭接收端会唤醒等待者.
        std::thread::Builder::new()
            .name("xfm-start-directory".into())
            .spawn(move || {
                #[cfg(windows)]
                if !platform.use_windows_directory_info(&path) {
                    return;
                }
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let Some(before) = version(platform.as_ref(), &path) else {
                    return;
                };
                let (signal, changes) = ChangeSignal::channel();
                let Ok(_watch) = watch_directory(&path, signal) else {
                    return;
                };
                let first_page = |first: &[xfm_core::Entry]| {
                    let _ = send.try_send(Update::First(Directory {
                        entries: Arc::from(first),
                        skipped: 0,
                    }));
                };
                #[cfg(windows)]
                let Some(dir) = super::directory_windows::read(&path, &stop, &mut { first_page })
                else {
                    return;
                };
                #[cfg(not(windows))]
                let Ok(dir) = super::read_directory(platform.as_ref(), &path, &stop, first_page)
                else {
                    return;
                };
                if stop.load(Ordering::Relaxed) || !changes.is_empty() {
                    return;
                }
                let prepared = prepare(dir);
                scanned.store(true, Ordering::Release);
                // 窗口就绪后再核验目录身份,属性与子项变化, 失效时交回普通读取.
                if claimed.recv().is_ok()
                    && !stop.load(Ordering::Relaxed)
                    && version(platform.as_ref(), &path) == Some(before)
                    && changes.is_empty()
                {
                    let _ = send.try_send(Update::Done(prepared));
                }
            })
            .ok()?;
        Some(task)
    }

    pub fn matches(&self, path: &Path) -> bool {
        self.path.as_os_str() == path.as_os_str()
    }

    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// 交接前只可能有一页只读预览.完整结果仍须由后台监听和身份检查放行.
    pub fn take_first_page(&mut self) -> Option<Directory> {
        if self.ready.is_closed() || self.stop.load(Ordering::Relaxed) {
            return None;
        }
        match self.ready.try_recv().ok()? {
            Update::First(dir) => Some(dir),
            Update::Done(_) => None,
        }
    }

    pub async fn receive(&self, mut preview: impl FnMut(Directory)) -> Option<T> {
        self.claim.send(()).ok()?;
        while let Ok(update) = self.ready.recv().await {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            match update {
                Update::First(dir)
                    if !self.scanned.load(Ordering::Acquire) && !self.ready.is_closed() =>
                {
                    preview(dir)
                }
                Update::First(_) => {}
                Update::Done(value) => return Some(value),
            }
        }
        None
    }
}

impl<T> Drop for StartupRead<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{fs, time::Duration};
    use xfm_platform_windows::Windows;

    fn read(root: &Path) -> StartupRead<Directory> {
        let (tx, rx) = mpsc::channel();
        let read = StartupRead::begin(Arc::new(Windows), root, move |dir| {
            tx.send(()).unwrap();
            dir
        })
        .unwrap();
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        read
    }

    #[test]
    fn only_matches_the_requested_local_path() {
        for path in [
            r"relative",
            r"\\host\share",
            r"C:\folder\..\other",
            r"C:folder",
        ] {
            assert!(StartupRead::begin(Arc::new(Windows), Path::new(path), |d| d).is_none());
        }
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("中文.txt"), b"sample").unwrap();
        let task = read(tmp.path());
        assert!(task.matches(tmp.path()));
        assert!(!task.matches(&tmp.path().join("child")));
        let dir = futures_lite::future::block_on(task.receive(|_| panic!())).unwrap();
        assert_eq!(dir.entries.len(), 1);
        assert_eq!(dir.entries[0].name(), "中文.txt");
    }

    #[test]
    fn startup_page_can_be_taken_once_before_claim_and_is_not_authoritative() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..super::super::PREVIEW_LIMIT {
            fs::File::create_new(tmp.path().join(i.to_string())).unwrap();
        }
        let mut task = read(tmp.path());
        assert_eq!(
            task.take_first_page().unwrap().entries.len(),
            super::super::PREVIEW_LIMIT
        );
        assert!(task.take_first_page().is_none());
        fs::write(tmp.path().join("added"), b"new").unwrap();
        assert!(futures_lite::future::block_on(task.receive(|_| panic!())).is_none());
    }

    #[test]
    fn changed_or_cancelled_initial_read_is_not_committed() {
        let tmp = tempfile::tempdir().unwrap();
        let task = read(tmp.path());
        fs::write(tmp.path().join("new"), b"new").unwrap();
        assert!(futures_lite::future::block_on(task.receive(|_| panic!())).is_none());
        let next = read(tmp.path());
        next.cancellation().store(true, Ordering::Relaxed);
        assert!(futures_lite::future::block_on(next.receive(|_| panic!())).is_none());
    }

    #[test]
    fn unfinished_read_shows_first_entries_once_and_completes() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..=super::super::PREVIEW_LIMIT {
            fs::File::create_new(tmp.path().join(i.to_string())).unwrap();
        }
        let (tx, rx) = mpsc::channel();
        let task = StartupRead::begin(Arc::new(Windows), tmp.path(), move |dir| {
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            dir
        })
        .unwrap();
        let mut count = 0;
        let dir = futures_lite::future::block_on(task.receive(|first| {
            count += 1;
            assert_eq!(first.entries.len(), super::super::PREVIEW_LIMIT);
            tx.send(()).unwrap();
        }))
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(dir.entries.len(), super::super::PREVIEW_LIMIT + 1);
    }
}
