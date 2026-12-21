use super::*;
use std::{
    io::ErrorKind,
    os::windows::{
        io::{AsHandle, AsRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HANDLE,
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_NULL,
    },
};

const LIMIT: Duration = Duration::from_millis(2500);
const CHECK: Duration = Duration::from_millis(400);
static PRIORITY_BUSY: AtomicBool = AtomicBool::new(false);
struct PrioritySlot;
impl Drop for PrioritySlot {
    fn drop(&mut self) {
        PRIORITY_BUSY.store(false, Ordering::Release);
    }
}

fn allow_command(job: &OwnedHandle) -> io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
    // 只有本次菜单进程在作业中. 同步更新限制后才允许 InvokeCommand, 即使主程序退出也不打断已开始的操作.
    unsafe {
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
    }
    Ok(())
}

fn responsive(window: NonZeroIsize, pid: u32) -> bool {
    let hwnd = HWND(window.get() as *mut _);
    // 在线程独立的监督器中限时探测菜单 STA, 不向扩展发送指针或执行命令.
    unsafe {
        owns(hwnd, pid)
            && SendMessageTimeoutW(
                hwnd,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                150,
                None,
            )
            .0 != 0
    }
}

pub(crate) fn request(
    parent: NonZeroIsize,
    at: (i32, i32),
    directory: &Path,
    paths: &[PathBuf],
    options: ShellMenuOptions,
    interaction: xfm_platform::ShellInteraction,
) -> io::Result<ShellMenuAction> {
    let wide = |p: &Path| p.as_os_str().encode_wide().collect::<Vec<_>>();
    let req = Request {
        trace: true,
        warm: false,
        extended: interaction.extended,
        custom: interaction.bridge.is_some(),
        priority: interaction.bridge.as_ref().and_then(|b| b.priority),
        pins: interaction
            .bridge
            .as_ref()
            .map(|b| b.pins.clone())
            .unwrap_or_default(),
        parent,
        pid: std::process::id(),
        at,
        directory: wide(directory),
        paths: paths.iter().map(|p| wide(p)).collect(),
        options,
        labels: XFM_ITEMS
            .iter()
            .map(|(_, label, _)| xfm_core::tr(label).to_owned())
            .collect(),
    };
    // 快速连点不同选区时, 常规菜单仍照常工作, 额外的隔离宿主最多一个.
    let _slot = if req.priority.is_some() {
        if PRIORITY_BUSY.swap(true, Ordering::AcqRel) {
            return Ok(ShellMenuAction::Dismissed);
        }
        Some(PrioritySlot)
    } else {
        None
    };
    supervise(req, &interaction)
}
// 原生模式在首帧,启用,回到窗口或切换目录后按需准备. 不定时唤醒, 不读用户选区.
// 跨窗口限频, 即使扩展加载失败, 反复切换焦点也不能触发进程风暴.
#[derive(Default)]
struct WarmGate {
    started: Option<Instant>,
    running: bool,
}
impl WarmGate {
    fn start(&mut self, now: Instant) -> bool {
        if self.running
            || self
                .started
                .is_some_and(|t| now.duration_since(t) < NATIVE_IDLE)
        {
            return false;
        }
        self.started = Some(now);
        self.running = true;
        true
    }
}
static WARM: std::sync::Mutex<WarmGate> = std::sync::Mutex::new(WarmGate {
    started: None,
    running: false,
});
fn finish_warmup() {
    WARM.lock().unwrap_or_else(|e| e.into_inner()).running = false;
}
static MENU_EPOCH: AtomicU32 = AtomicU32::new(0);
static SLOW: AtomicU32 = AtomicU32::new(0);
static FAILURES: AtomicU32 = AtomicU32::new(0);
pub(crate) fn incidents() -> (u32, u32) {
    (
        SLOW.load(Ordering::Relaxed),
        FAILURES.load(Ordering::Relaxed),
    )
}
pub(crate) fn reset_idle() {
    MENU_EPOCH.fetch_add(1, Ordering::Relaxed);
    IDLE.lock().unwrap_or_else(|e| e.into_inner()).take();
    WARM.lock().unwrap_or_else(|e| e.into_inner()).started = None;
}
pub(crate) fn warm_native(parent: NonZeroIsize, blocked: Vec<String>) {
    // 这里由 UI 线程调用, 拿不到锁或已有可复用进程时直接跳过.
    if let Ok(slot) = IDLE.try_lock() {
        if slot.as_ref().is_some_and(|s| s.until > Instant::now()) {
            return;
        }
    } else {
        return;
    }
    if !WARM
        .try_lock()
        .is_ok_and(|mut gate| gate.start(Instant::now()))
    {
        return;
    }
    let result = thread::Builder::new()
        .name("xfm-menu-warm".into())
        .spawn(move || {
            warm_local_folder(parent, blocked);
            finish_warmup();
        });
    if let Err(error) = result {
        finish_warmup();
        eprintln!("menu warm worker: {}", error.kind());
    }
}

