//! 在后台分批处理. 清单只存在于本次操作持有的临时文件中, 不存储凭据.
use super::{
    transport::{Client, write::MAX_SINGLE},
    *,
};
use futures_util::{StreamExt, stream};
use std::{
    fs,
    io::{BufReader, BufWriter, Read, Seek},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};
mod conflicts;
mod execute;
mod modes;
mod native;
pub use native::SftpUploadCheck;
mod preflight;
mod scan;
pub(super) use scan::flat;
mod scope;
mod uploads;

const WIDTH: usize = 4;
const BLOCK: usize = 256;
#[derive(Clone, Default)]
pub struct Meter {
    pub signal: Progress,
    counters: Arc<Counters>,
}
#[derive(Default)]
struct Counters {
    found: AtomicU64,
    size: AtomicU64,
    done: AtomicU64,
    transferred: Arc<AtomicU64>,
    removing: std::sync::atomic::AtomicBool,
}
impl Meter {
    pub fn stats(&self) -> (u64, u64, u64, u64, bool) {
        let c = &self.counters;
        (
            c.found.load(Ordering::Relaxed),
            c.size.load(Ordering::Relaxed),
            c.done.load(Ordering::Relaxed),
            c.transferred.load(Ordering::Relaxed),
            c.removing.load(Ordering::Relaxed),
        )
    }
    fn child(&self) -> Progress {
        Progress {
            activity: self.signal.activity.clone(),
            cancelled: self.signal.cancelled.clone(),
            aggregate: Some(self.counters.transferred.clone()),
            ..Default::default()
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Step {
    Fetch(Object, Option<String>),
    SaveAs(Object, String),
    Put(
        PathBuf,
        String,
        u64,
        SystemTime,
        #[serde(default, skip_serializing_if = "Option::is_none")] Option<[u8; 32]>,
    ),
    Folder(String),
    Remove(Object),
    Mode(Object),
    Copy(Object, String),
    Cleanup(Object, Object),
}
impl Step {
    fn label(&self) -> String {
        match self {
            Self::Mode(o) | Self::Fetch(o, None) | Self::Remove(o) => o.key.clone(),
            Self::Fetch(o, Some(target)) => format!("{} -> {target}", o.key),
            Self::SaveAs(o, target) => format!("{} -> {target}", o.key),
            Self::Folder(k) => k.clone(),
            Self::Put(path, k, ..) => format!("{} -> {k}", path.display()),
            Self::Copy(o, k) => format!("{} -> {k}", o.key),
            Self::Cleanup(o, _) => o.key.clone(),
        }
    }
    fn size(&self) -> u64 {
        match self {
            Self::Fetch(o, _) | Self::Remove(o) | Self::Copy(o, _) | Self::Cleanup(o, _) => o.size,
            Self::SaveAs(o, _) => o.size,
            Self::Put(_, _, n, ..) => *n,
            Self::Folder(_) | Self::Mode(_) => 0,
        }
    }
}

struct Sheet {
    ftp: conflicts::Conflicts,
    delete_folders: u64,
    unversioned_folders: u64,
    risk_confirmed: bool,
    mapped: u64,
    exclusive_dirs: bool,
    skipped: u64,
    skipped_sample: Vec<String>,
    origin_supported: bool,
    file: BufWriter<File>,
    count: u64,
    size: u64,
    sample: Vec<String>,
    linked_uploads: bool,
    dav_failure: Option<files::web::DavFailure>,
    errors: Vec<io::ErrorKind>,
}
impl Sheet {
    fn new() -> io::Result<Self> {
        Ok(Self {
            ftp: Default::default(),
            delete_folders: 0,
            unversioned_folders: 0,
            risk_confirmed: false,
            file: BufWriter::with_capacity(65536, tempfile::tempfile()?),
            mapped: 0,
            exclusive_dirs: false,
            skipped: 0,
            skipped_sample: Vec::new(),
            origin_supported: true,
            count: 0,
            size: 0,
            sample: Vec::new(),
            linked_uploads: false,
            dav_failure: None,
            errors: Vec::new(),
        })
    }
    fn push(&mut self, row: &Step, error: Option<io::ErrorKind>) -> io::Result<()> {
        // 临时清单只存错误类别的序号, 过滤重建后仍能恢复原始类型及导出文案.
        let cause = error.map(|kind| {
            self.errors
                .iter()
                .position(|e| *e == kind)
                .unwrap_or_else(|| {
                    self.errors.push(kind);
                    self.errors.len() - 1
                })
        });
        let data = serde_json::to_vec(&(row, cause)).map_err(|_| input())?;
        if data.len() > 256 * 1024 {
            return Err(input());
        }
        self.file.write_all(&(data.len() as u32).to_le_bytes())?;
        self.file.write_all(&data)?;
        if let Step::Remove(o) = row
            && o.folder
        {
            self.delete_folders += 1;
            self.unversioned_folders += u64::from(o.etag.is_none());
        }
        self.linked_uploads |= matches!(row, Step::Put(.., Some(_)));
        self.mapped += u64::from(matches!(row, Step::Fetch(_, Some(_))));
        self.size = self.size.checked_add(row.size()).ok_or_else(invalid)?;
        if self.sample.len() < 64 {
            let mut label = row.label();
            if let Some(kind) = error {
                label.push_str(&format!(" ({kind})"))
            }
            self.sample.push(label);
        }
        self.count += 1;
        Ok(())
    }
    fn reader(&mut self) -> io::Result<BufReader<&File>> {
        Self::open_reader(&mut self.file)
    }
    fn open_reader(file: &mut BufWriter<File>) -> io::Result<BufReader<&File>> {
        file.flush()?;
        file.get_mut().rewind()?;
        Ok(BufReader::with_capacity(65536, file.get_ref()))
    }
}
fn read(r: &mut impl Read) -> io::Result<Step> {
    read_record(r).map(|(step, _)| step)
}
fn read_record(r: &mut impl Read) -> io::Result<(Step, Option<usize>)> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > 256 * 1024 {
        return Err(invalid());
    }
    let mut data = vec![0; n];
    r.read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(|_| invalid())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Download,
    Upload,
    Folder,
    Delete,
    Rename,
    Cleanup,
    Duplicate,
}
pub struct Plan {
    sheet: Sheet,
    verified: Option<Sheet>,
    connection: Connection,
    kind: Kind,
    prefix: String,
    directory: Option<PathBuf>,
}
impl Plan {
    pub fn delete_folders(&self) -> u64 {
        self.sheet.delete_folders
    }
    pub fn unversioned_folders(&self) -> u64 {
        if self.connection.is_files() {
            self.sheet.unversioned_folders
        } else {
            0
        }
    }
    // 授权仅属于当前清单. 失败项重建清单后, 重试必须再次确认.
    pub fn confirm_unversioned_folders(&mut self) {
        self.sheet.risk_confirmed = true;
    }
    pub fn write_list(&mut self, path: &Path) -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(input)?)?;
        let n = self.count();
        let errors = self.sheet.errors.clone();
        let mut r = self.sheet.reader()?;
        for _ in 0..n {
            if !self.connection.connected() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (row, cause) = read_record(&mut r)?;
            if let Some(index) = cause {
                let reason = errors.get(index).ok_or_else(invalid)?;
                writeln!(tmp, "{}\t{reason}", row.label())?;
            } else {
                writeln!(tmp, "{}", row.label())?;
            }
        }
        tmp.as_file().sync_all()?;
        if !self.connection.connected() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
        Ok(())
    }
    pub fn first_error(&self) -> Option<io::ErrorKind> {
        self.sheet.errors.first().copied()
    }
    pub fn dav_failure(&self) -> Option<String> {
        self.sheet.dav_failure.as_ref().map(ToString::to_string)
    }
    pub fn mapped_count(&self) -> u64 {
        self.sheet.mapped
    }
    pub fn skipped_count(&self) -> u64 {
        self.sheet.skipped
    }
    pub fn skipped_sample(&self) -> &[String] {
        &self.sheet.skipped_sample
    }
    pub fn origin_supported(&self) -> bool {
        self.sheet.origin_supported
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn count(&self) -> u64 {
        self.sheet.count
    }
    pub fn size(&self) -> u64 {
        self.sheet.size
    }
    pub fn sample(&self) -> &[String] {
        &self.sheet.sample
    }
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
    pub fn connection(&self) -> &Connection {
        &self.connection
    }
    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }
    pub fn retry_directory(&self) -> bool {
        self.kind == Kind::Download && self.sheet.exclusive_dirs
    }
    pub fn retarget_download(&mut self, dir: &Path, signal: &Progress) -> io::Result<()> {
        if !self.retry_directory() || !dir.is_absolute() || !self.connection.connected() {
            return Err(input());
        }
        let prior = self.directory.replace(dir.canonicalize()?);
        let supported = self.sheet.origin_supported;
        if let Err(e) = self.check_downloads(signal) {
            self.directory = prior;
            self.sheet.origin_supported = supported;
            return Err(e);
        }
        Ok(())
    }
    pub fn pending_cleanup(&self) -> u64 {
        self.verified.as_ref().map_or(0, |s| s.count)
    }
    pub fn execute(self, m: &Meter) -> io::Result<Option<Self>> {
        if self.unversioned_folders() > 0 && !self.sheet.risk_confirmed {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                DirectoryVersionRequired,
            ));
        }
        self.connection.allow(&self.prefix, self.kind)?;
        let c = self.connection.clone();
        let mut this = self;
        this.filter_ftp_conflicts(&m.signal)?;
        this.validate_scope(&m.signal)?;
        m.counters.found.store(this.count(), Ordering::Relaxed);
        m.counters.size.store(this.size(), Ordering::Relaxed);
        if c.is_files() {
            return this.execute_files(m);
        }
        run(Some(&c), &m.signal, async {
            let client = Client::new(&c)?;
            this.apply(&client, m).await
        })
    }
    fn append(&mut self, row: Step, m: &Meter) -> io::Result<()> {
        m.signal.check()?;
        self.sheet.push(&row, None)?;
        m.counters.found.store(self.count(), Ordering::Relaxed);
        m.counters.size.store(self.size(), Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
impl Plan {
    pub(super) fn probe(connection: Connection, n: u64) -> io::Result<Self> {
        let mut sheet = Sheet::new()?;
        for i in 0..n {
            sheet.push(
                &Step::Remove(Object {
                    rights: Default::default(),
                    name: format!("{i}.webp"),
                    key: format!("photos/sub/{i}.webp"),
                    etag: Some("\"version1\"".into()),
                    size: 256,
                    modified: None,
                    owner: connection.profile.id.clone(),
                    folder: false,
                }),
                None,
            )?;
        }
        Ok(Self {
            sheet,
            connection,
            kind: Kind::Delete,
            prefix: String::new(),
            directory: None,
            verified: None,
        })
    }
}
