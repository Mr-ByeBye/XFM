use super::*;
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        Storage::FileSystem::MoveFileW,
    },
    core::HSTRING,
};

// 本机一次性的安装授权绑定 Windows 用户, 不需要开发者签名密钥, 也不信任随便放进 config 的 JSON.
fn protect(bytes: &mut [u8], seal: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        pbData: bytes.as_mut_ptr(),
        cbData: bytes.len() as u32,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: 输入在同步调用期间有效, 返回的系统缓冲区复制后以 LocalFree 释放一次
    unsafe {
        if seal {
            CryptProtectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(io::Error::other)?;
        if output.pbData.is_null() {
            return Err(invalid());
        }
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(data)
    }
}
fn executable(data: Vec<u8>) -> io::Result<Vec<u8>> {
    use async_zip::base::read::mem::ZipFileReader;
    use futures_lite::{future::block_on, io::AsyncReadExt};
    block_on(async {
        let zip = ZipFileReader::new(data).await.map_err(|_| invalid())?;
        let mut entries = zip
            .file()
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.filename().as_str().ok() == Some("XFM/XFM.exe"));
        let (i, entry) = entries.next().ok_or_else(invalid)?;
        let len = entry.uncompressed_size();
        if entries.next().is_some() || !(2..=LIMIT).contains(&len) {
            return Err(invalid());
        }
        let mut reader = zip.reader_with_entry(i).await.map_err(|_| invalid())?;
        let mut bytes = Vec::new();
        (&mut reader).take(len + 1).read_to_end(&mut bytes).await?;
        if bytes.len() as u64 != len
            || !bytes.starts_with(b"MZ")
            || reader.compute_hash() != entry.crc32()
        {
            return Err(invalid());
        }
        Ok(bytes)
    })
}
fn relocate(from: &Path, to: &Path) -> io::Result<()> {
    // SAFETY: 两个 UTF-16 路径在同步调用期间有效. MoveFileW 不覆盖目标
    unsafe { MoveFileW(&HSTRING::from(from), &HSTRING::from(to)) }.map_err(io::Error::other)
}
fn app() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if !exe
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("XFM.exe"))
    {
        return Err(invalid());
    }
    Ok(exe)
}
pub fn schedule(r: &Release, root: &Path) -> io::Result<()> {
    authorize(r, root, &app()?, &version())
}
fn authorize(r: &Release, root: &Path, exe: &Path, current: &str) -> io::Result<()> {
    if r.version() <= current {
        return Err(invalid());
    }
    let dir = root.join("updates");
    let zip = load(&dir.join(&r.name), r.size)?;
    r.verify(&zip)?;
    let next = hash(&executable(zip)?);
    let old = hash(&load(exe, LIMIT)?);
    let mut data = serde_json::to_vec(&(
        "xfm-update-v1",
        exe,
        &r.tag,
        &r.name,
        &r.digest,
        r.size,
        old,
        next,
    ))?;
    save(&dir.join("pending"), &protect(&mut data, true)?)
}
pub struct Installation {
    exe: PathBuf,
    backup: PathBuf,
    package: PathBuf,
    marker: PathBuf,
    old: String,
    next: String,
    digest: String,
    pub restart: bool,
}
impl Installation {
    fn replace(&self, bytes: &[u8]) -> io::Result<()> {
        let mut tmp = NamedTempFile::new_in(self.exe.parent().ok_or_else(invalid)?)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        let tmp = tmp.into_temp_path();
        relocate(&self.exe, &self.backup)?;
        if let Err(e) = relocate(&tmp, &self.exe) {
            relocate(&self.backup, &self.exe)?;
            return Err(e);
        }
        Ok(())
    }
    pub fn relaunch(&self) -> io::Result<()> {
        if Command::new(&self.exe)
            .args(
                std::env::args_os()
                    .skip(1)
                    .filter(|s| s != "--xfm-restart-wait"),
            )
            .spawn()
            .is_err()
        {
            self.rollback()?;
            Command::new(&self.exe)
                .args(
                    std::env::args_os()
                        .skip(1)
                        .filter(|s| s != "--xfm-restart-wait"),
                )
                .spawn()?;
        }
        Ok(())
    }
    fn rollback(&self) -> io::Result<()> {
        if hash(&load(&self.backup, LIMIT)?) != self.old
            || hash(&load(&self.exe, LIMIT)?) != self.next
        {
            return Err(invalid());
        }
        let failed = self.exe.with_file_name(format!("XFM-{}.failed", self.next));
        relocate(&self.exe, &failed)?;
        if let Err(error) = relocate(&self.backup, &self.exe) {
            relocate(&failed, &self.exe)?;
            return Err(error);
        }
        remove_verified(&failed, &self.next)?;
        fs::remove_file(&self.marker)
    }
    pub fn finish(self) -> io::Result<()> {
        // 等上次进程退出后再回收原程序. 杀毒软件短暂占用时保留标记供下次重试
        for _ in 0..10 {
            if !self.backup.try_exists()? {
                break;
            }
            match remove_verified(&self.backup, &self.old) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(std::time::Duration::from_millis(200))
                }
                result => {
                    result?;
                    break;
                }
            }
        }
        if self.backup.try_exists()? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if self.package.try_exists()? {
            remove_verified(&self.package, &self.digest)?
        }
        fs::remove_file(self.marker)
    }
}
fn remove_verified(path: &Path, expected: &str) -> io::Result<()> {
    if hash(&load(path, LIMIT)?) != expected {
        return Err(invalid());
    }
    fs::remove_file(path)
}
pub fn startup(root: &Path) -> io::Result<Option<Installation>> {
    prepare(root, &std::env::current_exe()?, &version())
}
fn prepare(root: &Path, exe: &Path, current: &str) -> io::Result<Option<Installation>> {
    let dir = root.join("updates");
    let marker = dir.join("pending");
    if !marker.try_exists()? {
        return Ok(None);
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    let mut sealed = load(&marker, 32768)?;
    let body = protect(&mut sealed, false)?;
    let (kind, path, tag, name, digest, size, old, next): (
        &str,
        PathBuf,
        &str,
        &str,
        &str,
        u64,
        String,
        String,
    ) = serde_json::from_slice(&body)?;
    if kind != "xfm-update-v1"
        || path != exe
        || tag < current
        || old.len() != 64
        || !old.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    let r = release(tag, name, digest, size)?;
    let plan = Installation {
        exe: path,
        backup: exe.with_file_name(format!("XFM-{old}.updating")),
        package: dir.join(name),
        marker,
        old,
        next,
        digest: r.digest.clone(),
        restart: tag > current,
    };
    let running = hash(&load(exe, LIMIT)?);
    if plan.restart {
        if running != plan.old {
            return Err(invalid());
        }
        let data = load(&plan.package, size)?;
        r.verify(&data)?;
        let bytes = executable(data)?;
        if hash(&bytes) != plan.next {
            return Err(invalid());
        }
        plan.replace(&bytes)?;
    } else if running != plan.next {
        return Err(invalid());
    }
    Ok(Some(plan))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tampered_install_authorization_is_rejected() {
        let mut sealed = protect(&mut b"local authorization".to_vec(), true).unwrap();
        assert_eq!(protect(&mut sealed, false).unwrap(), b"local authorization");
        sealed[1] ^= 1;
        assert!(protect(&mut sealed, false).is_err());
    }
    #[test]
    #[ignore = "requires a packaged release under XFM_TEST_ZIP"]
    fn packaged_update() {
        let zip = PathBuf::from(std::env::var_os("XFM_TEST_ZIP").unwrap());
        let data = fs::read(&zip).unwrap();
        let tag = version();
        let r = release(
            &tag,
            zip.file_name().unwrap().to_str().unwrap(),
            &hash(&data),
            data.len() as u64,
        )
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let exe = root.join("XFM.exe");
        save(&exe, b"original").unwrap();
        fs::create_dir(root.join("updates")).unwrap();
        let package = root.join("updates").join(&r.name);
        save(&package, &data).unwrap();
        let previous = "v2026010101";
        authorize(&r, root, &exe, previous).unwrap();
        fs::write(&package, b"corrupt").unwrap();
        assert!(prepare(root, &exe, previous).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        fs::write(&package, &data).unwrap();
        let plan = prepare(root, &exe, previous).unwrap().unwrap();
        plan.rollback().unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        authorize(&r, root, &exe, previous).unwrap();
        assert!(prepare(root, &exe, previous).unwrap().unwrap().restart);
        prepare(root, &exe, &tag)
            .unwrap()
            .unwrap()
            .finish()
            .unwrap();
        assert!(!package.exists());
        assert!(!root.join("updates/pending").exists());
        assert_eq!(fs::read(&exe).unwrap(), executable(data).unwrap());
    }
}