fn warm_local_folder(parent: NonZeroIsize, blocked: Vec<String>) {
    if IDLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|slot| slot.until > Instant::now())
    {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(sample) = exe.parent() else { return };
    let Some(parent_dir) = sample.parent() else {
        return;
    };
    let Some(root) = sample.ancestors().last() else {
        return;
    };
    use std::path::{Component, Prefix};
    let local_drive = matches!(root.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)));
    if !local_drive || !matches!(crate::drive_kind(root), xfm_platform::DriveKind::Fixed) {
        return;
    }
    let req = Request {
        parent,
        pid: std::process::id(),
        at: (0, 0),
        directory: parent_dir.as_os_str().encode_wide().collect(),
        paths: vec![sample.as_os_str().encode_wide().collect()],
        options: ShellMenuOptions {
            blocked,
            ..Default::default()
        },
        custom: false,
        priority: None,
        pins: vec![],
        labels: vec![],
        extended: false,
        warm: true,
        trace: true,
    };
    let interaction = xfm_platform::ShellInteraction {
        cancel: std::sync::Arc::new(AtomicBool::new(false)),
        bridge: None,
        extended: false,
    };
    if let Err(e) = supervise(req, &interaction) {
        crate::diagnostics::failure("menu-warm", e.kind());
    }
}

const ROOT_LIMIT: Duration = Duration::from_secs(8);
const NATIVE_IDLE: Duration = Duration::from_secs(90);

struct Watch {
    phase: Stage,
    start: Instant,
    root: Duration,
    limit: Duration,
    // 首轮准备完成后不再计入用户停留时间.
    ready: Option<Duration>,
    query: Option<Duration>,
    read: Option<Duration>,
    reused: bool,
    warming: bool,
}
impl Watch {
    fn new(root: Duration, limit: Duration) -> Self {
        Self {
            phase: Stage::Start,
            start: Instant::now(),
            root,
            limit,
            ready: None,
            query: None,
            read: None,
            reused: false,
            warming: false,
        }
    }
    fn progress(&mut self, next: Stage) {
        let elapsed = self.start.elapsed();
        match next {
            Stage::Query => self.query = Some(elapsed),
            Stage::Reading => self.read = Some(elapsed),
            Stage::Choosing | Stage::Tracking if self.ready.is_none() => self.ready = Some(elapsed),
            _ => {}
        }
        self.phase = next;
    }
    fn report(&self, kind: &str, result: &io::Result<ShellMenuAction>, cancelled: bool) {
        if cancelled {
            return;
        }
        let failure = result.as_ref().err();
        let elapsed = self.ready.unwrap_or_else(|| self.start.elapsed());
        if failure.is_none() && elapsed < Duration::from_secs(1) {
            return;
        }
        // 仅对慢查询或失败做计数. 正常菜单无需额外采样, 不记录选区.
        if kind != "pin" {
            let count = if failure.is_none() { &SLOW } else { &FAILURES };
            count.fetch_add(1, Ordering::Relaxed);
        }
        let elapsed_ms = |time: Option<Duration>| time.map(|t| t.as_millis() as i64).unwrap_or(-1);
        crate::diagnostics::menu_event(
            failure.is_none(),
            &format!(
                "mode={kind} stage={:?} reused={} query_start_ms={} query_end_ms={} ready_ms={} total_ms={} result={:?} code={:?}",
                self.phase,
                self.reused,
                elapsed_ms(self.query),
                elapsed_ms(self.read),
                elapsed_ms(self.ready),
                self.start.elapsed().as_millis(),
                failure.map(io::Error::kind),
                failure.and_then(io::Error::raw_os_error)
            ),
        );
    }
}

