//! 同盘三路,跨盘两路, 每路只预读一块.读线程只接触独立的只读句柄,
//! 写线程按文件偏移消费.这样不必先跨过未写入区间再回填.
use super::*;
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) const MIN_ORDERED: u64 = 128 * 1024 * 1024;

struct Request {
    offset: u64,
    block: Block,
}

struct Lane {
    submit: SyncSender<Request>,
    ready: Receiver<io::Result<Request>>,
}

impl Lane {
    fn schedule(&self, offset: u64, block: Block) -> io::Result<()> {
        self.submit
            .send(Request { offset, block })
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

fn read(mut source: &File, bytes: u64, mut task: Request) -> io::Result<Request> {
    let len = (bytes - task.offset).min(BLOCK as u64) as usize;
    source.seek(SeekFrom::Start(task.offset))?;
    source.read_exact(&mut task.block.bytes()[..len])?;
    Ok(task)
}

pub(super) fn copy(
    inputs: &[&File],
    output: &File,
    bytes: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    if !(2..=3).contains(&inputs.len()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let event = write_event()?;
    std::thread::scope(|scope| {
        let mut lanes = Vec::with_capacity(inputs.len());
        for (i, &source) in inputs.iter().enumerate() {
            let offset = (i * BLOCK) as u64;
            if offset >= bytes {
                break;
            }
            // 同一路在上次写入确认后才会再次收到请求.发生错误或取消时
            // 先销毁两端通道, 允许已有读取退出, 不再提交新的写入.
            let (submit, requests) = sync_channel(1);
            let (finished, ready) = sync_channel(1);
            std::thread::Builder::new()
                .name("xfm-copy-read".into())
                .spawn_scoped(scope, move || {
                    while let Ok(task) = requests.recv() {
                        if finished.send(read(source, bytes, task)).is_err() {
                            break;
                        }
                    }
                })?;
            let lane = Lane { submit, ready };
            lane.schedule(offset, Block::new())?;
            lanes.push(lane);
        }

        let mut cursor = 0;
        for lane in lanes.iter().cycle() {
            let mut task = lane.ready.recv().map_err(|_| io::ErrorKind::BrokenPipe)??;
            if task.offset != cursor {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let len = (bytes - cursor).min(BLOCK as u64) as usize;
            let padded = len.next_multiple_of(ALIGN);
            let data = task.block.bytes();
            data[len..padded].fill(0);
            write_at(output, &event, cursor, &data[..padded])?;
            cursor += len as u64;
            if !progress(cursor) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if cursor == bytes {
                break;
            }
            if let Some(next) = task.offset.checked_add((inputs.len() * BLOCK) as u64)
                && next < bytes
            {
                lane.schedule(next, task.block)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn output(path: &Path) -> File {
        File::options()
            .create_new(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_NO_BUFFERING.0)
            .open(path)
            .unwrap()
    }

    #[test]
    fn ordered_transfer_preserves_every_offset_and_trims_the_tail() {
        check_transfer(storage::SsdPair::SameDisk);
    }

    #[test]
    fn two_readers_alternate_until_the_unaligned_tail() {
        check_transfer(storage::SsdPair::SeparateDisks);
    }

    fn check_transfer(pair: storage::SsdPair) {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let dst = dir.path().join("partial");
        let mut data = vec![0_u8; 4 * BLOCK + 257];
        for (i, chunk) in data.chunks_mut(4096).enumerate() {
            chunk.fill((i % 251) as u8);
            chunk[..8].copy_from_slice(&(i as u64).to_le_bytes());
        }
        fs::write(&src, &data).unwrap();
        let a = File::open(&src).unwrap();
        let b = File::open(&src).unwrap();
        let out = output(&dst);
        let mut seen = Vec::new();
        transfer([&a, &b], Some(pair), &out, data.len() as u64, &mut |n| {
            seen.push(n as usize);
            true
        })
        .unwrap();
        out.sync_all().unwrap();
        drop(out);
        assert_eq!(seen, [BLOCK, 2 * BLOCK, 3 * BLOCK, 4 * BLOCK, data.len()]);
        assert!(fs::read(&dst).unwrap() == data);
        assert!(fs::read(&src).unwrap() == data);
    }

    #[test]
    fn ordered_cancel_does_not_write_prefetched_blocks() {
        check_cancel::<2>();
        check_cancel::<3>();
    }

    fn check_cancel<const READERS: usize>() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let dst = dir.path().join("partial");
        let size = 4 * BLOCK;
        fs::write(&src, vec![53; size]).unwrap();
        let inputs = std::array::from_fn::<_, READERS, _>(|_| File::open(&src).unwrap());
        let out = output(&dst);
        let mut seen = Vec::new();
        let err = copy(&inputs.each_ref(), &out, size as u64, &mut |n| {
            seen.push(n);
            false
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert_eq!(seen, [BLOCK as u64]);
        assert_eq!(out.metadata().unwrap().len(), BLOCK as u64);
        drop(inputs);
        fs::rename(&src, dir.path().join("released")).unwrap();
    }

    #[test]
    fn ordered_short_read_stops_before_the_missing_bytes() {
        check_short_read::<2>();
        check_short_read::<3>();
    }

    fn check_short_read<const READERS: usize>() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("short");
        fs::write(&src, vec![77; BLOCK + 17]).unwrap();
        let inputs = std::array::from_fn::<_, READERS, _>(|_| File::open(&src).unwrap());
        let out = output(&dir.path().join("partial"));
        let mut done = 0;
        let err = copy(&inputs.each_ref(), &out, (3 * BLOCK) as u64, &mut |n| {
            done = n;
            true
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(done, BLOCK as u64);
        assert_eq!(out.metadata().unwrap().len(), done);
    }

    #[test]
    fn ordered_write_failure_never_advances_progress() {
        check_write_failure::<2>();
        check_write_failure::<3>();
    }

    fn check_write_failure<const READERS: usize>() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let dst = dir.path().join("protected");
        fs::write(&src, vec![91; 2 * BLOCK]).unwrap();
        fs::write(&dst, b"keep").unwrap();
        let inputs = std::array::from_fn::<_, READERS, _>(|_| File::open(&src).unwrap());
        let readonly = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .open(&dst)
            .unwrap();
        let mut done = 0;
        assert!(
            copy(
                &inputs.each_ref(),
                &readonly,
                (2 * BLOCK) as u64,
                &mut |n| {
                    done = n;
                    true
                }
            )
            .is_err()
        );
        assert_eq!(done, 0);
        assert_eq!(fs::read(dst).unwrap(), b"keep");
    }
}
