use super::*;
use std::{
    cell::Cell,
    os::windows::fs::OpenOptionsExt,
    sync::atomic::{AtomicUsize, Ordering},
};
use xfm_platform::{FileOps, Place};
use xfm_platform_windows::Windows;

fn folder(path: &Path) -> Entry {
    Entry {
        path: path.to_path_buf(),
        name: "相册".into(),
        extension: None,
        kind: Kind::Directory,
        symlink: false,
        hidden: false,
        size: None,
        modified: None,
        details: Default::default(),
    }
}
fn jpeg(item: &Entry) -> bool {
    item.extension
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new("jpg")))
}

#[test]
fn album_is_shallow_natural_and_not_limited_to_the_summary() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("nested.jpg")).unwrap();
    fs::write(root.join("nested.jpg/inside.jpg"), b"deep").unwrap();
    fs::write(root.join("not.jpg.txt"), b"text").unwrap();
    File::options()
        .create_new(true)
        .write(true)
        .attributes(0x2)
        .open(root.join("隐藏.jpg"))
        .unwrap();
    for n in 1..=45 {
        fs::write(root.join(format!("图 {n}.JpG")), b"img").unwrap();
    }
    let entry = folder(root);
    let list = scan(&Windows, &entry, None, false, false, || false, jpeg).unwrap();
    assert!(!list.truncated && !list.remote);
    assert_eq!(list.images.len(), 45);
    for (n, item) in list.images.iter().enumerate() {
        assert_eq!(item.name.to_string_lossy(), format!("图 {}.JpG", n + 1));
    }
    let all = scan(&Windows, &entry, Some(list.id), true, false, || false, jpeg).unwrap();
    assert_eq!(all.images.len(), 46);
    assert_eq!(all.images.iter().filter(|item| item.hidden).count(), 1);
    assert!(matches!(
        scan(
            &Windows,
            &entry,
            Some(FileId(0, 0)),
            false,
            false,
            || false,
            jpeg
        ),
        Err(CHANGED)
    ));
    let calls = Cell::new(0);
    let result = scan(
        &Windows,
        &entry,
        None,
        false,
        false,
        || {
            calls.set(calls.get() + 1);
            calls.get() > 10
        },
        jpeg,
    );
    assert!(matches!(result, Err(CANCELLED)));
}

#[test]
fn opening_requires_matching_parent_direct_child_and_file_stamp() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("album");
    fs::create_dir(&path).unwrap();
    let name = path.join("a.jpg");
    fs::write(&name, b"img").unwrap();
    let mut list = scan(&Windows, &folder(&path), None, false, false, || false, jpeg).unwrap();
    let read = |l: &Album| l.read_child(&Windows, 0, 3, || false, |_, stamp| Some(stamp.bytes));
    assert_eq!(read(&list), Some(3));
    assert_eq!(
        list.read_child(&Windows, 0, 2, || false, |_, _| Some(0)),
        None
    );
    assert_eq!(
        list.read_child(&Windows, 0, 3, || true, |_, _| Some(0)),
        None
    );
    std::sync::Arc::make_mut(&mut list.images)[0].path = temp.path().join("a.jpg");
    assert_eq!(read(&list), None);
    std::sync::Arc::make_mut(&mut list.images)[0].path = name.clone();
    fs::write(&name, b"longer").unwrap();
    assert_eq!(read(&list), None);
    let refreshed = scan(&Windows, &folder(&path), None, false, false, || false, jpeg).unwrap();
    let replaced = refreshed.read_child(
        &Windows,
        0,
        6,
        || false,
        |_, _| {
            fs::rename(&name, path.join("changed.jpg")).unwrap();
            fs::write(&name, b"other!").unwrap();
            Some(1)
        },
    );
    assert_eq!(replaced, None);
    fs::rename(&path, temp.path().join("old")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(&name, b"img").unwrap();
    assert_eq!(read(&list), None);
}

// 在临时目录中模拟映射盘, 直接检查未授权情形的真实元数据访问次数.
struct Remote {
    calls: AtomicUsize,
    deny: Option<PathBuf>,
}
impl Platform for Remote {
    fn places(&self) -> Vec<Place> {
        unreachable!()
    }
    fn open(&self, _: &Path) -> std::io::Result<()> {
        unreachable!()
    }
    fn is_hidden(&self, path: &Path, meta: Option<&fs::Metadata>) -> bool {
        Windows.is_hidden(path, meta)
    }
    fn file_ops(&self) -> Option<&dyn FileOps> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Some(&Windows)
    }
    fn preview_summary_access(&self, _: &Path) -> PreviewAccess {
        PreviewAccess::Network
    }
    fn preview_access(&self, path: &Path) -> PreviewAccess {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.deny.as_deref() == Some(path) {
            PreviewAccess::Link
        } else {
            PreviewAccess::Network
        }
    }
    fn preview_attributes_allowed(&self, attrs: u32) -> bool {
        Windows.preview_attributes_allowed(attrs)
    }
}

#[test]
fn shared_directory_needs_permission_and_each_prefix_remains_checked() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("shared");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("image.jpg"), b"img").unwrap();
    let entry = folder(&path);
    let mut host = Remote {
        calls: AtomicUsize::new(0),
        deny: None,
    };
    for name in ["relative", r"Y:\a\..\b", r"Y:\a:stream", r"Y:\con"] {
        assert!(matches!(
            scan(
                &host,
                &folder(Path::new(name)),
                None,
                false,
                true,
                || false,
                jpeg
            ),
            Err(INVALID)
        ));
    }
    assert!(scan(&host, &entry, None, false, false, || false, jpeg).is_err());
    assert!(Album::from_listing(&host, &path, Default::default(), false, false, || false).is_err());
    assert_eq!(host.calls.load(Ordering::Relaxed), 0);
    let list = scan(&host, &entry, None, false, true, || false, jpeg).unwrap();
    assert!(list.remote);
    let wall =
        Album::from_listing(&host, &path, list.images.clone(), false, true, || false).unwrap();
    assert!(wall.remote);
    assert_eq!(
        wall.read_child(&host, 0, 3, || false, |_, stamp| Some(stamp.bytes)),
        Some(3)
    );
    assert_eq!(
        list.read_child(&host, 0, 3, || false, |_, stamp| Some(stamp.bytes)),
        Some(3)
    );
    host.deny = Some(temp.path().to_owned());
    assert!(Album::from_listing(&host, &path, list.images.clone(), false, true, || false).is_err());
    assert!(matches!(
        scan(&host, &entry, None, false, true, || false, jpeg),
        Err(REMOTE)
    ));
    assert_eq!(
        list.read_child(&host, 0, 3, || false, |_, stamp| Some(stamp.bytes)),
        None
    );
    assert_eq!(
        list.read_child(&Windows, 0, 3, || false, |_, stamp| Some(stamp.bytes)),
        None
    );
}
