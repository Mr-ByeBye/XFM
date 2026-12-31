//! 图片菜单使用单击时的文件快照. 操作前按句柄重新核对来源,
//! 复制像素走单图解码上限, 不能退回到瀑布流中的小缩略图.
use super::{Album, Bitmap, FileId, Platform, decode, limit};
use std::{fs::File, path::Component, sync::Arc};
use xfm_core::Entry;
use xfm_platform::{FileStamp, ObjectKind, PreviewAccess};

const CHANGED: &str = "图片来源已变化, 请重新加载";
const UNREADABLE: &str = "无法打开源文件";
const FAILED: &str = "无法复制图片内容, 请尝试复制文件";
pub const COPY_EDGE: u32 = 4096;

pub struct Source {
    pub entry: Entry,
    pub child: Option<(Arc<Album>, usize)>,
    pub expected: Option<FileId>,
    pub remote: bool,
}

impl Source {
    pub fn prepare(
        &self,
        platform: &dyn Platform,
        pixels: bool,
        cancel: impl Fn() -> bool,
    ) -> Result<Option<Bitmap>, &'static str> {
        let ext = self
            .entry
            .extension()
            .and_then(|e| e.to_str())
            .ok_or(CHANGED)?
            .to_ascii_lowercase();
        self.read(platform, &cancel, |file, stamp, remote| {
            if !pixels {
                return Ok(None);
            }
            if stamp.bytes > limit(&ext, remote, u32::MAX) {
                return Err(FAILED);
            }
            decode(
                platform,
                file,
                stamp.bytes as usize,
                &ext,
                COPY_EDGE,
                &cancel,
            )
            .map(Some)
            .ok_or(FAILED)
        })?
    }

    pub fn read<T>(
        &self,
        platform: &dyn Platform,
        cancel: impl Fn() -> bool,
        read: impl FnOnce(&mut File, FileStamp, bool) -> T,
    ) -> Result<T, &'static str> {
        let item = &self.entry;
        if cancel() || !eligible(item) {
            return Err(CHANGED);
        }
        if let Some((album, index)) = &self.child {
            if album.images.get(*index).is_none_or(|e| e.path != item.path) {
                return Err(CHANGED);
            }
            return album
                .read_child(platform, *index, u64::MAX, &cancel, |file, stamp| {
                    Some(read(file, stamp, album.remote))
                })
                .ok_or(CHANGED);
        }

        let scope =
            xfm_filesystem::preview::album::check_root(platform, &item.path, self.remote, &cancel)?;
        if (scope == PreviewAccess::Network) != self.remote || cancel() {
            return Err(UNREADABLE);
        }
        let ops = platform.file_ops().ok_or(UNREADABLE)?;
        let mut file = ops.open_source(&item.path).map_err(|_| UNREADABLE)?;
        let current = ops.inspect_open_file(&file).map_err(|_| UNREADABLE)?;
        let stamp = current.stamp;
        if cancel()
            || stamp.kind != ObjectKind::File
            || self.expected.is_some_and(|id| stamp.id != id)
            || item.size.is_some_and(|size| size != stamp.bytes)
            || item
                .modified
                .is_some_and(|time| Some(time) != stamp.modified)
            || item
                .details
                .created
                .is_some_and(|time| Some(time) != current.metadata.created().ok())
            || !platform.preview_attributes_allowed(stamp.attributes)
        {
            return Err(CHANGED);
        }
        let result = read(&mut file, stamp, scope == PreviewAccess::Network);
        if cancel()
            || ops.inspect_open_file(&file).map_err(|_| UNREADABLE)?.stamp != stamp
            || ops.inspect(&item.path).map_err(|_| UNREADABLE)?.stamp.id != stamp.id
        {
            return Err(CHANGED);
        }
        Ok(result)
    }
}

fn eligible(item: &Entry) -> bool {
    let path = &item.path;
    crate::is_image(item)
        && !item.symlink
        && !item
            .details
            .attributes()
            .is_some_and(|a| a.link || a.offline)
        && path.is_absolute()
        && path.file_name() == Some(item.name())
        && path
            .extension()
            .zip(item.extension())
            .is_some_and(|(path, ext)| path.eq_ignore_ascii_case(ext))
        && path.components().all(|part| match part {
            Component::Normal(name) => xfm_filesystem::validate_component(name).is_ok(),
            Component::CurDir | Component::ParentDir => false,
            _ => true,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn photo_operations_reject_mismatched_extensions_and_unsafe_names() {
        let root = std::env::temp_dir().join("Sample");
        let mut entry = Entry {
            label: xfm_core::EntryLabel::custom("Image.png".into(), Some("png".into())),
            path: root.join("Image.png"),
            kind: xfm_core::Kind::File,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        };
        assert!(eligible(&entry));
        entry.symlink = true;
        assert!(!eligible(&entry));
        entry.symlink = false;
        entry.path = root.join("..").join("Image.png");
        assert!(!eligible(&entry));
        for name in [
            "another.png",
            "img.exe",
            #[cfg(windows)]
            "1:s.png",
            #[cfg(windows)]
            "con.png",
        ] {
            entry.path = root.join(name);
            if name != "another.png" {
                entry.label = xfm_core::EntryLabel::custom(name.into(), Some("png".into()));
            }
            assert!(!eligible(&entry));
        }
    }
}
