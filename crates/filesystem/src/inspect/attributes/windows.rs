use super::{Edit, Job, Selection, check};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
use xfm_core::tr;

pub const READ_ONLY: u32 = FILE_ATTRIBUTE_READONLY.0;
pub const HIDDEN: u32 = FILE_ATTRIBUTE_HIDDEN.0;
pub const ARCHIVE: u32 = FILE_ATTRIBUTE_ARCHIVE.0;
pub(super) const EDITABLE: u32 = READ_ONLY | HIDDEN | ARCHIVE;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    volume: u32,
    index: u64,
    created: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Item {
    id: Identity,
    pub(super) bits: u32,
    links: u32,
}
impl Item {
    fn directory(self) -> bool {
        self.bits & FILE_ATTRIBUTE_DIRECTORY.0 != 0
    }
}

impl Selection {
    pub fn folders(&self) -> bool {
        self.any & FILE_ATTRIBUTE_DIRECTORY.0 != 0
    }
}
fn checked_path(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.components().skip(1).any(|p| {
            matches!(p, std::path::Component::ParentDir)
                || p.as_os_str().as_encoded_bytes().contains(&b':')
        })
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn open(path: &Path, write: bool, pin: bool) -> io::Result<File> {
    checked_path(path)?;
    let mut opts = OpenOptions::new();
    if pin {
        opts.share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
    }
    opts.access_mode(FILE_READ_ATTRIBUTES.0 | if write { FILE_WRITE_ATTRIBUTES.0 } else { 0 })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
}

fn read(f: &File) -> io::Result<Item> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: f 在调用期间持有句柄, info 是完整可写的输出结构体.
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info)? };
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other(tr("链接或重解析点不支持修改属性")));
    }
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::other(tr("无法确认文件身份")));
    }
    Ok(Item {
        id: Identity {
            volume: info.dwVolumeSerialNumber,
            index,
            created: u64::from(info.ftCreationTime.dwHighDateTime) << 32
                | u64::from(info.ftCreationTime.dwLowDateTime),
        },
        bits: info.dwFileAttributes,
        links: info.nNumberOfLinks,
    })
}

fn allocation(f: &File) -> Option<u64> {
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: FileStandardInfo 与输出缓冲区的类型和大小匹配, f 仍存活.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(f.as_raw_handle()),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
        .ok()?;
    }
    u64::try_from(info.AllocationSize).ok()
}

pub fn load(paths: &[PathBuf], stop: &AtomicBool) -> io::Result<Selection> {
    if paths.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut result = Selection {
        all: u32::MAX,
        any: 0,
        items: Vec::with_capacity(paths.len()),
        allocated: None,
        downloaded: false,
    };
    for path in paths {
        check(stop)?;
        let f = open(path, false, false)?;
        let item = read(&f)?;
        result.all &= item.bits;
        result.any |= item.bits;
        result.items.push(item);
        if paths.len() == 1 && !item.directory() {
            result.allocated = allocation(&f);
            let mut zone = path.as_os_str().to_owned();
            zone.push(":Zone.Identifier");
            // 仅检查来源标记是否存在. 是否解除由 Windows 属性对话框处理.
            result.downloaded = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(zone)
                .is_ok();
        }
    }
    Ok(result)
}

impl Edit {
    fn merge(self, bits: u32) -> u32 {
        let flags = ((bits & !self.mask) | (self.value & self.mask)) & !FILE_ATTRIBUTE_NORMAL.0;
        if flags == 0 {
            FILE_ATTRIBUTE_NORMAL.0
        } else {
            flags
        }
    }
}
fn update(f: &File, old: Item, edit: Edit) -> io::Result<bool> {
    let now = read(f)?;
    if now.id != old.id || (now.bits ^ old.bits) & edit.mask != 0 {
        return Err(io::Error::other(tr("项目或属性已变化, 请重新检查")));
    }
    let next = edit.merge(now.bits);
    if now.bits == next {
        return Ok(false);
    }
    let basic = FILE_BASIC_INFO {
        FileAttributes: next,
        ..Default::default()
    };
    // SAFETY: 仅对已验证的打开句柄调用, 结构中的时间为零表示保留, 不接管句柄.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(f.as_raw_handle()),
            FileBasicInfo,
            (&raw const basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )?;
    }
    if (read(f)?.bits ^ next) & edit.mask != 0 {
        return Err(io::Error::other(tr("属性写入后校验失败")));
    }
    Ok(true)
}

