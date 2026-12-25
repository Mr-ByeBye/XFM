//! 对象存储连接. 配置和凭据分离, 不读取环境中的 AWS 凭据.
use super::{Permit, Progress, component, invalid};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
pub mod batch;
mod download;
pub(super) mod files;
pub use files::web::DirectoryVersionRequired;
pub fn dav_failure(error: &io::Error) -> Option<String> {
    error
        .get_ref()?
        .downcast_ref::<files::web::DavFailure>()
        .map(ToString::to_string)
}
mod permissions;
mod unix;
pub use permissions::{Access, CheckResult, FtpAccess};
pub use unix::{FileRights, ModeChanges, ModePatch, mode_text, parse_mode};
mod listing;
mod sign;
use std::sync::Weak;
use tokio::runtime::Runtime;
use url::Url;
use xfm_core::BucketProfile;
use xfm_platform::Platform;
use zeroize::Zeroizing;
pub mod cache;
#[cfg(test)]
mod tests;
mod transport;
pub use transport::write::{Change, PendingList, PendingUpload};

struct Keys {
    access: Zeroizing<String>,
    secret: Zeroizing<String>,
    token: Zeroizing<String>,
}

#[derive(Clone)]
pub struct Connection {
    account_root: Option<Arc<BucketProfile>>,
    files: Option<super::Location>,
    session: Arc<std::sync::atomic::AtomicBool>,
    profile: Arc<BucketProfile>,
    keys: Arc<Keys>,
    permissions: Arc<permissions::Checks>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Object {
    #[serde(default, skip_serializing_if = "FileRights::empty")]
    pub rights: FileRights,
    pub name: String,
    pub folder: bool,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    key: String,
    etag: Option<String>,
    owner: String,
}

impl Object {
    pub fn identity(&self) -> (&str, Option<&str>) {
        (&self.key, self.etag.as_deref())
    }
    pub fn into_identity(self) -> (String, Option<String>) {
        (self.key, self.etag)
    }
    pub fn prefix(&self) -> Option<&str> {
        self.folder.then_some(&self.key)
    }
    pub fn actionable(&self) -> bool {
        self.folder || self.downloadable()
    }
    pub fn downloadable(&self) -> bool {
        !self.folder && self.etag.is_some() && download::valid_source(&self.name)
    }
    pub fn download_name(&self) -> io::Result<String> {
        Ok(download::local_name(&self.name)?.into_owned())
    }
    pub fn requires_mapping(&self) -> bool {
        download::requires_mapping(&self.name)
    }
}

fn input() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn safe_prefix(prefix: &str) -> bool {
    prefix.is_empty()
        || (prefix.len() <= 1024
            && prefix
                .strip_suffix('/')
                .is_some_and(|s| s.split('/').all(component)))
}

pub fn folder_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .split('/')
            .all(|s| component(s) && s.trim() == s && crate::validate_component(s.as_ref()).is_ok())
}

fn account(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|v| v.is_ascii_hexdigit())
}
fn r2_host(host: &str) -> bool {
    let Some(s) = host.strip_suffix(".r2.cloudflarestorage.com") else {
        return false;
    };
    let mut parts = s.split('.');
    parts.next().is_some_and(account)
        && matches!(parts.next(), None | Some("eu" | "fedramp" | "us"))
        && parts.next().is_none()
}

