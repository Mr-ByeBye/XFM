use crate::BATCH_COPY_LIMIT;
use std::io::{self, Read};

/// 生命周期限于当前工作线程的一次调度, 空闲时不占用文件数据缓冲.
#[derive(Default)]
pub struct CopyBuffer(Vec<u8>);

impl CopyBuffer {
    /// 先完整读取已保护的主数据流, 再允许调用方独占创建输出.
    /// 已复用的缓冲只暴露本次实际读取的部分, 短读不会返回旧数据.
    pub fn read_file(&mut self, input: impl Read, bytes: u64) -> io::Result<&[u8]> {
        self.read_bounded(input, bytes, BATCH_COPY_LIMIT)
    }

    /// 独占新目标的多选复制单个任务最多使用 8 个读缓冲.
    pub fn read_reserved(&mut self, input: impl Read, bytes: u64) -> io::Result<&[u8]> {
        self.read_bounded(input, bytes, 1024 * 1024)
    }

    fn read_bounded(&mut self, mut input: impl Read, bytes: u64, limit: u64) -> io::Result<&[u8]> {
        const ALIGN: usize = 4096;
        if bytes > limit {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if bytes == 0 {
            return Ok(&[]);
        }
        let n = bytes as usize;
        let needed = n.next_power_of_two() + ALIGN - 1;
        if self.0.len() < needed {
            let extra = needed - self.0.len();
            self.0
                .try_reserve_exact(extra)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
            self.0.resize(needed, 0);
        }
        let start = self.0.as_ptr().align_offset(ALIGN);
        let data = &mut self.0[start..start + n];
        input.read_exact(data)?;
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_incomplete_read_never_exposes_a_previous_file() {
        let mut buf = CopyBuffer::default();
        let bytes = vec![17; BATCH_COPY_LIMIT as usize];
        let data = buf.read_file(&bytes[..], BATCH_COPY_LIMIT).unwrap();
        assert_eq!(data, &bytes);
        let ptr = data.as_ptr();
        assert_eq!(ptr.align_offset(4096), 0);
        assert_eq!(
            buf.read_file(&[3][..], 2).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let next = buf.read_file(&[42][..], 1).unwrap();
        assert_eq!(next.as_ptr(), ptr);
        assert_eq!(next, [42]);
        assert!(buf.read_file(io::empty(), 0).unwrap().is_empty());
    }
    #[test]
    fn reserved_read_reuses_a_bounded_buffer_without_relaxing_batch_limit() {
        let mut buf = CopyBuffer::default();
        let data = vec![77; 1024 * 1024];
        assert_eq!(
            buf.read_reserved(data.as_slice(), data.len() as u64)
                .unwrap(),
            data
        );
        let capacity = buf.0.capacity();
        assert_eq!(
            buf.read_reserved(io::empty(), data.len() as u64 + 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            buf.read_file(&data[..], data.len() as u64)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            buf.read_reserved(&[1, 2][..], 3).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(buf.read_reserved(&[5, 6][..], 2).unwrap(), [5, 6]);
        assert_eq!(buf.0.capacity(), capacity);
    }
    #[test]
    fn large_lengths_are_rejected_before_allocation() {
        let mut buf = CopyBuffer::default();
        for n in [BATCH_COPY_LIMIT + 1, u64::MAX] {
            assert_eq!(
                buf.read_file(io::empty(), n).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert_eq!(buf.0.capacity(), 0);
    }
}