// 全进程最多保留一个空闲宿主. 交接只发生在完整的 Done 之后, 超时和已调用外部命令的宿主绝不复用.
struct Host {
    epoch: u32,
    blocked: Vec<String>,
    child: Child,
    job: OwnedHandle,
}
type Checkout = mpsc::SyncSender<Host>;
struct Idle {
    until: Instant,
    send: mpsc::SyncSender<Checkout>,
}
static IDLE: std::sync::Mutex<Option<Idle>> = std::sync::Mutex::new(None);
const KEEP_ALIVE: Duration = Duration::from_secs(15);

impl Host {
    fn acquire(watch: &mut Watch, blocked: &[String]) -> io::Result<Self> {
        let epoch = MENU_EPOCH.load(Ordering::Relaxed);
        let idle = IDLE.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(idle) = idle {
            let (send, get) = mpsc::sync_channel(1);
            if idle.until > Instant::now()
                && idle.send.send(send).is_ok()
                && let Ok(mut host) = get.recv_timeout(Duration::from_millis(100))
                && host.epoch == epoch
                && host.blocked == blocked
                && host.child.try_wait()?.is_none()
            {
                watch.reused = true;
                return Ok(host);
            }
        }
        let mut child = Command::new(std::env::current_exe()?)
            .arg(FLAG)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let job = crate::shell_worker::job_for(&child).inspect_err(|_| {
            let _ = child.kill();
        })?;
        Ok(Self {
            epoch,
            child,
            job,
            blocked: blocked.to_vec(),
        })
    }

    fn park(self, idle_for: Duration) {
        let epoch = self.epoch;
        // 新宿主替换空闲项会断开旧通道. 空闲超时后线程和作业句柄一起释放.
        let (send, wait) = mpsc::sync_channel::<Checkout>(1);
        if thread::Builder::new()
            .name("xfm-menu-idle".into())
            .spawn(move || {
                if let Ok(reply) = wait.recv_timeout(idle_for) {
                    let _ = reply.send(self);
                }
            })
            .is_ok()
        {
            let mut slot = IDLE.lock().unwrap_or_else(|e| e.into_inner());
            // 切换策略前已在运行的预热任务或菜单不能重新进入空闲池.
            if MENU_EPOCH.load(Ordering::Relaxed) != epoch {
                return;
            }
            *slot = Some(Idle {
                until: Instant::now() + idle_for,
                send,
            });
        }
    }
}

fn supervise(
    request: Request,
    interaction: &xfm_platform::ShellInteraction,
) -> io::Result<ShellMenuAction> {
    let (mode, root, idle) = if request.warm {
        ("warm", LIMIT, NATIVE_IDLE)
    } else if request.priority.is_some() {
        ("pin", LIMIT, KEEP_ALIVE)
    } else if request.custom {
        ("custom", ROOT_LIMIT, KEEP_ALIVE)
    } else {
        ("native", LIMIT, NATIVE_IDLE)
    };
    let mut watch = Watch::new(root, LIMIT);
    watch.warming = request.warm;
    let result = run_host(request, interaction, &mut watch, idle);
    if mode != "warm" {
        watch.report(mode, &result, interaction.cancel.load(Ordering::Acquire));
    }
    result
}