pub(super) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn b2_host(host: &str) -> bool {
    host.strip_prefix("s3.")
        .and_then(|s| s.strip_suffix(".backblazeb2.com"))
        .is_some_and(|region| !region.is_empty() && !region.contains('.'))
}
pub fn profile(mut p: BucketProfile) -> io::Result<BucketProfile> {
    use ring::rand::{SecureRandom, SystemRandom};
    if p.id.is_empty() {
        let mut bytes = [0; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| io::ErrorKind::Other)?;
        p.id = hex(&bytes);
    }
    if p.ssh.is_some() || p.ftp.is_some() || p.file_service || p.anonymous || !account(&p.id) {
        return Err(input());
    }
    let raw = p.endpoint.trim().trim_end_matches('/');
    let endpoint = if p.r2 && account(raw) {
        format!("https://{raw}.r2.cloudflarestorage.com")
    } else {
        raw.to_owned()
    };
    let url = Url::parse(&endpoint).map_err(|_| input())?;
    let host = url.host_str().ok_or_else(input)?;
    let canonical = url.origin().ascii_serialization();
    let secure = url.scheme() == "https"
        || (cfg!(test) && host == "127.0.0.1" && url.scheme() == "http" && !p.r2);
    if !secure
        || endpoint.len() > 512
        || !endpoint.eq_ignore_ascii_case(&canonical)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || (p.r2 && (!r2_host(host) || url.port().is_some()))
    {
        return Err(input());
    }
    if p.r2 {
        p.region = "auto".into();
        p.virtual_host = false;
    }
    p.endpoint = canonical;
    p.bucket = p.bucket.trim().to_owned();
    p.region = p.region.trim().to_owned();
    p.label = p.label.trim().to_owned();
    if p.label.is_empty() {
        p.label = if p.bucket.is_empty() {
            host.chars().take(64).collect()
        } else {
            p.bucket.clone()
        };
    }
    let b = &p.bucket;
    // B2 已有桶可能含大写字母. 仅路径式寻址能在签名和请求中原样保留桶名.
    let b2 = b2_host(host);
    let allow_uppercase = b2 && !p.virtual_host && !p.r2;
    if (!b.is_empty()
        && (!((if b2 { 6 } else { 3 })..=63).contains(&b.len())
            || b.parse::<std::net::Ipv4Addr>().is_ok()
            || !b.split('.').all(|s| {
                !s.is_empty()
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && s.bytes().all(|v| {
                        v.is_ascii_lowercase()
                            || v.is_ascii_digit()
                            || v == b'-'
                            || (allow_uppercase && v.is_ascii_uppercase())
                    })
            })
            || (b.contains('.') && (p.r2 || p.virtual_host))))
        || (b.is_empty() && !p.prefix.is_empty())
        || (p.virtual_host && url.domain().is_none())
        || p.region.is_empty()
        || p.region.len() > 64
        || !p
            .region
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || p.label.chars().count() > 64
        || p.label.chars().any(char::is_control)
    {
        return Err(input());
    }
    if !p.prefix.is_empty() && !p.prefix.ends_with('/') {
        p.prefix.push('/');
    }
    if !safe_prefix(&p.prefix) {
        return Err(input());
    }
    Ok(p)
}

// 便携配置即使被修改也不能让系统已记住的凭据改投另一个主机, 桶或前缀.
fn target(p: &BucketProfile) -> String {
    let mut h = Sha256::new();
    if p.file_service {
        h.update(b"xfm-file-login-v1\0");
        if let Some(ftp) = p.ftp {
            // 凭据限定到原来的 TLS 类型和数据连接方式, 不能通过编辑配置降级为明文
            h.update(b"ftp-v1\0");
            if ftp.writable {
                h.update(b"write\0");
            }
            h.update([
                match ftp.security {
                    xfm_core::FtpSecurity::ExplicitTls => 1,
                    xfm_core::FtpSecurity::ImplicitTls => 2,
                    xfm_core::FtpSecurity::Plain => 3,
                },
                u8::from(ftp.active),
            ]);
        }
        if let Some(ssh) = &p.ssh {
            h.update(b"ssh-v2\0");
            h.update(ssh.host_key.as_bytes());
            match &ssh.identity {
                xfm_core::SshIdentity::System => h.update([0]),
                xfm_core::SshIdentity::Password => h.update([1]),
                xfm_core::SshIdentity::PrivateKey(path) => {
                    h.update([2]);
                    h.update(path.as_bytes());
                }
            }
            h.update([0]);
        }
    }
    for s in [&p.id, &p.endpoint, &p.bucket, &p.region, &p.prefix] {
        h.update(s.as_bytes());
        h.update([0]);
    }
    h.update([p.virtual_host as u8, p.r2 as u8]);
    hex(&h.finalize())
}

pub fn forget(p: &BucketProfile, api: &dyn Platform) -> io::Result<()> {
    api.set_bucket_key(&target(p), None)
}

