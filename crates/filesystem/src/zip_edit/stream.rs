//! 数据流按块通过磁盘, 不把包或成员读入内存
use super::{
    metadata::{self, Archive, Entry},
    *,
};
use crate::zip_format::{self, Directory};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    fs::File,
    io::{Seek, SeekFrom},
};
use xfm_core::ZipSaveMode;

mod pipeline;
mod seal;
#[cfg(windows)]
mod watch;
use seal::Seal;
use seal::archive_signature;
#[cfg(windows)]
pub(super) use watch::Watch;

type Hash = [u8; 32];
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Signature {
    pub(super) id: u128,
    hash: Hash,
    zip: bool,
}

#[derive(Clone)]
pub(super) enum Baseline {
    Full(Signature),
    #[cfg(windows)]
    Watched {
        id: u128,
        headers: Hash,
        watch: std::sync::Arc<Watch>,
    },
}

impl Baseline {
    pub fn open(
        path: &Path,
        stop: &AtomicBool,
        progress: &Progress,
    ) -> io::Result<(Archive, Self)> {
        check_stop(stop)?;
        #[cfg(windows)]
        if let Ok(mut file) = open_source(path, true) {
            let id = identity(&file)?;
            if let Some(watch) = Watch::start(path, id) {
                let archive = Archive::read(&mut file, stop)?;
                let headers = Seal::start(&mut file, &archive, stop)?.headers();
                let baseline = Self::Watched {
                    id,
                    headers,
                    watch: watch.into(),
                };
                baseline.check_watch()?;
                return Ok((archive, baseline));
            }
        }
        // 未授予缓存权时不能靠时间戳代替原包内容校验.
        let mut file = source(path)?;
        let before = file.metadata()?;
        let archive = Archive::read(&mut file, stop)?;
        progress.stage(Phase::Checking, before.len());
        let hash = archive_signature(&mut file, &archive, stop, Some(progress))?;
        if before.len() != file.metadata()?.len()
            || before.modified()? != file.metadata()?.modified()?
        {
            return Err(InvalidData.into());
        }
        Ok((archive, Self::Full(hash)))
    }

    pub fn check_watch(&self) -> io::Result<()> {
        #[cfg(windows)]
        if let Self::Watched { watch, .. } = self
            && !watch.intact()
        {
            // 通知已失效后不能重新申请并把外部修改当成本次编辑的原始内容.
            return Err(InvalidData.into());
        }
        Ok(())
    }

    fn identity(&self) -> u128 {
        match self {
            Self::Full(hash) => hash.id,
            #[cfg(windows)]
            Self::Watched { id, .. } => *id,
        }
    }
    fn checked(&self, path: &Path) -> io::Result<Checked> {
        let id = self.identity();
        // 先阻止新写入, 再判断从编辑开始至今是否一直有效, 消除交接窗口.
        let input = Checked::open(path, id)?;
        self.check_watch()?;
        Ok(input)
    }

    fn compare_headers(&self, _seal: &Seal) -> io::Result<Option<Signature>> {
        match self {
            Self::Full(hash) => Ok(Some(*hash)),
            #[cfg(windows)]
            Self::Watched { headers, .. } if *headers == _seal.headers() => Ok(None),
            #[cfg(windows)]
            Self::Watched { .. } => Err(InvalidData.into()),
        }
    }
}

#[cfg(windows)]
pub(super) fn identity(file: &File) -> io::Result<u128> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 句柄由借用的 File 持有, 同步调用仅写入当前栈上的结构体
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
    Ok((u128::from(info.dwVolumeSerialNumber) << 64)
        | (u128::from(info.nFileIndexHigh) << 32)
        | u128::from(info.nFileIndexLow))
}
#[cfg(unix)]
pub(super) fn identity(file: &File) -> io::Result<u128> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok((u128::from(meta.dev()) << 64) | u128::from(meta.ino()))
}

const CHUNK: usize = 256 * 1024;

