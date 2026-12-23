use super::*;
use serde::{Deserialize, Serialize};

const MAX_MANIFEST: u64 = 4096;
const MAX_ITEMS: usize = 256;
const MAX_SCAN: usize = 4096;

#[derive(Clone)]
pub struct PendingUpload {
    pub key: String,
    pub size: u64,
    pub confirmed: u64,
    pub parts: usize,
    pub modified: SystemTime,
    width: u64,
    name: String,
    snapshot: [u8; 32],
    token: [u8; 32],
}

impl PendingUpload {
    pub fn token(&self) -> [u8; 32] {
        self.token
    }

    pub fn width(&self) -> u64 {
        self.width
    }
}

#[derive(Default)]
pub struct PendingList {
    pub items: Vec<PendingUpload>,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) digest: String,
    pub(super) key: String,
    pub(super) size: u64,
    pub(super) width: u64,
}

// 临时连接重启后会分配新 id. 和 V1 一样只按实际端点, 访问范围及凭据绑定.
fn scope(c: &Client<'_>) -> hmac::Key {
    let p = c.connection.profile();
    let key = hmac::Key::new(hmac::HMAC_SHA256, c.connection.keys.secret.as_bytes());
    let mut seed = hmac::Context::with_key(&key);
    seed.update(b"xfm-s3-pending-v1\0");
    for value in [
        c.origin.as_str(),
        &p.region,
        &p.bucket,
        &p.prefix,
        c.connection.keys.access.as_str(),
    ] {
        seed.update(value.as_bytes());
        seed.update(&[0]);
    }
    seed.update(&[p.virtual_host as u8, p.r2 as u8]);
    hmac::Key::new(hmac::HMAC_SHA256, seed.sign().as_ref())
}

fn digest_hex(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Manifest {
    pub(super) fn validate(&self, c: &Client<'_>) -> io::Result<()> {
        if !digest_hex(&self.digest)
            || self.key.len() > 1024
            || !self.key.starts_with(&c.connection.profile().prefix)
            || !self.key.split('/').all(component)
            || self.size == 0
            || self.width == 0
            || self.width > super::super::MAX_SINGLE
            || self.size.div_ceil(self.width) > super::super::MAX_PARTS as u64
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn read(c: &Client<'_>, path: &Path) -> io::Result<Self> {
        let file = open_regular(path, Access::Inspect, false, MAX_MANIFEST)?;
        Self::verify(c, path, &file)
    }
    fn verify(c: &Client<'_>, path: &Path, file: &fs::File) -> io::Result<Self> {
        let mut raw = Vec::new();
        file.take(MAX_MANIFEST + 1).read_to_end(&mut raw)?;
        if raw.len() > MAX_MANIFEST as usize || raw.len() <= 32 {
            return Err(invalid());
        }
        let (tag, data) = raw.split_at(32);
        hmac::verify(&scope(c), data, tag).map_err(|_| invalid())?;
        let manifest: Self = serde_json::from_slice(data).map_err(|_| invalid())?;
        manifest.validate(c)?;
        let root = path.parent().ok_or_else(invalid)?;
        if manifest.location(root, c).0.with_extension("pending") != path {
            return Err(invalid());
        }
        Ok(manifest)
    }
}

impl Journal {
    fn pin(&mut self, c: &Client<'_>, path: &Path) -> io::Result<()> {
        let f = open_regular(path, Access::Pin, false, MAX_MANIFEST)?;
        if Manifest::verify(c, path, &f)? != self.manifest {
            return Err(invalid());
        }
        self.record = Some(f);
        Ok(())
    }
    pub(super) fn register(&mut self, c: &Client<'_>) -> io::Result<()> {
        let path = self.path.with_extension("pending");
        match self.pin(c, &path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let data = serde_json::to_vec(&self.manifest).map_err(|_| invalid())?;
        if data.len() + 32 > MAX_MANIFEST as usize {
            return Err(invalid());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)?;
        tmp.write_all(hmac::sign(&scope(c), &data).as_ref())?;
        tmp.write_all(&data)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&path).map_err(|e| e.error)?;
        self.pin(c, &path)
    }

    // 一份本机回执可在远端过期后重新使用. 重试清单只关联原来那次上传.
    pub(in super::super) fn token(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"xfm-multipart-attempt-v1");
        hash.update(hmac::sign(&self.mac, b"xfm-slot-v1").as_ref());
        hash.update(self.id.as_bytes());
        hash.finalize().into()
    }

    fn confirmed(&self) -> u64 {
        (self.tags.len() as u64 * self.manifest.width).min(self.manifest.size)
    }

    // 管理界面打开后, 同一源文件可能重新启动上传, 或已有分片被更新.
    fn snapshot(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.id.as_bytes());
        for tag in &self.tags {
            h.update([0]);
            h.update(tag.as_bytes());
        }
        h.finalize().into()
    }
}

