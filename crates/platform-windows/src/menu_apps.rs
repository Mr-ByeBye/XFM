pub(crate) mod discovery;
mod recommendations;
pub(super) use discovery::installed;
use io::ErrorKind::{InvalidInput, PermissionDenied};
pub(super) use recommendations::recommended;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs, io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
};
use xfm_platform::MenuInput;

fn local(path: &Path) -> io::Result<fs::Metadata> {
    if !path.is_absolute()
        || !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(InvalidInput.into());
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_attributes() & (0x400 | 0x1000) != 0 {
        return Err(InvalidInput.into());
    }
    Ok(meta)
}

fn blocked(stem: &str) -> bool {
    [
        "cmd",
        "powershell",
        "powershell_ise",
        "pwsh",
        "cscript",
        "wscript",
        "mshta",
        "rundll32",
        "regsvr32",
        "wsl",
        "bash",
        "sh",
        "python",
        "pythonw",
        "node",
        "conhost",
        "wt",
        "xfm",
    ]
    .iter()
    .any(|s| stem.eq_ignore_ascii_case(s))
}
fn program(path: &Path) -> io::Result<(fs::File, String)> {
    if !local(path)?.is_file()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err(InvalidInput.into());
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(InvalidInput)?;
    if blocked(stem) {
        return Err(PermissionDenied.into());
    }
    // 校验期间仅共享读权限, 保持文件打开直至进程启动, 更新后的程序需要重新绑定
    let mut file = fs::OpenOptions::new().read(true).share_mode(1).open(path)?;
    let mut sha = Sha256::new();
    use std::{fmt::Write, io::Read};
    let mut buf = [0u8; 32768];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    let mut hash = String::with_capacity(64);
    for byte in sha.finalize() {
        write!(&mut hash, "{byte:02x}").map_err(io::Error::other)?;
    }
    Ok((file, hash))
}

pub(super) fn bind(path: &Path) -> io::Result<(PathBuf, String)> {
    let path = if local(path)?.is_dir() {
        let mut candidates = discovery::KNOWN
            .iter()
            .map(|(_, name)| path.join(name))
            .filter(|p| p.is_file());
        let first = candidates.next().ok_or(InvalidInput)?;
        if candidates.next().is_some() {
            return Err(InvalidInput.into());
        }
        first
    } else {
        path.to_owned()
    };
    let (_, hash) = program(&path)?;
    Ok((path, hash))
}

pub(super) fn launch(
    path: &Path,
    digest: &str,
    args: &[OsString],
    items: &[MenuInput],
) -> io::Result<()> {
    if items.is_empty()
        || args.is_empty()
        || path.as_os_str().encode_wide().count()
            + args
                .iter()
                .map(|x| x.encode_wide().count() + 3)
                .sum::<usize>()
            >= 32764
    {
        return Err(InvalidInput.into());
    }
    let (_guard, current) = program(path)?;
    if current != digest {
        return Err(PermissionDenied.into());
    }
    for item in items {
        let meta = local(&item.path)?;
        if meta.is_dir() != item.directory
            || (!item.directory
                && (!meta.is_file() || item.size.is_some_and(|size| size != meta.len())))
            || item
                .modified
                .is_some_and(|v| meta.modified().ok() != Some(v))
            || item.created.is_some_and(|v| meta.created().ok() != Some(v))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    // 使用可信程序目录作为工作目录, 保留原始路径边界, 不经命令解释器
    Command::new(path)
        .current_dir(path.parent().ok_or(InvalidInput)?)
        .args(args)
        .spawn()?;
    Ok(())
}