pub(super) fn source(path: &Path) -> io::Result<File> {
    open_source(path, false)
}
fn open_source(path: &Path, _protect: bool) -> io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || crate::blocked(&meta) {
        return Err(Unsupported.into());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        if _protect {
            use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
            // 允许系统改名/替换, 不允许另一个写句柄, 路径身份另行复查
            options.share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0);
        }
    }
    let file = options.open(path)?;
    let current = file.metadata()?;
    if !current.is_file() || crate::blocked(&current) || meta.len() != current.len() {
        return Err(InvalidData.into());
    }
    Ok(file)
}

fn check_stop(stop: &AtomicBool) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        Err(Interrupted.into())
    } else {
        Ok(())
    }
}

struct Pump<'a> {
    progress: Option<&'a Progress>,
    buf: Vec<u8>,
}
impl<'a> Pump<'a> {
    fn new(progress: Option<&'a Progress>) -> Self {
        Self {
            progress,
            buf: vec![0; CHUNK],
        }
    }
    /// 长度由已经核对的元数据给出. 不信任解压器会在声明长度处自行结束
    fn copy(
        &mut self,
        input: &mut dyn Read,
        out: &mut dyn Write,
        mut left: u64,
        stop: &AtomicBool,
        crc: bool,
    ) -> io::Result<(Hash, u32)> {
        let mut hash = Sha256::new();
        let mut checksum = crc32fast::Hasher::new();
        while left != 0 {
            check_stop(stop)?;
            let n = left.min(CHUNK as u64) as usize;
            let buf = &mut self.buf[..n];
            input.read_exact(buf)?;
            hash.update(&*buf);
            if crc {
                checksum.update(buf)
            }
            out.write_all(buf)?;
            left -= n as u64;
            if let Some(progress) = self.progress {
                progress.advance(n as u64)
            }
        }
        check_stop(stop)?;
        Ok((hash.finalize().into(), checksum.finalize()))
    }

    fn decoded(
        &mut self,
        file: &mut File,
        e: &Entry,
        stop: &AtomicBool,
        out: &mut dyn Write,
    ) -> io::Result<(Hash, Hash)> {
        file.seek(SeekFrom::Start(e.start))?;
        let r = &e.record;
        let (hash, crc, raw) = if r.method() == 0 {
            let (hash, crc) = self.copy(file, out, r.size, stop, true)?;
            (hash, crc, hash)
        } else {
            let mut packed = Sha256::new();
            let mut decoder = DeflateDecoder::new(seal::HashedReader {
                reader: file.take(r.packed),
                hash: &mut packed,
            });
            let result = self.copy(&mut decoder, out, r.size, stop, true)?;
            if decoder.read(&mut [0])? != 0 || decoder.total_in() != r.packed {
                return Err(InvalidData.into());
            }
            (result.0, result.1, packed.finalize().into())
        };
        if crc != r.crc() {
            return Err(InvalidData.into());
        }
        Ok((hash, raw))
    }
}

pub(super) fn fingerprint(file: &mut File, stop: &AtomicBool) -> io::Result<(u64, Signature)> {
    tracked(file, stop, None)
}
pub(super) fn import(
    path: &Path,
    progress: &Progress,
    archive: &Baseline,
) -> io::Result<(u64, Signature)> {
    let mut file = source(path)?;
    if identity(&file)? == archive.identity() {
        return Err(InvalidInput.into());
    }
    progress.stage(Phase::Importing, file.metadata()?.len());
    tracked(&mut file, &progress.stop, Some(progress))
}
pub(super) fn tracked(
    file: &mut File,
    stop: &AtomicBool,
    progress: Option<&Progress>,
) -> io::Result<(u64, Signature)> {
    let before = file.metadata()?;
    file.rewind()?;
    let (hash, _) = Pump::new(progress).copy(file, &mut io::sink(), before.len(), stop, false)?;
    let after = file.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(InvalidData.into());
    }
    Ok((
        before.len(),
        Signature {
            id: identity(file)?,
            hash,
            zip: false,
        },
    ))
}
#[cfg(test)]
pub(super) fn signature(path: &Path, stop: &AtomicBool) -> io::Result<(u64, Signature)> {
    fingerprint(&mut source(path)?, stop)
}
pub(super) fn verify(path: &Path, expected: Signature, stop: &AtomicBool) -> io::Result<()> {
    let mut file = source(path)?;
    if read_as(&mut file, expected, stop, None)? != expected {
        return Err(InvalidData.into());
    }
    Ok(())
}

