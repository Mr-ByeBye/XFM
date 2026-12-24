//! 文件协议共享目录模型及任务清单, 不经过对象签名和分片接口
use super::*;
use crate::remote::{Entry, Location, ftp, sftp};

#[cfg(test)]
mod tests;
pub(super) mod web;
pub(in crate::remote) trait Session {
    fn list(&mut self, key: &str, p: &Progress) -> io::Result<Vec<Entry>>;
    fn list_for_delete(
        &mut self,
        key: &str,
        p: &Progress,
        _version: &mut Option<String>,
    ) -> io::Result<Vec<Entry>> {
        self.list(key, p)
    }
    fn get(
        &mut self,
        key: &str,
        version: &str,
        size: u64,
        out: &mut (dyn Write + Send),
        p: &Progress,
    ) -> io::Result<()>;
    fn put(&mut self, key: &str, file: File, size: u64, p: &Progress) -> io::Result<()>;
    fn check_uploaded(&mut self, _key: &str, _size: Option<u64>, _p: &Progress) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn mkdir(&mut self, key: &str, p: &Progress) -> io::Result<()>;
    fn rename(&mut self, key: &str, to: &str, version: &str, p: &Progress) -> io::Result<()>;
    fn remove(&mut self, key: &str, version: &str, p: &Progress) -> io::Result<()>;
    fn remove_unversioned_directory(&mut self, _key: &str, _p: &Progress) -> io::Result<()> {
        Err(invalid())
    }
}
pub(in crate::remote) fn resolve(root: &Location, key: &str) -> io::Result<Location> {
    let mut loc = root.clone();
    if key.is_empty() {
        return Ok(loc);
    }
    let path = key.strip_suffix('/').unwrap_or(key);
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        loc = loc.child(&Entry {
            name: name.into(),
            folder: parts.peek().is_some() || key.ends_with('/'),
            bytes: None,
            version: None,
        })?;
    }
    Ok(loc)
}
impl Connection {
    pub fn files(root: Location) -> io::Result<Self> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut nonce = [0; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| io::ErrorKind::Other)?;
        let protocol = if let Some(opts) = root.ftp {
            if opts.security == xfm_core::FtpSecurity::Plain {
                "FTP"
            } else {
                "FTPS"
            }
        } else if root.secure_shell() {
            "SFTP"
        } else {
            "WebDAV"
        };
        let profile = BucketProfile {
            file_service: true,
            ftp: root.ftp,
            read_only: root.ftp.is_some(),
            ssh: root.auth.ssh.clone(),
            anonymous: root.auth.user.is_empty(),
            id: hex(&nonce),
            label: protocol.into(),
            bucket: protocol.into(),
            endpoint: root.url.to_string(),
            ..Default::default()
        };
        Ok(Self {
            account_root: None,
            files: Some(root),
            profile: Arc::new(profile),
            keys: Arc::new(Keys {
                access: Default::default(),
                secret: Default::default(),
                token: Default::default(),
            }),
            session: Arc::new(true.into()),
            permissions: Default::default(),
        })
    }
    pub fn named_files(root: Location, label: &str, remember: bool) -> io::Result<Self> {
        let label = label.trim();
        if label.chars().count() > 64 || label.chars().any(char::is_control) {
            return Err(input());
        }
        let host = root
            .url
            .host_str()
            .ok_or_else(input)?
            .chars()
            .take(64)
            .collect::<String>();
        let mut c = Self::files(root)?;
        let p = Arc::make_mut(&mut c.profile);
        p.label = if label.is_empty() { host } else { label.into() };
        p.remembered = remember && !p.anonymous;
        if p.remembered
            && p.ftp
                .is_some_and(|o| o.security == xfm_core::FtpSecurity::Plain)
        {
            return Err(input());
        }
        Ok(c)
    }
    // 仅重新输入登录信息时复用已保存的标识, 不替换连接或撤销其他标签.
    pub fn reuse_file_profile(mut self, saved: &BucketProfile) -> Self {
        if self.is_files() && !saved.remembered && account(&saved.id) {
            let mut matching = self.profile().clone();
            matching.id = saved.id.clone();
            if &matching == saved {
                self.profile = Arc::new(matching);
            }
        }
        self
    }
    pub(super) fn restore_files(
        p: BucketProfile,
        user: &str,
        password: String,
    ) -> io::Result<Self> {
        if !account(&p.id) || p.anonymous != user.is_empty() {
            return Err(input());
        }
        let loc = if let Some(options) = p.ftp {
            Location::ftp(&p.endpoint, user, password, options)?
        } else if let Some(ssh) = p.ssh.clone() {
            Location::parse(&p.endpoint, user, String::new())?.with_ssh(ssh, password)?
        } else {
            Location::parse(&p.endpoint, user, password)?
        };
        let mut c = Self::named_files(loc, &p.label, p.remembered)?;
        Arc::make_mut(&mut c.profile).id = p.id.clone();
        if c.profile() != &p {
            return Err(input());
        }
        Ok(c)
    }
    pub fn file_address(&self, item: &Object) -> Option<String> {
        let loc = resolve(self.files.as_ref()?, &item.key).ok()?;
        Some(loc.url.into())
    }
    pub fn is_files(&self) -> bool {
        self.files.is_some()
    }
    pub(super) fn with_files<T: Send>(
        &self,
        p: &Progress,
        f: impl FnOnce(&mut dyn Session) -> io::Result<T> + Send,
    ) -> io::Result<T> {
        p.check()?;
        if !self.connected() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let root = self.files.as_ref().ok_or_else(input)?;
        if root.ftp.is_some() {
            // 每条 curl 请求已在 Progress::run 中取得并发许可
            f(&mut ftp::Reader(root))
        } else if root.secure_shell() {
            sftp::session(root, p, f)
        } else {
            let _permit = Permit::acquire(p.background)?;
            f(&mut web::Dav::new(root)?)
        }
    }
}
// 部分 WebDAV 服务器在 XML 中返回裸 ETag, 条件请求仍要求带引号
fn version(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with("W/") || raw == "*" || raw.contains(',') && !raw.starts_with('"') {
        return None;
    }
    let quoted = if raw.starts_with('"') {
        raw.to_owned()
    } else {
        format!("\"{raw}\"")
    };
    listing::valid_etag(&quoted).then_some(quoted)
}
pub(super) fn list(
    c: &Connection,
    s: &mut dyn Session,
    prefix: &str,
    p: &Progress,
    delete_version: Option<&mut Option<String>>,
) -> io::Result<Vec<Object>> {
    static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let entries = if let Some(version) = delete_version {
        s.list_for_delete(prefix, p, version)?
    } else {
        s.list(prefix, p)?
    };
    for e in entries {
        if !component(&e.name) || !seen.insert(e.name.clone()) {
            return Err(invalid());
        }
        let key = format!("{prefix}{}{}", e.name, if e.folder { "/" } else { "" });
        let tag = e.version.as_deref().and_then(version);
        let modified = if c.profile.ftp.is_some() {
            tag.as_ref()
                .and_then(|v| v.trim_matches('"').split('-').next()?.parse::<u64>().ok())
                .filter(|&n| n > 0)
                .and_then(|n| std::time::UNIX_EPOCH.checked_add(Duration::from_secs(n)))
        } else if c.files.as_ref().is_some_and(Location::secure_shell) {
            tag.as_ref()
                .and_then(|v| v.trim_matches('"').split('-').next()?.parse::<u32>().ok())
                .map(|n| std::time::UNIX_EPOCH + Duration::from_secs(n.into()))
        } else {
            None
        };
        rows.push(Object {
            key,
            owner: c.profile.id.clone(),
            name: e.name,
            folder: e.folder,
            size: if e.folder {
                0
            } else {
                e.bytes.unwrap_or_default()
            },
            modified,
            etag: if e.folder || e.bytes.is_some() {
                Some(tag.unwrap_or_else(|| format!("missing:{generation}")))
            } else {
                None
            },
        });
    }
    Ok(rows)
}

