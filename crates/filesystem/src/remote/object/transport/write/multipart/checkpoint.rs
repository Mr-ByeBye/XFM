//! V1 回执按序追加, 每项绑定上传标识. 管理清单独立认证, 不记录明文源路径或密钥.
use super::{
    Client, Digest, Parts, Path, PathBuf, Progress, Sha256, fs, hex, input, invalid, io, listing,
};
use crate::remote::object::{component, directory_guard, safe_prefix};
use ring::hmac;
use std::{
    io::{Read, Seek, Write},
    time::SystemTime,
};
mod catalog;
use catalog::Manifest;
pub use catalog::{PendingList, PendingUpload};
pub(super) use catalog::{matches, pending, reopen};
#[cfg(test)]
mod tests;

pub(super) fn root() -> io::Result<PathBuf> {
    let base = std::env::var_os("XFM_SESSION_DIR").map(PathBuf::from);
    #[cfg(windows)]
    let base =
        base.or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("XFM")));
    #[cfg(target_os = "macos")]
    let base = base.or_else(|| {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support/XFM"))
    });
    Ok(base.ok_or_else(input)?.join("ObjectUploads"))
}

pub(in super::super) struct Journal {
    pub(super) id: String,
    pub(super) tags: Vec<String>,
    path: PathBuf,
    file: fs::File,
    _dir: fs::File,
    mac: hmac::Key,
    manifest: Manifest,
    record: Option<fs::File>,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 4096 && s.bytes().all(|v| v.is_ascii_graphic())
}

fn guard_root(root: &Path) -> io::Result<fs::File> {
    if !root.is_absolute() {
        return Err(input());
    }
    let guard = directory_guard(root)?;
    let meta = root.symlink_metadata()?;
    if !meta.is_dir() || meta.is_symlink() || crate::blocked(&meta) {
        return Err(invalid());
    }
    Ok(guard)
}

enum Access {
    Journal,
    Inspect,
    Pin,
}

fn open_regular(path: &Path, access: Access, create: bool, limit: u64) -> io::Result<fs::File> {
    let journal = matches!(access, Access::Journal);
    let mut opts = fs::OpenOptions::new();
    opts.read(true)
        .write(journal)
        .create(create)
        .truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::*;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        match access {
            Access::Journal => {
                opts.access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0)
                    .share_mode(0);
            }
            Access::Inspect => {
                opts.share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0);
            }
            Access::Pin => {
                opts.access_mode((FILE_GENERIC_READ | DELETE).0)
                    .share_mode(FILE_SHARE_READ.0);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path)?;
    if journal {
        file.try_lock().map_err(io::Error::from)?;
    }
    let meta = file.metadata()?;
    if !meta.is_file() || crate::blocked(&meta) || meta.len() > limit {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: 同步借用打开的句柄, 输出缓冲区在整个调用期间有效.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
        if info.nNumberOfLinks != 1 {
            return Err(invalid());
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(invalid());
        }
    }
    Ok(file)
}

#[cfg(windows)]
fn remove_pinned(file: &fs::File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: 仅标记已验证的独占句柄, 关闭时生效, 无需释放锁再按路径删除.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const info).cast(),
            std::mem::size_of_val(&info) as u32,
        )?;
    }
    Ok(())
}

impl Manifest {
    fn from_source(
        c: &Client<'_>,
        src: &Path,
        key: &str,
        parts: &Parts,
        modified: SystemTime,
    ) -> io::Result<Self> {
        if parts.width == 0 || parts.size.div_ceil(parts.width) != parts.digests.len() as u64 {
            return Err(input());
        }
        let mut identity = Sha256::new();
        let profile = &c.connection.profile;
        for label in [
            c.origin.as_str(),
            &profile.region,
            &profile.bucket,
            &profile.prefix,
            key,
            c.connection.keys.access.as_str(),
            src.to_str().ok_or_else(input)?,
        ] {
            identity.update(label.as_bytes());
            identity.update([0]);
        }
        identity.update([profile.virtual_host as u8, profile.r2 as u8]);
        identity.update(parts.width.to_le_bytes());
        identity.update(parts.size.to_le_bytes());
        identity.update(serde_json::to_vec(&modified).map_err(|_| input())?);
        for hash in &parts.digests {
            identity.update(hash);
        }
        let manifest = Self {
            digest: hex(&identity.finalize()),
            key: key.to_owned(),
            width: parts.width,
            size: parts.size,
        };
        manifest.validate(c)?;
        Ok(manifest)
    }

