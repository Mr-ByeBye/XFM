//! 本地大文件按设备与大小选择分块传输.只写新建的暂存文件,发布仍由文件系统层负责.
use super::*;
use std::{
    io::{Read, Seek, SeekFrom},
    os::windows::io::{FromRawHandle, OwnedHandle},
    sync::atomic::{AtomicU64, Ordering},
    sync::mpsc::sync_channel,
};
use windows::{
    Wdk::Storage::FileSystem::{FILE_EA_INFORMATION, FileEaInformation, NtQueryInformationFile},
    Win32::{
        Foundation::{ERROR_IO_PENDING, GENERIC_READ},
        Storage::FileSystem::{
            FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FileStreamInfo,
            ReOpenFile, SetFileInformationByHandle, WriteFile,
        },
        System::{
            IO::{GetOverlappedResult, IO_STATUS_BLOCK, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0},
            Threading::CreateEventW,
        },
    },
};

const BLOCK: usize = 4 * 1024 * 1024;
const ALIGN: usize = 4096;
pub(super) const MIN_BYTES: u64 = xfm_copy_engine::LARGE_FILE;
mod kernel;
mod ordered;
mod refs;

// 查不到信息或有额外流,扩展属性时由系统复制完整文件, 不自行丢弃任何流.
pub(super) fn plain(file: &File) -> bool {
    let handle = HANDLE(file.as_raw_handle());
    let mut status = IO_STATUS_BLOCK::default();
    let mut ea = FILE_EA_INFORMATION::default();
    let mut words = [0u64; 16];
    // SAFETY: input 是同步打开的文件.输出为有界的栈上结构, 流缓冲按 8 字节对齐.
    unsafe {
        if NtQueryInformationFile(
            handle,
            &mut status,
            (&raw mut ea).cast(),
            size_of_val(&ea) as u32,
            FileEaInformation,
        )
        .0 != 0
            || status.Information != size_of_val(&ea)
            || ea.EaSize != 0
        {
            return false;
        }
        if GetFileInformationByHandleEx(
            handle,
            FileStreamInfo,
            words.as_mut_ptr().cast(),
            size_of_val(&words) as u32,
        )
        .is_err()
        {
            return false;
        }
    }
    // FILE_STREAM_INFO: NextEntryOffset=0 且 StreamNameLength=14, 仅一个 ::$DATA.
    if words[0] != 14u64 << 32 {
        return false;
    }
    let first = words[3].to_le_bytes();
    let second = words[4].to_le_bytes();
    first == [b':', 0, b':', 0, b'$', 0, b'D', 0] && second[..6] == [b'A', 0, b'T', 0, b'A', 0]
}

pub(super) fn preserve(output: &File, metadata: &std::fs::Metadata) -> io::Result<()> {
    let basic = FILE_BASIC_INFO {
        CreationTime: metadata.creation_time() as i64,
        LastAccessTime: metadata.last_access_time() as i64,
        LastWriteTime: metadata.last_write_time() as i64,
        FileAttributes: metadata.file_attributes(),
        ChangeTime: 0,
    };
    // SAFETY: 只在持有独占写入权时同步设置当前文件的时间和属性.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(output.as_raw_handle()),
            FileBasicInfo,
            (&raw const basic).cast(),
            size_of_val(&basic) as u32,
        )?;
    }
    Ok(())
}

fn write_event() -> io::Result<OwnedHandle> {
    // SAFETY: 新建事件的所有权仅转交一次, 线程退出前已经等待最后一次写入完成.
    unsafe {
        Ok(OwnedHandle::from_raw_handle(
            CreateEventW(None, true, false, PCWSTR::null())?.0,
        ))
    }
}

struct Block {
    storage: Vec<u8>,
    start: usize,
}
impl Block {
    fn new() -> Self {
        let storage = vec![0; BLOCK + ALIGN];
        let start = storage.as_ptr().align_offset(ALIGN);
        Self { storage, start }
    }
    fn bytes(&mut self) -> &mut [u8] {
        &mut self.storage[self.start..self.start + BLOCK]
    }
}

