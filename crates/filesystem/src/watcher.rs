use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_channel::{Receiver, Sender};
use notify::{Config, Event, EventKind, PollWatcher, RecommendedWatcher, RecursiveMode, Watcher};

#[derive(Clone)]
pub struct ChangeSignal {
    wake: Sender<()>,
    failed: Arc<AtomicBool>,
}

impl ChangeSignal {
    pub fn channel() -> (Self, Receiver<()>) {
        let (wake, receive) = async_channel::bounded(1);
        (
            Self {
                wake,
                failed: Arc::default(),
            },
            receive,
        )
    }

    pub fn changed(&self) {
        let _ = self.wake.try_send(());
    }

    // 目录自身在父目录中改名时, 子项监听可能没有事件. 后台只查元数据,
    // 无法确认仍是目录时交给正常读取流程复核并报告具体原因
    pub fn verify_directory(&self, path: &Path) {
        if !self.is_closed() && !path.is_dir() {
            self.changed();
        }
    }

    pub fn fail(&self) {
        self.failed.store(true, Ordering::Relaxed);
        self.changed();
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.wake.close();
    }

    pub fn is_closed(&self) -> bool {
        self.wake.is_closed()
    }
}

pub fn watch_directory(path: &Path, signal: ChangeSignal) -> notify::Result<RecommendedWatcher> {
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<Event>| match event {
            Ok(event) if !matches!(event.kind, EventKind::Access(_)) => signal.changed(),
            Err(_) => signal.fail(),
            _ => {}
        })?;
    watcher.watch(path, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

/// 在同一个监听器上逐个注册已展开的目录, 不递归监听整棵子树.
pub fn watch_listing(
    path: &Path,
    expanded: &[std::path::PathBuf],
    signal: ChangeSignal,
    polling: bool,
) -> notify::Result<Box<dyn Send>> {
    let mut watcher: Box<dyn Watcher + Send> = if polling {
        Box::new(poll_directory(path, signal.clone())?)
    } else {
        Box::new(watch_directory(path, signal.clone())?)
    };
    for folder in expanded {
        if signal.is_closed() {
            break;
        }
        watcher.watch(folder, RecursiveMode::NonRecursive)?;
    }
    Ok(watcher)
}

/// 只在显式搜索本地目录时监听. 排除配置和索引写入, 防止刷新循环
pub fn watch_search(
    path: &Path,
    recursive: bool,
    profile: Option<std::path::PathBuf>,
    index_dir: Option<std::path::PathBuf>,
    signal: ChangeSignal,
) -> notify::Result<RecommendedWatcher> {
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<Event>| match event {
            Ok(event)
                if !matches!(event.kind, EventKind::Access(_))
                    && (event.paths.is_empty()
                        || event.paths.iter().any(|p| {
                            ![profile.as_deref(), index_dir.as_deref()]
                                .into_iter()
                                .flatten()
                                .any(|dir| p.starts_with(dir))
                        })) =>
            {
                signal.changed()
            }
            Err(_) => signal.fail(),
            _ => {}
        })?;
    watcher.watch(
        path,
        if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        },
    )?;
    Ok(watcher)
}

pub fn poll_directory(path: &Path, signal: ChangeSignal) -> notify::Result<PollWatcher> {
    let mut watcher = PollWatcher::new(
        move |event: notify::Result<Event>| match event {
            Ok(_) => signal.changed(),
            Err(_) => signal.fail(),
        },
        Config::default().with_poll_interval(Duration::from_secs(2)),
    )?;
    watcher.watch(path, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WatchToken(u64);

#[derive(Default)]
pub struct WatchEpoch(u64);

impl WatchEpoch {
    pub fn advance(&mut self) -> WatchToken {
        self.0 += 1;
        WatchToken(self.0)
    }

    pub fn accepts(&self, token: WatchToken) -> bool {
        self.0 == token.0
    }
}