struct Sink<'a>(&'a mut File, Option<&'a mut Sha256>);
impl Write for Sink<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.0.write(b)?;
        if let Some(d) = &mut self.1 {
            d.update(&b[..n]);
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
pub(super) fn fetch(
    s: &mut dyn Session,
    o: &Object,
    dir: &Path,
    p: &Progress,
    digest: Option<&mut Sha256>,
    name: &str,
) -> io::Result<()> {
    if !o.downloadable()
        || !dir.is_absolute()
        || !download::valid_source(name)
        || download::requires_mapping(name)
    {
        return Err(input());
    }
    let root = dir.canonicalize()?;
    let _guard = directory_guard(&root)?;
    let path = root.join(name);
    if path.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
    let out = tmp.as_file_mut();
    reserve(out, o.size)?;
    let opening = digest.is_some();
    s.get(
        &o.key,
        o.etag.as_deref().ok_or_else(input)?,
        o.size,
        &mut Sink(out, digest),
        p,
    )?;
    p.check()?;
    if p.bytes() != o.size || out.metadata()?.len() != o.size || dir.canonicalize()? != root {
        return Err(invalid());
    }
    out.flush()?;
    #[cfg(target_os = "macos")]
    {
        let _ = opening;
        mark_download(out)?;
    }
    out.sync_all()?;
    #[cfg(windows)]
    download::mark(&tmp, opening)?;
    p.check()?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}
pub(super) fn probe(
    s: &mut dyn Session,
    key: &str,
    data: &[u8],
    p: &Progress,
    remaining: &mut Option<String>,
) -> io::Result<Access> {
    use std::io::{Seek, SeekFrom};
    let mut file = tempfile::tempfile()?;
    file.write_all(data)?;
    file.seek(SeekFrom::Start(0))?;
    *remaining = Some(key.into());
    match s.put(key, file, data.len() as u64, p) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            *remaining = None;
            return Ok(Access::WriteDenied);
        }
        other => other?,
    }
    let (base, name) = key.split_at(key.rfind('/').map_or(0, |i| i + 1));
    let entry = s
        .list(base, p)?
        .into_iter()
        .find(|e| e.name == name && !e.folder && e.bytes == Some(data.len() as u64))
        .ok_or_else(invalid)?;
    let tag = entry
        .version
        .as_deref()
        .and_then(version)
        .ok_or_else(invalid)?;
    let mut check = Vec::new();
    s.get(key, &tag, data.len() as u64, &mut check, p)?;
    if check != data {
        return Err(invalid());
    }
    match s.remove(key, &tag, p) {
        Ok(()) => {
            *remaining = None;
            Ok(Access::Verified)
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(Access::DeleteDenied),
        Err(e) => Err(e),
    }
}
