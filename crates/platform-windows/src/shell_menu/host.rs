//! 原生菜单在隔离进程内串行运行. 不复用图标进程, 不让挂起的插件占住主窗口或后台文件任务.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::windows::ffi::OsStringExt,
};
use windows::{
    Win32::{
        Graphics::Gdi::ClientToScreen,
        System::Ole::{OleInitialize, OleUninitialize},
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetForegroundWindow, GetWindowThreadProcessId,
                IsIconic, SetForegroundWindow, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::w,
};
mod supervisor;
pub(crate) use supervisor::{incidents, request, reset_idle, window_active};

const FLAG: &str = "--xfm-private-menu-host";
const MAX_REQUEST: usize = 16 * 1024 * 1024;
const MAX_REPLY: usize = 512 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    parent: NonZeroIsize,
    pid: u32,
    at: (i32, i32),
    directory: Vec<u16>,
    paths: Vec<Vec<u16>>,
    options: ShellMenuOptions,
    extended: bool,
    custom: bool,
    #[serde(default)]
    origin: Option<u64>,
    priority: Option<xfm_platform::PinnedHandler>,
    #[serde(default)]
    cascade: Option<String>,
    labels: Vec<String>,
    #[serde(default)]
    trace: bool,
}

#[derive(Serialize, Deserialize)]
enum Event {
    Stage(Stage),
    Tracking(NonZeroIsize),
    Rows(u32, Vec<xfm_platform::ShellRow>),
    Invoke,
    PropertySheet(NonZeroIsize, Vec<String>),
    Done(ShellMenuAction, Vec<String>),
    Failed(Option<i32>),
}

// 进度只标记阶段, 不传文件名,扩展名或选区. 阶段变化不重置总时限.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Stage {
    Start,
    Binding,
    Fallback,
    Query,
    Reading,
    Commands,
    Choosing,
    Submenu,
    Tracking,
    Invoking,
}
pub(super) fn stage(enabled: bool, stage: Stage) -> Result<()> {
    if enabled {
        event(Event::Stage(stage))?;
    }
    Ok(())
}

