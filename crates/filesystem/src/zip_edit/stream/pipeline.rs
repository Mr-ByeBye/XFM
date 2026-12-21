//! 大成员分块复用缓冲区, 依次经过读取, 摘要, 写入. 同一份 SHA-256 按原顺序
//! 更新, 和串行路径的签名完全一致. 回读校验只需要读取线程, 不再启动写入线程.
use super::*;
use std::{sync::mpsc::sync_channel, thread};

const BLOCK: usize = 2 * 1024 * 1024;
const SLOTS: usize = 4;
const MIN_BYTES: u64 = 32 * 1024 * 1024;

impl Pump<'_> {
    pub(super) fn raw(
        &mut self,
        input: &mut File,
        out: Option<&mut File>,
        len: u64,
        stop: &AtomicBool,
        crc: bool,
    ) -> io::Result<(Hash, u32)> {
        if len < MIN_BYTES || thread::available_parallelism().is_ok_and(|n| n.get() < 3) {
            return match out {
                Some(out) => self.copy(input, out, len, stop, crc),
                None => self.copy(input, &mut io::sink(), len, stop, crc),
            };
        }
        transfer(
            input,
            out.map(|f| f as &mut (dyn Write + Send)),
            len,
            stop,
            crc,
            self.progress,
        )
    }
}

fn transfer(
    input: &mut (impl Read + Send),
    out: Option<&mut (dyn Write + Send)>,
    len: u64,
    stop: &AtomicBool,
    crc: bool,
    progress: Option<&Progress>,
) -> io::Result<(Hash, u32)> {
    check_stop(stop)?;
    thread::scope(|scope| {
        // 所有通道共用这四块内存. 任一阶段退出都会断开相邻通道,
        // 唤醒等待缓冲区的线程, 返回前由 scope 回收本次操作的全部工作线程.
        let (free, pool) = sync_channel::<Vec<u8>>(SLOTS);
        let (read, chunks) = sync_channel::<Vec<u8>>(SLOTS);
        for _ in 0..SLOTS {
            free.send(vec![0; BLOCK]).map_err(|_| BrokenPipe)?;
        }
        let reader = thread::Builder::new()
            .name("xfm-zip-read".into())
            .spawn_scoped(scope, move || -> io::Result<()> {
                let mut left = len;
                while left > 0 {
                    let mut buf = pool.recv().map_err(|_| BrokenPipe)?;
                    check_stop(stop)?;
                    buf.truncate(left.min(BLOCK as u64) as usize);
                    input.read_exact(&mut buf)?;
                    left -= buf.len() as u64;
                    read.send(buf).map_err(|_| BrokenPipe)?;
                }
                Ok(())
            })?;

        // 只有最后一个阶段持有回收端. 写入失败时即使所有缓冲区都在写队列里,
        // 回收端也会立即关闭, 唤醒正在等空闲缓冲区的读取线程.
        let (next, writer) = if let Some(out) = out {
            let (send, ready) = sync_channel::<Vec<u8>>(SLOTS);
            let task = thread::Builder::new()
                .name("xfm-zip-write".into())
                .spawn_scoped(scope, move || -> io::Result<()> {
                    for buf in ready {
                        check_stop(stop)?;
                        out.write_all(&buf)?;
                        if let Some(progress) = progress {
                            progress.advance(buf.len() as u64);
                        }
                        // 读取结束时不再需要回收最后一批缓冲区.
                        let _ = free.send(buf);
                    }
                    Ok(())
                })?;
            (send, Some(task))
        } else {
            (free, None)
        };
        let mut hash = Sha256::new();
        let mut checksum = crc32fast::Hasher::new();
        let mut processed = 0;
        for buf in chunks {
            check_stop(stop)?;
            hash.update(&buf);
            if crc {
                checksum.update(&buf);
            }
            processed += buf.len() as u64;
            if writer.is_some() {
                if next.send(buf).is_err() {
                    // 由 join 返回写入失败的具体原因, 包括空间不足.
                    break;
                }
            } else {
                if let Some(progress) = progress {
                    progress.advance(buf.len() as u64);
                }
                let _ = next.send(buf);
            }
        }
        drop(next);
        if let Some(task) = writer {
            task.join().map_err(|_| io::Error::from(Other))??;
        }
        reader.join().map_err(|_| io::Error::from(Other))??;
        check_stop(stop)?;
        if processed != len {
            return Err(UnexpectedEof.into());
        }
        Ok((hash.finalize().into(), checksum.finalize()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_pipeline_preserves_chunk_order_and_handles_a_short_tail() {
        let data: Vec<_> = (0..BLOCK * 6 + 157)
            .map(|i| ((i / BLOCK) ^ i) as u8)
            .collect();
        let progress = Progress::default();
        let mut written = Vec::new();
        let (hash, crc) = transfer(
            &mut data.as_slice(),
            Some(&mut written),
            data.len() as u64,
            &progress.stop,
            true,
            Some(&progress),
        )
        .unwrap();
        assert_eq!(written, data);
        assert_eq!(hash, digest(&data));
        let (recheck, _) = transfer(
            &mut data.as_slice(),
            None,
            data.len() as u64,
            &progress.stop,
            false,
            None,
        )
        .unwrap();
        assert_eq!(recheck, hash);
        assert_eq!(crc, crc32fast::hash(&data));
        assert_eq!(progress.snapshot().done, data.len() as u64);
    }

    struct Fail<'a> {
        progress: &'a Progress,
        cancel: bool,
    }
    impl Write for Fail<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            // 模拟慢盘耗尽空间或等待写入时取消, 让前两段有机会用完全部空闲块.
            thread::sleep(std::time::Duration::from_millis(150));
            if self.cancel {
                self.progress.cancel();
                Ok(data.len())
            } else {
                Err(StorageFull.into())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pipeline_does_not_publish_partial_or_cancelled_work() {
        let length = (BLOCK * 11) as u64;
        for cancel in [false, true] {
            let progress = Progress::default();
            let mut out = Fail {
                progress: &progress,
                cancel,
            };
            let err = transfer(
                &mut io::repeat(3),
                Some(&mut out),
                length,
                &progress.stop,
                false,
                Some(&progress),
            )
            .unwrap_err();
            assert_eq!(err.kind(), if cancel { Interrupted } else { StorageFull });
            assert!(progress.snapshot().done <= BLOCK as u64);
        }
        let stop = AtomicBool::new(false);
        let err = transfer(
            &mut io::repeat(2).take(length - 1),
            None,
            length,
            &stop,
            false,
            None,
        )
        .unwrap_err();
        assert_eq!(err.kind(), UnexpectedEof);
    }
}
