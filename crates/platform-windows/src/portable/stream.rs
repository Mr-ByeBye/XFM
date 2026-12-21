use super::worker::Request;
use std::io;
use windows::Win32::System::Com::IStream;
fn chunk(n: u32) -> Vec<u8> {
    vec![0; (n as usize).clamp(64 * 1024, 1024 * 1024)]
}

// IStream 由调用方持有, 只能在当前 COM 线程同步读写. 不缓存整个文件.
pub(super) fn receive(
    request: &Request,
    input: &IStream,
    mut remaining: u64,
    optimal: u32,
    sink: &mut dyn io::Write,
) -> io::Result<()> {
    let mut buf = chunk(optimal);
    loop {
        request.check()?;
        let len = remaining.clamp(1, buf.len() as u64) as u32;
        let mut n = 0;
        unsafe {
            input
                .Read(buf.as_mut_ptr().cast(), len, Some(&mut n))
                .ok()?;
        }
        if n == 0 {
            break;
        }
        if n > len || n as u64 > remaining {
            return Err(io::ErrorKind::InvalidData.into());
        }
        sink.write_all(&buf[..n as usize])?;
        remaining -= n as u64;
    }

    if remaining != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }

    Ok(())
}
pub(super) fn send(
    request: &Request,
    out: &IStream,
    size: u64,
    optimal: u32,
    source: &mut dyn io::Read,
) -> io::Result<()> {
    let mut buf = chunk(optimal);
    let mut remaining = size;
    while remaining > 0 {
        request.check()?;
        let len = remaining.min(buf.len() as u64) as usize;
        let n = source.read(&mut buf[..len])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut offset = 0;
        while offset < n {
            request.check()?;
            let mut written = 0;
            // 输入切片有效至同步 Write 返回. 处理短写和驱动异常返回值.
            unsafe {
                out.Write(
                    buf[offset..].as_ptr().cast(),
                    (n - offset) as u32,
                    Some(&mut written),
                )
                .ok()?;
            }
            if written == 0 || written as usize > n - offset {
                return Err(io::ErrorKind::WriteZero.into());
            }
            offset += written as usize;
        }
        remaining -= n as u64;
    }
    if source.read(&mut [0])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{System::Com::STREAM_SEEK_SET, UI::Shell::SHCreateMemStream};
    #[test]
    fn native_stream_round_trip_rejects_changed_size_and_cancel() {
        let req = Request::transfer(Default::default());
        // Windows 内存流和游标始终留在当前测试线程.
        let stream = unsafe { SHCreateMemStream(None) }.unwrap();
        let bytes = vec![0x73; 1024 * 1024 + 17];
        let size = bytes.len() as u64;
        send(&req, &stream, size, 0, &mut bytes.as_slice()).unwrap();
        for n in [size, size - 1, size + 1] {
            unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }.unwrap();
            let mut result = Vec::new();
            let read = receive(&req, &stream, n, u32::MAX, &mut result);
            if n == size {
                read.unwrap();
                assert_eq!(bytes, result)
            } else {
                assert!(read.is_err());
            }
        }
        assert!(send(&req, &stream, 2, 0, &mut &[1][..]).is_err());
        assert!(send(&req, &stream, 1, 0, &mut &[1, 2][..]).is_err());
        let cancelled = Request::transfer(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )));
        assert!(send(&cancelled, &stream, size, 0, &mut bytes.as_slice()).is_err());
        assert!(receive(&cancelled, &stream, size, 0, &mut Vec::new()).is_err());
    }
}
