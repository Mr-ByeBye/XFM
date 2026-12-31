//! 图片目录只列出当前层. 列表是快照, 每次借出文件前重新核对来源,
//! 不在预览期间一直占用目录和文件句柄.
use std::{
    fs::{self, File},
    path::{Component, Path, PathBuf},
};
use xfm_core::{Entry, Kind, compare_names_naturally};
use xfm_platform::{FileId, FileStamp, ObjectKind, Platform, PreviewAccess};

#[cfg(all(test, windows))]
mod tests;

const MAX_VISITED: usize = 200_000;
const MAX_IMAGES: usize = 50_000;
// 长路径重复保存在每个 Entry 中, 只限制数量不足以约束占用.
const MAX_NAMES: usize = 32 * 1024 * 1024;
const CANCELLED: &str = "预览任务已中断, 请重新预览";
const CHANGED: &str = "来源已变化, 请重新核对";
const INVALID: &str = "此路径不支持预览";
const DENIED: &str = "无法读取预览, 请检查来源和读取权限";
const REMOTE: &str = "网络位置不可用或无权访问";

pub struct Album {
    pub id: FileId,
    pub remote: bool,
    pub solid_state: bool,
    pub images: std::sync::Arc<[Entry]>,
    pub truncated: bool,
    directory: PathBuf,
    show_hidden: bool,
}

/// 检查完整文件或目录路径. 共享路径仅在获准后才逐级尝试读取元数据.
pub fn check_root(
    platform: &dyn Platform,
    path: &Path,
    allow_network: bool,
    cancel: &impl Fn() -> bool,
) -> Result<PreviewAccess, &'static str> {
    if cancel() {
        return Err(CANCELLED);
    }
    let scope = platform.preview_summary_access(path);
    match scope {
        PreviewAccess::Network if !allow_network => return Err("网络位置, 仅显示已有属性"),
        PreviewAccess::Network => {
            // 摘要检查对远端只分类. 获准后才访问元数据, 从上到下排除父级重解析点.
            let mut current = PathBuf::new();
            for part in path.components() {
                current.push(part);
                if !matches!(part, Component::Normal(_)) {
                    continue;
                }
                if cancel() {
                    return Err(CANCELLED);
                }
                let part_access = platform.preview_access(&current);
                #[cfg(target_os = "macos")]
                if current != path && part_access == PreviewAccess::Local {
                    continue;
                }
                if part_access != scope {
                    return Err(REMOTE);
                }
            }
        }
        PreviewAccess::Link => return Err("链接, 未访问目标"),
        PreviewAccess::Placeholder => return Err("离线项目, 未下载内容"),
        PreviewAccess::Unavailable => return Err("位置不可用或无权访问"),
        PreviewAccess::Local => {}
    }
    Ok(scope)
}

fn valid_directory(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|part| match part {
            Component::Normal(name) => crate::validate_component(name).is_ok(),
            Component::CurDir | Component::ParentDir => false,
            _ => true,
        })
}
pub fn scan(
    platform: &dyn Platform,
    folder: &Entry,
    expected: Option<FileId>,
    show_hidden: bool,
    allow_network: bool,
    cancel: impl Fn() -> bool,
    accept: impl Fn(&Entry) -> bool,
) -> Result<Album, &'static str> {
    scan_inner(
        platform,
        folder,
        expected,
        (show_hidden, allow_network),
        cancel,
        accept,
        Scan::All,
    )
}

/// 仅为可见的本地文件夹选取少量候选. 不递归, 不读取隐藏或未下载的内容.
pub fn covers(
    platform: &dyn Platform,
    path: &Path,
    accept: impl Fn(&Entry) -> bool,
) -> Option<Album> {
    let entry = Entry {
        path: path.into(),
        label: xfm_core::EntryLabel::custom(path.file_name()?.to_owned(), None),
        kind: Kind::Directory,
        symlink: false,
        hidden: false,
        size: None,
        modified: None,
        details: Default::default(),
    };
    scan_inner(
        platform,
        &entry,
        None,
        (false, false),
        || false,
        accept,
        Scan::Covers,
    )
    .ok()
}
enum Scan<'a> {
    All,
    Covers,
    First(&'a dyn Fn(&Path) -> bool),
}