    fn location(&self, root: &Path, c: &Client<'_>) -> (PathBuf, hmac::Key) {
        let digest = &self.digest;
        let private = hmac::Key::new(hmac::HMAC_SHA256, c.connection.keys.secret.as_bytes());
        let seed = hmac::sign(&private, format!("xfm-s3-resume-v1/{digest}").as_bytes());
        let mac = hmac::Key::new(hmac::HMAC_SHA256, seed.as_ref());
        // 密钥轮换后建立全新断点, 不复用旧账号的分片或覆盖原有记录.
        let slot = hex(hmac::sign(&mac, b"xfm-slot-v1").as_ref());
        (root.join(format!("xfm-v1-{slot}.upload")), mac)
    }
}

// V1 将原始路径纳入指纹. 仅显式续传可尝试切换 Win32 长路径前缀,
// 不做大小写折叠, 不接受设备路径, 别名或有不同规范化语义的组件.
#[cfg(windows)]
fn alternate_source(src: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let raw = src.to_str()?;
    if !src.is_absolute() || raw.contains('/') {
        return None;
    }
    let Component::Prefix(prefix) = src.components().next()? else {
        return None;
    };
    let relative = raw
        .strip_prefix(prefix.as_os_str().to_str()?)?
        .strip_prefix('\\')?;
    if relative
        .split('\\')
        .any(|part| crate::validate_component(part.as_ref()).is_err())
    {
        return None;
    }
    let path = match prefix.kind() {
        Prefix::Disk(_) => format!(r"\\?\{raw}"),
        Prefix::VerbatimDisk(_) => raw.strip_prefix(r"\\?\")?.to_owned(),
        Prefix::UNC(_, _) => format!(r"\\?\UNC\{}", raw.strip_prefix(r"\\")?),
        Prefix::VerbatimUNC(_, _) => format!(r"\\{}", raw.strip_prefix(r"\\?\UNC\")?),
        _ => return None,
    };
    Some(path.into())
}

#[cfg(windows)]
fn same_source(src: &Path, alias: &Path, size: u64, modified: SystemTime) -> io::Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let identify = |path: &Path| -> io::Result<(fs::File, FILE_ID_INFO)> {
        let file = fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || crate::blocked(&meta)
            || meta.len() != size
            || meta.modified()? != modified
        {
            return Err(invalid());
        }
        let mut info = FILE_ID_INFO::default();
        // SAFETY: FileIdInfo 对应 FILE_ID_INFO, 同步调用期间句柄和缓冲区均有效.
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FileIdInfo,
                (&raw mut info).cast(),
                std::mem::size_of_val(&info) as u32,
            )?;
        }
        Ok((file, info))
    };
    // 同时持有两个只读句柄, 防止释放后文件标识被复用.
    let (_first, left) = identify(src)?;
    let (_second, right) = identify(alias)?;
    Ok(left.FileId.Identifier != [0; 16] && left == right)
}

impl Journal {
    pub(super) fn open(
        root: &Path,
        c: &Client<'_>,
        src: &Path,
        key: &str,
        parts: &Parts,
        modified: SystemTime,
    ) -> io::Result<Self> {
        if !root.is_absolute() {
            return Err(input());
        }
        let manifest = Manifest::from_source(c, src, key, parts, modified)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(root)?;
        let mut state = Self::acquire(root, c, manifest, true)?;
        // 在创建远端上传之前登记. 旧断点只有通过源指纹和 V1 回执核验才能补登.
        state.register(c)?;
        Ok(state)
    }

