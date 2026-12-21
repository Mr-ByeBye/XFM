//! 跨卷移动仅允许完整保留 Windows 下载来源标记.其他附加流不能无声丢弃.
use super::*;
use std::{
    ffi::OsStr,
    io::{Read, Write},
    path::{Component, PathBuf, Prefix},
};
use windows::Win32::{
    Foundation::ERROR_HANDLE_EOF,
    Storage::FileSystem::{
        FILE_SHARE_READ, FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
        WIN32_FIND_STREAM_DATA,
    },
};

const ZONE: &str = ":Zone.Identifier:$DATA";
const LIMIT: usize = 1024 * 1024;

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        xfm_core::tr("含附加数据流, 请用资源管理器处理"),
    )
}
fn changed() -> io::Error {
    io::Error::other(xfm_core::tr("对象在操作期间发生变化"))
}
fn bounded(len: usize) -> io::Result<usize> {
    if len > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            xfm_core::tr("文件来源标记超过 1 MiB, 已保留原件"),
        ));
    }
    Ok(len)
}

// 只拼接程序内的常量,拒绝已有的流名,设备名空间和非文件路径.
fn base_path(path: &Path) -> bool {
    let plain = |s: &OsStr| {
        !s.is_empty()
            && !s
                .as_encoded_bytes()
                .iter()
                .any(|&c| matches!(c, 0 | b':' | b'/' | b'\\'))
    };
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let supported = match prefix.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            plain(server)
                && plain(share)
                && server != "."
                && server != "?"
                && !["pipe", "ipc$", "mailslot"]
                    .iter()
                    .any(|s| share.eq_ignore_ascii_case(OsStr::new(s)))
        }
        _ => false,
    };
    supported
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(s) if plain(s)))
        && path.file_name().is_some_and(|name| {
            path.as_os_str()
                .as_encoded_bytes()
                .ends_with(name.as_encoded_bytes())
        })
}
fn zone_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ZONE);
    name.into()
}

fn classify(
    entry: &WIN32_FIND_STREAM_DATA,
    zone: &mut Option<usize>,
    allow_zone: bool,
) -> io::Result<()> {
    let end = entry
        .cStreamName
        .iter()
        .position(|&n| n == 0)
        .ok_or_else(unsupported)?;
    let name = &entry.cStreamName[..end];
    if name.iter().copied().eq("::$DATA".encode_utf16()) {
        return Ok(());
    }
    if !allow_zone
        || zone.is_some()
        || !String::from_utf16(name).is_ok_and(|s| s.eq_ignore_ascii_case(ZONE))
    {
        return Err(unsupported());
    }
    *zone = Some(bounded(
        usize::try_from(entry.StreamSize).map_err(|_| unsupported())?,
    )?);
    Ok(())
}

