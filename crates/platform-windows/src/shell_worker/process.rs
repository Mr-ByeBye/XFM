use super::{FLAG, read_frame, write_frame};
use std::{
    io::{self, ErrorKind},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::{
        OnceLock,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
    },
    core::PCWSTR,
};

// 按类别各最多一个子进程. 热路径复用匿名管道, 空闲回收进程和读写线程
pub(super) static BIN: Service = Service::new("recycle-list", 20, 3);
pub(super) static PROGRESS: Service = Service::new("taskbar", 3, 10);
pub(super) static LINKS: Service = Service::new("links", 3, 8);
pub(super) static ICONS: Service = Service::new("icons", 3, 12);

pub(super) static DEVICES: Service = Service::new("devices", 7, 4);
struct Call {
    frame: Vec<u8>,
    deadline: Instant,
    reply: SyncSender<io::Result<Vec<u8>>>,
}
pub(super) struct Service {
    name: &'static str,
    timeout: Duration,
    idle: Duration,
    channel: OnceLock<Option<SyncSender<Call>>>,
}
impl Service {
    const fn new(name: &'static str, timeout: u64, idle: u64) -> Self {
        Self {
            name,
            timeout: Duration::from_secs(timeout),
            idle: Duration::from_secs(idle),
            channel: OnceLock::new(),
        }
    }

    pub(super) fn call(&'static self, frame: Vec<u8>) -> io::Result<Vec<u8>> {
        let queue = self
            .channel
            .get_or_init(|| {
                let (tx, rx) = mpsc::sync_channel(4);
                thread::Builder::new()
                    .name(format!("xfm-{}", self.name))
                    .spawn(move || self.supervise(rx))
                    .ok()?;
                Some(tx)
            })
            .as_ref()
            .ok_or(ErrorKind::NotConnected)?;
        let (reply, rx) = mpsc::sync_channel(1);
        queue
            .try_send(Call {
                frame,
                deadline: Instant::now() + self.timeout,
                reply,
            })
            .map_err(|_| ErrorKind::WouldBlock)?;
        rx.recv_timeout(self.timeout)
            .map_err(|_| ErrorKind::TimedOut)?
    }

    fn supervise(&self, rx: Receiver<Call>) {
        let mut worker = None;
        let mut retry = Instant::now();
        loop {
            let call = if worker.is_none() {
                let Ok(call) = rx.recv() else { break };
                call
            } else {
                match rx.recv_timeout(self.idle) {
                    Ok(call) => call,
                    Err(_) => {
                        worker = None;
                        continue;
                    }
                }
            };
            let now = Instant::now();
            if now < retry || call.deadline <= now {
                let _ = call.reply.send(Err(ErrorKind::WouldBlock.into()));
                continue;
            }
            let result = (|| {
                if worker.is_none() {
                    worker = Some(Worker::start()?)
                }
                worker
                    .as_ref()
                    .ok_or(ErrorKind::NotConnected)?
                    .exchange(call.frame, call.deadline)
            })();
            if let Err(e) = &result {
                // 不重放可疑请求, 避免同一目录中数百个文件连续启动卡死的扩展
                worker = None;
                retry = Instant::now() + Duration::from_secs(10);
                crate::diagnostics::failure(self.name, e.kind());
            }
            let _ = call.reply.send(result);
        }
    }
}