fn read_as(
    file: &mut File,
    expected: Signature,
    stop: &AtomicBool,
    progress: Option<&Progress>,
) -> io::Result<Signature> {
    if expected.zip {
        let archive = Archive::read(file, stop)?;
        archive_signature(file, &archive, stop, progress)
    } else {
        Ok(tracked(file, stop, progress)?.1)
    }
}

// 大包校验期间路径可能已经指向别的文件. 比较句柄和路径, 并在另一个大文件校验后再次核对
pub(super) struct Checked {
    pub file: File,
    id: u128,
    len: u64,
    modified: std::time::SystemTime,
}
impl Checked {
    pub fn open(path: &Path, id: u128) -> io::Result<Self> {
        let checked = Self::from_file(open_source(path, true)?)?;
        if checked.id != id {
            return Err(InvalidData.into());
        }
        Ok(checked)
    }
    fn from_file(file: File) -> io::Result<Self> {
        let meta = file.metadata()?;
        let id = identity(&file)?;
        Ok(Self {
            file,
            id,
            len: meta.len(),
            modified: meta.modified()?,
        })
    }
    pub fn size(&self) -> u64 {
        self.len
    }
    pub fn confirm(&self, path: &Path) -> io::Result<()> {
        let file = source(path)?;
        let meta = file.metadata()?;
        if identity(&file)? != self.id
            || meta.len() != self.len
            || meta.modified()? != self.modified
        {
            return Err(InvalidData.into());
        }
        Ok(())
    }
}
pub(super) fn recheck(
    path: &Path,
    expected: Signature,
    stop: &AtomicBool,
    progress: &Progress,
) -> io::Result<Checked> {
    let mut checked = Checked::open(path, expected.id)?;
    if read_as(&mut checked.file, expected, stop, Some(progress))? != expected {
        return Err(InvalidData.into());
    }
    checked.confirm(path)?;
    Ok(checked)
}
pub(super) fn same_file(path: &Path, expected: Signature) -> bool {
    source(path)
        .and_then(|f| identity(&f))
        .is_ok_and(|id| id == expected.id)
}

impl Plan {
    pub fn stream_member(
        &self,
        i: usize,
        stop: &AtomicBool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        check_stop(stop)?;
        let item = self.items.get(i).ok_or(InvalidInput)?;
        match &item.source {
            Source::Existing(index) => {
                let mut input = self.baseline.checked(&self.path)?;
                let file = &mut input.file;
                let a = Archive::read(file, stop)?;
                let seal = Seal::start(file, &a, stop)?;
                if let Some(expected) = self.baseline.compare_headers(&seal)?
                    && seal.finish(file, &a, &mut Pump::new(None), stop)? != expected
                {
                    return Err(InvalidData.into());
                }
                let e = a.entries.get(*index).ok_or(InvalidData)?;
                if e.record.size != item.size {
                    return Err(InvalidData.into());
                }
                Pump::new(None).decoded(file, e, stop, out)?;
                input.confirm(&self.path)?;
                self.baseline.check_watch()?;
            }
            Source::Folder(_) => return Err(InvalidInput.into()),
            Source::Local(path, expected) => {
                let mut file = source(path)?;
                if identity(&file)? != expected.id
                    || file.metadata()?.len() != item.size
                    || Pump::new(None)
                        .copy(&mut file, out, item.size, stop, false)?
                        .0
                        != expected.hash
                {
                    return Err(InvalidData.into());
                }
            }
        }
        Ok(())
    }
}

