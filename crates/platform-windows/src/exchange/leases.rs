//! 对方在 Drop 返回后仍可能按路径打开文件. 仅保留本次生成的私有临时目录.
use std::{
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::Foundation::{E_FAIL, STG_E_MEDIUMFULL},
    core::HRESULT,
};
use xfm_platform::StagedFiles;
struct Stored {
    id: u64,
    expires: Option<Instant>,
    _files: StagedFiles,
}
static LIVE: Mutex<Vec<Stored>> = Mutex::new(Vec::new());
pub(super) struct Lease {
    pub paths: Vec<PathBuf>,
    id: u64,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut live) = LIVE.lock()
            && let Some(entry) = live.iter_mut().find(|e| e.id == self.id)
        {
            entry.expires = Some(Instant::now() + Duration::from_secs(120))
        }
    }
}
pub(crate) fn cleanup() {
    let files = LIVE.lock().map(|mut live| std::mem::take(&mut *live));
    drop(files)
}
pub(super) fn retain(files: StagedFiles) -> Result<Lease, HRESULT> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    static THREAD: OnceLock<bool> = OnceLock::new();
    if !THREAD.get_or_init(|| {
        std::thread::Builder::new()
            .name("xfm-share-cleanup".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(10));
                    let Ok(mut live) = LIVE.lock() else { break };
                    let old = live
                        .extract_if(.., |entry| {
                            entry.expires.is_some_and(|t| t <= Instant::now())
                        })
                        .collect::<Vec<_>>();
                    drop(live);
                    drop(old)
                }
            })
            .is_ok()
    }) {
        return Err(E_FAIL);
    }
    let mut live = LIVE.lock().map_err(|_| E_FAIL)?;
    if live.len() >= 32 {
        return Err(STG_E_MEDIUMFULL);
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let lease = Lease {
        id,
        paths: files.paths.clone(),
    };
    live.push(Stored {
        id,
        expires: None,
        _files: files,
    });
    Ok(lease)
}