fn enumerate(path: &Path, allow_zone: bool) -> io::Result<Option<usize>> {
    let name = wide_path(path)?;
    let mut entry = WIN32_FIND_STREAM_DATA::default();
    // 同步枚举.名称缓冲区以 NUL 结尾,输出指针始终指向同一个定长结构体.
    let handle = match unsafe {
        FindFirstStreamW(
            PCWSTR(name.as_ptr()),
            FindStreamInfoStandard,
            (&mut entry as *mut WIN32_FIND_STREAM_DATA).cast(),
            None,
        )
    } {
        Ok(handle) => handle,
        Err(e) if e.code() == ERROR_HANDLE_EOF.to_hresult() => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut zone = None;
    let result = loop {
        if let Err(e) = classify(&entry, &mut zone, allow_zone) {
            break Err(e);
        }
        // 枚举句柄一直由本函数持有;遇到额外流或系统错误也要释放.
        if let Err(e) =
            unsafe { FindNextStreamW(handle, (&mut entry as *mut WIN32_FIND_STREAM_DATA).cast()) }
        {
            break if e.code() == ERROR_HANDLE_EOF.to_hresult() {
                Ok(zone)
            } else {
                Err(e.into())
            };
        }
    };
    // 句柄来自成功的 FindFirstStreamW,同一线程只关闭一次.
    unsafe { FindClose(handle)? };
    result
}

pub(super) fn check_plain(path: &Path) -> io::Result<()> {
    // 没有复制标记能力的调用方仍然只接受默认流.
    enumerate(path, false).map(|_| ())
}

fn guard(ops: &Windows, path: &Path, expected: FileStamp) -> io::Result<File> {
    if !base_path(path) || !matches!(expected.kind, ObjectKind::File | ObjectKind::Directory) {
        return Err(unsupported());
    }
    // 不跟随最终重解析点,持有不共享删除权限的文件句柄,避免枚举期间被替换.
    let file = ops.guard_directory(path)?;
    if ops.inspect_open_file(&file)?.stamp != expected {
        return Err(changed());
    }
    Ok(file)
}

fn verify_handle(ops: &Windows, stream: &File, expected: FileStamp, len: usize) -> io::Result<()> {
    let stamp = ops.inspect_open_file(stream)?.stamp;
    if stamp.id != expected.id || stamp.kind != ObjectKind::File || stamp.bytes != len as u64 {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn read(ops: &Windows, path: &Path, expected: FileStamp) -> io::Result<Option<Vec<u8>>> {
    let file = guard(ops, path, expected)?;
    let len = enumerate(path, expected.kind == ObjectKind::File)?;
    let data = if let Some(len) = len {
        let mut stream = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(zone_path(path))?;
        verify_handle(ops, &stream, expected, len)?;
        let mut data = vec![0; len];
        stream.read_exact(&mut data)?;
        if stream.read(&mut [0])? != 0 {
            return Err(changed());
        }
        Some(data)
    } else {
        None
    };
    if ops.inspect_open_file(&file)?.stamp != expected || ops.inspect(path)?.stamp != expected {
        return Err(changed());
    }
    Ok(data)
}

pub(super) fn write(
    ops: &Windows,
    path: &Path,
    expected: FileStamp,
    data: &[u8],
) -> io::Result<()> {
    bounded(data.len())?;
    if expected.kind != ObjectKind::File {
        return Err(unsupported());
    }
    let file = guard(ops, path, expected)?;
    let mut identity = BY_HANDLE_FILE_INFORMATION::default();
    // 对应本次移动新建的临时文件,不能连带修改硬链接指向的其他目录项.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut identity)? };
    if identity.nNumberOfLinks != 1 {
        return Err(unsupported());
    }
    check_plain(path)?;
    let mut stream = File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(zone_path(path))?;
    verify_handle(ops, &stream, expected, 0)?;
    stream.write_all(data)?;
    stream.sync_all()?;
    verify_handle(ops, &stream, expected, data.len())?;
    drop(stream);
    // 写入标记会改变时间戳,只检查文件身份和主流大小;调用方随后恢复时间并读回.
    let now = ops.inspect(path)?.stamp;
    if now.id != expected.id || now.kind != expected.kind || now.bytes != expected.bytes {
        return Err(changed());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn stamp(path: &Path) -> FileStamp {
        Windows.inspect(path).unwrap().stamp
    }

    #[test]
    fn move_preserves_binary_zone_without_touching_primary_stream() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("中文 下载.PDF");
        let target = root.path().join("target.tmp");
        fs::write(&source, b"original").unwrap();
        let mut output = File::create_new(&target).unwrap();
        output.write_all(b"copy").unwrap();
        assert_eq!(Windows.move_zone(&source, stamp(&source)).unwrap(), None);
        let data = b"[ZoneTransfer]\r\nZoneId=3\r\n\x00\xff";
        let mut stream = source.as_os_str().to_owned();
        stream.push(":zOnE.iDENtifier");
        fs::write(stream, data).unwrap();
        assert!(Windows.check_move_attributes(&source).is_err());
        let bytes = Windows.move_zone(&source, stamp(&source)).unwrap().unwrap();
        assert_eq!(bytes, data);
        let current = Windows.inspect_open_file(&output).unwrap().stamp;
        Windows.write_move_zone(&target, current, &bytes).unwrap();
        drop(output);
        assert!(
            Windows
                .write_move_zone(&target, stamp(&target), b"new")
                .is_err()
        );
        assert_eq!(
            Windows
                .move_zone(&target, stamp(&target))
                .unwrap()
                .as_deref(),
            Some(data.as_slice())
        );
        assert_eq!(fs::read(&source).unwrap(), b"original");
        assert_eq!(fs::read(&target).unwrap(), b"copy");
    }

    #[test]
    fn no_implicit_overwrite_on_replaced_linked_or_aliased_target() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("target.tmp");
        let other = root.path().join("other");
        fs::write(&path, b"unchanged").unwrap();
        fs::write(&other, b"unchanged").unwrap();
        let stale = stamp(&other);
        assert!(Windows.move_zone(&path, stale).is_err());
        assert!(Windows.write_move_zone(&path, stale, b"other").is_err());
        assert!(
            Windows
                .write_move_zone(&zone_path(&path), stamp(&path), b"alias")
                .is_err()
        );
        fs::hard_link(&path, root.path().join("linked")).unwrap();
        assert!(
            Windows
                .write_move_zone(&path, stamp(&path), b"linked")
                .is_err()
        );
        assert_eq!(Windows.move_zone(&path, stamp(&path)).unwrap(), None);
        assert_eq!(fs::read(&path).unwrap(), b"unchanged");
        let link = root.path().join("symlink");
        if symlink_file(&other, &link).is_ok() {
            assert!(Windows.move_zone(&link, stamp(&other)).is_err());
            assert!(
                Windows
                    .write_move_zone(&link, stamp(&other), b"link")
                    .is_err()
            );
            assert_eq!(Windows.move_zone(&other, stamp(&other)).unwrap(), None);
        }
    }

    #[test]
    fn unknown_stream_and_directory_marker_are_never_dropped() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("folder");
        fs::create_dir(&directory).unwrap();
        assert_eq!(
            Windows.move_zone(&directory, stamp(&directory)).unwrap(),
            None
        );
        assert!(
            Windows
                .write_move_zone(&directory, stamp(&directory), b"")
                .is_err()
        );
        fs::write(zone_path(&directory), b"directory").unwrap();
        assert!(Windows.move_zone(&directory, stamp(&directory)).is_err());
        let path = root.path().join("with-extra");
        fs::write(&path, b"main").unwrap();
        fs::write(zone_path(&path), b"zone").unwrap();
        let extra = root.path().join("with-extra:other");
        fs::write(&extra, b"extra").unwrap();
        let reason = Windows.move_zone(&path, stamp(&path)).unwrap_err();
        assert_eq!(reason.kind(), io::ErrorKind::Unsupported);
        assert_eq!(reason.to_string(), unsupported().to_string());
        assert!(Windows.check_move_attributes(&path).is_err());
        assert_eq!(fs::read(&extra).unwrap(), b"extra");
        assert_eq!(fs::read(zone_path(&path)).unwrap(), b"zone");
    }

    #[test]
    fn empty_zone_is_distinct_from_absence_and_limits_are_inclusive() {
        let root = tempfile::tempdir().unwrap();
        for size in [0, LIMIT] {
            let path = root.path().join(size.to_string());
            fs::write(&path, []).unwrap();
            let path = fs::canonicalize(path).unwrap();
            let data = vec![7; size];
            Windows.write_move_zone(&path, stamp(&path), &data).unwrap();
            assert_eq!(Windows.move_zone(&path, stamp(&path)).unwrap(), Some(data));
        }
        let over = root.path().join("over");
        fs::write(&over, []).unwrap();
        let bytes = vec![42; LIMIT + 1];
        assert!(
            Windows
                .write_move_zone(&over, stamp(&over), &bytes)
                .is_err()
        );
        assert_eq!(Windows.move_zone(&over, stamp(&over)).unwrap(), None);
        fs::write(zone_path(&over), &bytes).unwrap();
        assert!(Windows.move_zone(&over, stamp(&over)).is_err());
        assert_eq!(fs::read(zone_path(&over)).unwrap(), bytes);
    }

    #[test]
    fn basename_and_stream_names_are_checked_before_use() {
        for path in [
            r"C:\a\b",
            r"\\?\C:\folder\file",
            r"\\server\share\file",
            r"\\?\UNC\server\share\file",
        ] {
            assert!(base_path(Path::new(path)), "{path}");
        }
        for path in [
            r"file",
            r"C:relative",
            r"C:\",
            r"C:\folder\",
            r"C:\a\b:Zone.Identifier",
            r"C:\foo:ads\file",
            r"C:\a\..\b",
            r"\\.\pipe\x",
            r"\\s\IPC$\x",
            r"\\?\UNC\s\sh:are\x",
            "C:\\a\0b",
        ] {
            assert!(!base_path(Path::new(path)), "{path}");
        }
        let mut entry = WIN32_FIND_STREAM_DATA::default();
        for (slot, u) in entry
            .cStreamName
            .iter_mut()
            .zip(":Zone.Identifier:$data".encode_utf16())
        {
            *slot = u;
        }
        let mut seen = None;
        classify(&entry, &mut seen, true).unwrap();
        assert_eq!(seen, Some(0));
        assert!(classify(&entry, &mut seen, true).is_err());
        entry.StreamSize = -1;
        assert!(classify(&entry, &mut None, true).is_err());
    }
}