fn run_host(
    request: Request,
    interaction: &xfm_platform::ShellInteraction,
    watch: &mut Watch,
    idle: Duration,
) -> io::Result<ShellMenuAction> {
    let cancel = &*interaction.cancel;
    if cancel.load(Ordering::Acquire) {
        return Ok(ShellMenuAction::Dismissed);
    }
    let parent = HWND(request.parent.get() as *mut _);
    let warm = request.warm;
    let mut host = Host::acquire(watch, &request.options.blocked)?;
    let child = &mut host.child;
    let pid = child.id();
    let ack = child.stdin.as_mut().ok_or(ErrorKind::BrokenPipe)?;
    let mut input = std::fs::File::from(ack.as_handle().try_clone_to_owned()?);
    let mut output = std::fs::File::from(
        child
            .stdout
            .as_ref()
            .ok_or(ErrorKind::BrokenPipe)?
            .as_handle()
            .try_clone_to_owned()?,
    );
    // 仅向本次启动的子进程授予弹出原生菜单所需的前台资格.
    unsafe {
        if !warm {
            let _ = AllowSetForegroundWindow(pid);
        }
    }
    let (tx, rx) = mpsc::sync_channel(1);
    // 写请求和读不完整的帧也必须受时限保护. 在父进程保留一个写端用于命令握手.
    thread::Builder::new()
        .name("xfm-menu-pipe".into())
        .spawn(move || {
            if let Err(error) = write(&mut input, &request, MAX_REQUEST) {
                let _ = tx.send(Err(error));
                return;
            }
            loop {
                let msg = read::<Event>(&mut output, MAX_REPLY);
                let stop = !matches!(
                    msg,
                    Ok(Event::Stage(_)
                        | Event::Tracking(_)
                        | Event::Pins(_)
                        | Event::Rows(..)
                        | Event::Invoke)
                );
                if tx.send(msg).is_err() || stop {
                    break;
                }
            }
        })?;
    let action = monitor(
        parent,
        pid,
        &host.job,
        ack,
        rx,
        (cancel, interaction.bridge.as_ref()),
        watch,
    )?;
    if !matches!(
        action,
        ShellMenuAction::Invoked | ShellMenuAction::Properties | ShellMenuAction::Unconfirmed
    ) && !cancel.load(Ordering::Acquire)
        && owns(parent, std::process::id())
    {
        host.park(idle)
    }
    Ok(action)
}

fn present_properties(parent: HWND, sheet: HWND, pid: u32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, HWND_TOP, HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
    };
    // 用户点菜单时可能已经撤销了宿主启动时的前台授权. 由收到点击的 XFM
    // 在属性页实际出现时激活一次, 用户已切走时不抢焦点.
    if !owns(parent, std::process::id()) || !owns(sheet, pid) {
        return;
    }
    // 两个 HWND 仅在本次授权的命令中借用. 跨进程只异步调整层级, 不连接输入队列.
    unsafe {
        let front = GetForegroundWindow();
        if IsIconic(parent).as_bool() || (front != parent && front != sheet && !owns(front, pid)) {
            return;
        }
        let pinned = GetWindowLongW(parent, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        let top = if pinned { HWND_TOPMOST } else { HWND_TOP };
        let _ = SetWindowPos(
            sheet,
            Some(top),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE,
        );
        if front != sheet {
            let _ = SetForegroundWindow(sheet);
        }
    }
}