enum Verify {
    // 原压缩段和数据描述符直接复制, 完整校验时额外比对回读摘要
    Raw(Hash),
    // 新压缩的数据需要解压, 核对未压缩长度, CRC 和导入文件摘要
    Added(Hash),
}
struct Expected {
    local: Hash,
    payload: Verify,
}
struct Written {
    directory_offset: u64,
    directory: Vec<u8>,
    comment: Vec<u8>,
    expected: Vec<Expected>,
}

impl Written {
    pub fn verify(
        &self,
        file: &mut File,
        mode: ZipSaveMode,
        stop: &AtomicBool,
        progress: &Progress,
    ) -> io::Result<(Archive, Signature)> {
        let dir = Directory::read(file, &|| stop.load(Ordering::Relaxed))?;
        if dir.offset != self.directory_offset
            || dir.data != self.directory
            || dir.comment != self.comment
            || dir.count != self.expected.len()
        {
            return Err(InvalidData.into());
        }
        drop(dir);
        let a = Archive::read(file, stop)?;
        let mut pump = Pump::new(Some(progress));
        let mut seal = Seal::start(file, &a, stop)?;
        for (index, (entry, expected)) in a.entries.iter().zip(&self.expected).enumerate() {
            check_stop(stop)?;
            if digest(&entry.local) != expected.local {
                return Err(InvalidData.into());
            }
            match expected.payload {
                Verify::Raw(hash) => {
                    if mode == ZipSaveMode::Full {
                        file.seek(SeekFrom::Start(entry.start))?;
                        let len = entry.end - entry.start;
                        if pump.raw(file, None, len, stop, false)?.0 != hash {
                            return Err(InvalidData.into());
                        }
                    }
                    // 快速保存复用复制时的预期摘要, 后续冲突检查仍能发现内容变化
                    seal.record(index, hash)?;
                }
                Verify::Added(hash) => {
                    let (actual, packed) = pump.decoded(file, entry, stop, &mut io::sink())?;
                    if actual != hash || entry.end - entry.start != entry.record.packed {
                        return Err(InvalidData.into());
                    }
                    seal.record(index, packed)?;
                }
            }
        }
        let signature = seal.finish(file, &a, &mut pump, stop)?;
        Ok((a, signature))
    }
}

