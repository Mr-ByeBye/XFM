//! 同盘普通文件的系统分块传输.每个槽独占事件,状态块和偏移.
//! 仅在两个句柄均异步时使用.未完成请求按提交顺序回收, 不按目标文件长度判断成功.
use super::batch::{CopyChunk, check_copy, kernel_copy};
use super::*;
use std::ptr::NonNull;
use windows::Win32::{
    Foundation::{NTSTATUS, STATUS_PENDING, WAIT_OBJECT_0},
    System::Threading::{INFINITE, ResetEvent, WaitForSingleObject},
};

#[derive(Default)]
struct Request {
    result: IO_STATUS_BLOCK,
    source: i64,
    dest: i64,
}

struct Slot {
    event: OwnedHandle,
    pending: Option<NonNull<Request>>,
    size: u32,
}

impl Slot {
    fn new() -> io::Result<Self> {
        Ok(Self {
            event: write_event()?,
            pending: None,
            size: 0,
        })
    }

    fn event(&self) -> HANDLE {
        HANDLE(self.event.as_raw_handle())
    }

    fn submit(
        &mut self,
        copy: CopyChunk,
        input: &File,
        output: &File,
        offset: u64,
        size: u32,
    ) -> io::Result<bool> {
        if self.pending.is_some() || self.size != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let start = i64::try_from(offset).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: 此槽的上一次请求已经完成.只有当前传输线程复用这个事件.
        unsafe { ResetEvent(self.event())? };
        // 使用稳定的独立分配.同步完成时在此处收回, 挂起时由 wait 在事件触发后收回.
        let state = NonNull::from(Box::leak(Box::new(Request {
            source: start,
            dest: start,
            ..Request::default()
        })));
        let p = state.as_ptr();
        // SAFETY: 源由已锁定的同步句柄重开, 目标独占写入.传输函数在释放任一文件之前
        // 等待所有槽退出.各个请求地址固定, 只有内核在挂起期间访问状态及两个偏移.
        let status = unsafe {
            copy(
                HANDLE(input.as_raw_handle()),
                HANDLE(output.as_raw_handle()),
                self.event(),
                &raw mut (*p).result,
                size,
                &raw mut (*p).source,
                &raw mut (*p).dest,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        self.size = size;
        if status == STATUS_PENDING {
            self.pending = Some(state);
            Ok(true)
        } else {
            // SAFETY: 未挂起时系统已经结束对请求的访问.
            let state = unsafe { Box::from_raw(p) };
            check_copy(status, state.result.Information, size)
        }
    }

    fn wait(&mut self) -> io::Result<Option<(NTSTATUS, usize)>> {
        let Some(ptr) = self.pending.take() else {
            return Ok(None);
        };
        // SAFETY: 私有事件直到槽销毁才关闭.若等待本身失败, 放弃回收分配以防仍有内核写入.
        unsafe {
            if WaitForSingleObject(self.event(), INFINITE) != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            let request = Box::from_raw(ptr.as_ptr());
            Ok(Some((
                request.result.Anonymous.Status,
                request.result.Information,
            )))
        }
    }

    fn finish(&mut self) -> io::Result<u32> {
        if let Some((status, n)) = self.wait()?
            && !check_copy(status, n, self.size)?
        {
            return Ok(0);
        }
        Ok(std::mem::take(&mut self.size))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // 提交失败,用户取消或回调提前退出时仍要等完所有已发出的请求.
        let _ = self.wait();
    }
}

pub(super) fn try_copy(
    input: &File,
    output: &File,
    bytes: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<bool> {
    // 在本机对超过 EOF 的分块请求, 系统可能仍报告完整长度并在末尾补零.
    // 先独立验证持有写入和删除保护的同步源句柄, 不依赖异步完成长度推断 EOF.
    if input.metadata()?.len() != bytes {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let Some(copy) = kernel_copy() else {
        return Ok(false);
    };
    // SAFETY: 仅重开同一个源对象, 不再按路径查找, 原始源锁在整个函数内保持有效.
    let source = unsafe {
        let Ok(h) = ReOpenFile(
            HANDLE(input.as_raw_handle()),
            GENERIC_READ.0,
            FILE_SHARE_READ,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OVERLAPPED,
        ) else {
            return Ok(false);
        };
        File::from_raw_handle(h.0)
    };
    let mut slots = [Slot::new()?, Slot::new()?, Slot::new()?];
    let aligned = bytes / ALIGN as u64 * ALIGN as u64;
    // 单独确认首块, 兼容提交时和完成时才报告不支持的驱动.
    // 只有确认尚未写入任何数据的情况才允许改用原先的读写路径.
    let first = aligned.min(BLOCK as u64) as u32;
    if first == 0 || !slots[0].submit(copy, &source, output, 0, first)? || slots[0].finish()? == 0 {
        return Ok(false);
    }
    let mut done = u64::from(first);
    if !progress(done) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut sent = done;
    let mut next = 0;
    while done < aligned {
        let slot = &mut slots[next];
        if slot.size != 0 {
            let n = slot.finish()?;
            if n == 0 {
                return Err(io::ErrorKind::Unsupported.into());
            }
            done += u64::from(n);
            if done == aligned && input.metadata()?.len() != bytes {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if !progress(done) {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        if sent < aligned {
            let n = (aligned - sent).min(BLOCK as u64) as u32;
            if !slot.submit(copy, &source, output, sent, n)? {
                return Err(io::ErrorKind::Unsupported.into());
            }
            sent += u64::from(n);
        }
        next = (next + 1) % slots.len();
    }
    // 无缓冲写入要求对齐.最后不足 4 KiB 的部分由同步源句柄读取,
    // 只在目标补零, transfer 完成后会截回真实长度.
    if done < bytes {
        let mut file = input;
        let mut tail = [0u8; ALIGN * 2];
        let n = (bytes - done) as usize;
        let start = tail.as_ptr().align_offset(ALIGN);
        let buf = &mut tail[start..start + ALIGN];
        file.seek(SeekFrom::Start(done))?;
        file.read_exact(&mut buf[..n])?;
        write_at(output, &slots[0].event, done, buf)?;
        if !progress(bytes) {
            return Err(io::ErrorKind::Interrupted.into());
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn target(path: &Path) -> File {
        File::options()
            .create_new(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_NO_BUFFERING.0)
            .open(path)
            .unwrap()
    }

    #[test]
    fn queued_copy_preserves_offsets_short_last_chunk_and_unaligned_tail() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let dst = dir.path().join("staged");
        let len = 5 * BLOCK + 2 * ALIGN + 17;
        let mut content = vec![0u8; len];
        for (i, page) in content.chunks_mut(ALIGN).enumerate() {
            page.fill((i % 239) as u8);
            page[..8].copy_from_slice(&(i as u64).to_le_bytes());
        }
        fs::write(&src, &content).unwrap();
        let source = File::open(&src).unwrap();
        let out = target(&dst);
        out.set_len(len.next_multiple_of(ALIGN) as u64).unwrap();
        let mut seen = Vec::new();
        let used = try_copy(&source, &out, len as u64, &mut |n| {
            seen.push(n as usize);
            true
        })
        .unwrap();
        if !used {
            assert!(seen.is_empty());
            return;
        }
        assert_eq!(
            seen,
            [
                BLOCK,
                2 * BLOCK,
                3 * BLOCK,
                4 * BLOCK,
                5 * BLOCK,
                len - 17,
                len
            ]
        );
        out.set_len(len as u64).unwrap();
        out.sync_all().unwrap();
        drop(out);
        assert!(fs::read(&dst).unwrap() == content);
        assert!(fs::read(&src).unwrap() == content);
    }

    #[test]
    fn cancelling_with_outstanding_requests_does_not_report_their_progress() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let dst = dir.path().join("staged");
        let data = vec![57u8; 5 * BLOCK];
        fs::write(&src, &data).unwrap();
        let mut seen = Vec::new();
        {
            let source = File::open(&src).unwrap();
            let out = target(&dst);
            out.set_len(data.len() as u64).unwrap();
            let r = try_copy(&source, &out, data.len() as u64, &mut |n| {
                seen.push(n);
                n < BLOCK as u64 * 2
            });
            if matches!(r, Ok(false)) {
                assert!(seen.is_empty());
                return;
            }
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        }
        assert_eq!(seen, [BLOCK as u64, 2 * BLOCK as u64]);
        assert!(fs::read(&src).unwrap() == data);
        for path in [src, dst] {
            File::options().read(true).share_mode(0).open(path).unwrap();
        }
    }

    #[test]
    fn short_source_stops_before_progress_for_missing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("short");
        fs::write(&src, vec![31u8; BLOCK + ALIGN]).unwrap();
        let source = File::open(&src).unwrap();
        let out = target(&dir.path().join("staged"));
        out.set_len(2 * BLOCK as u64).unwrap();
        let mut seen = 0;
        let r = try_copy(&source, &out, 2 * BLOCK as u64, &mut |n| {
            seen = n;
            true
        });
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(seen, 0);
        drop(out);
        assert!(
            fs::read(dir.path().join("staged"))
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
    }
}