impl Job<'_> {
    pub(super) fn visit(&mut self, path: &Path, expected: Option<Item>, depth: usize) {
        if self.stopped() {
            return;
        }
        if let Err(err) = self.apply_one(path, expected, depth) {
            self.report.fail(path, err);
        }
    }

    fn apply_one(&mut self, path: &Path, expected: Option<Item>, depth: usize) -> io::Result<()> {
        if depth > 128 {
            return Err(io::Error::other(tr("目录层级过深")));
        }
        // 遍历期间保持每一级目录的句柄, 不共享删除权限, 避免被换成目录联接.
        let f = open(path, false, self.edit.recursive)?;
        let current = read(&f)?;
        // 子目录中的多硬链接文件可能还在选择范围外有其他名称.
        if depth != 0 && !current.directory() && current.links > 1 {
            return Err(io::Error::other(tr("递归修改已跳过硬链接文件")));
        }
        let old = expected.unwrap_or(current);
        if old.id != current.id || (old.bits ^ current.bits) & self.edit.mask != 0 {
            return Err(io::Error::other(tr("项目或属性已变化, 请重新检查")));
        }
        if self.edit.recursive && current.directory() {
            for child in fs::read_dir(path)? {
                if self.stopped() {
                    return Ok(());
                }
                match child {
                    Ok(entry) => self.visit(&entry.path(), None, depth + 1),
                    Err(err) => self.report.fail(path, err),
                }
            }
        }
        if !self.stopped() && current.bits != self.edit.merge(current.bits) {
            let writer = open(path, true, true)?;
            if update(&writer, old, self.edit)? {
                self.report.changed += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::apply;
    use super::*;

    fn switch(bit: u32, on: bool) -> Edit {
        Edit {
            mask: bit,
            value: if on { bit } else { 0 },
            recursive: false,
        }
    }
    fn fixture() -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let paths = vec![dir.path().join("中文 1.txt"), dir.path().join("b.txt")];
        for path in &paths {
            fs::write(path, b"untouched").unwrap();
        }
        (dir, paths)
    }
    #[test]
    fn flags_preserve_content_time_and_non_target_bits() {
        let (_dir, paths) = fixture();
        let stop = AtomicBool::new(false);
        let t = fs::metadata(&paths[0]).unwrap().modified().unwrap();
        let original = load(&paths, &stop).unwrap();
        let report = apply(&paths, &original, switch(READ_ONLY | HIDDEN, true), &stop);
        assert_eq!(report.changed, 2, "{:?}", report.first_error);
        let now = load(&paths, &stop).unwrap();
        assert_eq!(now.state(READ_ONLY), Some(true));
        assert_eq!(now.state(HIDDEN), Some(true));
        assert_eq!(original.state(ARCHIVE), now.state(ARCHIVE));
        assert_eq!(
            apply(&paths, &now, switch(READ_ONLY | HIDDEN, false), &stop).failed,
            0
        );
        assert_eq!(fs::metadata(&paths[0]).unwrap().modified().unwrap(), t);
        assert_eq!(fs::read(&paths[0]).unwrap(), b"untouched");
        let normal = load(&paths, &stop).unwrap();
        assert_eq!(
            apply(&paths, &normal, switch(ARCHIVE, false), &stop).failed,
            0
        );
        assert_eq!(load(&paths, &stop).unwrap().state(ARCHIVE), Some(false));
    }
    #[test]
    fn mixed_bits_and_concurrent_edits() {
        let (_dir, paths) = fixture();
        let stop = AtomicBool::new(false);
        let first = &paths[..1];
        let before = load(&paths, &stop).unwrap();
        assert_eq!(
            apply(
                first,
                &load(first, &stop).unwrap(),
                switch(HIDDEN, true),
                &stop
            )
            .failed,
            0
        );
        let mixed = load(&paths, &stop).unwrap();
        assert_eq!(mixed.state(HIDDEN), None);
        let report = apply(&paths, &before, switch(ARCHIVE, false), &stop);
        assert_eq!(report.failed, 0);
        assert_eq!(load(&paths, &stop).unwrap().state(HIDDEN), None);
        let conflict = apply(&paths, &before, switch(HIDDEN, true), &stop);
        assert_eq!((conflict.failed, conflict.changed), (1, 1));
    }
    #[test]
    fn replaced_target_cancel_and_invalid_requests_do_not_write() {
        let (dir, paths) = fixture();
        let stop = AtomicBool::new(false);
        let old = load(&paths, &stop).unwrap();
        fs::rename(&paths[0], dir.path().join("old")).unwrap();
        fs::write(&paths[0], b"replacement").unwrap();
        let edit = switch(HIDDEN, true);
        assert!(apply(&paths, &old, edit, &AtomicBool::new(true)).cancelled);
        assert_eq!(load(&paths, &stop).unwrap().state(HIDDEN), Some(false));
        assert_ne!(apply(&paths, &old, switch(4, true), &stop).failed, 0);
        assert_eq!(apply(&paths, &old, edit, &stop).failed, 1);
        assert_eq!(load(&paths[..1], &stop).unwrap().state(HIDDEN), Some(false));
        for path in [r"C:\", r"C:\file:stream", r"C:\dir\..\file", "relative"] {
            assert!(checked_path(Path::new(path)).is_err());
        }
    }
    #[test]
    fn directory_recursion_is_explicit_and_skips_external_links() {
        let (dir, paths) = fixture();
        let root = dir.path().join("group");
        fs::create_dir_all(root.join("子")).unwrap();
        let inside = vec![root.join("子").join("plain.txt")];
        fs::write(&inside[0], b"data").unwrap();
        fs::hard_link(&paths[0], root.join("hardlink")).unwrap();
        let links = std::os::windows::fs::symlink_file(&paths[1], root.join("sym")).is_ok();
        let folders = vec![root];
        let stop = AtomicBool::new(false);
        let mut edit = switch(HIDDEN, true);
        let r = apply(&folders, &load(&folders, &stop).unwrap(), edit, &stop);
        assert_eq!(r.changed, 1, "{:?}", r.first_error);
        assert_eq!(load(&inside, &stop).unwrap().state(HIDDEN), Some(false));
        edit.recursive = true;
        let r = apply(&folders, &load(&folders, &stop).unwrap(), edit, &stop);
        assert_eq!(r.failed, 1 + usize::from(links), "{:?}", r.first_error);
        assert_eq!(load(&inside, &stop).unwrap().state(HIDDEN), Some(true));
        assert_eq!(load(&paths, &stop).unwrap().state(HIDDEN), Some(false));
    }
    #[test]
    fn detects_zone_without_removing_it() {
        let (_dir, paths) = fixture();
        let mut stream = paths[0].as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let marker = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        fs::write(&stream, marker).unwrap();
        let stop = AtomicBool::new(false);
        let original = load(&paths[..1], &stop).unwrap();
        assert!(original.downloaded);
        assert!(original.allocated.is_some());
        assert_eq!(
            apply(&paths[..1], &original, switch(HIDDEN, true), &stop).failed,
            0
        );
        assert_eq!(fs::read(stream).unwrap(), marker);
    }
}