pub(in super::super) fn matches(journal: &Journal, item: &PendingUpload) -> bool {
    !journal.id.is_empty()
        && journal.path.file_name() == Some(item.name.as_ref())
        && journal.manifest.key == item.key
        && journal.manifest.size == item.size
        && journal.manifest.width == item.width
        && journal.confirmed() == item.confirmed
        && journal.tags.len() == item.parts
        && journal.token() == item.token
        && journal.snapshot() == item.snapshot
        && journal.file.metadata().and_then(|m| m.modified()).ok() == Some(item.modified)
}

fn existing(root: &Path, c: &Client<'_>, path: &Path, manifest: Manifest) -> io::Result<Journal> {
    let mut state = Journal::acquire(root, c, manifest, false)?;
    // 首次读取只用于按账号和前缀筛选. 获得排他锁之后重新验证清单.
    if state.id.is_empty() {
        return Err(invalid());
    }
    state.pin(c, path)?;
    Ok(state)
}

pub(in super::super) fn reopen(
    root: &Path,
    c: &Client<'_>,
    item: &PendingUpload,
) -> io::Result<Journal> {
    if !c.connection.connected() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let _guard = guard_root(root)?;
    let path = root.join(&item.name).with_extension("pending");
    let manifest = Manifest::read(c, &path)?;
    let state = existing(root, c, &path, manifest)?;
    if !matches(&state, item) {
        return Err(invalid());
    }
    Ok(state)
}

fn inspect(
    root: &Path,
    c: &Client<'_>,
    prefix: &str,
    path: &Path,
) -> io::Result<Option<PendingUpload>> {
    let manifest = Manifest::read(c, path)?;
    if !manifest.key.starts_with(prefix) {
        return Ok(None);
    }
    let state = existing(root, c, path, manifest)?;
    let name = state
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid)?;
    Ok(Some(PendingUpload {
        key: state.manifest.key.clone(),
        size: state.manifest.size,
        confirmed: state.confirmed(),
        parts: state.tags.len(),
        modified: state.file.metadata()?.modified()?,
        width: state.manifest.width,
        name: name.to_owned(),
        snapshot: state.snapshot(),
        token: state.token(),
    }))
}

pub(in super::super) fn pending(
    root: &Path,
    c: &Client<'_>,
    prefix: &str,
    p: &Progress,
) -> io::Result<PendingList> {
    p.check()?;
    if !c.connection.connected() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !safe_prefix(prefix) || !prefix.starts_with(&c.connection.profile().prefix) {
        return Err(input());
    }
    let mut list = PendingList::default();
    let _guard = match guard_root(root) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(list),
        Err(e) => return Err(e),
    };
    for (i, entry) in fs::read_dir(root)?.enumerate() {
        p.check()?;
        if !c.connection.connected() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if i >= MAX_SCAN {
            list.truncated = true;
            break;
        }
        let entry = entry?;
        if !entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("xfm-v1-"))
            .and_then(|name| name.strip_suffix(".pending"))
            .is_some_and(digest_hex)
        {
            continue;
        }
        match inspect(root, c, prefix, &entry.path()) {
            Ok(Some(_)) if list.items.len() >= MAX_ITEMS => {
                list.truncated = true;
                break;
            }
            Ok(Some(item)) => list.items.push(item),
            Ok(None) => {}
            // 其他账户, 无效记录, 正在写入或已经清除的记录均不可操作.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::InvalidData
                        | io::ErrorKind::WouldBlock
                ) || cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) => {}
            Err(e) => return Err(e),
        }
    }
    list.items
        .sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then(a.key.cmp(&b.key)));
    Ok(list)
}
