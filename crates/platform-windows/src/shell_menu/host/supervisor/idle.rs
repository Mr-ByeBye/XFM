//! 只保留一个已结束菜单会话的空闲进程. 借用时直接取走进程,
//! 旧等待线程不持有作业句柄, 也不能回收已借出或再次归还的宿主
use super::*;
use std::{
    os::windows::io::FromRawHandle,
    sync::{Arc, Mutex},
};
use windows::Win32::{
    Foundation::{FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification},
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{CreateEventW, GetProcessTimes, SetEvent, WaitForMultipleObjects},
    },
    UI::WindowsAndMessaging::IsWindowVisible,
};

const ACTIVE: Duration = Duration::from_secs(300);
const BACKGROUND: Duration = Duration::from_secs(30);
const MAX_PRIVATE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
struct Key {
    priority: Option<PinnedHandler>,
    origin: Option<u64>,
}

#[derive(Clone, Copy)]
struct Lifetime {
    until: Instant,
    extended: bool,
}

impl Lifetime {
    fn new(now: Instant, idle: Duration, bytes: Option<usize>) -> Self {
        let small = bytes.is_some_and(|v| v > 0 && v <= MAX_PRIVATE);
        let extended = idle == KEEP_ALIVE && small;
        let ttl = if extended {
            ACTIVE
        } else if small {
            idle
        } else {
            idle.min(KEEP_ALIVE)
        };
        Self {
            until: now + ttl,
            extended,
        }
    }

    fn deadline(self, background: Option<Instant>) -> Instant {
        background.map_or(self.until, |since| self.until.min(since + BACKGROUND))
    }

    fn may_replace(self, old: Self, now: Instant, background: Option<Instant>) -> bool {
        self.extended || !old.extended || now >= old.deadline(background)
    }
}

struct Idle {
    host: Host,
    key: Key,
    life: Lifetime,
    wake: Arc<OwnedHandle>,
}
struct Pool {
    epoch: u32,
    idle: Option<Idle>,
    background: Option<Instant>,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    epoch: 0,
    idle: None,
    background: None,
});

fn pool() -> std::sync::MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

fn notify(item: &Idle) {
    // 自动复位事件由池和该次归还的等待线程共同持有
    let _ = unsafe { SetEvent(HANDLE(item.wake.as_raw_handle())) };
}

pub(super) fn invalidate() {
    let mut state = pool();
    state.epoch = state.epoch.wrapping_add(1);
    if let Some(item) = &state.idle {
        notify(item);
    }
}

pub(crate) fn window_active(active: bool) {
    let now = Instant::now();
    let mut state = pool();
    if active == state.background.is_none() {
        return;
    }
    let prior = state.background;
    state.background = (!active).then_some(now);
    if let Some(item) = &mut state.idle {
        // 已到期的窗口不能靠重新激活而复活过期项
        if now >= item.life.deadline(prior) {
            item.life.until = now;
        }
        notify(item);
    }
}

// 取出进程与核对策略版本共用一把锁. 锁外唤醒等待线程, 过期进程也在锁外销毁
pub(super) fn take(priority: Option<PinnedHandler>, origin: Option<u64>) -> (u32, Option<Host>) {
    let mut state = pool();
    let epoch = state.epoch;
    let Some(item) = state.idle.take_if(|s| s.key == Key { priority, origin }) else {
        return (epoch, None);
    };
    let deadline = item.life.deadline(state.background);
    let valid = item.host.epoch == epoch && Instant::now() < deadline;
    drop(state);
    notify(&item);
    (epoch, valid.then_some(item.host))
}

fn private_bytes(process: HANDLE) -> Option<usize> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size,
        ..Default::default()
    };
    // 进程句柄由调用者借出. 向系统提供带完整结构长度的扩展计数器
    unsafe { K32GetProcessMemoryInfo(process, (&raw mut counters).cast(), size) }
        .as_bool()
        .then_some(counters.PrivateUsage)
}

fn cpu_time(process: HANDLE) -> Option<u64> {
    let mut t = [FILETIME::default(); 4];
    let [start, end, kernel, user] = &mut t;
    // 同步读取当前子进程时间, 所有输出缓冲区都由本线程持有
    unsafe { GetProcessTimes(process, start, end, kernel, user) }.ok()?;
    let ticks = |s: &FILETIME| (u64::from(s.dwHighDateTime) << 32) | u64::from(s.dwLowDateTime);
    Some(ticks(kernel) + ticks(user))
}

fn visible(window: NonZeroIsize) -> bool {
    let hwnd = HWND(window.get() as *mut _);
    // 只检查主窗口的可见状态, 不切换焦点或发送窗口消息
    unsafe {
        owns(hwnd, std::process::id())
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
    }
}

fn retire(wake: &Arc<OwnedHandle>) {
    let item = pool().idle.take_if(|s| Arc::ptr_eq(&s.wake, wake));
    drop(item);
}

