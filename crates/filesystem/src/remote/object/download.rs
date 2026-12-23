//! 远端键不参与本地路径解析. 先逐段校验, 永远不把修正后的名称发回服务端.
use super::*;
use std::borrow::Cow;

pub(super) fn valid_source(name: &str) -> bool {
    component(name)
        && !matches!(name.trim_end_matches(' '), "." | "..")
        && !(name.len() == 2 && name.as_bytes()[0].is_ascii_alphabetic() && name.ends_with(':'))
}

pub(super) fn requires_mapping(name: &str) -> bool {
    crate::validate_component(name.as_ref()).is_err()
        || if cfg!(windows) {
            name.encode_utf16().count() > 255
        } else {
            name.len() > 255
        }
}

pub(super) fn local_name(name: &str) -> io::Result<Cow<'_, str>> {
    if !valid_source(name) {
        return Err(input());
    }
    if !requires_mapping(name) {
        return Ok(Cow::Borrowed(name));
    }
    // 保留普通扩展名, 加入原名的短摘要, 仍通过预检和不覆盖提交来防止重名.
    let (stem, ext) = name
        .rsplit_once('.')
        .filter(|(base, ext)| {
            !base.is_empty()
                && (1..=24).contains(&ext.len())
                && ext.bytes().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or((name, ""));
    let mut result = String::from("_");
    for c in stem.chars() {
        if result.len() + c.len_utf8() > 200 {
            break;
        }
        result.push(if "<>:\"\\|?*".contains(c) { '_' } else { c });
    }
    result.push('~');
    result.push_str(&hex(&Sha256::digest(name.as_bytes())[..6]));
    if !ext.is_empty() {
        result.push('.');
        result.push_str(ext);
    }
    crate::validate_component(result.as_ref())?;
    Ok(Cow::Owned(result))
}

pub(super) fn relative(raw: &str) -> io::Result<Option<String>> {
    let key = raw.strip_suffix('/').unwrap_or(raw);
    if raw.len() > 1024 || !key.split('/').all(valid_source) {
        return Err(input());
    }
    if !key.split('/').any(requires_mapping) {
        return Ok(None);
    }
    let mut target = String::new();
    for part in key.split('/') {
        if !target.is_empty() {
            target.push('/');
        }
        target.push_str(&local_name(part)?);
    }
    if raw.ends_with('/') {
        target.push('/');
    }
    Ok(Some(target))
}

#[cfg(windows)]
pub(super) fn named_streams(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::GetVolumeInformationByHandleW};
    const FILE_NAMED_STREAMS: u32 = 0x00040000;
    let mut flags = 0u32;
    // SAFETY: 文件或目录句柄由调用者持有, 输出缓冲在同步调用结束前有效.
    unsafe {
        GetVolumeInformationByHandleW(
            HANDLE(file.as_raw_handle()),
            None,
            None,
            None,
            Some(&mut flags),
            None,
        )?;
    }
    Ok(flags & FILE_NAMED_STREAMS != 0)
}

#[cfg(windows)]
pub(super) fn mark(tmp: &tempfile::NamedTempFile, for_open: bool) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut details = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: 同步查询借用文件句柄, details 由本函数持有.
        unsafe {
            GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut details)?;
        }
        Ok((
            details.dwVolumeSerialNumber,
            details.nFileIndexHigh,
            details.nFileIndexLow,
        ))
    }
    if !named_streams(tmp.as_file())? {
        // FAT / exFAT 无命名流. 普通下载由确认界面提示, 将要交给外部程序的缓存不放行.
        return if for_open {
            Err(io::ErrorKind::Unsupported.into())
        } else {
            Ok(())
        };
    }
    let guard = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(tmp.path())?;
    if crate::blocked(&guard.metadata()?) || identity(&guard)? != identity(tmp.as_file())? {
        return Err(invalid());
    }
    let mut path = tmp.path().as_os_str().to_owned();
    path.push(":Zone.Identifier");
    let mut zone = OpenOptions::new()
        .create_new(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    zone.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
    zone.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_sources_never_become_relative_targets() {
        for key in [
            "", "/", ".", "..", "../a", "x/./b", "x/.. /b", r"x\..\y", "/escape", "a//b", "C:/b",
            "x/\0",
        ] {
            assert!(relative(key).is_err(), "{key:?}");
        }
        assert_eq!(relative("普通 名称/abc.txt").unwrap(), None);
        let long = "蓝".repeat(300) + ".png";
        let mapped = local_name(&long).unwrap();
        assert!(mapped.len() <= 255 && mapped.ends_with(".png"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_are_stable_and_not_devices_or_ads() {
        for key in [
            "CON",
            "nul.txt",
            "com².txt",
            "ab:Zone.Identifier",
            "a?b",
            "a*b",
            "x. ",
            "x|y",
        ] {
            let name = local_name(key).unwrap();
            assert_ne!(name, key);
            assert_eq!(local_name(key).unwrap(), name);
            assert_eq!(local_name(&name).unwrap(), name);
            assert!(!name.contains(':'));
            crate::validate_component(name.as_ref().as_ref()).unwrap();
        }
        assert_ne!(local_name("a?b").unwrap(), local_name("a*b").unwrap());
        assert!(relative("NUL/").unwrap().unwrap().ends_with('/'));
    }

    #[cfg(windows)]
    #[test]
    fn ordinary_download_mark_survives_publication_without_overwriting_an_existing_stream() {
        let dir = tempfile::tempdir().unwrap();
        let mut tmp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        tmp.write_all(b"temporary test").unwrap();
        mark(&tmp, false).unwrap();
        if !named_streams(tmp.as_file()).unwrap() {
            assert!(mark(&tmp, true).is_err());
            return;
        }
        assert!(mark(&tmp, false).is_err());
        let dest = dir.path().join("test.bin");
        tmp.persist_noclobber(&dest).unwrap();
        let mut stream = dest.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        assert_eq!(
            std::fs::read(stream).unwrap(),
            b"[ZoneTransfer]\r\nZoneId=3\r\n"
        );
        assert_eq!(std::fs::read(dest).unwrap(), b"temporary test");
    }
}
