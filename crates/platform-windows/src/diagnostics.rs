//! 异常时只记录状态, 不读取文件名,输入内容,锁名或转储, 不联网.
use std::{
    fs,
    io::{self, Write},
    num::NonZeroIsize,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime},
};
use windows::Win32::{
    Foundation::HWND,
    System::Diagnostics::Debug::*,
    UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsHungAppWindow},
};

static ROOT: OnceLock<PathBuf> = OnceLock::new();

// 记录每个实际进入回收站的调用, 不按整个删除批次的耗时推断阻塞
static RECYCLE: std::sync::Mutex<Vec<ArcStart>> = std::sync::Mutex::new(Vec::new());
type ArcStart = std::sync::Arc<std::time::Instant>;
pub(crate) struct RecycleGuard(ArcStart);
pub(crate) fn recycle_guard() -> RecycleGuard {
    let start = std::sync::Arc::new(std::time::Instant::now());
    if let Ok(mut entries) = RECYCLE.lock() {
        entries.push(start.clone())
    }
    RecycleGuard(start)
}
impl Drop for RecycleGuard {
    fn drop(&mut self) {
        if let Ok(mut entries) = RECYCLE.lock() {
            entries.retain(|e| !std::sync::Arc::ptr_eq(e, &self.0))
        }
    }
}
pub(crate) fn recycle_slow() -> bool {
    RECYCLE.lock().is_ok_and(|entries| {
        entries
            .iter()
            .any(|e| e.elapsed() >= Duration::from_secs(5))
    })
}
pub fn monitor(handle: NonZeroIsize, profile: &Path) {
    if ROOT.set(profile.join("diagnostics")).is_err() {
        return;
    }
    // 只监视注册成功的主窗口, 退出或句柄复用时停止
    let tid = unsafe { GetWindowThreadProcessId(HWND(handle.get() as *mut _), None) };
    if tid == 0 {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("xfm-response".into())
        .spawn(move || {
            let hwnd = HWND(handle.get() as *mut _);
            let mut reported = false;
            let mut recycling = false;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let mut pid = 0;
                // 仅查询窗口所属线程与 Windows 响应状态, 不向 UI 同步发送消息
                if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } != tid
                    || pid != std::process::id()
                {
                    break;
                }
                let hung = unsafe { IsHungAppWindow(hwnd) }.as_bool();
                if hung && !reported {
                    report("ui", "unresponsive");
                    report("wait", &wait_chain(tid));
                }
                reported = hung;
                let wait = recycle_slow();
                if wait && !recycling {
                    report("recycle", "waiting")
                }
                recycling = wait;
            }
        })
    {
        eprintln!("XFM response monitor: {error}")
    }
}

fn wait_chain(tid: u32) -> String {
    let mut nodes = [WAITCHAIN_NODE_INFO::default(); WCT_MAX_NODE_COUNT as usize];
    let mut count = WCT_MAX_NODE_COUNT;
    let mut cycle = Default::default();
    // 同步会话仅查询当前进程的等待链. 缓冲区保持有效, 不解引用联合体中的对象名
    unsafe {
        let session = OpenThreadWaitChainSession(Default::default(), None);
        if session.is_null() {
            return "unavailable".into();
        }
        let result = GetThreadWaitChain(
            session,
            None,
            Default::default(),
            tid,
            &mut count,
            nodes.as_mut_ptr(),
            &mut cycle,
        );
        CloseThreadWaitChainSession(session);
        if result.is_err() {
            return "unavailable".into();
        }
    }
    let states: Vec<_> = nodes
        .iter()
        .take(count as usize)
        .map(|n| format!("{}/{}", n.ObjectType.0, n.ObjectStatus.0))
        .collect();
    format!("cycle={} type/status={}", cycle.as_bool(), states.join(","))
}

pub(crate) fn failure(service: &'static str, error: io::ErrorKind) {
    report(service, &format!("{error:?}"));
}

pub(crate) fn menu_event(slow: bool, detail: &str) {
    report(if slow { "menu-slow" } else { "menu" }, detail)
}

fn report(category: &str, detail: &str) {
    let Some(root) = ROOT.get() else { return };
    if let Err(error) = write_report(root, category, detail) {
        eprintln!("XFM diagnostics: {error}")
    }
}
fn write_report(root: &Path, category: &str, detail: &str) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    fs::create_dir_all(root)?;
    // 每种异常保留最多四份小记录, 不覆盖已有文件
    for slot in 1..=4 {
        match fs::File::create_new(root.join(format!("xfm-{category}-{slot}.log"))) {
            Ok(mut f) => {
                return writeln!(
                    f,
                    "xfm={} unix={stamp} {category} {detail}",
                    env!("CARGO_PKG_VERSION")
                );
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_are_bounded_and_never_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let existing = d.path().join("xfm-icons-1.log");
        fs::write(&existing, "existing").unwrap();
        for _ in 0..8 {
            write_report(d.path(), "icons", "TimedOut").unwrap()
        }
        assert_eq!(fs::read_to_string(existing).unwrap(), "existing");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 4);
    }
}