fn wait(
    wake: &Arc<OwnedHandle>,
    process: OwnedHandle,
    low: OwnedHandle,
    window: NonZeroIsize,
    life: Lifetime,
) {
    let child = HANDLE(process.as_raw_handle());
    let handles = [
        HANDLE(wake.as_raw_handle()),
        HANDLE(low.as_raw_handle()),
        child,
    ];
    let mut check = if life.extended {
        Instant::now() + KEEP_ALIVE
    } else {
        life.until
    };
    let mut cpu = cpu_time(child);
    loop {
        let deadline = {
            let state = pool();
            let Some(item) = &state.idle else { return };
            if !Arc::ptr_eq(&item.wake, wake) || item.host.epoch != state.epoch {
                return;
            }
            item.life.deadline(state.background)
        };
        let now = Instant::now();
        if now >= deadline || !visible(window) {
            return;
        }
        // 仅长驻项在 15 秒后和此后每分钟复核一次. 退出, 窗口切换和低内存由系统事件唤醒
        if now >= check {
            let next = cpu_time(child);
            if private_bytes(child).is_none_or(|n| n > MAX_PRIVATE)
                || xfm_platform::Platform::is_memory_low(&crate::Windows)
                || cpu
                    .zip(next)
                    .is_none_or(|(a, b)| b.saturating_sub(a) > 2_500_000)
            {
                return;
            }
            cpu = next;
            check = now + Duration::from_secs(60);
        }
        let ms = deadline
            .min(check)
            .saturating_duration_since(now)
            .as_millis() as u32;
        // 等待期间三个句柄均有效. 内存告警, 子进程退出或系统等待失败时释放空闲项
        match unsafe { WaitForMultipleObjects(&handles, false, ms.max(1)) } {
            WAIT_OBJECT_0 | WAIT_TIMEOUT => (),
            _ => return,
        }
    }
}

pub(super) fn park(
    host: Host,
    window: NonZeroIsize,
    idle: Duration,
    priority: Option<PinnedHandler>,
    origin: Option<u64>,
) {
    if !visible(window) {
        return;
    }
    let Ok(process) = host.child.as_handle().try_clone_to_owned() else {
        return;
    };
    let life = Lifetime::new(
        Instant::now(),
        idle,
        private_bytes(HANDLE(process.as_raw_handle())),
    );
    // 两个新句柄均由本进程独占, 不继承到扩展进程. 任一创建失败则放弃复用
    let Ok(low) = (unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) })
    else {
        return;
    };
    let low = unsafe { OwnedHandle::from_raw_handle(low.0) };
    let Ok(signal) = (unsafe { CreateEventW(None, false, false, PCWSTR::null()) }) else {
        return;
    };
    let wake = Arc::new(unsafe { OwnedHandle::from_raw_handle(signal.0) });
    let old = {
        let mut state = pool();
        let now = Instant::now();
        if host.epoch != state.epoch
            || now >= life.deadline(state.background)
            || state.idle.as_ref().is_some_and(|s| {
                s.host.epoch == host.epoch && !life.may_replace(s.life, now, state.background)
            })
        {
            return;
        }
        state.idle.replace(Idle {
            host,
            key: Key { priority, origin },
            life,
            wake: wake.clone(),
        })
    };
    if let Some(old) = old {
        notify(&old);
    }
    let worker = wake.clone();
    if thread::Builder::new()
        .name("xfm-menu-idle".into())
        .spawn(move || {
            wait(&worker, process, low, window, life);
            retire(&worker);
        })
        .is_err()
    {
        retire(&wake);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_small_directed_hosts_receive_five_minutes() {
        let now = Instant::now();
        for bytes in [None, Some(0), Some(MAX_PRIVATE + 1)] {
            let item = Lifetime::new(now, KEEP_ALIVE, bytes);
            assert!(!item.extended);
            assert_eq!(item.until, now + Duration::from_secs(15));
        }
        let small = Lifetime::new(now, KEEP_ALIVE, Some(MAX_PRIVATE));
        assert!(small.extended);
        assert_eq!(small.until, now + Duration::from_secs(300));
        let full = Lifetime::new(now, Duration::from_secs(2), Some(1));
        assert!(!full.extended);
        assert_eq!(full.until, now + Duration::from_secs(2));
        let native = Lifetime::new(now, NATIVE_IDLE, Some(1));
        assert!(!native.extended);
        assert_eq!(native.until, now + NATIVE_IDLE);
    }

    #[test]
    fn temporary_focus_loss_does_not_shorten_subsequent_foreground_use() {
        let now = Instant::now();
        let pin = Lifetime::new(now, KEEP_ALIVE, Some(3 << 20));
        let first = now + Duration::from_secs(10);
        let second = now + Duration::from_secs(120);
        assert_eq!(pin.deadline(Some(first)), now + Duration::from_secs(40));
        assert_eq!(pin.deadline(None), now + ACTIVE);
        assert_eq!(pin.deadline(Some(second)), now + Duration::from_secs(150));
        assert_eq!(
            pin.deadline(Some(now + Duration::from_secs(295))),
            now + ACTIVE
        );
        let renewed = Lifetime::new(second, KEEP_ALIVE, Some(3 << 20));
        assert_eq!(renewed.deadline(None), second + ACTIVE);
    }

    #[test]
    fn an_occasional_full_menu_cannot_evict_a_lightweight_host() {
        let now = Instant::now();
        let pin = Lifetime::new(now, KEEP_ALIVE, Some(3 << 20));
        let large = Lifetime::new(now, KEEP_ALIVE, Some(MAX_PRIVATE + 1));
        let full = Lifetime::new(now, Duration::from_secs(2), Some(3 << 20));
        assert!(!full.may_replace(pin, now, None));
        assert!(!large.may_replace(pin, now, None));
        assert!(pin.may_replace(full, now, None));
        assert!(pin.may_replace(pin, now, None));
        assert!(full.may_replace(pin, now + ACTIVE, None));
        assert!(full.may_replace(pin, now + BACKGROUND, Some(now)));
    }
}