// 每路只有一次未完成的写入, 复用独立的手动复位事件.
// 句柄以 OVERLAPPED 打开, 即使同步完成也从完成结果读取实际字节数.
fn write_at(output: &File, event: &OwnedHandle, offset: u64, buf: &[u8]) -> io::Result<()> {
    let handle = HANDLE(output.as_raw_handle());
    let request = OVERLAPPED_0_0 {
        Offset: offset as u32,
        OffsetHigh: (offset >> 32) as u32,
    };
    let mut state = OVERLAPPED {
        hEvent: HANDLE(event.as_raw_handle()),
        Anonymous: OVERLAPPED_0 { Anonymous: request },
        ..Default::default()
    };
    let mut written = 0;
    // SAFETY: event 属于当前线程, state,buf 和文件在完成之前都不移动或释放.
    // 对挂起的操作一直等待到本次 I/O 返回, 取消也不能提前复用缓冲.
    unsafe {
        if let Err(err) = WriteFile(handle, Some(buf), None, Some(&raw mut state))
            && err.code() != ERROR_IO_PENDING.to_hresult()
        {
            return Err(err.into());
        }
        GetOverlappedResult(handle, &raw const state, &mut written, true)?;
    }
    if written as usize != buf.len() {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

fn transfer(
    inputs: [&File; 2],
    ordered: Option<storage::SsdPair>,
    output: &File,
    bytes: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    // 暂存文件可能存在尚未写入的区域, 完成必须逐块确认, 不以预设长度为依据.
    output.set_len(bytes.next_multiple_of(ALIGN as u64))?;
    let cloned = refs::try_prefix(inputs[0], output, bytes, progress)?;
    // 同盘优先让系统在两个异步句柄间复制.跨物理盘保留文件间并发.
    match ordered {
        Some(storage::SsdPair::SameDisk) if cloned == 0 => {
            if !kernel::try_copy(inputs[0], output, bytes, progress)? {
                if let Some(third) = reopen(inputs[0]) {
                    ordered::copy(&[inputs[0], inputs[1], &third], output, bytes, progress)?;
                } else {
                    write_suffix(inputs, output, bytes, 0, progress)?;
                }
            }
        }
        Some(storage::SsdPair::SeparateDisks) if cloned == 0 => {
            ordered::copy(&inputs, output, bytes, progress)?;
        }
        _ if cloned < bytes => write_suffix(inputs, output, bytes, cloned, progress)?,
        _ => {}
    }
    if !bytes.is_multiple_of(ALIGN as u64) {
        output.set_len(bytes)?;
    }
    Ok(())
}

// 可以从已克隆的最后一个完整区间之后继续写.每个工作线程独立读取, 总进度包含前缀.
fn write_suffix(
    inputs: [&File; 2],
    output: &File,
    bytes: u64,
    cloned: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    let next = AtomicU64::new(cloned);
    std::thread::scope(|scope| -> io::Result<()> {
        let (send, results) = sync_channel::<io::Result<u64>>(0);
        for mut input in inputs {
            let tx = send.clone();
            let cursor = &next;
            std::thread::Builder::new()
                .name("xfm-transfer".into())
                .spawn_scoped(scope, move || {
                    let mut run = || -> io::Result<()> {
                        let event = write_event()?;
                        let mut block = Block::new();
                        loop {
                            let offset = cursor.fetch_add(BLOCK as u64, Ordering::Relaxed);
                            if offset >= bytes {
                                break;
                            }
                            let n = (bytes - offset).min(BLOCK as u64) as usize;
                            let padded = n.next_multiple_of(ALIGN);
                            let buf = block.bytes();
                            input.seek(SeekFrom::Start(offset))?;
                            input.read_exact(&mut buf[..n])?;
                            buf[n..padded].fill(0);
                            write_at(output, &event, offset, &buf[..padded])?;
                            // 暂停时等待主线程继续接收.取消或出错时接收端先销毁, 不再发出下一块.
                            if tx.send(Ok(n as u64)).is_err() {
                                break;
                            }
                        }
                        Ok(())
                    };
                    if let Err(err) = run() {
                        let _ = tx.send(Err(err));
                    }
                })?;
        }
        drop(send);
        let mut done = cloned;
        for result in results {
            done += result?;
            if !progress(done) {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        if done != bytes {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    })
}

mod batch;
pub(super) use batch::{prepare_flush, small};

fn reopen(input: &File) -> Option<File> {
    // SAFETY: 源句柄保持只读共享.按同一文件对象重开, 每路独立的读指针只归一个线程.
    unsafe {
        let handle = ReOpenFile(
            HANDLE(input.as_raw_handle()),
            GENERIC_READ.0,
            FILE_SHARE_READ,
            FILE_FLAG_OPEN_REPARSE_POINT,
        )
        .ok()?;
        Some(File::from_raw_handle(handle.0))
    }
}

pub(super) fn ordered_candidate(
    source: &Path,
    target: &Path,
    bytes: u64,
) -> Option<storage::SsdPair> {
    if bytes < ordered::MIN_ORDERED {
        return None;
    }
    storage::internal_ssd_pair(source, target.parent()?)
}

pub(super) fn try_copy(
    source: &Path,
    input: &File,
    metadata: &std::fs::Metadata,
    target: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<Option<File>> {
    if !plain(input) {
        return Ok(None);
    }
    if !progress(0) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let Some(second) = reopen(input) else {
        return Ok(None);
    };
    let ordered = ordered_candidate(source, target, metadata.len());
    let output = match File::options()
        .write(true)
        .share_mode(FILE_SHARE_READ.0)
        .create_new(true)
        .custom_flags(
            FILE_FLAG_NO_BUFFERING.0 | FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_OPEN_REPARSE_POINT.0,
        )
        .open(target)
    {
        Ok(file) => file,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    transfer([input, &second], ordered, &output, metadata.len(), progress)?;
    Ok(Some(output))
}