impl Connection {
    pub fn new(
        p: BucketProfile,
        access: String,
        secret: String,
        token: String,
    ) -> io::Result<Self> {
        let access = Zeroizing::new(access);
        let secret = Zeroizing::new(secret);
        let token = Zeroizing::new(token);
        let p = profile(p)?;
        if access.is_empty()
            || secret.is_empty()
            || access.len() > 256
            || secret.len() > 1024
            || token.len() > 8192
            || !access
                .bytes()
                .chain(secret.bytes())
                .chain(token.bytes())
                .all(|b| b.is_ascii_graphic())
            || (!token.is_empty() && p.remembered)
        {
            return Err(input());
        }
        Ok(Self {
            profile: Arc::new(p),
            account_root: None,
            files: None,
            permissions: Default::default(),
            session: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            keys: Arc::new(Keys {
                access,
                secret,
                token,
            }),
        })
    }

    pub fn is_bucket_list(&self) -> bool {
        !self.is_files() && self.profile.bucket.is_empty()
    }
    pub fn multi_bucket(&self) -> bool {
        self.account_root.is_some() || self.is_bucket_list()
    }
    pub fn login_profile(&self) -> &BucketProfile {
        self.account_root.as_deref().unwrap_or(&self.profile)
    }

    // 根连接共享凭据和断开信号. 每个桶有独立的对象归属和权限记录.
    pub fn at_bucket(&self, name: &str) -> io::Result<Self> {
        if name == self.profile.bucket {
            return Ok(self.clone());
        }
        let root = self.account_root.as_ref().unwrap_or(&self.profile);
        if self.is_files() || !root.bucket.is_empty() || name.trim() != name {
            return Err(input());
        }
        let mut next = self.clone();
        next.permissions = Default::default();
        if name.is_empty() {
            next.profile = root.clone();
            next.account_root = None;
        } else {
            let mut child = (**root).clone();
            child.bucket = name.into();
            if name.contains('.') || name.bytes().any(|b| b.is_ascii_uppercase()) {
                child.virtual_host = false;
            }
            child.id = target(&child)[..32].into();
            child.remembered = false;
            next.profile = Arc::new(profile(child)?);
            next.account_root = Some(root.clone());
        }
        Ok(next)
    }
    pub fn attach(mut self, session: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.session = session;
        self
    }
    pub fn connected(&self) -> bool {
        self.session.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn profile(&self) -> &BucketProfile {
        &self.profile
    }
    pub fn remember(&self, api: &dyn Platform) -> io::Result<()> {
        if let Some(loc) = self.files.as_ref() {
            if !self.profile.remembered || loc.auth.user.is_empty() {
                return Err(input());
            }
            let mut data = Zeroizing::new(loc.auth.user.as_bytes().to_vec());
            data.push(0);
            data.extend_from_slice(loc.auth.password.as_bytes());
            return api.set_bucket_key(&target(&self.profile), Some(&data));
        }
        if !self.profile.remembered || !self.keys.token.is_empty() {
            return Err(input());
        }
        let mut data = Zeroizing::new(Vec::with_capacity(
            self.keys.access.len() + self.keys.secret.len() + 1,
        ));
        data.extend_from_slice(self.keys.access.as_bytes());
        data.push(0);
        data.extend_from_slice(self.keys.secret.as_bytes());
        api.set_bucket_key(&target(&self.profile), Some(&data))
    }
    pub fn restore(p: BucketProfile, api: &dyn Platform) -> io::Result<Self> {
        if p.file_service && p.anonymous && !p.remembered {
            return Self::restore_files(p, "", String::new());
        }
        if !p.remembered || !account(&p.id) || (!p.file_service && profile(p.clone())? != p) {
            return Err(input());
        }
        let data = Zeroizing::new(api.bucket_key(&target(&p))?);
        let (a, b) = std::str::from_utf8(&data)
            .ok()
            .and_then(|s| s.split_once('\0'))
            .ok_or_else(invalid)?;
        if p.file_service {
            return Self::restore_files(p, a, b.into());
        }
        Self::new(p, a.into(), b.into(), String::new())
    }

    fn check_object<'a>(&self, item: &'a Object) -> io::Result<&'a str> {
        let marker = item.key.ends_with('/') && item.size == 0;
        let key = if marker {
            item.key.trim_end_matches('/')
        } else {
            &item.key
        };
        if item.folder
            || !item.etag.as_deref().is_some_and(|tag| {
                listing::valid_etag(tag) || self.is_files() && tag.starts_with("missing:")
            })
            || item.owner != self.profile.id
            || !item.key.starts_with(&self.profile.prefix)
            || key.rsplit('/').next() != Some(&item.name)
            || item.key.contains("//")
            || !key.split('/').all(component)
        {
            return Err(input());
        }
        item.etag.as_deref().ok_or_else(input)
    }

    /// 按需复查列表中的版本和长度. 普通列表和下载不会额外发出 HEAD.
    pub fn check_version(&self, item: &Object, progress: &Progress) -> io::Result<()> {
        progress.check()?;
        self.check_object(item)?;
        run(Some(self), progress, async {
            let client = transport::Client::new(self)?;
            let response = client.object(item, true, None, progress).await?;
            if transport::length(&response)? != Some(item.size) {
                return Err(invalid());
            }
            progress.check()
        })
    }

    /// 有界分段读取. 不将片段作为完整文件写入对象缓存.
    pub fn read_range(
        &self,
        item: &Object,
        range: std::ops::Range<u64>,
        progress: &Progress,
    ) -> io::Result<Vec<u8>> {
        progress.check()?;
        self.check_object(item)?;
        let len = range
            .end
            .checked_sub(range.start)
            .filter(|n| *n > 0 && *n <= super::LIMIT && range.end <= item.size)
            .ok_or_else(input)?;
        run(Some(self), progress, async {
            let client = transport::Client::new(self)?;
            let mut response = client.object(item, false, Some(range), progress).await?;
            let mut data = Vec::with_capacity(len as usize);
            while let Some(bytes) = response.chunk().await.map_err(transport::network)? {
                progress.check()?;
                if data.len() + bytes.len() > len as usize {
                    return Err(invalid());
                }
                data.extend_from_slice(&bytes);
                progress.advance(data.len() as u64);
            }
            if data.len() != len as usize {
                return Err(invalid());
            }
            progress.check()?;
            Ok(data)
        })
    }

    pub fn download(&self, item: &Object, dir: &Path, progress: &Progress) -> io::Result<()> {
        self.download_checked(item, dir, progress, None)
    }

    fn download_checked(
        &self,
        item: &Object,
        dir: &Path,
        progress: &Progress,
        digest: Option<&mut Sha256>,
    ) -> io::Result<()> {
        progress.check()?;
        self.check_object(item)?;
        if self.is_files() {
            return self.with_files(progress, |s| {
                files::fetch(
                    s,
                    item,
                    dir,
                    progress,
                    digest,
                    &download::local_name(&item.name)?,
                )
            });
        }
        if !dir.is_absolute() {
            return Err(input());
        }
        run(Some(self), progress, async {
            let client = transport::Client::new(self)?;
            self.fetch(&client, item, dir, progress, digest).await
        })
    }
    async fn fetch(
        &self,
        client: &transport::Client<'_>,
        item: &Object,
        dir: &Path,
        progress: &Progress,
        digest: Option<&mut Sha256>,
    ) -> io::Result<()> {
        self.fetch_as(
            client,
            item,
            dir,
            progress,
            digest,
            &download::local_name(&item.name)?,
        )
        .await
    }
    async fn fetch_as(
        &self,
        client: &transport::Client<'_>,
        item: &Object,
        dir: &Path,
        progress: &Progress,
        mut digest: Option<&mut Sha256>,
        name: &str,
    ) -> io::Result<()> {
        if !item.downloadable()
            || item.key.ends_with('/')
            || !download::valid_source(name)
            || download::requires_mapping(name)
        {
            return Err(input());
        }
        let root = dir.canonicalize()?;
        // Windows 锁定删除共享, macOS 在提交前复核目录身份.
        let _guard = directory_guard(&root)?;
        let path = root.join(name);
        match path.symlink_metadata() {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
        let out = tmp.as_file_mut();
        let mut response = client.object(item, false, None, progress).await?;
        reserve(out, item.size)?;
        let mut total = 0u64;
        while let Some(bytes) = response.chunk().await.map_err(transport::network)? {
            progress.check()?;
            total = total
                .checked_add(bytes.len() as u64)
                .filter(|n| *n <= item.size)
                .ok_or_else(invalid)?;
            out.write_all(&bytes)?;
            if let Some(digest) = digest.as_mut() {
                digest.update(&bytes)
            }
            progress.advance(total);
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            let original = _guard.metadata()?;
            let current = root.symlink_metadata()?;
            if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
                return Err(invalid());
            }
            mark_download(out)?;
        }
        if total != item.size || dir.canonicalize()? != root {
            return Err(invalid());
        }
        out.flush()?;
        if out.metadata()?.len() != item.size {
            return Err(invalid());
        }
        out.sync_all()?;
        #[cfg(windows)]
        download::mark(&tmp, digest.is_some())?;
        progress.check()?;
        tmp.persist_noclobber(&path).map_err(|e| e.error)?;
        Ok(())
    }
}