/// 仅探测本地目录的一个媒体项, 隐藏, 链接和目录身份检查仍然生效
pub fn first_media(
    platform: &dyn Platform,
    folder: &Entry,
    expected: FileId,
    show_hidden: bool,
    cancel: impl Fn() -> bool,
    candidate: impl Fn(&Path) -> bool,
) -> Result<Album, &'static str> {
    scan_inner(
        platform,
        folder,
        Some(expected),
        (show_hidden, false),
        cancel,
        |_| true,
        Scan::First(&candidate),
    )
}

fn scan_inner(
    platform: &dyn Platform,
    folder: &Entry,
    expected: Option<FileId>,
    (show_hidden, allow_network): (bool, bool),
    cancel: impl Fn() -> bool,
    accept: impl Fn(&Entry) -> bool,
    mode: Scan<'_>,
) -> Result<Album, &'static str> {
    let covers = matches!(mode, Scan::Covers);
    let path = &folder.path;
    if folder.kind != Kind::Directory || !valid_directory(path) {
        return Err(INVALID);
    }
    if folder.symlink || folder.details.attributes().is_some_and(|a| a.link) {
        return Err("链接, 未访问目标");
    }
    if folder.details.attributes().is_some_and(|a| a.offline) {
        return Err("离线项目, 未下载内容");
    }
    let remote = check_root(platform, path, allow_network, &cancel)? == PreviewAccess::Network;
    if cancel() {
        return Err(CANCELLED);
    }
    let failure = if remote { REMOTE } else { DENIED };
    let ops = platform.file_ops().ok_or(failure)?;
    let guard = ops.guard_directory(path).map_err(|_| failure)?;
    let stamp = ops.inspect_open_file(&guard).map_err(|_| failure)?.stamp;
    if stamp.kind != ObjectKind::Directory
        || !platform.preview_attributes_allowed(stamp.attributes)
        || expected.is_some_and(|id| id != stamp.id)
    {
        return Err(CHANGED);
    }
    let mut images = Vec::new();
    let mut retained = 0;
    let mut truncated = false;
    if cancel() {
        return Err(CANCELLED);
    }
    for (i, item) in fs::read_dir(path).map_err(|_| failure)?.enumerate() {
        if cancel() {
            return Err(CANCELLED);
        }
        if i >= MAX_VISITED || (covers && (i >= 128 || images.len() >= 8)) {
            truncated = true;
            break;
        }
        let item = item.map_err(|_| failure)?;
        let name = item.file_name();
        if crate::validate_component(&name).is_err() {
            continue;
        }
        if let Scan::First(candidate) = mode
            && !candidate(Path::new(&name))
        {
            continue;
        }
        let path = item.path();
        // Windows 的 DirEntry 自带枚举时的元数据, 不为每张照片查询文件句柄.
        let Ok(meta) = item.metadata() else {
            truncated = true;
            continue;
        };
        if !meta.is_file()
            || meta.is_symlink()
            || !platform.preview_attributes_allowed({
                #[cfg(windows)]
                {
                    std::os::windows::fs::MetadataExt::file_attributes(&meta)
                }
                #[cfg(unix)]
                {
                    std::os::unix::fs::MetadataExt::mode(&meta)
                }
            })
        {
            continue;
        }
        let hidden = platform.is_hidden(&path, Some(&meta));
        if hidden && !show_hidden {
            continue;
        }
        let entry = Entry {
            label: Default::default(),
            path,
            kind: Kind::File,
            symlink: false,
            hidden,
            size: Some(meta.len()),
            modified: meta.modified().ok(),
            details: crate::entry_details(&meta, hidden),
        };
        if !accept(&entry) {
            continue;
        }
        retained += entry.path.capacity();
        if retained > MAX_NAMES || images.len() == MAX_IMAGES {
            truncated = true;
            break;
        }
        images.push(entry);
        if matches!(mode, Scan::First(_)) {
            truncated = true;
            break;
        }
    }
    if cancel() {
        return Err(CANCELLED);
    }
    if ops.inspect(path).map_err(|_| failure)?.stamp.id != stamp.id {
        return Err(CHANGED);
    }
    drop(guard);
    images.sort_unstable_by(|a, b| {
        compare_names_naturally(a.name(), b.name()).then_with(|| a.name().cmp(b.name()))
    });
    if cancel() {
        return Err(CANCELLED);
    }
    Ok(Album {
        id: stamp.id,
        remote,
        solid_state: matches!(mode, Scan::All)
            && !remote
            && platform.search_storage(path).rotational == Some(false),
        images: images.into(),
        truncated,
        directory: path.clone(),
        show_hidden,
    })
}

