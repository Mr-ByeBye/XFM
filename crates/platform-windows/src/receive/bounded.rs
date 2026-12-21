//! OLE Drop 必须在返回前确定数据是否可用, 不可向尚未读取的来源报告成功
use super::*;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        System::{
            Com::CoWaitForMultipleHandles,
            Threading::{CreateEventW, SetEvent},
        },
    },
    core::{AgileReference, PCWSTR},
};

// OLE 来源必须等内容独立后才能确认复制. 只有持续收到有效数据时才延长等待.
#[derive(Clone, Default)]
pub(crate) struct Progress(Arc<AtomicUsize>);
impl Progress {
    pub(super) fn touch(&self) -> bool {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .is_ok()
    }
    fn stop(&self) {
        self.0.store(usize::MAX, Ordering::Relaxed);
    }
}

pub(super) fn receive(
    data: &IDataObject,
    kind: DropKind,
) -> std::result::Result<DropFiles, xfm_platform::DropFailure> {
    use xfm_platform::DropFailure;
    let progress = Progress::default();
    let pulse = progress.clone();
    let task = Pending::start(data, move |data| Some(super::read_drop(data, kind, &pulse)))
        .ok_or(DropFailure::Timeout)?;
    let start = Instant::now();
    let mut last = 0;
    loop {
        let left = 1000u32.saturating_sub(start.elapsed().as_millis() as u32);
        if let Some(result) = task.poll(left.min(250)) {
            return result.ok_or(DropFailure::Invalid)?;
        }
        let count = progress.0.load(Ordering::Relaxed);
        if count == last || left <= 250 {
            progress.stop();
            return Err(DropFailure::Timeout);
        }
        last = count;
    }
}

#[test]
fn stopped_drop_cannot_resume_background_staging() {
    let p = Progress::default();
    let worker = p.clone();
    assert!(worker.touch());
    p.stop();
    assert!(!worker.touch());
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(super) struct Pending<T> {
    ready: Arc<OwnedHandle>,
    rx: mpsc::Receiver<Option<T>>,
}
impl<T: Send + 'static> Pending<T> {
    pub(super) fn start(
        data: &IDataObject,
        read: impl FnOnce(&IDataObject) -> Option<T> + Send + 'static,
    ) -> Option<Self> {
        // 卡住的 COM 调用不强杀线程, 最多占用两个位置
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .ok()?;
        let slot = Slot;
        let reference = AgileReference::new(data).ok()?;
        let (tx, rx) = mpsc::sync_channel(1);
        // 事件由两个 Arc 共同持有, 等待超时也不会提前关闭
        let ready = Arc::new(unsafe {
            OwnedHandle::from_raw_handle(CreateEventW(None, true, false, PCWSTR::null()).ok()?.0)
        });
        let signal = ready.clone();
        std::thread::Builder::new()
            .name("xfm-incoming".into())
            .spawn(move || {
                let start = Instant::now();
                // 在本 STA 获取代理并在反初始化前释放, 不传递裸 COM 指针
                let initialized = unsafe { OleInitialize(None) }.is_ok();
                let result = if initialized {
                    reference.resolve().ok().and_then(|d| read(&d))
                } else {
                    None
                };
                drop(reference);
                if initialized {
                    unsafe { OleUninitialize() };
                }
                // Drop 可能紧接着格式查询到达, 必须先归还配额再通知窗口
                drop(slot);
                let _ = tx.send(result);
                unsafe {
                    let _ = SetEvent(HANDLE(signal.as_raw_handle()));
                }
                if start.elapsed().as_secs() >= 1 {
                    crate::diagnostics::failure("incoming", std::io::ErrorKind::TimedOut)
                }
            })
            .ok()?;
        Some(Self { ready, rx })
    }
    pub(super) fn poll(&self, ms: u32) -> Option<Option<T>> {
        // 只在必要时泵送 COM 调用, 不启动嵌套的普通 UI 消息循环
        if ms > 0 {
            unsafe { CoWaitForMultipleHandles(0, ms, &[HANDLE(self.ready.as_raw_handle())]) }
                .ok()?;
        }
        self.rx.try_recv().ok()
    }
}

pub(super) fn kind(data: &IDataObject) -> Option<DropKind> {
    // 只探测格式, 拖动经过窗口不请求实际文件
    unsafe {
        if data.QueryGetData(&format()) == S_OK {
            Some(DropKind::Paths)
        } else if data.QueryGetData(&shell_format()) == S_OK {
            // WPD 也可能提供虚拟描述符, 优先保留设备的原生流式传输
            Some(DropKind::Device)
        } else if data.QueryGetData(&crate::exchange::formats()[0]) == S_OK {
            Some(DropKind::Virtual)
        } else {
            None
        }
    }
}