fn write(out: &mut impl Write, data: &impl Serialize, limit: usize) -> io::Result<()> {
    let data = serde_json::to_vec(data)?;
    if data.len() > limit {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    out.write_all(&(data.len() as u32).to_le_bytes())?;
    out.write_all(&data)?;
    out.flush()
}

fn read<T: serde::de::DeserializeOwned>(input: &mut impl Read, limit: usize) -> io::Result<T> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let size = u32::from_le_bytes(header) as usize;
    if size > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

fn event(message: Event) -> io::Result<()> {
    write(&mut io::stdout().lock(), &message, MAX_REPLY)
}

fn owns(handle: HWND, pid: u32) -> bool {
    let mut owner = 0;
    // 仅查询句柄, 每次跨进程使用前核对所属进程.
    unsafe { GetWindowThreadProcessId(handle, Some(&mut owner)) != 0 && owner == pid }
}

pub(super) struct Owner {
    pub(super) window: HWND,
    pub(super) point: POINT,
    parent: HWND,
    pid: u32,
}

impl Owner {
    fn new(request: &Request) -> Result<Self> {
        let parent = HWND(request.parent.get() as *mut _);
        let mut point = POINT {
            x: request.at.0,
            y: request.at.1,
        };
        // STA 私有的顶层工具窗口处理菜单消息. 不给主窗口跨线程挂子类或连接输入队列.
        unsafe {
            if !owns(parent, request.pid) || !ClientToScreen(parent, &mut point).as_bool() {
                return Err(windows::Win32::Foundation::E_ABORT.into());
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP,
                point.x,
                point.y,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            Ok(Self {
                window,
                point,
                parent,
                pid: request.pid,
            })
        }
    }

    pub(super) fn begin(&self) -> Result<bool> {
        let handle = NonZeroIsize::new(self.window.0 as isize)
            .ok_or(windows::Win32::Foundation::E_HANDLE)?;
        // 准备期间切走或最小化时不在其他应用上弹出过期菜单.
        unsafe {
            let foreground = GetForegroundWindow();
            if !owns(self.parent, self.pid)
                || IsIconic(self.parent).as_bool()
                || (!foreground.is_invalid() && foreground != self.parent)
            {
                return Ok(false);
            }
            authorize(Event::Tracking(handle))?;
            let _ = SetForegroundWindow(self.window);
        }
        Ok(true)
    }

    pub(super) fn restore(&self) {
        // 只在前台仍属于本菜单时归还焦点, 不抢其他应用焦点.
        unsafe {
            if GetForegroundWindow() == self.window && owns(self.parent, self.pid) {
                let _ = SetForegroundWindow(self.parent);
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // 创建和释放均在同一 STA, 子类已经先于窗口移除.
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

// 只发送行信息, 在 STA 上等待本次菜单的选择或关闭消息.
pub(super) fn present(parent: u32, rows: Vec<xfm_platform::ShellRow>) -> Result<u32> {
    event(Event::Rows(parent, rows))?;
    Ok(wait_with_messages(|| {
        let mut bytes = [0; 4];
        io::stdin().lock().read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    })?)
}
// 必须先由父进程解除超时回收再执行用户选择的 Shell 命令. 管道断开则放弃执行.
pub(super) fn before_invoke() -> Result<()> {
    authorize(Event::Invoke)
}
fn authorize(msg: Event) -> Result<()> {
    let mut ack = [0];
    if event(msg).is_err() || io::stdin().read_exact(&mut ack).is_err() || ack != [1] {
        return Err(windows::Win32::Foundation::E_ABORT.into());
    }
    Ok(())
}

// 复用 STA 时也要处理 Shell 隐藏窗口的消息. 仅在两次菜单之间交给读线程,
// 收齐一帧并退出后, STA 才能读本次的授权字节. 空闲时等待内核事件, 不轮询.
fn wait_with_messages<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
        System::Threading::INFINITE,
        UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
            PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_QUIT,
        },
    };
    let reader = std::thread::Builder::new()
        .name("xfm-menu-wait".into())
        .spawn(work)?;
    let handles = [HANDLE(reader.as_raw_handle())];
    loop {
        // 线程句柄由 reader 持有直至等待结束. 只在创建窗口的 STA 分发自己的消息.
        unsafe {
            match MsgWaitForMultipleObjectsEx(
                Some(&handles),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            ) {
                WAIT_OBJECT_0 => {
                    return reader
                        .join()
                        .map_err(|_| io::Error::other("Menu pipe stopped"))?;
                }
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => {}
            }
            let mut msg = MSG::default();
            if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

// Shell 的 properties 命令即使带 NOASYNC 也可能在另一线程创建属性页.
// 只跟踪本次独占宿主的可见对话框, 不依赖本地化标题或具体的文件名.
fn property_window() -> Option<HWND> {
    use windows::{
        Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, IsWindowVisible},
        core::BOOL,
    };
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        if owns(hwnd, std::process::id()) && unsafe { IsWindowVisible(hwnd).as_bool() } {
            let mut name = [0; 16];
            // EnumWindows 在本线程同步回调, found 仅在本次枚举期间由回调访问.
            unsafe {
                let n = GetClassNameW(hwnd, &mut name);
                if name[..n as usize]
                    .iter()
                    .copied()
                    .eq("#32770".encode_utf16())
                {
                    *(param.0 as *mut Option<HWND>) = Some(hwnd);
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }
    let mut found = None;
    // found 是栈上的返回槽, 系统不会保留其指针.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(std::ptr::from_mut(&mut found) as isize));
    }
    found
}

// 独立宿主只执行一次已授权的 Shell 命令. 某些扩展 (例如图片旋转) 即使指定
// NOASYNC 仍会在 InvokeCommand 返回后继续写文件. 引用计数必须活到最后一次 Release
static SHELL_REFS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub(super) fn invoke_with_refs(invoke: impl FnOnce() -> Result<()>) -> Result<()> {
    use windows::Win32::UI::Shell::{SHCreateThreadRef, SHSetInstanceExplorer, SHSetThreadRef};
    // 仅在菜单进程主 STA 安装. 局部 COM 引用持有到撤销两个注册之后
    unsafe {
        let mut reference = None;
        SHCreateThreadRef(SHELL_REFS.as_ptr(), &mut reference)?;
        SHSetThreadRef(reference.as_ref())?;
        SHSetInstanceExplorer(reference.as_ref());
        let result = invoke();
        SHSetInstanceExplorer(None);
        let cleared = SHSetThreadRef(None);
        result.and(cleared)
    }
}

fn wait_for_shell_refs() -> io::Result<()> {
    use std::sync::atomic::Ordering;
    if SHELL_REFS.load(Ordering::Acquire) == 0 {
        return Ok(());
    }
    // 仅已获授权的宿主等待, 主窗口仍可操作. 不因超时中断正在写文件的命令
    wait_with_messages(|| {
        while SHELL_REFS.load(Ordering::Acquire) != 0 {
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        Ok(())
    })
}

fn wait_for_properties(labels: Vec<String>) -> io::Result<()> {
    use std::time::{Duration, Instant};
    // 等待期间 STA 继续处理 COM 和窗口消息. 只限制等待创建的时间,
    // 用户查看或修改属性没有超时. 关闭后退出宿主, 不把它交回菜单池.
    wait_with_messages(move || {
        let start = Instant::now();
        let sheet = loop {
            if let Some(hwnd) = property_window() {
                break hwnd;
            }
            if start.elapsed() >= Duration::from_secs(10) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        // 看到窗口才确认成功. 主窗口退出或管道断开也不能中止用户正在编辑的属性页.
        let handle = NonZeroIsize::new(sheet.0 as isize).ok_or(io::ErrorKind::InvalidData)?;
        let reply = event(Event::PropertySheet(handle, labels));
        while owns(sheet, std::process::id()) {
            std::thread::sleep(Duration::from_millis(250));
        }
        reply
    })
}

fn run(request: Request) -> io::Result<bool> {
    let path = |s: &[u16]| PathBuf::from(OsString::from_wide(s));
    let directory = path(&request.directory);
    let paths = request.paths.iter().map(|s| path(s)).collect::<Vec<_>>();
    if !directory.is_absolute()
        || paths.iter().any(|p| !p.is_absolute())
        || request.directory.contains(&0)
        || request.paths.iter().any(|p| p.contains(&0))
        || (request.priority.is_some() && !request.custom)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // 每次重新创建菜单和拥有者, 不跨请求保留选区或菜单接口.
    stage(request.trace, Stage::Binding)?;
    filter::install(&request.options.blocked)?;
    let owner = Owner::new(&request)?;
    if let Some(label) = &request.cascade
        && (request.priority.is_none()
            || request.extended
            || paths.is_empty()
            || paths.len() > 64
            || !same_parent(&paths)
            || !xfm_platform::registered_menu_name(label))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let action = show(
        &owner,
        &directory,
        &paths,
        request.options,
        &request.labels,
        Query {
            trace: request.trace,
            custom: request.custom,
            origin: request.origin,
            extended: request.extended,
            priority: request.priority,
            cascade: request.cascade,
        },
    );
    // 菜单对象先释放, 避免等待扩展自己持有的引用. 即使命令报错也不截断已启动的工作
    wait_for_shell_refs()?;
    let action = action?;
    if matches!(action, ShellMenuAction::Properties) {
        wait_for_properties(catalog::observed())?;
        return Ok(false);
    }
    event(Event::Done(action, catalog::observed()))?;
    Ok(!matches!(action, ShellMenuAction::Invoked))
}

pub fn run_if_requested() -> bool {
    if std::env::args_os().nth(1).is_none_or(|a| a != FLAG) {
        return false;
    }
    crate::worker_ready();
    let first = read(&mut io::stdin().lock(), MAX_REQUEST);
    // 仅在专用进程主线程初始化一次, 所有菜单和 COM 对象均在同一 STA 上释放.
    let initialized = unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)
    };
    if let Err(error) = initialized {
        let _ = event(Event::Failed(Some(error.code().0)));
        return true;
    }
    let mut result = first.and_then(run);
    while matches!(result, Ok(true)) {
        result = wait_with_messages(|| read(&mut io::stdin().lock(), MAX_REQUEST)).and_then(run);
    }
    if let Err(error) = result {
        let _ = event(Event::Failed(error.raw_os_error()));
    }
    // 与同一线程上成功的 OleInitialize 配对.
    unsafe { OleUninitialize() };
    true
}
