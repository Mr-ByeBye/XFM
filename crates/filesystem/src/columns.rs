//! 仅在显式请求时读取内容或遍历子目录
mod office;
pub use office::office_properties;
use sha2::Digest;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::Path,
};
use xfm_core::{SortKey, SortKey::*};

fn checked(path: &Path) -> io::Result<Metadata> {
    let m = fs::symlink_metadata(path)?;
    if m.is_symlink() || (!m.is_file() && !m.is_dir()) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // 不追随重解析点, 不触发脱机文件下载
        if m.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    Ok(m)
}
fn check(stop: &dyn Fn() -> bool) -> io::Result<()> {
    if stop() {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}
pub fn calculate(
    path: &Path,
    keys: &[SortKey],
    stop: &dyn Fn() -> bool,
) -> io::Result<Vec<(SortKey, String)>> {
    check(stop)?;
    let before = checked(path)?;
    let mut out = vec![];
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    if before.is_dir() {
        let mut pending = vec![path.to_owned()];
        let mut counts = [0u64; 4];
        let recursive = keys.iter().any(|k| matches!(k, AllFiles | AllDirs));
        while let Some(dir) = pending.pop() {
            check(stop)?;
            checked(&dir)?;
            for item in fs::read_dir(&dir)? {
                check(stop)?;
                let item = item?;
                let f = item.file_type()?;
                if f.is_symlink() {
                    continue;
                }
                let i = usize::from(f.is_dir());
                if dir == path {
                    counts[i] += 1
                }
                counts[2 + i] += 1;
                if recursive && f.is_dir() {
                    let child = item.path();
                    match checked(&child) {
                        Ok(_) => pending.push(child),
                        Err(e) if e.kind() == io::ErrorKind::Unsupported => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        for (k, n) in [FileCount, DirCount, AllFiles, AllDirs]
            .into_iter()
            .zip(counts)
        {
            if keys.contains(&k) {
                out.push((k, n.to_string()))
            }
        }
    } else if keys.iter().any(|k| k.digest()) {
        let mut f = File::open(path)?;
        let mut b = vec![0; 256 * 1024];
        let mut md = md5::Md5::new();
        let mut sha = sha1_smol::Sha1::new();
        let mut s2 = sha2::Sha256::new();
        let mut s5 = sha2::Sha512::new();
        let mut crc = crc32fast::Hasher::new();
        let mut b3 = blake3::Hasher::new();
        let mut bytes = 0u64;
        loop {
            check(stop)?;
            let n = f.read(&mut b)?;
            if n == 0 {
                break;
            }
            bytes += n as u64;
            let buf = &b[..n];
            for key in keys {
                match key {
                    Md5 => md.update(buf),
                    Sha1 => sha.update(buf),
                    Sha256 => s2.update(buf),
                    Sha512 => s5.update(buf),
                    Crc32 => crc.update(buf),
                    Blake3 => {
                        b3.update(buf);
                    }
                    _ => {}
                }
            }
        }
        if bytes != before.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for &k in keys {
            let text = match k {
                Md5 => hex(&md.clone().finalize()),
                Sha1 => sha.digest().to_string(),
                Sha256 => hex(&s2.clone().finalize()),
                Sha512 => hex(&s5.clone().finalize()),
                Crc32 => format!("{:08x}", crc.clone().finalize()),
                Blake3 => b3.finalize().to_string(),
                _ => continue,
            };
            out.push((k, text));
        }
    }
    let after = checked(path)?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(out)
}
pub fn zip_sizes(path: &Path) -> Option<(u64, u64)> {
    if !checked(path).ok()?.is_file() {
        return None;
    }
    let dir = crate::zip_format::Directory::read(&mut File::open(path).ok()?, &|| false).ok()?;
    dir.records(&|| false)
        .ok()?
        .iter()
        .try_fold((0u64, 0u64), |(a, b), r| {
            Some((a.checked_add(r.size)?, b.checked_add(r.packed)?))
        })
}
pub fn disk(path: &Path) -> Option<(u64, u64)> {
    let m = checked(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
            },
        };
        if !m.is_file() {
            return None;
        }
        let f = File::open(path).ok()?;
        let mut info = FILE_STANDARD_INFO::default();
        // SAFETY: 文件句柄在调用期间有效, 输出结构类型和大小与 FileStandardInfo 一致
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(f.as_raw_handle()),
                FileStandardInfo,
                (&raw mut info).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            )
            .ok()?;
        }
        Some((
            info.AllocationSize.try_into().ok()?,
            info.NumberOfLinks.into(),
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.blocks() * 512, m.nlink()))
    }
}

#[test]
fn known_file_and_nested_counts() {
    let p = std::env::temp_dir().join(format!("xfm-columns-{}", std::process::id()));
    fs::create_dir(&p).unwrap();
    let d = p.join("nested");
    fs::create_dir(&d).unwrap();
    let f = d.join("abc");
    fs::write(&f, b"abc").unwrap();
    let v = calculate(&f, &[Md5, Sha1, Sha256, Sha512, Blake3, Crc32], &|| false).unwrap();
    assert_eq!(v[0].1, "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(v[1].1, "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(
        v[2].1,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(v[3].1.len(), 128);
    assert_eq!(
        v[4].1,
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );
    assert_eq!(v[5].1, "352441c2");
    assert!(calculate(&f, &[Sha1], &|| true).is_err());
    assert_eq!(
        calculate(&p, &[AllFiles, AllDirs, FileCount, DirCount], &|| false).unwrap(),
        [
            (FileCount, "0".into()),
            (DirCount, "1".into()),
            (AllFiles, "1".into()),
            (AllDirs, "1".into())
        ]
    );
    fs::remove_file(f).unwrap();
    fs::remove_dir(d).unwrap();
    fs::remove_dir(p).unwrap();
}
