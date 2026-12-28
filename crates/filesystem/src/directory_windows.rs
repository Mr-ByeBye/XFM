//! Windows 本地目录批量枚举. 与搜索索引隔离, 每次打开目录都重新读取.
//! 文件系统拒绝该信息类或包含重解析点时回到标准枚举, 以保留原链接语义.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    mem::{offset_of, size_of, size_of_val},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, HANDLE},
    Storage::FileSystem::*,
};
use xfm_core::{Attributes, Directory, Entry, EntryDetails, Kind};

const PAGE_BYTES: usize = 64 * 1024;
const NAME: usize = offset_of!(FILE_FULL_DIR_INFO, FileName);

fn timestamp(raw: i64) -> Option<SystemTime> {
    const EPOCH: u64 = 116_444_736_000_000_000;
    let ticks = u64::try_from(raw).ok()?;
    let delta = ticks.abs_diff(EPOCH);
    let span = Duration::new(delta / 10_000_000, (delta % 10_000_000) as u32 * 100);
    if ticks >= EPOCH {
        UNIX_EPOCH.checked_add(span)
    } else {
        UNIX_EPOCH.checked_sub(span)
    }
}

// 返回的两个引用都只借用这一页. 最后一条记录的 offset 为 0.
fn record(page: &[u64]) -> Option<(&FILE_FULL_DIR_INFO, &[u16], usize)> {
    let available = size_of_val(page);
    if available < size_of::<FILE_FULL_DIR_INFO>() {
        return None;
    }
    // SAFETY: 缓冲区按 u64 对齐且至少包含一份完整结构, 结构中只有整数.
    let row = unsafe { &*page.as_ptr().cast::<FILE_FULL_DIR_INFO>() };
    let next = row.NextEntryOffset as usize;
    let bytes = row.FileNameLength as usize;
    let end = NAME.checked_add(bytes)?;
    if bytes == 0
        || !bytes.is_multiple_of(2)
        || end > available
        || next > available
        || (next != 0
            && (!next.is_multiple_of(8)
                || next < end
                || available - next < size_of::<FILE_FULL_DIR_INFO>()))
    {
        return None;
    }
    // SAFETY: FileName 的偶数字节偏移和长度都位于同一份借用页内.
    let name = unsafe {
        std::slice::from_raw_parts(page.as_ptr().byte_add(NAME).cast::<u16>(), bytes / 2)
    };
    if name.iter().any(|c| matches!(c, 0 | 47 | 58 | 92)) {
        return None;
    }
    Some((row, name, next / 8))
}

// record 已排除路径分隔符和冒号. 单个文件名只需找最后一个点,
// 非 Unicode 名称交给 Path 保留原始编码
fn extension(name: &OsStr) -> Option<OsString> {
    let Some(text) = name.to_str() else {
        return Path::new(name).extension().map(ToOwned::to_owned);
    };
    let (stem, suffix) = text.rsplit_once('.')?;
    (!stem.is_empty() && text != "..").then(|| OsString::from(suffix))
}

fn entry(prefix: &OsStr, row: &FILE_FULL_DIR_INFO, wide: &[u16]) -> Option<Entry> {
    let attr = row.FileAttributes;
    if attr & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return None;
    }
    let hidden = attr & FILE_ATTRIBUTE_HIDDEN.0 != 0;
    let directory = attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let name = OsString::from_wide(wide);
    // 已验证单个文件名, 目录前缀只构造一次, 不再对完整路径重复转换 UTF-16.
    let mut full = OsString::with_capacity(prefix.len() + name.len());
    full.push(prefix);
    full.push(&name);
    Some(Entry {
        path: PathBuf::from(full),
        extension: extension(&name),
        name,
        hidden,
        symlink: false,
        kind: if directory {
            Kind::Directory
        } else {
            Kind::File
        },
        size: if directory {
            None
        } else {
            Some(u64::try_from(row.EndOfFile).ok()?)
        },
        modified: Some(timestamp(row.LastWriteTime)?),
        details: EntryDetails {
            created: Some(timestamp(row.CreationTime)?),
            accessed: Some(timestamp(row.LastAccessTime)?),
            attributes: Some(Attributes {
                readonly: attr & FILE_ATTRIBUTE_READONLY.0 != 0,
                hidden,
                directory,
                link: false,
                system: attr & FILE_ATTRIBUTE_SYSTEM.0 != 0,
                archive: attr & FILE_ATTRIBUTE_ARCHIVE.0 != 0,
                compressed: attr & FILE_ATTRIBUTE_COMPRESSED.0 != 0,
                encrypted: attr & FILE_ATTRIBUTE_ENCRYPTED.0 != 0,
                offline: attr & FILE_ATTRIBUTE_OFFLINE.0 != 0,
            }),
        },
    })
}

