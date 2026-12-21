use async_channel::{Receiver, Sender};
use std::{
    io::{self, Read, Write},
    num::NonZeroU16,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use xfm_platform::{ConsoleSession, Platform, TerminalKind};

pub(super) struct Screen {
    pub parser: vt100::Parser,
    pub status: String,
    pub ended: bool,
    pub revision: u64,
}
pub(super) struct Session {
    pub screen: Arc<Mutex<Screen>>,
    pub keys: mpsc::SyncSender<Vec<u8>>,
    resize: mpsc::SyncSender<(u16, u16)>,
}
pub(super) fn dim(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}
impl Session {
    pub fn spawn(
        platform: Arc<dyn Platform>,
        dir: PathBuf,
        kind: TerminalKind,
        lines: usize,
    ) -> io::Result<(Self, Receiver<()>)> {
        let screen = Arc::new(Mutex::new(Screen {
            parser: vt100::Parser::new(dim(16), dim(90), lines.clamp(100, 10000)),
            status: xfm_core::tr("正在启动...").into(),
            ended: false,
            revision: 0,
        }));
        let (wake, rx) = async_channel::bounded(1);
        let (keys, feed) = mpsc::sync_channel(64);
        let (resize, events) = mpsc::sync_channel(4);
        let shared = screen.clone();
        thread::Builder::new()
            .name("xfm-console".into())
            .spawn(move || {
                let result = platform
                    .console(&dir, kind, 90, 16)
                    .and_then(|pty| pump(pty, &shared, feed, events, &wake));
                if let Ok(mut s) = shared.lock() {
                    s.status = match result {
                        Ok(code) => xfm_core::i18n::render(
                            "进程已退出, 代码 {code}",
                            &[format!("{}", code)],
                        ),
                        Err(e) => xfm_core::i18n::render("终端已停止: {e}", &[format!("{}", e)]),
                    };
                    s.ended = true;
                }
                let _ = wake.try_send(());
            })?;
        Ok((
            Self {
                screen,
                keys,
                resize,
            },
            rx,
        ))
    }
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        self.resize.try_send((cols, rows)).is_ok()
    }
}

// 写入可能因子进程不消费输入而阻塞, 控制线程始终可以独立关闭作业.
// 窗口丢弃 Session 后两个发送端断开, 无需在 UI 线程等待退出
fn pump(
    pty: ConsoleSession,
    shared: &Arc<Mutex<Screen>>,
    feed: mpsc::Receiver<Vec<u8>>,
    events: mpsc::Receiver<(u16, u16)>,
    wake: &Sender<()>,
) -> io::Result<u32> {
    let ConsoleSession {
        control,
        mut input,
        mut output,
    } = pty;
    let screen = shared.clone();
    let redraw = wake.clone();
    let reader = thread::Builder::new()
        .name("xfm-console-read".into())
        .spawn(move || -> io::Result<()> {
            let mut buf = [0u8; 16384];
            loop {
                match output.read(&mut buf) {
                    Ok(0) => return Ok(()),
                    Ok(n) => {
                        let mut s = screen
                            .lock()
                            .map_err(|_| io::Error::other(xfm_core::tr("无法读取终端")))?;
                        s.parser.process(&buf[..n]);
                        s.revision = s.revision.wrapping_add(1);
                        drop(s);
                        let _ = redraw.try_send(());
                    }
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        })?;
    let (stop, closed) = mpsc::channel::<()>();
    let writer = thread::Builder::new()
        .name("xfm-console-write".into())
        .spawn(move || -> io::Result<()> {
            while closed.try_recv() != Err(mpsc::TryRecvError::Disconnected) {
                match feed.recv_timeout(Duration::from_millis(100)) {
                    Ok(bytes) => input.write_all(&bytes)?,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
            }
            Ok(())
        })?;
    let result = (|| {
        if let Ok(mut s) = shared.lock() {
            s.status.clear();
        }
        let _ = wake.try_send(());
        loop {
            if let Some(code) = control.exit_code()? {
                return Ok(code);
            }
            if reader.is_finished() {
                return Err(io::Error::other(xfm_core::tr("输出已断开")));
            }
            if writer.is_finished() {
                return Err(io::Error::other(xfm_core::tr("输入已断开")));
            }
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(mut size) => {
                    while let Ok(new) = events.try_recv() {
                        size = new;
                    }
                    let (cols, rows) = size;
                    if let Ok(mut s) = shared.lock() {
                        s.parser.set_size(dim(rows), dim(cols));
                        s.revision = s.revision.wrapping_add(1);
                    }
                    control.resize(cols, rows)?;
                    let _ = wake.try_send(());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                _ => {}
            }
        }
    })();
    drop(stop);
    drop(control);
    reader
        .join()
        .map_err(|_| io::Error::other(xfm_core::tr("输出线程已停止")))??;
    writer
        .join()
        .map_err(|_| io::Error::other(xfm_core::tr("输入线程已停止")))??;
    result
}
