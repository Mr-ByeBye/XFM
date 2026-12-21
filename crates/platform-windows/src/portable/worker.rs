//! WPD 和 Shell 调用可能在驱动中长时间阻塞. 队列只传普通数据, COM 接口永不离开所属线程.
use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

static DISCOVERY: AtomicUsize = AtomicUsize::new(0);
static READING: AtomicUsize = AtomicUsize::new(0);

struct Slot(&'static AtomicUsize);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub(super) struct Request {
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl Request {
    pub(super) fn transfer(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel,
            deadline: None,
        }
    }
    pub(super) fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::ErrorKind::Interrupted.into())
        } else if self.deadline.is_some_and(|d| Instant::now() >= d) {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(())
        }
    }
}

pub(super) fn run<T: Send + 'static>(
    cancel: Option<Arc<AtomicBool>>,
    timeout: Duration,
    job: impl FnOnce(&Request) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    // 分开限制后台探测与用户访问. 超时不能安全终止驱动线程, 必须等它实际返回后才释放名额
    let (counter, limit) = if cancel.is_some() {
        (&READING, 3)
    } else {
        (&DISCOVERY, 2)
    };
    let request = Request {
        cancel: cancel.unwrap_or_default(),
        deadline: Some(Instant::now() + timeout),
    };
    request.check()?;
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < limit).then_some(n + 1)
        })
        .map_err(|_| io::ErrorKind::WouldBlock)?;
    let slot = Slot(counter);
    let runner = request.clone();
    let (send, recv) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("xfm-portable".into())
        .spawn(move || {
            let _slot = slot;
            let result = (|| {
                // 仅初始化当前线程. job 返回时已释放在其内部创建的所有 COM 接口
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
                }
                let _apartment = Apartment;
                runner.check()?;
                job(&runner)
            })();
            let _ = send.send(result);
        })?;
    loop {
        request.check()?;
        match recv.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => {
                request.check()?;
                return result;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(xfm_core::tr(
                    "Windows Shell 打开线程异常退出",
                )));
            }
        }
    }
}