    pub(super) fn open_matching(
        root: &Path,
        c: &Client<'_>,
        src: &Path,
        key: &str,
        parts: &Parts,
        modified: SystemTime,
        item: &PendingUpload,
    ) -> io::Result<Self> {
        let manifest = Manifest::from_source(c, src, key, parts, modified)?;
        let state = reopen(root, c, item)?;
        if manifest == state.manifest {
            return Ok(state);
        }
        #[cfg(windows)]
        if let Some(alias) = alternate_source(src)
            && Manifest::from_source(c, &alias, key, parts, modified)? == state.manifest
            && same_source(src, &alias, parts.size, modified)?
        {
            return Ok(state);
        }
        Err(invalid())
    }

    fn acquire(root: &Path, c: &Client<'_>, manifest: Manifest, create: bool) -> io::Result<Self> {
        let guard = guard_root(root)?;
        let (path, mac) = manifest.location(root, c);
        let file = open_regular(&path, Access::Journal, create, 3 * 1024 * 1024)?;
        let length = file.metadata()?.len();
        let count = manifest.size.div_ceil(manifest.width) as usize;
        let mut state = Self {
            id: String::new(),
            tags: Vec::new(),
            path,
            file,
            _dir: guard,
            mac,
            manifest,
            record: None,
        };
        if length > 0 {
            state.restore(length, count)?;
        }
        Ok(state)
    }

    fn message(&self, value: &str) -> String {
        format!("{}\0{}\0{value}", self.id, self.tags.len())
    }

    fn restore(&mut self, length: u64, max: usize) -> io::Result<()> {
        let mut data = Vec::with_capacity(length as usize);
        (&mut self.file).take(length).read_to_end(&mut data)?;
        if data.len() as u64 != length {
            return Err(invalid());
        }
        let mut bytes = data.as_slice();
        while !bytes.is_empty() {
            let n = bytes
                .get(..2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]) as usize)
                .ok_or_else(invalid)?;
            let token = bytes.get(2..34).ok_or_else(invalid)?;
            let value = std::str::from_utf8(bytes.get(34..34 + n).ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            hmac::verify(&self.mac, self.message(value).as_bytes(), token)
                .map_err(|_| invalid())?;
            if self.id.is_empty() && valid_id(value) {
                self.id = value.into();
            } else if !self.id.is_empty() && self.tags.len() < max && listing::valid_etag(value) {
                self.tags.push(value.into());
            } else {
                return Err(invalid());
            }
            bytes = &bytes[34 + n..];
        }
        Ok(())
    }

    fn save(&mut self, value: &str) -> io::Result<()> {
        let tag = hmac::sign(&self.mac, self.message(value).as_bytes());
        let mut row = Vec::with_capacity(34 + value.len());
        row.extend_from_slice(&(value.len() as u16).to_le_bytes());
        row.extend_from_slice(tag.as_ref());
        row.extend_from_slice(value.as_bytes());
        self.file.write_all(&row)?;
        self.file.sync_data()
    }

    pub(super) fn start(&mut self, id: &str) -> io::Result<()> {
        if !valid_id(id) {
            return Err(invalid());
        }
        self.id.clear();
        self.tags.clear();
        self.file.rewind()?;
        self.file.set_len(0)?;
        self.save(id)?;
        self.id = id.into();
        Ok(())
    }

    pub(super) fn append(&mut self, tag: &str) -> io::Result<()> {
        if !listing::valid_etag(tag) {
            return Err(invalid());
        }
        self.save(tag)?;
        self.tags.push(tag.into());
        Ok(())
    }

    pub(in super::super) fn finish(self) -> io::Result<()> {
        #[cfg(windows)]
        {
            remove_pinned(self.record.as_ref().ok_or_else(invalid)?)?;
            remove_pinned(&self.file)
        }
        #[cfg(target_os = "macos")]
        {
            fs::remove_file(self.path.with_extension("pending"))?;
            fs::remove_file(self.path)
        }
    }
}