pub(super) fn read(
    root: &Path,
    cancelled: &AtomicBool,
    preview: &mut impl FnMut(&[Entry]),
) -> Option<Directory> {
    let file = File::options()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(root)
        .ok()?;
    let prefix = root.join("");
    let mut entries = Vec::new();
    let mut page = vec![0u64; PAGE_BYTES / 8];
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        // SAFETY: 同步句柄由当前函数独占, 输出缓冲区整个调用期间可写, 容量以字节计.
        match unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FileFullDirectoryInfo,
                page.as_mut_ptr().cast(),
                PAGE_BYTES as u32,
            )
        } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(_) => return None,
        }
        let mut rest = &page[..];
        loop {
            let (row, name, next) = record(rest)?;
            if name != [46] && name != [46, 46] {
                entries.push(entry(prefix.as_os_str(), row, name)?);
                if entries.len() == super::PREVIEW_LIMIT {
                    preview(&entries);
                    if cancelled.load(Ordering::Relaxed) {
                        return None;
                    }
                }
            }
            if next == 0 {
                break;
            }
            rest = &rest[next..];
        }
    }
    Some(Directory {
        entries: entries.into(),
        skipped: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use xfm_platform::Platform;
    use xfm_platform_windows::Windows;

    #[test]
    fn suffix_matches_path_for_single_components() {
        for name in [
            "plain",
            ".",
            "..",
            ".profile",
            "a.",
            "a..",
            ".a.b",
            "资料.备份.zip",
            "a.中文",
        ] {
            assert_eq!(
                extension(OsStr::new(name)).as_deref(),
                Path::new(name).extension()
            );
        }
        let name = OsString::from_wide(&[97, 46, 0xd800]);
        assert_eq!(extension(&name).as_deref(), Path::new(&name).extension());
    }

    #[test]
    fn paged_and_standard_entries_match_including_directory_and_unicode() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(Windows.use_windows_directory_info(root));
        assert!(!Windows.use_windows_directory_info(Path::new(r"\\host\share")));
        assert!(!Windows.use_windows_directory_info(Path::new("relative")));
        let cancel = AtomicBool::new(false);
        fs::create_dir(root.join("子目录.ext")).unwrap();
        for i in 0..600 {
            fs::write(root.join(format!("多页 {i} 📁.txt")), b"abcd").unwrap();
        }
        fs::write(root.join(".hidden"), b"").unwrap();
        for path in [root.to_path_buf(), root.join("")] {
            let mut first = Vec::new();
            let result = read(&path, &cancel, &mut |p| first.push(p.len())).unwrap();
            assert_eq!(first, [super::super::PREVIEW_LIMIT]);
            let standard = super::super::read_standard(&Windows, &path, &cancel, |_| {}).unwrap();
            assert_eq!(result.entries.len(), 602);
            assert_eq!(result.entries.len(), standard.entries.len());
            for (x, y) in result.entries.iter().zip(standard.entries.iter()) {
                assert_eq!(x.path.as_os_str(), y.path.as_os_str());
                assert_eq!(x.name, y.name);
                assert_eq!(x.extension, y.extension);
                assert_eq!(x.kind, y.kind);
                assert_eq!(x.size, y.size);
                assert_eq!(x.modified, y.modified);
                assert_eq!(x.hidden, y.hidden);
                assert_eq!(x.symlink, y.symlink);
                assert_eq!(x.details, y.details);
            }
        }
        let result = super::super::read_directory(&Windows, root, &cancel, |_| {
            cancel.store(true, Ordering::Relaxed)
        });
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    }

    #[test]
    fn invalid_records_cannot_escape_a_page_or_parent() {
        fn page(name: &[u16], length: u32, next: u32) -> [u64; 20] {
            let mut bytes = [0u8; 160];
            bytes[..4].copy_from_slice(&next.to_le_bytes());
            let n = offset_of!(FILE_FULL_DIR_INFO, FileNameLength);
            bytes[n..n + 4].copy_from_slice(&length.to_le_bytes());
            for (unit, place) in name.iter().zip(bytes[NAME..].as_chunks_mut::<2>().0) {
                place.copy_from_slice(&unit.to_le_bytes());
            }
            std::array::from_fn(|i| u64::from_le_bytes(bytes[i * 8..][..8].try_into().unwrap()))
        }
        assert!(record(&[]).is_none());
        assert!(record(&page(&[97], 2, 72)).is_some());
        for bad in [
            page(&[97], 0, 0),
            page(&[97], 1, 0),
            page(&[97], 1024, 0),
            page(&[97], 2, 64),
            page(&[97], 2, 73),
            page(&[97], 2, 160),
            page(&[97], 2, u32::MAX),
            page(&[0], 2, 0),
            page(&[47], 2, 0),
            page(&[92], 2, 0),
            page(&[58], 2, 0),
        ] {
            assert!(record(&bad).is_none());
        }
        assert!(
            entry(
                OsStr::new("dir"),
                &FILE_FULL_DIR_INFO {
                    FileAttributes: FILE_ATTRIBUTE_REPARSE_POINT.0,
                    ..Default::default()
                },
                &[97]
            )
            .is_none()
        );
        assert_eq!(
            timestamp(116_444_735_999_999_999),
            UNIX_EPOCH.checked_sub(Duration::from_nanos(100))
        );
        assert_eq!(timestamp(-1), None);
    }
}