fn monitor(
    parent: HWND,
    pid: u32,
    job: &OwnedHandle,
    ack: &mut impl Write,
    rx: mpsc::Receiver<io::Result<Event>>,
    (cancel, bridge): (&AtomicBool, Option<&xfm_platform::ShellBridge>),
    watch: &mut Watch,
) -> io::Result<ShellMenuAction> {
    let mut tracking = None;
    let mut warned = false;
    let mut chosen = false;
    let mut last = Instant::now();
    loop {
        let limit = if watch.ready.is_none() {
            watch.root
        } else {
            watch.limit
        };
        let tick = if tracking.is_none() && bridge.is_some() {
            Duration::from_millis(45)
        } else {
            CHECK
        };
        let timeout = tick.min(limit.saturating_sub(last.elapsed()));
        let event = match rx.recv_timeout(timeout) {
            Ok(msg) => msg?,
            Err(RecvTimeoutError::Disconnected) => return Err(ErrorKind::BrokenPipe.into()),
            Err(RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::Acquire) || !owns(parent, std::process::id()) {
                    return Ok(ShellMenuAction::Dismissed);
                }
                // 选择时间不限. 只要消息循环正常, 用户可以一直停留在菜单上.
                if tracking.is_some_and(|hwnd| responsive(hwnd, pid)) {
                    last = Instant::now();
                }
                if !warned
                    && watch.ready.is_none()
                    && watch.root > watch.limit
                    && last.elapsed() >= watch.limit
                    && let Some(bridge) = bridge
                {
                    warned = true;
                    if !(bridge.rows)(xfm_platform::SHELL_READING, Vec::new()) {
                        cancel.store(true, Ordering::Release);
                        return Ok(ShellMenuAction::Dismissed);
                    }
                }
                if last.elapsed() >= limit {
                    return Err(ErrorKind::TimedOut.into());
                }
                continue;
            }
        };
        // 预热阶段不允许任何显示或执行握手, 即使读到错误顺序的消息.
        if watch.warming
            && !matches!(
                &event,
                Event::Stage(_) | Event::Done(ShellMenuAction::Dismissed, _) | Event::Failed(_)
            )
        {
            return Err(ErrorKind::InvalidData.into());
        }
        match event {
            Event::Stage(step)
                if watch.ready.is_none()
                    && matches!(
                        (watch.phase, step),
                        (Stage::Start, Stage::Binding)
                            | (Stage::Binding, Stage::Query)
                            | (Stage::Query, Stage::Reading)
                            | (Stage::Reading, Stage::Commands)
                    ) =>
            {
                if cancel.load(Ordering::Acquire) || !owns(parent, std::process::id()) {
                    return Ok(ShellMenuAction::Dismissed);
                }
                watch.progress(step);
            }
            Event::Pins(rows) if !chosen => {
                let bridge = bridge.ok_or(ErrorKind::InvalidData)?;
                if cancel.load(Ordering::Acquire) || !(bridge.rows)(xfm_platform::EARLY_PINS, rows)
                {
                    return Ok(ShellMenuAction::Dismissed);
                }
            }
            Event::Rows(parent_id, rows) if bridge.is_some() && !chosen => {
                let bridge = bridge.ok_or(ErrorKind::InvalidData)?;
                watch.progress(Stage::Choosing);
                let offered = (bridge.rows)(parent_id, rows);
                let id = loop {
                    if !offered
                        || cancel.load(Ordering::Acquire)
                        || !owns(parent, std::process::id())
                    {
                        break 0;
                    }
                    match bridge.choice.recv_timeout(Duration::from_millis(200)) {
                        Ok(id) => break id,
                        Err(RecvTimeoutError::Disconnected) => break 0,
                        Err(RecvTimeoutError::Timeout) => {
                            // 选择期间宿主意外退出时, 只令当前扩展区失效.
                            if !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                                return Err(ErrorKind::BrokenPipe.into());
                            }
                        }
                    }
                };
                chosen = (1..0x10000).contains(&id);
                ack.write_all(&id.to_le_bytes())?;
                if id == 0 {
                    // 用户已经关闭菜单, 且尚未授权外部命令. 只在收到完整退出确认后复用.
                    // 扩展可能卡在释放 COM 对象, 不再为此占满整个加载时限.
                    match rx.recv_timeout(limit.min(Duration::from_millis(200))) {
                        Ok(Ok(Event::Done(ShellMenuAction::Dismissed, labels))) => {
                            for label in labels {
                                catalog::remember(&label)
                            }
                        }
                        _ => cancel.store(true, Ordering::Release),
                    }
                    return Ok(ShellMenuAction::Dismissed);
                }
                watch.progress(if chosen {
                    Stage::Invoking
                } else {
                    Stage::Submenu
                });
                last = Instant::now();
            }
            Event::Tracking(handle)
                if bridge.is_none()
                    && tracking.is_none()
                    && owns(HWND(handle.get() as *mut _), pid) =>
            {
                if cancel.load(Ordering::Acquire) {
                    return Ok(ShellMenuAction::Dismissed);
                }
                ack.write_all(&[1])?;
                watch.progress(Stage::Tracking);
                tracking = Some(handle);
                last = Instant::now();
            }
            Event::Invoke if tracking.is_some() || chosen => {
                if cancel.load(Ordering::Acquire) || !owns(parent, std::process::id()) {
                    return Ok(ShellMenuAction::Dismissed);
                }
                watch.progress(Stage::Invoking);
                allow_command(job)?;
                ack.write_all(&[1])?;
                // 从此不再回收进程或弹备用菜单, 也不能把未知结果当成失败重试.
                return Ok(match rx.recv_timeout(Duration::from_secs(60)) {
                    Ok(Ok(Event::PropertySheet(handle, labels))) => {
                        present_properties(parent, HWND(handle.get() as *mut _), pid);
                        for label in labels {
                            catalog::remember(&label)
                        }
                        ShellMenuAction::Properties
                    }
                    Ok(Ok(Event::Done(ShellMenuAction::Invoked, labels))) => {
                        for label in labels {
                            catalog::remember(&label)
                        }
                        ShellMenuAction::Invoked
                    }
                    _ => ShellMenuAction::Unconfirmed,
                });
            }
            Event::Done(action, labels) => {
                for label in labels {
                    catalog::remember(&label);
                }
                return Ok(action);
            }
            Event::Failed(code) => {
                return Err(code
                    .map(io::Error::from_raw_os_error)
                    .unwrap_or_else(|| io::Error::other("Shell menu failed")));
            }
            _ => return Err(ErrorKind::InvalidData.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Child;

    // 只创建空窗口和本工作区的隔离测试进程, 不注册或调用机器上的 Shell 扩展.
    struct Fixture {
        window: HWND,
        child: Child,
    }
    impl Fixture {
        fn new() -> Self {
            // 测试线程拥有该隐藏窗口, Drop 在同一线程销毁.
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "shell_worker::process::tests::stall",
                ])
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            Self { window, child }
        }
        fn tracking(&self) -> Event {
            Event::Tracking(NonZeroIsize::new(self.window.0 as isize).unwrap())
        }
        fn observe(
            &self,
            rx: mpsc::Receiver<io::Result<Event>>,
            cancel: bool,
            ack: &mut Vec<u8>,
        ) -> io::Result<ShellMenuAction> {
            let job = crate::shell_worker::job_for(&self.child).unwrap();
            monitor(
                self.window,
                std::process::id(),
                &job,
                ack,
                rx,
                (&AtomicBool::new(cancel), None),
                &mut Watch::new(Duration::from_millis(60), Duration::from_millis(60)),
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            // 窗口始终属于运行该用例的线程.
            unsafe {
                DestroyWindow(self.window).unwrap();
            }
        }
    }

    #[test]
    fn slow_root_gets_one_notice_and_can_still_deliver_the_real_rows() {
        let test = Fixture::new();
        let job = crate::shell_worker::job_for(&test.child).unwrap();
        let (tx, rx) = mpsc::channel();
        let (send, choice) = mpsc::sync_channel(1);
        drop(send);
        let (observed, log) = mpsc::channel();
        let bridge = xfm_platform::ShellBridge {
            priority: None,
            pins: vec![],
            choice,
            rows: Box::new(move |id, _| observed.send(id).is_ok()),
        };
        tx.send(Ok(Event::Stage(Stage::Binding))).unwrap();
        tx.send(Ok(Event::Stage(Stage::Query))).unwrap();
        let thread = thread::spawn(move || {
            // 收到软提示才继续, 不依赖线程调度刚好落在某个时间窗.
            assert_eq!(
                log.recv_timeout(Duration::from_secs(3)).unwrap(),
                xfm_platform::SHELL_READING
            );
            tx.send(Ok(Event::Stage(Stage::Reading))).unwrap();
            tx.send(Ok(Event::Rows(0, vec![]))).unwrap();
            assert_eq!(log.recv_timeout(Duration::from_secs(3)).unwrap(), 0);
            tx.send(Ok(Event::Done(ShellMenuAction::Dismissed, vec![])))
                .unwrap();
        });
        let mut ack = vec![];
        let mut watch = Watch::new(Duration::from_secs(3), Duration::from_millis(100));
        let result = monitor(
            test.window,
            std::process::id(),
            &job,
            &mut ack,
            rx,
            (&AtomicBool::new(false), Some(&bridge)),
            &mut watch,
        );
        thread.join().unwrap();
        assert!(matches!(result, Ok(ShellMenuAction::Dismissed)));
        assert!(watch.ready.is_some());
        assert_eq!(ack, 0u32.to_le_bytes());
    }

    #[test]
    fn extension_submenu_still_has_the_shorter_deadline() {
        let test = Fixture::new();
        let job = crate::shell_worker::job_for(&test.child).unwrap();
        let (tx, rx) = mpsc::channel();
        let (send, choice) = mpsc::sync_channel(1);
        send.send(0x10001).unwrap();
        let bridge = xfm_platform::ShellBridge {
            priority: None,
            pins: vec![],
            choice,
            rows: Box::new(|_, _| true),
        };
        tx.send(Ok(Event::Rows(0, vec![]))).unwrap();
        let mut ack = vec![];
        let mut watch = Watch::new(Duration::from_secs(5), Duration::from_millis(70));
        let result = monitor(
            test.window,
            std::process::id(),
            &job,
            &mut ack,
            rx,
            (&AtomicBool::new(false), Some(&bridge)),
            &mut watch,
        );
        assert!(matches!(result,Err(e) if e.kind()==ErrorKind::TimedOut));
        assert_eq!(watch.phase, Stage::Submenu);
        assert!(watch.start.elapsed() < Duration::from_secs(3));
        assert_eq!(ack, 0x10001u32.to_le_bytes());
    }
    #[test]
    fn invalid_stage_transitions_do_not_authorize_anything() {
        let test = Fixture::new();
        let (tx, rx) = mpsc::channel();
        for _ in 0..2 {
            tx.send(Ok(Event::Stage(Stage::Binding))).unwrap();
        }
        let mut ack = vec![];
        assert!(
            matches!(test.observe(rx,false,&mut ack),Err(e) if e.kind()==ErrorKind::InvalidData)
        );
        assert!(ack.is_empty());
    }

    #[test]
    fn foreground_and_navigation_share_a_bounded_warmup() {
        let now = Instant::now();
        let mut gate = WarmGate::default();
        assert!(gate.start(now));
        assert!(!gate.start(now + NATIVE_IDLE)); // 仍在运行
        gate.running = false;
        assert!(!gate.start(now + NATIVE_IDLE / 2));
        assert!(gate.start(now + NATIVE_IDLE));
        assert!(!gate.start(now + NATIVE_IDLE));
    }

    #[test]
    fn warmup_never_acknowledges_a_popup_or_command() {
        let test = Fixture::new();
        let job = crate::shell_worker::job_for(&test.child).unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(test.tracking())).unwrap();
        let mut ack = vec![];
        let mut watch = Watch::new(LIMIT, LIMIT);
        watch.warming = true;
        let result = monitor(
            test.window,
            std::process::id(),
            &job,
            &mut ack,
            rx,
            (&AtomicBool::new(false), None),
            &mut watch,
        );
        assert!(matches!(result,Err(e) if e.kind()==ErrorKind::InvalidData));
        assert!(ack.is_empty());
    }
    #[test]
    fn stalled_query_times_out_and_only_reaps_its_host() {
        let mut test = Fixture::new();
        let (_tx, rx) = mpsc::channel();
        assert!(test.child.try_wait().unwrap().is_none());
        let start = Instant::now();
        assert!(
            matches!(test.observe(rx,false,&mut vec![]),Err(e) if e.kind()==ErrorKind::TimedOut)
        );
        // 作业句柄关闭时 Windows 可返回退出码 0. 测量实际退出时间, 而非猜测退出码.
        let _ = test.child.wait().unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn live_popup_can_stay_open_beyond_preparation_limit() {
        let test = Fixture::new();
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(test.tracking())).unwrap();
        let sender = thread::spawn(move || {
            thread::sleep(Duration::from_millis(220));
            tx.send(Ok(Event::Done(ShellMenuAction::Rename, vec![])))
                .unwrap();
        });
        let mut ack = vec![];
        assert!(matches!(
            test.observe(rx, false, &mut ack),
            Ok(ShellMenuAction::Rename)
        ));
        assert_eq!(ack, [1]);
        sender.join().unwrap();
    }

    #[test]
    fn cancellation_and_out_of_order_invocation_never_authorize_commands() {
        for cancel in [true, false] {
            let test = Fixture::new();
            let (tx, rx) = mpsc::channel();
            if cancel {
                tx.send(Ok(test.tracking())).unwrap();
            }
            tx.send(Ok(Event::Invoke)).unwrap();
            let mut ack = vec![];
            let result = test.observe(rx, cancel, &mut ack);
            assert!(if cancel {
                matches!(result, Ok(ShellMenuAction::Dismissed))
            } else {
                result.is_err()
            });
            assert!(ack.is_empty());
        }
    }

    #[test]
    fn properties_return_without_refresh_or_reclaiming_the_host() {
        let mut test = Fixture::new();
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(test.tracking())).unwrap();
        tx.send(Ok(Event::Invoke)).unwrap();
        tx.send(Ok(Event::PropertySheet(
            NonZeroIsize::new(test.window.0 as isize).unwrap(),
            vec![],
        )))
        .unwrap();
        let mut ack = vec![];
        assert!(matches!(
            test.observe(rx, false, &mut ack),
            Ok(ShellMenuAction::Properties)
        ));
        assert_eq!(ack, [1, 1]);
        assert!(test.child.try_wait().unwrap().is_none());
    }

    #[test]
    fn lost_command_reply_neither_retries_nor_kills_an_authorized_host() {
        let mut test = Fixture::new();
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(test.tracking())).unwrap();
        tx.send(Ok(Event::Invoke)).unwrap();
        drop(tx);
        let mut ack = vec![];
        assert!(matches!(
            test.observe(rx, false, &mut ack),
            Ok(ShellMenuAction::Unconfirmed)
        ));
        assert_eq!(ack, [1, 1]);
        thread::sleep(Duration::from_millis(50));
        assert!(test.child.try_wait().unwrap().is_none());
    }

    #[test]
    fn unacknowledged_close_never_returns_a_busy_host_to_the_pool() {
        let fixture = Fixture::new();
        let job = crate::shell_worker::job_for(&fixture.child).unwrap();
        let (tx, rx) = mpsc::channel();
        let (send, choice) = mpsc::sync_channel(1);
        drop(send);
        let bridge = xfm_platform::ShellBridge {
            priority: None,
            pins: vec![],
            choice,
            rows: Box::new(|_, _| true),
        };
        tx.send(Ok(Event::Rows(0, vec![]))).unwrap();
        let mut ack = Vec::new();
        let cancel = AtomicBool::new(false);
        let result = monitor(
            fixture.window,
            std::process::id(),
            &job,
            &mut ack,
            rx,
            (&cancel, Some(&bridge)),
            &mut Watch::new(Duration::from_secs(2), Duration::from_secs(2)),
        );
        assert!(matches!(result, Ok(ShellMenuAction::Dismissed)));
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(ack, 0u32.to_le_bytes());
    }

    #[test]
    fn dropped_custom_menu_tells_host_to_close_without_invoking() {
        let fixture = Fixture::new();
        let job = crate::shell_worker::job_for(&fixture.child).unwrap();
        let (tx, rx) = mpsc::channel();
        let (send, choice) = mpsc::sync_channel(1);
        drop(send);
        let bridge = xfm_platform::ShellBridge {
            priority: None,
            pins: vec![],
            choice,
            rows: Box::new(|parent, _| parent == 0),
        };
        tx.send(Ok(Event::Rows(0, vec![]))).unwrap();
        let reply = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            let _ = tx.send(Ok(Event::Done(ShellMenuAction::Dismissed, vec![])));
        });
        let mut ack = Vec::new();
        let result = monitor(
            fixture.window,
            std::process::id(),
            &job,
            &mut ack,
            rx,
            (&AtomicBool::new(false), Some(&bridge)),
            &mut Watch::new(Duration::from_secs(2), Duration::from_secs(2)),
        );
        reply.join().unwrap();
        assert!(matches!(result, Ok(ShellMenuAction::Dismissed)));
        assert_eq!(ack, 0u32.to_le_bytes());
    }
    #[test]
    fn truncated_or_oversized_frames_do_not_construct_actions() {
        let mut bytes = Vec::new();
        write(
            &mut bytes,
            &Event::Done(ShellMenuAction::Delete { permanent: true }, vec![]),
            MAX_REPLY,
        )
        .unwrap();
        bytes.pop();
        assert!(read::<Event>(&mut &bytes[..], MAX_REPLY).is_err());
        assert!(read::<Event>(&mut &u32::MAX.to_le_bytes()[..], MAX_REPLY).is_err());
    }
}