// 大文件写入前只预留簇, 不改逻辑大小. 文件系统不支持时继续使用顺序写入.
#[cfg(windows)]
fn reserve(out: &File, size: u64) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_ALLOCATION_INFO, FileAllocationInfo, SetFileInformationByHandle,
        },
    };
    if !(4 * 1024 * 1024..=256 * 1024 * 1024).contains(&size) {
        return Ok(());
    }
    let allocation = FILE_ALLOCATION_INFO {
        AllocationSize: size as i64,
    };
    // out 是当前任务私有的新建临时文件. 系统同步读取结构, 不接管句柄.
    if let Err(e) = unsafe {
        SetFileInformationByHandle(
            HANDLE(out.as_raw_handle()),
            FileAllocationInfo,
            (&allocation as *const FILE_ALLOCATION_INFO).cast(),
            size_of_val(&allocation) as u32,
        )
    } {
        let error = io::Error::from_raw_os_error(e.code().0 & 0xffff);
        if error.kind() == io::ErrorKind::StorageFull {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn reserve(out: &File, size: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    if (4 * 1024 * 1024..=256 * 1024 * 1024).contains(&size) {
        let mut space = libc::fstore_t {
            fst_flags: libc::F_ALLOCATEALL,
            fst_posmode: libc::F_PEOFPOSMODE,
            fst_offset: 0,
            fst_length: size as i64,
            fst_bytesalloc: 0,
        };
        // 同步调用仅借用新建临时文件的描述符和本栈上的分配参数.
        if unsafe { libc::fcntl(out.as_raw_fd(), libc::F_PREALLOCATE, &mut space) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::StorageFull {
                return Err(e);
            }
        }
    }
    Ok(())
}

fn upload_parent_guard(dir: &Path) -> io::Result<File> {
    // Darwin 的系统临时目录可经 /var 或 /tmp 访问, 仅放行系统固定别名.
    #[cfg(target_os = "macos")]
    let dir = match dir.to_str() {
        Some("/var") if dir.canonicalize()? == Path::new("/private/var") => {
            Path::new("/private/var")
        }
        Some("/tmp") if dir.canonicalize()? == Path::new("/private/tmp") => {
            Path::new("/private/tmp")
        }
        _ => dir,
    };
    let meta = dir.symlink_metadata()?;
    if meta.is_symlink() || crate::blocked(&meta) {
        return Err(input());
    }
    directory_guard(dir)
}

#[cfg(target_os = "macos")]
fn directory_guard(root: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(root)
}

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
fn directory_guard(root: &Path) -> io::Result<File> {
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    OpenOptions::new()
        .access_mode(0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(root)
}

#[cfg(target_os = "macos")]
fn mark_download(out: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let value = format!("0081;{:x};XFM;", time.as_secs());
    // 在发布前给本任务的临时文件添加下载来源, 系统同步复制数据, 不持有指针.
    let rc = unsafe {
        libc::fsetxattr(
            out.as_raw_fd(),
            c"com.apple.quarantine".as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn run<T>(
    connection: Option<&Connection>,
    p: &Progress,
    job: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    static ACTIVE_RUNTIME: Mutex<Weak<Runtime>> = Mutex::new(Weak::new());
    p.check()?;
    let disconnected = || connection.is_some_and(|c| !c.connected());
    if disconnected() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let _permit = Permit::acquire(p.background)?;
    // 并发请求借用同一个运行时. 只在后台任务中持有强引用, 用完即释放.
    let runtime = {
        let mut slot = ACTIVE_RUNTIME.lock().map_err(|_| invalid())?;
        if let Some(active) = slot.upgrade() {
            active
        } else {
            let rt = Arc::new(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()?,
            );
            *slot = Arc::downgrade(&rt);
            rt
        }
    };
    runtime.block_on(async {
        let cancelled = async {
            while !p.is_cancelled() && !disconnected() {
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        };
        tokio::select! {
            biased;
            _=cancelled=>Err(io::ErrorKind::Interrupted.into()),
            result=job=>result
        }
    })
}
