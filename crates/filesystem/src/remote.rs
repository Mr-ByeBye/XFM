//! 明确连接才启动传输, 列表和凭据只留在当前页. 批量任务通过受限会话执行
use percent_encoding::percent_decode_str;
#[cfg(windows)]
use std::os::windows::{ffi::OsStringExt, process::CommandExt};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use url::Url;
#[cfg(windows)]
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
mod curl;
mod dav;
mod ftp;

pub mod object;
mod sftp;
pub use sftp::auth::{PrivateKeyError, SshHost, host_changed, run_askpass};

const MAX_ITEMS: usize = 10000;
const LIMIT: u64 = 8 * 1024 * 1024;
const BLOCK: usize = 64 * 1024;
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Permit {
    fn acquire(background: bool) -> io::Result<Self> {
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < if background { 2 } else { 3 }).then_some(n + 1)
            })
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        Ok(Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn text(s: &str) -> io::Result<String> {
    percent_decode_str(s)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| invalid())
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && !s.contains(['/', '\\'])
        && !matches!(s, "." | "..")
        && !s.chars().any(char::is_control)
}
#[cfg(windows)]
fn system() -> io::Result<std::path::PathBuf> {
    let mut path = [0u16; 1024];
    // SAFETY: Windows 只在调用期间借用缓冲区, 失败或截断时不使用结果
    let n = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if n == 0 || n >= path.len() {
        return Err(invalid());
    }
    Ok(std::ffi::OsString::from_wide(&path[..n]).into())
}
#[derive(Clone, Default)]
pub struct Progress {
    background: bool,
    activity: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    aggregate: Option<Arc<AtomicU64>>,
    upload: std::sync::OnceLock<Arc<std::sync::Mutex<[u8; 32]>>>,
}
enum Completion {
    Curl,
    SftpClose,
}
// 仅在协议处理完整返回后区分 SSH 退出异常. 255 同样可能表示断线, 不能算作成功
#[derive(Debug)]
struct UncertainSftpExit;
impl std::fmt::Display for UncertainSftpExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SFTP response received but SSH exited with 255")
    }
}
impl std::error::Error for UncertainSftpExit {}