fn write(
    plan: &Plan,
    mut archive: Archive,
    input: &mut File,
    output: &mut File,
    stop: &AtomicBool,
    progress: &Progress,
) -> io::Result<Written> {
    let mut seal = Seal::start(input, &archive, stop)?;
    let expected_source = plan.baseline.compare_headers(&seal)?;
    let mut expected = Vec::with_capacity(plan.items.len());
    let mut directory = Vec::new();
    let mut pump = Pump::new(Some(progress));
    for item in &plan.items {
        check_stop(stop)?;
        let offset = output.stream_position()?;
        let (record, verify) = match &item.source {
            Source::Existing(index) => {
                let entry = archive.entries.get_mut(*index).ok_or(InvalidData)?;
                if entry.record.size != item.size {
                    return Err(InvalidData.into());
                }
                entry.rename(&item.name)?;
                output.write_all(&entry.local)?;
                input.seek(SeekFrom::Start(entry.start))?;
                let stored = entry.record.method() == 0;
                let (hash, crc) = pump.raw(
                    input,
                    Some(output),
                    entry.end - entry.start,
                    stop,
                    stored && entry.record.flags() & 8 == 0,
                )?;
                seal.record(*index, hash)?;
                if stored && entry.record.flags() & 8 == 0 && entry.record.crc() != crc {
                    return Err(InvalidData.into());
                }
                (
                    entry.record.clone(),
                    Expected {
                        local: digest(&entry.local),
                        payload: Verify::Raw(hash),
                    },
                )
            }
            Source::Folder(folder) => {
                if !item.name.ends_with('/') || item.size != 0 {
                    return Err(InvalidData.into());
                }
                let (local, r) = metadata::added(&item.name, 0, 0, 0, None, folder.modified)?;
                output.write_all(&local)?;
                (
                    r,
                    Expected {
                        local: digest(&local),
                        payload: Verify::Raw(digest(&[])),
                    },
                )
            }
            Source::Local(path, id) => {
                let mut file = source(path)?;
                if identity(&file)? != id.id || file.metadata()?.len() != item.size {
                    return Err(InvalidData.into());
                }
                let original = if let Some(i) = item.original {
                    let entry = archive.entries.get_mut(i).ok_or(InvalidData)?;
                    entry.rename(&item.name)?;
                    Some(&*entry)
                } else {
                    None
                };
                let modified = file.metadata()?.modified()?;
                let (placeholder, _) =
                    metadata::added(&item.name, item.size, 0, 0, original, modified)?;
                output.write_all(&placeholder)?;
                let start = output.stream_position()?;
                let mut deflate = DeflateEncoder::new(&mut *output, Compression::default());
                let (hash, crc) = pump.copy(&mut file, &mut deflate, item.size, stop, true)?;
                deflate.finish()?;
                if hash != id.hash {
                    return Err(InvalidData.into());
                }
                let end = output.stream_position()?;
                let (local, r) =
                    metadata::added(&item.name, item.size, end - start, crc, original, modified)?;
                if local.len() != placeholder.len() {
                    return Err(InvalidData.into());
                }
                output.seek(SeekFrom::Start(offset))?;
                output.write_all(&local)?;
                output.seek(SeekFrom::Start(end))?;
                (
                    r,
                    Expected {
                        local: digest(&local),
                        payload: Verify::Added(hash),
                    },
                )
            }
        };
        metadata::append(record, offset, &mut directory)?;
        expected.push(verify);
    }
    // 有连续监视时, 被删除或替换的数据无需读入. 无监视时仍覆盖全部原始数据
    if let Some(expected) = expected_source
        && seal.finish(input, &archive, &mut pump, stop)? != expected
    {
        return Err(InvalidData.into());
    }
    plan.baseline.check_watch()?;
    let offset = output.stream_position()?;
    output.write_all(&directory)?;
    zip_format::finish(
        output,
        offset,
        directory.len() as u64,
        expected.len(),
        &archive.comment,
        archive.zip64,
    )?;
    Ok(Written {
        directory_offset: offset,
        directory,
        expected,
        comment: archive.comment,
    })
}

fn create_output(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("writing-").suffix(".part");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_TEMPORARY, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        // 从创建到提交保持同一个句柄, 禁止其他写入, 同时允许同卷改名
        builder.make_in(dir, |path| {
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                .custom_flags(FILE_ATTRIBUTE_TEMPORARY.0)
                .open(path)
        })
    }
    #[cfg(not(windows))]
    builder.tempfile_in(dir)
}

