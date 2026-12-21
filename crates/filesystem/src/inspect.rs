#[cfg(any(windows, target_os = "macos"))]
pub mod attributes;
mod usage;
use sha2::{Digest, Sha256, Sha512};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};
pub use usage::{Scan, Totals, Usage};
use xfm_platform::Platform;

pub struct Info {
    pub accessed: Option<SystemTime>,
    pub hidden: bool,
    pub attributes: Option<u32>,
    pub folder: bool,
    pub bytes: Option<u64>,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub readonly: bool,
    pub link: bool,
}
fn check(stop: &AtomicBool) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}
pub fn info(api: &dyn Platform, path: &Path) -> io::Result<Info> {
    let m = std::fs::symlink_metadata(path)?;
    let link = crate::blocked(&m) || m.is_symlink();
    #[cfg(windows)]
    let attributes = Some(std::os::windows::fs::MetadataExt::file_attributes(&m));
    #[cfg(target_os = "macos")]
    let attributes = Some(std::os::macos::fs::MetadataExt::st_flags(&m));
    #[cfg(not(any(windows, target_os = "macos")))]
    let attributes = None;
    Ok(Info {
        folder: m.is_dir() && !link,
        link,
        bytes: (m.is_file() && !link).then_some(m.len()),
        readonly: m.permissions().readonly(),
        created: m.created().ok(),
        modified: m.modified().ok(),
        accessed: m.accessed().ok(),
        attributes,
        hidden: api.is_hidden(path, Some(&m)),
    })
}

pub fn aggregate(
    api: &dyn Platform,
    paths: &[PathBuf],
    stop: &AtomicBool,
    mut progress: impl FnMut(Totals),
) -> io::Result<Totals> {
    let mut total = Totals::default();
    let mut last = std::time::Instant::now();
    for path in paths {
        check(stop)?;
        match info(api, path) {
            Ok(v) if v.folder => {
                if paths.len() > 1 {
                    total.directories += 1;
                }
                match Scan::open(api, path) {
                    Ok(mut scan) => {
                        while !scan.done() {
                            scan.step(stop)?;
                            if last.elapsed().as_millis() >= 100 {
                                let mut partial = total;
                                partial.merge(scan.totals());
                                progress(partial);
                                last = std::time::Instant::now();
                            }
                        }
                        total.merge(scan.totals());
                    }
                    Err(e) if paths.len() == 1 => return Err(e),
                    Err(e) => total.failed(&e),
                }
            }
            Ok(v) => {
                if let Some(bytes) = v.bytes {
                    total.files += 1;
                    total.bytes = total.bytes.saturating_add(bytes)
                } else {
                    total.skipped += 1
                }
            }
            Err(e) => total.failed(&e),
        }
        if last.elapsed().as_millis() >= 100 {
            progress(total);
            last = std::time::Instant::now();
        }
    }
    Ok(total)
}

#[derive(Debug, Clone)]
pub struct Digests {
    pub sha256: String,
    pub sha512: String,
}
pub fn checksum(
    api: &dyn Platform,
    path: &Path,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> io::Result<Digests> {
    check(stop)?;
    let ops = api.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    let stamp = ops.inspect(path)?.stamp;
    if stamp.kind != xfm_platform::ObjectKind::File {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut f = ops.open_source(path)?;
    if ops.inspect_open_file(&f)?.stamp != stamp {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let result = hash(&mut f, stop, |n| progress(n, stamp.bytes))?;
    check(stop)?;
    if ops.inspect_open_file(&f)?.stamp != stamp || ops.inspect(path)?.stamp != stamp {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(result)
}
fn hash(f: &mut impl Read, stop: &AtomicBool, mut tick: impl FnMut(u64)) -> io::Result<Digests> {
    let mut bytes = 0;
    let mut last = std::time::Instant::now();
    let (mut a, mut b) = (Sha256::new(), Sha512::new());
    let mut buf = vec![0; 256 * 1024];
    loop {
        check(stop)?;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        a.update(&buf[..n]);
        b.update(&buf[..n]);
        bytes += n as u64;
        if last.elapsed().as_millis() >= 90 {
            tick(bytes);
            last = std::time::Instant::now();
        }
    }
    fn hex(data: &[u8]) -> String {
        use std::fmt::Write;
        data.iter().fold(String::new(), |mut s, v| {
            let _ = write!(s, "{v:02x}");
            s
        })
    }
    Ok(Digests {
        sha256: hex(&a.finalize()),
        sha512: hex(&b.finalize()),
    })
}

// 写完且刷新成功后才以目标名发布. 不替换已存在的报告.
pub fn export_report(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}
#[test]
fn known_digest_and_cancel() {
    let stop = AtomicBool::new(false);
    let v = hash(&mut &b"abc"[..], &stop, |_| {}).unwrap();
    assert!(
        v.sha256
            .eq("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    stop.store(true, Ordering::Relaxed);
    assert!(hash(&mut &b""[..], &stop, |_| {}).is_err());
}

#[test]
fn export_refuses_an_existing_report() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.txt");
    export_report(&path, "first").unwrap();
    assert_eq!(
        export_report(&path, "second").unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "first");
}
