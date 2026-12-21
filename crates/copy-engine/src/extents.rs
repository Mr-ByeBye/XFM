//! 仅在平台确认两个句柄支持块克隆后调用.普通写入必须从返回的偏移继续.
use std::io;

/// 克隆完整对齐区间.只有明确完成的请求才算进度.能力拒绝退回普通复制,
/// 取消,I/O 错误和空间不足直接失败.每段之间仍可暂停或取消.
pub fn clone_prefix(
    bytes: u64,
    mut duplicate: impl FnMut(u64, u64) -> io::Result<bool>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<u64> {
    const ALIGN: u64 = 64 * 1024;
    const RANGE: u64 = 64 * 1024 * 1024;
    let end = bytes - bytes % ALIGN;
    let mut done = 0;
    while done < end {
        let n = RANGE.min(end - done);
        if !duplicate(done, n)? {
            break;
        }
        done += n;
        if !progress(done) {
            return Err(io::ErrorKind::Interrupted.into());
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unaligned_tail_and_large_offsets() {
        let size = 12_u64 * 1024 * 1024 * 1024 + 65536 + 37;
        let mut cursor = 0;
        let mut sent = 0;
        let end = clone_prefix(
            size,
            |offset, n| {
                assert_eq!(cursor, offset);
                assert!(n > 0 && n <= 64 * 1024 * 1024 && n % 65536 == 0);
                cursor += n;
                Ok(true)
            },
            &mut |p| {
                assert!(p > sent);
                sent = p;
                true
            },
        )
        .unwrap();
        assert_eq!((cursor, sent, end), (size - 37, size - 37, size - 37));
    }
    #[test]
    fn unsupported_range_is_rewritten_from_the_last_confirmed_byte() {
        let end = clone_prefix(1 << 29, |offset, _| Ok(offset == 0), &mut |_| true).unwrap();
        assert_eq!(end, 64 << 20);
        assert_eq!(
            clone_prefix(1 << 28, |_, _| Ok(false), &mut |_| panic!("no bytes")).unwrap(),
            0
        );
    }
    #[test]
    fn disk_error_and_cancel_stop_the_operation() {
        let err = clone_prefix(
            1 << 28,
            |_, _| Err(io::ErrorKind::StorageFull.into()),
            &mut |_| true,
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        let err = clone_prefix(
            1 << 28,
            |at, _| {
                assert_eq!(at, 0);
                Ok(true)
            },
            &mut |_| false,
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }
}