impl Album {
    /// 主视图复用已枚举的直接子项. 每次打开仍由 read_child 核对目录身份和文件版本
    pub fn from_listing(
        platform: &dyn Platform,
        directory: &Path,
        images: std::sync::Arc<[Entry]>,
        show_hidden: bool,
        allow_network: bool,
        cancel: impl Fn() -> bool,
    ) -> Result<Self, &'static str> {
        if !valid_directory(directory) {
            return Err(INVALID);
        }
        let remote =
            check_root(platform, directory, allow_network, &cancel)? == PreviewAccess::Network;
        if cancel() {
            return Err(CANCELLED);
        }
        let ops = platform.file_ops().ok_or(DENIED)?;
        let guard = ops.guard_directory(directory).map_err(|_| DENIED)?;
        let stamp = ops.inspect_open_file(&guard).map_err(|_| DENIED)?.stamp;
        if stamp.kind != ObjectKind::Directory
            || !platform.preview_attributes_allowed(stamp.attributes)
        {
            return Err(DENIED);
        }
        Ok(Self {
            id: stamp.id,
            remote,
            solid_state: !remote && platform.search_storage(directory).rotational == Some(false),
            images,
            truncated: false,
            directory: directory.to_owned(),
            show_hidden,
        })
    }

    pub fn virtual_images(id: FileId, images: Vec<Entry>, truncated: bool) -> Self {
        Self {
            id,
            images: images.into(),
            truncated,
            remote: false,
            solid_state: false,
            directory: PathBuf::new(),
            show_hidden: false,
        }
    }
    /// 校验和解码共用一个以 OPEN_REPARSE_POINT 打开的句柄. 列表后被替换,变大,
    /// 隐藏,脱机或变成链接的文件均不会直接交给解码器.
    pub fn read_child<T>(
        &self,
        platform: &dyn Platform,
        index: usize,
        limit: u64,
        cancel: impl Fn() -> bool,
        read: impl FnOnce(&mut File, FileStamp) -> Option<T>,
    ) -> Option<T> {
        let item = self.images.get(index)?;
        if item.kind != Kind::File
            || item.symlink
            || item.path.parent() != Some(&self.directory)
            || item.path.file_name() != Some(item.name())
            || crate::validate_component(item.name()).is_err()
            || item.size? > limit
        {
            return None;
        }
        let scope = check_root(platform, &self.directory, self.remote, &cancel).ok()?;
        if (scope == PreviewAccess::Network) != self.remote || cancel() {
            return None;
        }
        let ops = platform.file_ops()?;
        let guard = ops.guard_directory(&self.directory).ok()?;
        let parent = ops.inspect_open_file(&guard).ok()?.stamp;
        if parent.kind != ObjectKind::Directory
            || parent.id != self.id
            || !platform.preview_attributes_allowed(parent.attributes)
            || cancel()
            || platform.preview_access(&item.path) != scope
        {
            return None;
        }
        let mut file = ops.open_source(&item.path).ok()?;
        let actual = ops.inspect_open_file(&file).ok()?;
        let stamp = actual.stamp;
        if stamp.kind != ObjectKind::File
            || stamp.bytes > limit
            || item.size != Some(stamp.bytes)
            || stamp.modified != item.modified
            || actual.metadata.created().ok() != item.details.created
            || !platform.preview_attributes_allowed(stamp.attributes)
            || (!self.show_hidden && platform.is_hidden(&item.path, Some(&actual.metadata)))
            || cancel()
        {
            return None;
        }
        let result = read(&mut file, stamp)?;
        if cancel()
            || ops.inspect_open_file(&file).ok()?.stamp != stamp
            || ops.inspect(&item.path).ok()?.stamp.id != stamp.id
        {
            return None;
        }
        Some(result)
    }
}
