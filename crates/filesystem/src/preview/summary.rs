use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path},
};
use xfm_core::{Entry, Kind, compare_names_naturally};
use xfm_platform::{FileId, ObjectKind, Platform, PreviewAccess};

pub enum Summary {
    Folder {
        id: FileId,
        items: Vec<Entry>,
        more: bool,
        hidden: bool,
    },
    Executable {
        architecture: Option<&'static str>,
        bytes: u64,
    },
    Status(&'static str),
}

// 子目录展开前从预览根目录起锁住已展示的祖先, 避免展开已被替换的树
pub fn child_summary(
    platform: &dyn Platform,
    ancestors: &[(std::path::PathBuf, FileId)],
    entry: &Entry,
    show_hidden: bool,
    cancel: impl Fn() -> bool,
) -> io::Result<Summary> {
    let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    let mut guards = Vec::new();
    let mut parent = entry.path.parent();
    for (path, _) in ancestors.iter().rev() {
        if parent != Some(path.as_path()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        parent = path.parent();
    }
    if ancestors.is_empty() || entry.kind != Kind::Directory {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (path, id) in ancestors {
        if cancel() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if platform.preview_summary_access(path) != PreviewAccess::Local {
            return Ok(Summary::Status(xfm_core::tr("上级目录不可用")));
        }
        let handle = ops.guard_directory(path)?;
        let stamp = ops.inspect_open_file(&handle)?.stamp;
        if stamp.kind != ObjectKind::Directory
            || stamp.id != *id
            || !platform.preview_attributes_allowed(stamp.attributes)
        {
            return Ok(Summary::Status(xfm_core::tr("上级目录已变化, 请重新预览")));
        }
        guards.push(handle);
    }
    summary(platform, entry, None, show_hidden, cancel)
}

pub fn summary(
    platform: &dyn Platform,
    entry: &Entry,
    expected: Option<FileId>,
    show_hidden: bool,
    cancel: impl Fn() -> bool,
) -> io::Result<Summary> {
    let path = &entry.path;
    if cancel() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if entry.symlink || entry.details.attributes.is_some_and(|a| a.link) {
        return Ok(Summary::Status(xfm_core::tr("链接, 未访问目标")));
    }
    // 在任何元数据查询之前排除设备名, 备用数据流和相对路径
    if !path.is_absolute()
        || path.components().any(|part| match part {
            Component::Normal(name) => crate::validate_component(name).is_err(),
            Component::CurDir | Component::ParentDir => true,
            _ => false,
        })
    {
        return Ok(Summary::Status(xfm_core::tr("此路径不支持预览")));
    }
    match platform.preview_summary_access(path) {
        PreviewAccess::Network => {
            return Ok(Summary::Status(xfm_core::tr("网络位置, 仅显示已有属性")));
        }
        PreviewAccess::Link => return Ok(Summary::Status(xfm_core::tr("链接, 未访问目标"))),
        PreviewAccess::Placeholder => {
            return Ok(Summary::Status(xfm_core::tr("离线项目, 未下载内容")));
        }
        PreviewAccess::Unavailable => {
            return Ok(Summary::Status(xfm_core::tr("位置不可用或无权访问")));
        }
        PreviewAccess::Local => {}
    }
    let ops = platform.file_ops().ok_or(io::ErrorKind::Unsupported)?;
    let (mut file, kind) = match entry.kind {
        Kind::Directory => (ops.guard_directory(path)?, ObjectKind::Directory),
        Kind::File => (ops.open_source(path)?, ObjectKind::File),
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    let stamp = ops.inspect_open_file(&file)?.stamp;
    if stamp.kind != kind
        || !platform.preview_attributes_allowed(stamp.attributes)
        || expected.is_some_and(|id| id != stamp.id)
    {
        return Ok(Summary::Status(xfm_core::tr("来源已变化, 请重新核对")));
    }
    if cancel() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let result = if kind == ObjectKind::Directory {
        folder(platform, path, stamp.id, show_hidden, cancel)?
    } else {
        Summary::Executable {
            architecture: architecture(&mut file, stamp.bytes)?,
            bytes: stamp.bytes,
        }
    };
    if ops.inspect_open_file(&file)?.stamp != stamp {
        return Ok(Summary::Status(xfm_core::tr(
            "读取期间内容发生变化, 请重试",
        )));
    }
    Ok(result)
}

fn folder(
    platform: &dyn Platform,
    path: &Path,
    id: FileId,
    show_hidden: bool,
    cancel: impl Fn() -> bool,
) -> io::Result<Summary> {
    // 只查看首批枚举结果. 隐藏文件也计入上限, 不跟随子项链接
    const LIMIT: usize = 32;
    let mut items = Vec::new();
    let mut more = false;
    let mut hidden = false;
    for (index, item) in fs::read_dir(path)?.enumerate() {
        if cancel() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let item = item?;
        if index == LIMIT {
            more = true;
            break;
        }
        let path = item.path();
        let meta = item.metadata()?;
        let is_hidden = platform.is_hidden(&path, Some(&meta));
        if !show_hidden && is_hidden {
            hidden = true;
            continue;
        }
        items.push(Entry {
            name: item.file_name(),
            extension: path.extension().map(ToOwned::to_owned),
            kind: if meta.is_dir() {
                Kind::Directory
            } else {
                Kind::File
            },
            size: meta.is_file().then_some(meta.len()),
            modified: meta.modified().ok(),
            symlink: meta.is_symlink(),
            details: crate::entry_details(&meta, is_hidden),
            hidden: is_hidden,
            path,
        });
    }
    items.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| compare_names_naturally(&a.name, &b.name))
    });
    Ok(Summary::Folder {
        id,
        items,
        more,
        hidden,
    })
}

// 只读取 DOS 头和 PE 头的固定字段, 不映射程序, 不读取资源或代码段
fn architecture(file: &mut fs::File, bytes: u64) -> io::Result<Option<&'static str>> {
    let mut dos = [0; 64];
    if bytes < dos.len() as u64 {
        return Ok(None);
    }
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    let mut pe = [0; 26];
    if &dos[..2] != b"MZ" || !(64..=65536).contains(&offset) || offset + pe.len() as u64 > bytes {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut pe)?;
    let optional_size = u16::from_le_bytes([pe[20], pe[21]]);
    if &pe[..4] != b"PE\0\0" || optional_size < 2 || offset + 24 + u64::from(optional_size) > bytes
    {
        return Ok(None);
    }
    let machine = u16::from_le_bytes([pe[4], pe[5]]);
    let magic = u16::from_le_bytes([pe[24], pe[25]]);
    Ok(match (machine, magic) {
        (0x014c, 0x10b) => Some("x86"),
        (0x01c4, 0x10b) => Some("ARM"),
        (0x8664, 0x20b) => Some("x64"),
        (0xaa64, 0x20b) => Some("ARM64"),
        (0xa641, 0x20b) => Some("ARM64EC"),
        _ => None,
    })
}