fn check_overwrite(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.permissions().readonly() {
        return Err(PermissionDenied.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
        // 仅探测读取和替换所需的访问权, 不持续阻止其他应用读取
        let _probe = File::options()
            .access_mode(0x80000000 | 0x10000)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
    }
    Ok(())
}

pub(super) fn save(
    plan: &Plan,
    dest: &Path,
    stop: &AtomicBool,
    progress: &Progress,
    target: Option<job::Target<'_>>,
) -> io::Result<Plan> {
    check_stop(stop)?;

    if !dest.is_absolute()
        || dest
            .extension()
            .is_none_or(|x| !x.eq_ignore_ascii_case("zip"))
    {
        return Err(InvalidInput.into());
    }
    crate::validate_component(dest.file_name().ok_or(InvalidInput)?)?;
    if dest != plan.path && dest.try_exists()? {
        return Err(AlreadyExists.into());
    }
    let mut input = plan.baseline.checked(&plan.path)?;
    if dest == plan.path {
        check_overwrite(dest)?
    }
    let archive = Archive::read(&mut input.file, stop)?;
    let (work, required) = plan.budget(&archive)?;
    if let Some(t) = &target {
        progress.check_space(required, t.free)?
    }
    let added = plan
        .items
        .iter()
        .filter(|it| matches!(it.source, Source::Local(..)))
        .map(|it| it.size)
        .sum::<u64>();
    let writing = match plan.baseline {
        Baseline::Full(_) => archive
            .entries
            .iter()
            .map(|e| e.end - e.start)
            .sum::<u64>()
            .saturating_add(added),
        #[cfg(windows)]
        Baseline::Watched { .. } => work,
    };
    let mode = target.as_ref().map_or(ZipSaveMode::Full, |t| t.mode);
    let scratch = recovery::Scratch::create(dest, target.map(|t| t.profile))?;
    let mut temp = create_output(&scratch.dir)?;
    progress.stage(Phase::Writing, writing);
    let written = write(
        plan,
        archive,
        &mut input.file,
        temp.as_file_mut(),
        stop,
        progress,
    )?;
    input.confirm(&plan.path)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    let (file, temp) = temp.into_parts();
    let mut output = Checked::from_file(file)?;
    output.confirm(&temp)?;
    let verify_bytes = match mode {
        ZipSaveMode::Quick => added,
        ZipSaveMode::Full => work,
    };
    progress.stage(Phase::Verifying, verify_bytes);
    let (checked, hash) = written.verify(&mut output.file, mode, stop, progress)?;
    output.confirm(&temp)?;
    let next = Plan::from_archive(dest.to_owned(), Baseline::Full(hash), checked)?;
    if next.items.len() != plan.items.len()
        || next
            .items
            .iter()
            .zip(&plan.items)
            .any(|(a, b)| a.name != b.name || a.size != b.size)
    {
        return Err(InvalidData.into());
    }
    // Windows 的两个句柄在复查和提交之间持续阻止外部写入. 其他平台仍按内容复查
    let extra = if cfg!(windows) {
        0
    } else {
        input.size().saturating_add(output.size())
    };
    progress.stage(Phase::Rechecking, added.saturating_add(extra));
    for item in &plan.items {
        if let Source::Local(path, id) = &item.source {
            recheck(path, *id, stop, progress)?;
        }
    }
    // 文件内容回读结束后再核对目录, 包括空目录, 避免保存时静默漏收
    folders::verify_directories(&plan.items, stop)?;
    let original = replace::Original {
        guard: input,
        baseline: &plan.baseline,
    };
    let updated = replace::Verified {
        guard: output,
        signature: hash,
    };
    if dest == plan.path {
        replace::publish(temp, dest, original, updated, stop, progress)?;
    } else {
        original.confirm(&plan.path, stop, progress)?;
        updated.confirm(&temp, stop, progress)?;
        progress.commit(stop)?;
        temp.persist_noclobber(dest).map_err(|e| e.error)?;
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_and_full_check_new_payloads_and_keep_the_same_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.zip");
        fs::write(&path, super::super::tests::legacy_zip(true)).unwrap();
        let mut plan = Plan::open(path.clone()).unwrap();
        plan.change(Some(0), "改名.docx".into(), None).unwrap();
        let added = dir.path().join("new.txt");
        let content = b"verify added data";
        fs::write(&added, content).unwrap();
        plan.add_files("", vec![added]).unwrap();
        let stop = AtomicBool::new(false);
        let mut input = source(&path).unwrap();
        let archive = Archive::read(&mut input, &stop).unwrap();
        let mut output = create_output(dir.path()).unwrap();
        let written = write(
            &plan,
            archive,
            &mut input,
            output.as_file_mut(),
            &stop,
            &Progress::default(),
        )
        .unwrap();
        let file = output.as_file_mut();
        let quick = Progress::default();
        let full = Progress::default();
        let (archive, expected) = written
            .verify(file, ZipSaveMode::Quick, &stop, &quick)
            .unwrap();
        let (_, checked) = written
            .verify(file, ZipSaveMode::Full, &stop, &full)
            .unwrap();
        assert!(expected == checked);
        assert_eq!(quick.snapshot().done, content.len() as u64);
        let original = &archive.entries[0];
        assert_eq!(
            full.snapshot().done - quick.snapshot().done,
            original.end - original.start
        );

        // 模拟已写入的数据损坏. 完整校验在提交前检出, 快速保存留下的预期摘要
        // 也能在下一次复查时检出, 不能把损坏的内容当作新的基准
        file.seek(SeekFrom::Start(original.start)).unwrap();
        let mut byte = [0u8];
        file.read_exact(&mut byte).unwrap();
        file.seek(SeekFrom::Start(original.start)).unwrap();
        file.write_all(&[byte[0] ^ 1]).unwrap();
        assert!(
            written
                .verify(file, ZipSaveMode::Full, &stop, &full)
                .is_err()
        );
        assert!(archive_signature(file, &archive, &stop, None).unwrap() != expected);
        file.seek(SeekFrom::Start(original.start)).unwrap();
        file.write_all(&byte).unwrap();
        file.seek(SeekFrom::Start(archive.entries[1].start))
            .unwrap();
        file.write_all(&[0xff]).unwrap();
        for mode in [ZipSaveMode::Quick, ZipSaveMode::Full] {
            assert!(
                written
                    .verify(file, mode, &stop, &Progress::default())
                    .is_err()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn temporary_zip_denies_external_writers_until_publish() {
        let dir = tempfile::tempdir().unwrap();
        let temp = create_output(dir.path()).unwrap();
        let blocked = |path: &Path| {
            assert!(File::options().write(true).open(path).is_err());
        };
        blocked(temp.path());
        let (file, path) = temp.into_parts();
        let output = Checked::from_file(file).unwrap();
        blocked(&path);
        output.confirm(&path).unwrap();
        drop(output);
        File::options().write(true).open(&path).unwrap();
    }

    #[test]
    fn checked_path_rejects_replaced_or_modified_files_without_removing_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("updated.zip");
        let before = dir.path().join("first");
        fs::write(&path, b"data").unwrap();
        let job = Progress::default();
        let sig = signature(&path, &job.stop).unwrap().1;
        let state = recheck(&path, sig, &job.stop, &job).unwrap();
        state.confirm(&path).unwrap();
        fs::rename(&path, &before).unwrap();
        fs::write(&path, b"data").unwrap();
        assert!(state.confirm(&path).is_err());
        #[cfg(windows)]
        assert!(fs::write(&before, b"blocked").is_err());
        let mut state = state;
        state.file = source(&path).unwrap();
        fs::write(&before, b"external changes").unwrap();
        assert!(state.confirm(&before).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"data");
        assert_eq!(fs::read(&before).unwrap(), b"external changes");
    }

    // 在一个完整块和一段短写后模拟磁盘写满, 不修改真实卷的可用空间
    struct Quota<'a> {
        file: &'a mut File,
        left: usize,
    }
    impl Write for Quota<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.left == 0 {
                return Err(StorageFull.into());
            }
            let n = self.file.write(&bytes[..self.left.min(bytes.len())])?;
            self.left -= n;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }
    #[test]
    fn full_disk_after_short_write_discards_partial_and_keeps_original() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file.zip");
        fs::write(&dest, b"untouched").unwrap();
        let job = Progress::default();
        job.stage(Phase::Writing, 2 * CHUNK as u64);
        {
            let scratch = recovery::Scratch::create(&dest, Some(dir.path())).unwrap();
            let mut temp = tempfile::NamedTempFile::new_in(&scratch.dir).unwrap();
            let mut writer = Quota {
                file: temp.as_file_mut(),
                left: CHUNK + 11,
            };
            let err = Pump::new(Some(&job))
                .copy(
                    &mut io::repeat(0x87),
                    &mut writer,
                    2 * CHUNK as u64,
                    &job.stop,
                    false,
                )
                .unwrap_err();
            assert_eq!(err.kind(), StorageFull);
            assert_eq!(job.snapshot().done, CHUNK as u64);
            assert_eq!(
                temp.as_file().metadata().unwrap().len(),
                (CHUNK + 11) as u64
            );
        }
        assert_eq!(fs::read(&dest).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(interrupted(dir.path()).unwrap().is_empty());
    }
}
