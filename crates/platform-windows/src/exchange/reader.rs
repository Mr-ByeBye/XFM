use super::*;
use std::{
    ffi::c_void,
    io::{self, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use xfm_platform::PortableEntry;
const BLOCK: usize = 256 * 1024;
type Packet = io::Result<Vec<u8>>;
struct Sink {
    tx: mpsc::SyncSender<Packet>,
    cancel: Arc<AtomicBool>,
    left: u64,
    skip: u64,
}
impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if b.len() as u64 > self.left {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let skip = self.skip.min(b.len() as u64);
        self.skip -= skip;
        self.left -= b.len() as u64;
        for part in b[skip as usize..].chunks(BLOCK) {
            let mut msg = Ok(part.to_vec());
            let started = Instant::now();
            loop {
                match self.tx.try_send(msg) {
                    Ok(()) => break,
                    Err(mpsc::TrySendError::Full(v))
                        if started.elapsed() < Duration::from_secs(60)
                            && !self.cancel.load(Ordering::Acquire) =>
                    {
                        msg = v;
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    _ => return Err(io::ErrorKind::BrokenPipe.into()),
                }
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Feed {
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Packet>,
    block: Vec<u8>,
    offset: usize,
}
impl Drop for Feed {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}
#[derive(Default)]
struct Cursor {
    pos: u64,
    feed: Option<Feed>,
    failed: bool,
    verified_empty: bool,
}
#[implement(IStream)]
struct Reader {
    source: Arc<dyn ExportFiles>,
    item: PortableEntry,
    cursor: Mutex<Cursor>,
}
pub(super) fn open(source: Arc<dyn ExportFiles>, item: PortableEntry) -> IStream {
    Reader {
        source,
        item,
        cursor: Mutex::default(),
    }
    .into()
}
impl Reader {
    fn size(&self) -> u64 {
        self.item.bytes.unwrap_or_default()
    }
    fn start(&self, skip: u64) -> io::Result<Feed> {
        use std::sync::atomic::AtomicUsize;
        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                ACTIVE.fetch_sub(1, Ordering::Relaxed);
            }
        }
        ACTIVE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 8).then_some(n + 1)
            })
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        let permit = Permit;
        let (tx, rx) = mpsc::sync_channel(3);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut sink = Sink {
            tx,
            cancel: cancel.clone(),
            left: self.size(),
            skip,
        };
        let source = self.source.clone();
        let entry = self.item.clone();
        std::thread::Builder::new()
            .name("xfm-ole-stream".into())
            .spawn(move || {
                let _permit = permit;
                let result = source
                    .stream(&entry, sink.cancel.clone(), &mut sink)
                    .and_then(|_| {
                        if sink.left == 0 {
                            Ok(vec![])
                        } else {
                            Err(io::ErrorKind::UnexpectedEof.into())
                        }
                    });
                let mut msg = result;
                let started = Instant::now();
                while let Err(mpsc::TrySendError::Full(v)) = sink.tx.try_send(msg) {
                    if started.elapsed() > Duration::from_secs(60)
                        || sink.cancel.load(Ordering::Acquire)
                    {
                        break;
                    }
                    msg = v;
                    std::thread::sleep(Duration::from_millis(2))
                }
            })?;
        Ok(Feed {
            cancel,
            rx,
            block: vec![],
            offset: 0,
        })
    }
    fn pull(&self, c: &mut Cursor, buf: &mut [std::mem::MaybeUninit<u8>]) -> io::Result<usize> {
        if c.failed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if self.size() == 0 && !c.verified_empty {
            let feed = self.start(0)?;
            if !feed
                .rx
                .recv_timeout(Duration::from_secs(60))
                .map_err(|_| io::ErrorKind::TimedOut)??
                .is_empty()
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            c.verified_empty = true;
        }
        if buf.is_empty() || c.pos >= self.size() {
            return Ok(0);
        }
        if c.feed.is_none() {
            c.feed = Some(self.start(c.pos)?)
        }
        let feed = c.feed.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let packet = || {
            feed.rx
                .recv_timeout(Duration::from_secs(120))
                .map_err(|_| io::ErrorKind::TimedOut)?
        };
        let mut n = 0;
        while n < buf.len() && c.pos < self.size() {
            if feed.offset == feed.block.len() {
                feed.block = packet()?;
                feed.offset = 0;
                if feed.block.is_empty() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            let take = (buf.len() - n).min(feed.block.len() - feed.offset);
            // 目标为调用方未初始化的输出区, 两个缓冲区独立且都至少有 take 字节.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    feed.block.as_ptr().add(feed.offset),
                    buf.as_mut_ptr().add(n).cast(),
                    take,
                )
            }
            feed.offset += take;
            n += take;
            c.pos += take as u64;
        }
        // 最后一次 Read 返回前等待设备核对对象和长度, 即使接收端不再读 EOF.
        if c.pos == self.size() {
            if !packet()?.is_empty() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            c.feed = None;
        }
        Ok(n)
    }
}
// COM 调用方保证输出缓冲区在同步调用期间有效, 开始时清零可选计数.
fn set<T: Copy>(p: *mut T, v: T) {
    if !p.is_null() {
        unsafe { p.write(v) }
    }
}
#[allow(non_snake_case)]
impl ISequentialStream_Impl for Reader_Impl {
    fn Read(&self, p: *mut c_void, n: u32, got: *mut u32) -> HRESULT {
        set(got, 0);
        if n == 0 {
            return S_OK;
        }
        if p.is_null() {
            return E_POINTER;
        }
        let Ok(mut cursor) = self.cursor.lock() else {
            return E_FAIL;
        };
        // Read 的 pv 指向调用方提供的 cb 字节, 不借用未初始化内存中的原值.
        let buf = unsafe { std::slice::from_raw_parts_mut(p.cast(), n as usize) };
        match self.pull(&mut cursor, buf) {
            Ok(count) => {
                set(got, count as u32);
                if count == buf.len() { S_OK } else { S_FALSE }
            }
            Err(_) => {
                cursor.feed = None;
                cursor.failed = true;
                STG_E_READFAULT
            }
        }
    }
    fn Write(&self, _: *const c_void, _: u32, n: *mut u32) -> HRESULT {
        set(n, 0);
        STG_E_ACCESSDENIED
    }
}
#[allow(non_snake_case)]
impl IStream_Impl for Reader_Impl {
    fn Seek(&self, delta: i64, origin: STREAM_SEEK, out: *mut u64) -> Result<()> {
        let mut c = self.cursor.lock().map_err(|_| E_FAIL)?;
        let start = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => c.pos,
            STREAM_SEEK_END => self.size(),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let next = start
            .checked_add_signed(delta)
            .ok_or(STG_E_INVALIDFUNCTION)?;
        if next != c.pos {
            *c = Cursor {
                pos: next,
                ..Default::default()
            }
        }
        set(out, next);
        Ok(())
    }
    fn Stat(&self, p: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if p.is_null() {
            return Err(E_POINTER.into());
        }
        set(
            p,
            STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.size(),
                ..Default::default()
            },
        );
        Ok(())
    }
    fn CopyTo(
        &self,
        target: Ref<'_, IStream>,
        length: u64,
        read: *mut u64,
        written: *mut u64,
    ) -> Result<()> {
        set(read, 0);
        set(written, 0);
        let target = target.ok()?;
        let mut buf = vec![0u8; BLOCK];
        let mut n = 0;
        while n < length {
            let mut got = 0;
            self.Read(
                buf.as_mut_ptr().cast(),
                (length - n).min(BLOCK as u64) as u32,
                &mut got,
            )
            .ok()?;
            if got == 0 {
                break;
            }
            set(read, n + got as u64);
            let mut put = 0;
            // 当前块在同步 Write 返回前保持有效.
            unsafe {
                target
                    .Write(buf.as_ptr().cast(), got, Some(&mut put))
                    .ok()?
            }
            n += put as u64;
            set(written, n);
            if put != got {
                return Err(STG_E_WRITEFAULT.into());
            }
        }
        Ok(())
    }
    fn Clone(&self) -> Result<IStream> {
        let pos = self.cursor.lock().map_err(|_| E_FAIL)?.pos;
        Ok(Reader {
            source: self.source.clone(),
            item: self.item.clone(),
            cursor: Mutex::new(Cursor {
                pos,
                ..Default::default()
            }),
        }
        .into())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
}
