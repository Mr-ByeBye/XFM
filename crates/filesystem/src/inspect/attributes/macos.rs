use super::{Job, Selection, check};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::{File, Metadata},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        macos::fs::MetadataExt,
        unix::ffi::OsStrExt,
    },
    path::{Component, Path, PathBuf},
    sync::atomic::AtomicBool,
};
use xfm_core::tr;

pub const LOCKED: u32 = libc::UF_IMMUTABLE;
pub const HIDDEN: u32 = libc::UF_HIDDEN;
pub(super) const EDITABLE: u32 = LOCKED | HIDDEN;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity(u64, u64, i64, i64);
#[derive(Clone, Copy)]
pub(super) struct Item {
    id: Identity,
    pub(super) bits: u32,
    folder: bool,
    package: bool,
}

impl Selection {
    pub fn folders(&self) -> bool {
        self.items.iter().any(|i| i.folder && !i.package)
    }
    pub fn package(&self) -> bool {
        self.items.len() == 1 && self.items[0].package
    }
}
fn item(meta: &Metadata, path: &Path) -> io::Result<Item> {
    if crate::blocked(meta) || !(meta.is_dir() || meta.is_file()) {
        return Err(io::Error::other(tr("无法编辑文件属性")));
    }
    let id = Identity(
        meta.st_dev(),
        meta.st_ino(),
        meta.st_birthtime(),
        meta.st_birthtime_nsec(),
    );
    let package = meta.is_dir()
        && path.extension().is_some_and(|ext| {
            [
                "app",
                "bundle",
                "framework",
                "plugin",
                "appex",
                "xpc",
                "photoslibrary",
                "rtfd",
                "pages",
                "numbers",
                "key",
            ]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
        });
    Ok(Item {
        id,
        bits: meta.st_flags(),
        folder: meta.is_dir(),
        package,
    })
}
fn validate(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.parent() == Some(Path::new("/Volumes"))
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}
fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}
fn open_at(base: RawFd, name: &CStr, flags: i32) -> io::Result<File> {
    // SAFETY: 调用方保持目录描述符存活, name 为 NUL 结尾的路径. 不创建文件, 只转移新描述符的所有权.
    let fd = unsafe {
        libc::openat(
            base,
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn load(paths: &[PathBuf], stop: &AtomicBool) -> io::Result<Selection> {
    if paths.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut s = Selection {
        items: Vec::with_capacity(paths.len()),
        all: u32::MAX,
        any: 0,
        allocated: None,
        dot_hidden: false,
    };
    for path in paths {
        check(stop)?;
        validate(path)?;
        let m = std::fs::symlink_metadata(path)?;
        let entry = item(&m, path)?;
        s.dot_hidden |= path
            .file_name()
            .is_some_and(|n| n.as_bytes().starts_with(b"."));
        s.all &= entry.bits;
        s.any |= entry.bits;
        if paths.len() == 1 && !entry.folder {
            s.allocated = m.st_blocks().checked_mul(512);
        }
        s.items.push(entry);
    }
    Ok(s)
}

// 目录流只在当前工作线程中使用. fdopendir 成功后由 closedir 释放描述符.
struct Dir(*mut libc::DIR);
impl Drop for Dir {
    fn drop(&mut self) {
        // SAFETY: 仅在 fdopendir 成功后构造 Dir, 独占指针且只关闭一次.
        unsafe {
            libc::closedir(self.0);
        }
    }
}
impl Dir {
    fn new(parent: &File) -> io::Result<Self> {
        let reader = open_at(parent.as_raw_fd(), c".", libc::O_RDONLY | libc::O_DIRECTORY)?;
        // SAFETY: reader 是刚打开的独立目录描述符, 失败时由 File 负责清理.
        let dir = unsafe { libc::fdopendir(reader.as_raw_fd()) };
        if dir.is_null() {
            return Err(io::Error::last_os_error());
        }
        std::mem::forget(reader);
        Ok(Self(dir))
    }
    fn next(&mut self) -> io::Result<Option<(&CStr, u64)>> {
        // SAFETY: errno 为当前线程私有, readdir 返回的名字在下一次读取前有效, 借用绑定到 &mut self.
        unsafe {
            *libc::__error() = 0;
            let entry = libc::readdir(self.0);
            if entry.is_null() {
                if *libc::__error() == 0 {
                    return Ok(None);
                }
                return Err(io::Error::last_os_error());
            }
            Ok(Some((
                CStr::from_ptr((*entry).d_name.as_ptr()),
                (*entry).d_ino,
            )))
        }
    }
}
fn stale() -> io::Error {
    io::Error::other(tr("项目或属性已变化, 请重新检查"))
}
impl Job<'_> {
    pub(super) fn visit(&mut self, path: &Path, expected: Option<Item>, depth: usize) {
        let result = validate(path)
            .and_then(|()| open_at(libc::AT_FDCWD, &c_path(path)?, libc::O_EVTONLY))
            .and_then(|file| self.apply_one(path, &file, expected, None, depth));
        if let Err(err) = result {
            self.report.fail(path, err)
        }
    }
    fn apply_one(
        &mut self,
        path: &Path,
        file: &File,
        expected: Option<Item>,
        child: Option<(u64, u64)>,
        depth: usize,
    ) -> io::Result<()> {
        if depth > 128 {
            return Err(io::Error::other(tr("目录层级过深")));
        }
        if self.stopped() {
            return Ok(());
        }
        let meta = file.metadata()?;
        let current = item(&meta, path)?;
        let mask = self.edit.mask;
        if expected.is_some_and(|s| s.id != current.id || (s.bits ^ current.bits) & mask != 0)
            || child.is_some_and(|pair| pair != (current.id.0, current.id.1))
        {
            return Err(stale());
        }
        if child.is_some() && meta.is_file() && meta.st_nlink() > 1 {
            return Err(io::Error::other(tr("递归修改已跳过硬链接文件")));
        }
        // 不沿子项的符号链接或挂载点走出当前卷, 不修改应用包内部文件.
        if self.edit.recursive && current.folder && !current.package {
            let mut stream = Dir::new(file)?;
            while let Some((name, ino)) = stream.next()? {
                if self.stopped() {
                    return Ok(());
                }
                if name == c"." || name == c".." {
                    continue;
                }
                let display = path.join(OsStr::from_bytes(name.to_bytes()));
                let result = open_at(file.as_raw_fd(), name, libc::O_EVTONLY).and_then(|f| {
                    self.apply_one(&display, &f, None, Some((current.id.0, ino)), depth + 1)
                });
                if let Err(err) = result {
                    self.report.fail(&display, err)
                }
            }
        }
        if self.stopped() {
            return Ok(());
        }
        let now = file.metadata()?;
        let flags = now.st_flags();
        if (flags ^ current.bits) & mask != 0 || crate::blocked(&now) {
            return Err(stale());
        }
        let next = (flags & !mask) | (self.edit.value & mask);
        if flags != next {
            // SAFETY: 只在已核验的同一打开对象上更新 Finder 标记, 不改 POSIX 权限,ACL 或隔离属性.
            if unsafe { libc::fchflags(file.as_raw_fd(), next) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if (file.metadata()?.st_flags() ^ next) & mask != 0 {
                return Err(io::Error::other(tr("属性写入后校验失败")));
            }
            self.report.changed += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Edit, apply};
    use super::*;
    use std::{fs, os::unix::fs::symlink};
    fn flag(path: &Path, bit: u32) -> bool {
        fs::symlink_metadata(path).unwrap().st_flags() & bit != 0
    }
    fn set(mask: u32, value: u32, recursive: bool) -> Edit {
        Edit {
            mask,
            value,
            recursive,
        }
    }
    #[test]
    fn finder_lock_and_hidden_do_not_rewrite_permissions() {
        let temp = tempfile::tempdir().unwrap();
        let paths = [temp.path().join("中文 file.txt")];
        let p = &paths[0];
        fs::write(p, b"data").unwrap();
        let mode = fs::metadata(p).unwrap().st_mode();
        let stop = AtomicBool::new(false);
        let original = load(&paths, &stop).unwrap();
        assert!(original.allocated.is_some());
        let r = apply(&paths, &original, set(EDITABLE, EDITABLE, false), &stop);
        let next = load(&paths, &stop).unwrap();
        let undo = apply(&paths, &next, set(EDITABLE, 0, false), &stop);
        assert_eq!(r.changed, 1, "{:?}", r.first_error);
        assert_eq!(next.first() & EDITABLE, EDITABLE);
        assert_eq!(undo.changed, 1, "{:?}", undo.first_error);
        assert_eq!(fs::metadata(p).unwrap().st_mode(), mode);
        assert!(!flag(p, EDITABLE));
        assert_eq!(fs::read(p).unwrap(), b"data");
    }
    #[test]
    fn never_descend_into_apps_links_or_external_hardlinks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("test");
        let app = root.join("demo.APP");
        fs::create_dir_all(app.join("Contents")).unwrap();
        let inside = app.join("Contents/file");
        let outside = temp.path().join("external");
        let ordinary = root.join("ordinary");
        for p in [&inside, &outside, &ordinary] {
            fs::write(p, b"x").unwrap()
        }
        symlink(&outside, root.join("alias")).unwrap();
        fs::hard_link(&outside, root.join("other")).unwrap();
        let stop = AtomicBool::new(false);
        assert!(load(&[root.join("alias")], &stop).is_err());
        assert!(!load(std::slice::from_ref(&app), &stop).unwrap().folders());
        let paths = [root];
        let selection = load(&paths, &stop).unwrap();
        let report = apply(&paths, &selection, set(HIDDEN, HIDDEN, true), &stop);
        assert_eq!(
            (report.changed, report.failed),
            (3, 2),
            "{:?}",
            report.first_error
        );
        assert!(flag(&ordinary, HIDDEN));
        assert!(!flag(&inside, HIDDEN));
        assert!(!flag(&outside, HIDDEN));
    }
    #[test]
    fn dots_and_replaced_files_and_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let paths = [temp.path().join(".dot")];
        fs::write(&paths[0], b"first").unwrap();
        let stop = AtomicBool::new(false);
        let selection = load(&paths, &stop).unwrap();
        assert!(selection.dot_hidden);
        let edit = set(HIDDEN, HIDDEN, false);
        assert!(apply(&paths, &selection, edit, &AtomicBool::new(true)).cancelled);
        fs::rename(&paths[0], temp.path().join("old")).unwrap();
        fs::write(&paths[0], b"new").unwrap();
        assert_eq!(apply(&paths, &selection, edit, &stop).failed, 1);
        assert!(!flag(&paths[0], HIDDEN));
        assert!(validate(Path::new("/Volumes/USB")).is_err());
        assert!(validate(Path::new("/")).is_err());
    }
}
