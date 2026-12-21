//! 仅用于编辑会话的内容指纹. 每个成员的原始数据段独立计算 SHA-256, 复制和回读均可复用
//! 本地头, 数据描述符, 中央目录及尾部全覆盖. 这里的组合摘要不作为文件 SHA-256 对外展示
use super::*;

pub(super) struct Seal {
    state: Sha256,
    bodies: Vec<Option<Hash>>,
}

impl Seal {
    #[cfg(windows)]
    pub(super) fn headers(&self) -> Hash {
        self.state.clone().finalize().into()
    }

    pub fn start(file: &mut File, archive: &Archive, stop: &AtomicBool) -> io::Result<Self> {
        let mut state = Sha256::new();
        state.update(b"xfm-zip-v1");
        state.update((archive.entries.len() as u64).to_le_bytes());
        let mut tail = 0;
        // 按中央目录索引记录物理边界, 允许目录顺序和成员的实际存放顺序不同
        for e in &archive.entries {
            check_stop(stop)?;
            state.update(e.record.offset.to_le_bytes());
            state.update(e.start.to_le_bytes());
            state.update(e.end.to_le_bytes());
            state.update(&e.local);
            tail = tail.max(e.end);
        }
        let len = file.metadata()?.len();
        let remaining = len.checked_sub(tail).ok_or(InvalidData)?;
        if remaining > crate::zip_format::MAX_HEADERS as u64 + 98 + u16::MAX as u64 {
            return Err(InvalidData.into());
        }
        file.seek(SeekFrom::Start(tail))?;
        state.update(remaining.to_le_bytes());
        let mut buf = [0; 16384];
        let mut left = remaining;
        while left > 0 {
            check_stop(stop)?;
            let n = left.min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..n])?;
            state.update(&buf[..n]);
            left -= n as u64;
        }
        Ok(Self {
            state,
            bodies: vec![None; archive.entries.len()],
        })
    }
    pub fn record(&mut self, index: usize, body: Hash) -> io::Result<()> {
        if self
            .bodies
            .get_mut(index)
            .ok_or(InvalidData)?
            .replace(body)
            .is_some()
        {
            return Err(InvalidData.into());
        }
        Ok(())
    }
    pub fn finish(
        mut self,
        file: &mut File,
        archive: &Archive,
        pump: &mut Pump<'_>,
        stop: &AtomicBool,
    ) -> io::Result<Signature> {
        // 写包时已复制的成员不再重读, 移除和替换的旧段也必须核对, 不能因计划中不再引用就跳过
        for (e, known) in archive.entries.iter().zip(self.bodies) {
            check_stop(stop)?;
            let body = if let Some(hash) = known {
                hash
            } else {
                file.seek(SeekFrom::Start(e.start))?;
                pump.copy(file, &mut io::sink(), e.end - e.start, stop, false)?
                    .0
            };
            self.state.update(body);
        }
        Ok(Signature {
            id: identity(file)?,
            hash: self.state.finalize().into(),
            zip: true,
        })
    }
}

pub(in crate::zip_edit) fn archive_signature(
    file: &mut File,
    archive: &Archive,
    stop: &AtomicBool,
    progress: Option<&Progress>,
) -> io::Result<Signature> {
    let before = file.metadata()?;
    let seal = Seal::start(file, archive, stop)?;
    let sig = seal.finish(file, archive, &mut Pump::new(progress), stop)?;
    let after = file.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(InvalidData.into());
    }
    Ok(sig)
}

// 新增的 Deflate 段在解压校验时同步记录压缩字节, 避免为计算原始段摘要重读
pub(super) struct HashedReader<'a, R> {
    pub reader: R,
    pub hash: &'a mut Sha256,
}
impl<R: Read> Read for HashedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}