impl Progress {
    // 每个批量上传子任务独立记录实际使用的分片会话. 普通文件不分配记录.
    fn remember_upload(&self, token: [u8; 32]) {
        if self.aggregate.is_some() {
            let slot = self
                .upload
                .get_or_init(|| Arc::new(std::sync::Mutex::new(token)));
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = token;
        }
    }
    fn remembered_upload(&self) -> Option<[u8; 32]> {
        self.upload
            .get()
            .map(|slot| *slot.lock().unwrap_or_else(|e| e.into_inner()))
    }
    pub fn thumbnail() -> Self {
        Self {
            background: true,
            ..Default::default()
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
    fn advance(&self, bytes: u64) {
        let prev = self.bytes.swap(bytes, Ordering::Relaxed);
        if let Some(aggregate) = &self.aggregate {
            aggregate.fetch_add(bytes.saturating_sub(prev), Ordering::Relaxed);
        }
    }
    fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }
    // 每项任务只有一个子进程, 定期检查取消和停滞, 在返回前回收进程和管道
    fn run<T: Send>(
        &self,
        cmd: &mut Command,
        completion: Completion,
        process: impl FnOnce(std::process::ChildStdin, std::process::ChildStdout) -> io::Result<T>
        + Send,
    ) -> io::Result<T> {
        self.check()?;
        let _permit = Permit::acquire(self.background)?;
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if matches!(completion, Completion::SftpClose) {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .spawn()?;
        let input = child.stdin.take().ok_or_else(invalid)?;
        let output = child.stdout.take().ok_or_else(invalid)?;
        std::thread::scope(|scope| {
            let diagnostics = child.stderr.take().map(|mut pipe| {
                scope.spawn(move || {
                    // 持续排空 stderr, 只识别错误类别, 不保留主机地址和本地路径
                    let mut bytes = Vec::new();
                    let _ = pipe.by_ref().take(16384).read_to_end(&mut bytes);
                    let _ = io::copy(&mut pipe, &mut io::sink());
                    sftp::auth::diagnostic(&String::from_utf8_lossy(&bytes))
                })
            });
            let worker = std::thread::Builder::new()
                .name("xfm-remote-io".into())
                .spawn_scoped(scope, move || process(input, output));
            let worker = match worker {
                Ok(w) => w,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            };
            let mut clock = Instant::now();
            let mut count = (self.bytes(), self.activity.load(Ordering::Relaxed));
            let mut stopped = false;
            while !worker.is_finished() {
                std::thread::sleep(Duration::from_millis(50));
                let current = (self.bytes(), self.activity.load(Ordering::Relaxed));
                if count != current {
                    count = current;
                    clock = Instant::now();
                }
                if self.check().is_err() || clock.elapsed() > Duration::from_secs(30) {
                    let _ = child.kill();
                    stopped = true;
                    break;
                }
            }
            let result = worker.join().map_err(|_| invalid()).and_then(|r| r);
            let start = Instant::now();
            while child.try_wait()?.is_none() {
                if result.is_err() || start.elapsed() >= Duration::from_secs(2) {
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            let status = child.wait()?;
            self.check()?;
            if stopped {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Some(d) = diagnostics
                && let Some(error) = d.join().map_err(|_| invalid())?
                && (host_changed(&error) || result.is_err())
            {
                return Err(error);
            }
            let res = result?;
            // 某些 SFTP 服务器完成 CLOSE 后直接关闭子系统, 没有 SSH exit-status.
            // Windows OpenSSH 此时返回 -1. 只在全部数据和 SSH_FX_OK 已验证后接受该状态
            let closed = matches!(completion, Completion::SftpClose) && status.code() == Some(-1);
            if matches!(completion, Completion::SftpClose) && status.code() == Some(255) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    UncertainSftpExit,
                ));
            }
            if !status.success() && !closed {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            Ok(res)
        })
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.password.zeroize();
    }
}
struct Login {
    ssh: Option<xfm_core::SshOptions>,
    user: String,
    password: String,
}

#[derive(Clone)]
pub struct Location {
    ftp: Option<xfm_core::FtpOptions>,
    url: Url,
    auth: Arc<Login>,
    depth: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    rights: object::FileRights,
    pub name: String,
    pub folder: bool,
    pub bytes: Option<u64>,
    version: Option<String>,
}
impl Location {
    pub fn parse(address: &str, user: &str, password: String) -> io::Result<Self> {
        Self::parse_service(address, user, password, None)
    }
    pub fn ftp(
        address: &str,
        user: &str,
        password: String,
        options: xfm_core::FtpOptions,
    ) -> io::Result<Self> {
        Self::parse_service(address, user, password, Some(options))
    }
    fn parse_service(
        address: &str,
        user: &str,
        password: String,
        ftp: Option<xfm_core::FtpOptions>,
    ) -> io::Result<Self> {
        if address.len() > 4096
            || user.len() + password.len() > 1024
            || (user.is_empty() && !password.is_empty())
            || [address, user, &password]
                .iter()
                .any(|s| s.chars().any(char::is_control))
            || address.contains('\\')
            || user.contains(':')
        {
            return Err(invalid());
        }
        let mut url = Url::parse(address.trim()).map_err(|_| invalid())?;
        let scheme_ok = match ftp {
            Some(options) => {
                let scheme = if options.security == xfm_core::FtpSecurity::Plain {
                    "ftp"
                } else {
                    "ftps"
                };
                url.scheme() == scheme
                    && url.port() != Some(0)
                    && address.trim().split_once("://").is_some_and(|(_, tail)| {
                        let authority = tail.split('/').next().unwrap_or_default();
                        !authority.is_empty() && !authority.contains('@')
                    })
            }
            None => matches!(url.scheme(), "https" | "sftp"),
        };
        if !scheme_ok
            || url
                .host_str()
                .is_none_or(|s| s.starts_with('-') || s.contains('%'))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        if url.scheme() == "sftp"
            && (!password.is_empty()
                || !user
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        {
            return Err(invalid());
        }
        for s in url.path().split('/').filter(|s| !s.is_empty()) {
            if !component(&text(s)?) {
                return Err(invalid());
            }
        }
        if ftp.is_some() && url.path().contains("//") {
            return Err(invalid());
        }
        if url.path().is_empty() {
            url.set_path("/");
        } else if !url.path().ends_with('/') {
            url.path_segments_mut().map_err(|_| invalid())?.push("");
        }
        Ok(Self {
            ftp,
            url,
            auth: Arc::new(Login {
                ssh: None,
                user: user.into(),
                password,
            }),
            depth: 0,
        })
    }
    pub fn address(&self) -> String {
        text(self.url.as_str()).unwrap_or_else(|_| self.url.to_string())
    }

    pub fn breadcrumbs(&self) -> Vec<String> {
        let url = self.url.as_str().trim_end_matches('/');
        let mut parts = url
            .rsplitn(self.depth + 1, '/')
            .map(|s| text(s).unwrap_or_else(|_| s.to_owned()))
            .collect::<Vec<_>>();
        parts.reverse();
        parts
    }
    pub fn secure_shell(&self) -> bool {
        self.url.scheme() == "sftp"
    }
    pub fn parent(&self) -> Option<Self> {
        if self.depth == 0 {
            return None;
        }
        let mut up = self.clone();
        up.url
            .path_segments_mut()
            .ok()?
            .pop_if_empty()
            .pop()
            .push("");
        up.depth -= 1;
        Some(up)
    }
    pub fn child(&self, item: &Entry) -> io::Result<Self> {
        if !component(&item.name) || self.depth >= 128 || self.url.as_str().len() > 16000 {
            return Err(invalid());
        }
        let mut next = self.clone();
        next.url
            .path_segments_mut()
            .map_err(|_| invalid())?
            .pop_if_empty()
            .push(&item.name);
        if item.folder {
            next.url
                .path_segments_mut()
                .map_err(|_| invalid())?
                .push("");
        }
        next.depth += 1;
        Ok(next)
    }
    pub fn list(&self, progress: &Progress) -> io::Result<Vec<Entry>> {
        let mut items = if self.ftp.is_some() {
            ftp::list(self, progress)?
        } else if self.secure_shell() {
            sftp::list(self, progress)?
        } else {
            dav::list(self, progress)?
        };
        items.sort_unstable_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.cmp(&b.name)));
        if items.windows(2).any(|w| w[0].name == w[1].name) {
            return Err(invalid());
        }
        Ok(items)
    }
    pub fn download(&self, item: &Entry, dir: &Path, progress: &Progress) -> io::Result<()> {
        progress.check()?;
        if item.folder || !dir.is_absolute() {
            return Err(invalid());
        }
        crate::validate_component(std::ffi::OsStr::new(&item.name))?;
        let target = dir.join(&item.name);
        if target.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let child = self.child(item)?;
        save(&target, item.bytes, progress, |out| {
            if child.ftp.is_some() {
                ftp::fetch(
                    self,
                    &item.name,
                    item.version.as_deref().ok_or_else(invalid)?,
                    item.bytes.ok_or_else(invalid)?,
                    out,
                    progress,
                )
            } else if child.secure_shell() {
                sftp::get(&child, out, item.bytes, progress)
            } else {
                dav::get(&child, out, item.bytes, progress)
            }
        })
    }
}
fn save(
    target: &Path,
    expected: Option<u64>,
    progress: &Progress,
    fetch: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    progress.check()?;
    let mut tmp = NamedTempFile::new_in(target.parent().ok_or_else(invalid)?)?;
    fetch(tmp.as_file_mut())?;
    tmp.as_file_mut().flush()?;
    let n = tmp.as_file().metadata()?.len();
    if expected.is_some_and(|size| size != n) || n != progress.bytes() {
        return Err(invalid());
    }
    tmp.as_file().sync_all()?;
    progress.check()?;
    tmp.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_origins_and_file_names() {
        assert!(Location::parse("https://host/", "", "secret".into()).is_err());
        for bad in [
            "http://example.org/",
            "https://u:p@host",
            "https://host/%2Fbad",
            "sftp://-oProxyCommand=foo/",
            "ftp://host/",
            "https://example.org/x?token=1",
        ] {
            assert!(Location::parse(bad, "", String::new()).is_err(), "{bad}");
        }
        for root in ["https://example.org/目录/", "sftp://example.org/"] {
            let base = Location::parse(root, "test", String::new()).unwrap();
            let mut entry = Entry {
                rights: Default::default(),
                name: "test #% 中文".into(),
                folder: true,
                version: None,
                bytes: None,
            };
            let sub = base.child(&entry).unwrap();
            assert_eq!(sub.parent().unwrap().url, base.url);

            {
                let first = root.trim_end_matches('/');
                assert_eq!(base.breadcrumbs(), [first]);
                assert_eq!(sub.breadcrumbs(), [first, entry.name.as_str()]);
                let deep = sub.child(&entry).unwrap();
                assert_eq!(deep.breadcrumbs(), [first, &entry.name, &entry.name]);
                assert_eq!(deep.parent().unwrap().breadcrumbs(), sub.breadcrumbs());
            }
            assert!(base.parent().is_none());
            for name in ["..", "a/b", r"a\b", "a\n"] {
                entry.name = name.into();
                assert!(base.child(&entry).is_err());
            }
        }
    }
    #[test]
    fn never_install_a_cancelled_short_or_conflicting_download() -> io::Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("download");
        let p = Progress::default();
        p.advance(1);
        assert!(save(&path, Some(2), &p, |f| f.write_all(b"a")).is_err());
        assert!(!path.exists());
        save(&path, Some(1), &p, |f| f.write_all(b"a"))?;
        assert!(save(&path, None, &p, |f| f.write_all(b"b")).is_err());
        assert_eq!(std::fs::read(path)?, b"a");
        p.cancel();
        assert!(save(&d.path().join("cancelled"), None, &p, |_| Ok(())).is_err());
        assert_eq!(d.path().read_dir()?.count(), 1);
        Ok(())
    }
}