pub(crate) struct Worker {
    process: Child,
    _job: OwnedHandle,
    send: SyncSender<Vec<u8>>,
    receive: Receiver<io::Result<Vec<u8>>>,
}
impl Worker {
    pub(crate) fn start() -> io::Result<Self> {
        Self::start_for(FLAG)
    }
    pub(crate) fn start_for(flag: &'static str) -> io::Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg(flag)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let setup = (|| {
            let job = job_for(&child)?;
            if flag == crate::interaction::PICKER {
                // 将前台激活权交给本次选择窗口, 不禁用 XFM 主窗口
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                        child.id(),
                    );
                }
            }
            let mut input = child.stdin.take().ok_or(ErrorKind::BrokenPipe)?;
            let mut output = child.stdout.take().ok_or(ErrorKind::BrokenPipe)?;
            let (send, requests) = mpsc::sync_channel::<Vec<u8>>(1);
            let (results, receive) = mpsc::sync_channel(1);
            // 超时覆盖写入和读取, 包括半帧. 终止专属子进程会关闭管道另一端
            thread::Builder::new()
                .name("xfm-shell-pipe".into())
                .spawn(move || {
                    while let Ok(frame) = requests.recv() {
                        let result = if flag == FLAG {
                            write_frame(&mut input, &frame).and_then(|_| read_frame(&mut output))
                        } else {
                            crate::interaction::exchange(&mut input, &mut output, &frame)
                        };
                        let failed = result.is_err();
                        if results.send(result).is_err() || failed {
                            break;
                        }
                    }
                })?;
            Ok::<_, io::Error>((job, send, receive))
        })();
        match setup {
            Ok((_job, send, receive)) => Ok(Self {
                process: child,
                _job,
                send,
                receive,
            }),
            Err(error) => {
                let _ = child.kill();
                Err(error)
            }
        }
    }

    // 诊断可取消, 即使某个扩展卡在初始化中, 也不能拖住下一次检测.
    pub(crate) fn probe(
        &self,
        frame: Vec<u8>,
        deadline: Instant,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> io::Result<Vec<u8>> {
        self.send
            .try_send(frame)
            .map_err(|_| ErrorKind::BrokenPipe)?;
        loop {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(ErrorKind::Interrupted.into());
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(ErrorKind::TimedOut)?;
            match self
                .receive
                .recv_timeout(left.min(Duration::from_millis(80)))
            {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(ErrorKind::BrokenPipe.into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
    pub(crate) fn exchange(&self, frame: Vec<u8>, deadline: Instant) -> io::Result<Vec<u8>> {
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(ErrorKind::TimedOut)?;
        self.send
            .try_send(frame)
            .map_err(|_| ErrorKind::BrokenPipe)?;
        self.receive.recv_timeout(left).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => ErrorKind::TimedOut,
            mpsc::RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe,
        })?
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        // 不等待扩展析构或 DLL 卸载, 子进程中没有用户文件写入任务
        let _ = self.process.kill();
    }
}

pub(crate) fn job_for(child: &Child) -> io::Result<OwnedHandle> {
    // 非继承句柄只由监督线程持有. 仅在成功加入作业后才发请求.
    // 扩展自行启动的其他应用不归本作业所有
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0) };
    let handle = HANDLE(job.as_raw_handle());
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
    // 两个句柄覆盖整个调用, 结构由系统同步复制
    unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        AssignProcessToJobObject(handle, HANDLE(child.as_raw_handle()))?;
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unresponsive_pipe_is_bounded() {
        let (send, _input) = mpsc::sync_channel(1);
        let (_output, receive) = mpsc::sync_channel(1);
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "shell_worker::process::tests::stall",
            ])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let job = job_for(&child).unwrap();
        let worker = Worker {
            process: child,
            _job: job,
            send,
            receive,
        };
        let start = Instant::now();
        assert_eq!(
            worker
                .exchange(vec![1], start + Duration::from_millis(80))
                .unwrap_err()
                .kind(),
            ErrorKind::TimedOut
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        drop(worker);
    }

    #[test]
    fn clipboard_wait_cancels_without_replaying() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (send, input) = mpsc::sync_channel(1);
        let (_output, receive) = mpsc::sync_channel(1);
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "shell_worker::process::tests::stall",
            ])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let worker = Worker {
            _job: job_for(&child).unwrap(),
            process: child,
            send,
            receive,
        };
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let cancel = &cancelled;
            let handle = scope.spawn(move || {
                assert_eq!(input.recv().unwrap(), vec![1, 1]);
                cancel.store(true, Ordering::Release);
                input
            });
            let start = Instant::now();
            assert_eq!(
                worker
                    .probe(vec![1, 1], start + Duration::from_secs(8), cancel)
                    .unwrap_err()
                    .kind(),
                ErrorKind::Interrupted
            );
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(handle.join().unwrap().try_recv().is_err());
        });
    }
    #[test]
    #[ignore = "仅供超时测试启动的隔离进程"]
    fn stall() {
        thread::sleep(Duration::from_secs(10))
    }
}
