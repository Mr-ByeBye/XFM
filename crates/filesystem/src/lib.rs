pub mod compare;
pub mod duplicates;
pub mod inspect;
pub mod zip_edit;
mod zip_format;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use xfm_core::{Directory, Entry, Kind};
use xfm_platform::Platform;

pub mod access;
pub mod address;
pub mod app_lock;
#[cfg(windows)]
mod directory_windows;
mod startup_read;
pub use startup_read::StartupRead;
pub mod folder_size;
pub mod git_status;
mod operations;
pub mod preview;
#[cfg(target_os = "macos")]
pub mod promises;
pub mod search;
mod session_store;
mod task_queue;
pub mod update;
#[cfg(windows)]
pub mod virtual_file;
mod watcher;
pub use operations::*;
pub use session_store::*;
pub use task_queue::*;
pub use watcher::*;
pub mod network;
pub mod remote;

const PREVIEW_LIMIT: usize = 512;

// 普通目录和搜索使用同一份枚举元数据, 表格绘制时不再读盘
fn entry_details(meta: &fs::Metadata, hidden: bool) -> xfm_core::EntryDetails {
    let attributes = xfm_core::Attributes {
        readonly: meta.permissions().readonly(),
        directory: meta.is_dir(),
        link: meta.is_symlink(),
        hidden,
        ..Default::default()
    };
    #[cfg(windows)]
    let attributes = {
        let mut attributes = attributes;
        use std::os::windows::fs::MetadataExt;
        let flags = meta.file_attributes();
        attributes.system = flags & 0x4 != 0;
        attributes.archive = flags & 0x20 != 0;
        attributes.link |= flags & 0x400 != 0;
        attributes.compressed = flags & 0x800 != 0;
        attributes.offline = flags & 0x1000 != 0;
        attributes.encrypted = flags & 0x4000 != 0;
        attributes
    };
    #[cfg(target_os = "macos")]
    let attributes = {
        use std::os::macos::fs::MetadataExt;
        xfm_core::Attributes {
            offline: meta.st_flags() & 0x4000_0000 != 0,
            ..attributes
        }
    };
    xfm_core::EntryDetails {
        created: meta.created().ok(),
        accessed: meta.accessed().ok(),
        attributes: Some(attributes),
    }
}

pub fn resolve_typed(base: &Path, input: &str) -> io::Result<PathBuf> {
    if input.is_empty() || input.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("请输入有效的目录路径"),
        ));
    }
    let path = Path::new(input);
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && !path.has_root()
    {
        if path.components().count() == 1 && matches!(prefix.kind(), std::path::Prefix::Disk(_)) {
            return Ok(PathBuf::from(format!("{input}\\")));
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("请输入带完整盘符和根分隔符的路径"),
        ));
    }
    Ok(base.join(path))
}

fn blocked(meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // SF_DATALESS, 不递归访问尚未下载的 iCloud 条目
        if meta.st_flags() & 0x4000_0000 != 0 {
            return true;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // 重解析点 (含 junction), 离线占位及访问时需召回的条目
        if meta.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub fn read_directory(
    platform: &dyn Platform,
    path: &Path,
    cancelled: &AtomicBool,
    preview: impl FnMut(&[Entry]),
) -> io::Result<Directory> {
    #[cfg(windows)]
    let mut preview = preview;
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    #[cfg(windows)]
    {
        // 遇到不支持的条目时完整重读, 同一请求只发布一次首批, 不覆盖用户的选择.
        let mut sent = false;
        if platform.use_windows_directory_info(path)
            && let Some(result) = directory_windows::read(path, cancelled, &mut |entries| {
                sent = true;
                preview(entries);
            })
        {
            return Ok(result);
        }
        read_standard(platform, path, cancelled, |entries| {
            if !sent {
                preview(entries);
            }
        })
    }
    #[cfg(not(windows))]
    read_standard(platform, path, cancelled, preview)
}

fn read_standard(
    platform: &dyn Platform,
    path: &Path,
    cancelled: &AtomicBool,
    mut preview: impl FnMut(&[Entry]),
) -> io::Result<Directory> {
    let mut entries = Vec::new();
    let mut skipped = 0;
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    for item in fs::read_dir(path)? {
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let item = match item {
            Ok(item) => item,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };

        let path = item.path();
        let name = item.file_name();
        let metadata = item.metadata().ok();
        let file_type = metadata
            .as_ref()
            .map(fs::Metadata::file_type)
            .or_else(|| item.file_type().ok());
        let symlink = file_type.is_some_and(|file_type| file_type.is_symlink());
        let target_type = if symlink {
            fs::metadata(&path).ok().map(|meta| meta.file_type())
        } else {
            file_type
        };
        let kind = match target_type {
            Some(file_type) if file_type.is_dir() && platform.is_application(&path) => {
                Kind::Application
            }
            Some(file_type) if file_type.is_dir() => Kind::Directory,
            Some(file_type) if file_type.is_file() => Kind::File,
            Some(_) => Kind::Other,
            None => Kind::Unknown,
        };
        let hidden = platform.is_hidden(&path, metadata.as_ref());
        entries.push(Entry {
            hidden,
            details: metadata
                .as_ref()
                .map(|meta| entry_details(meta, hidden))
                .unwrap_or_default(),
            extension: path.extension().map(ToOwned::to_owned),
            size: metadata
                .as_ref()
                .filter(|meta| meta.is_file())
                .map(fs::Metadata::len),
            modified: metadata.as_ref().and_then(|meta| meta.modified().ok()),
            path,
            name,
            kind,
            symlink,
        });
        // 列表先显示一批可浏览条目,扫描完成后再交付统一排序的完整结果.
        if entries.len() == PREVIEW_LIMIT {
            preview(&entries);
        }
    }
    Ok(Directory {
        entries: entries.into(),
        skipped,
    })
}

pub mod columns;
