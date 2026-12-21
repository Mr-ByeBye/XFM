use std::{
    fs::{self, Metadata},
    io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use tempfile::tempdir;
use xfm_core::Kind;
use xfm_filesystem::{read_directory, resolve_typed};
use xfm_platform::{Place, Platform};

struct TestPlatform;

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn folder_size_events_identify_the_affected_child_after_a_deep_write() {
    #[cfg(windows)]
    let host = xfm_platform_windows::Windows;
    #[cfg(target_os = "macos")]
    let host = xfm_platform_macos::Mac;
    let temp = tempdir().unwrap();
    let root = temp.path().join("root");
    let nested = root.join("资料").join("子目录");
    fs::create_dir_all(&nested).unwrap();
    let file = nested.join("test.dat");
    fs::write(&file, b"one").unwrap();
    let (_watch, events) = xfm_filesystem::folder_size::watch_sizes(&host, &root).unwrap();
    fs::write(&file, b"longer").unwrap();
    let start = std::time::Instant::now();
    loop {
        let batch = events.take();
        assert!(!batch.failed);
        if batch.children.contains(std::ffi::OsStr::new("资料")) {
            break;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(6),
            "missing nested change"
        );
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

#[test]
fn folder_size_requires_a_local_volume() {
    use xfm_filesystem::folder_size::LocalFolders;
    let parent = tempdir().unwrap();
    assert!(
        LocalFolders::new(&TestPlatform, parent.path())
            .unwrap()
            .is_none()
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn native_folder_size_counts_only_local_data() {
    use xfm_filesystem::folder_size::{FolderSize, LocalFolders};
    #[cfg(windows)]
    let host = xfm_platform_windows::Windows;
    #[cfg(target_os = "macos")]
    let host = xfm_platform_macos::Mac;
    let temp = tempdir().unwrap();
    let inside = temp.path().join("inside");
    fs::create_dir(&inside).unwrap();
    fs::write(inside.join("a"), b"abc").unwrap();
    let folders = LocalFolders::new(&host, temp.path()).unwrap().unwrap();
    let cancel = AtomicBool::new(false);
    assert_eq!(
        folders.measure(&inside, &cancel),
        Some(FolderSize::Complete(3))
    );
    #[cfg(windows)]
    {
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("b"), b"outside").unwrap();
        let result = std::process::Command::new("cmd.exe")
            .current_dir(temp.path())
            .args(["/D", "/C", "mklink", "/J", r"inside\junction", "outside"])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(matches!(
            folders.measure(&inside, &cancel),
            Some(FolderSize::Complete(3) | FolderSize::Incomplete)
        ));
        assert!(
            LocalFolders::new(&host, &inside.join("junction"))
                .unwrap()
                .is_none()
        );
    }
    #[cfg(target_os = "macos")]
    {
        fs::write(inside.join(".example.icloud"), b"stub").unwrap();
        assert_eq!(
            folders.measure(&inside, &cancel),
            Some(FolderSize::Incomplete)
        );
    }
}

impl Platform for TestPlatform {
    fn places(&self) -> Vec<Place> {
        Vec::new()
    }
    fn open(&self, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn is_hidden(&self, path: &Path, _: Option<&Metadata>) -> bool {
        path.file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
    }
    fn is_application(&self, path: &Path) -> bool {
        path.extension().is_some_and(|extension| extension == "app")
    }
}

#[test]
fn empty_temporary_directory_is_a_successful_read() {
    let dir = tempdir().unwrap();
    let listing =
        read_directory(&TestPlatform, dir.path(), &AtomicBool::new(false), |_| {}).unwrap();
    assert!(listing.entries.is_empty());
    assert_eq!(listing.skipped, 0);
}

#[test]
fn reads_chinese_names_spaces_and_metadata_without_scanning_children() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("项目 说明.txt");
    fs::write(&file, b"hello").unwrap();
    let folder = dir.path().join("素材");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("nested.txt"), b"child").unwrap();
    fs::create_dir(dir.path().join("Demo.app")).unwrap();
    let listing =
        read_directory(&TestPlatform, dir.path(), &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(listing.entries.len(), 3);
    let entry = listing
        .entries
        .iter()
        .find(|entry| entry.path == file)
        .unwrap();
    assert_eq!(entry.name, "项目 说明.txt");
    assert_eq!(
        entry.extension.as_deref(),
        Some(std::ffi::OsStr::new("txt"))
    );
    assert_eq!(entry.kind, Kind::File);
    assert_eq!(entry.size, Some(5));
    assert!(entry.modified.is_some());
    let meta = fs::metadata(&file).unwrap();
    assert_eq!(entry.details.created, meta.created().ok());
    assert_eq!(entry.details.accessed, meta.accessed().ok());
    let attrs = entry.details.attributes.unwrap();
    assert_eq!(attrs.readonly, meta.permissions().readonly());
    assert!(!attrs.directory);
    let folder = listing
        .entries
        .iter()
        .find(|entry| entry.kind == Kind::Directory)
        .unwrap();
    assert_eq!(folder.name, "素材");
    assert!(folder.details.attributes.unwrap().directory);
    assert_eq!(folder.size, None);
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| entry.kind == Kind::Application)
    );
}

#[test]
fn hidden_policy_is_propagated_to_entries() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".hidden"), []).unwrap();
    let listing =
        read_directory(&TestPlatform, dir.path(), &AtomicBool::new(false), |_| {}).unwrap();
    assert!(listing.entries[0].hidden);
    assert!(listing.entries[0].details.attributes.unwrap().hidden);
}

#[test]
fn missing_directory_file_and_invalid_input_return_errors() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("missing");
    let file = dir.path().join("file");
    fs::write(&file, []).unwrap();
    let cancelled = AtomicBool::new(false);
    assert_eq!(
        read_directory(&TestPlatform, &missing, &cancelled, |_| {})
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert!(read_directory(&TestPlatform, &file, &cancelled, |_| {}).is_err());
    assert!(resolve_typed(dir.path(), "").is_err());
    assert!(resolve_typed(dir.path(), "bad\0name").is_err());
    assert_eq!(
        resolve_typed(dir.path(), "还 未存在").unwrap(),
        dir.path().join("还 未存在")
    );
}

#[test]
fn an_expired_scan_stops_after_publishing_its_first_batch() {
    let dir = tempdir().unwrap();
    for index in 0..520 {
        fs::File::create(dir.path().join(format!("sample-{index}"))).unwrap();
    }
    let token = AtomicBool::new(false);
    let result = read_directory(&TestPlatform, dir.path(), &token, |preview| {
        assert_eq!(preview.len(), 512);
        token.store(true, Ordering::Relaxed);
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
}

#[cfg(unix)]
#[test]
fn preserves_non_utf8_names_and_identifies_links_without_recursive_reads() {
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let dir = tempdir().unwrap();
    let raw = OsStr::from_bytes(b"bad-\xff");
    let accepts_raw_name = fs::write(dir.path().join(raw), []).is_ok();
    symlink(dir.path(), dir.path().join("loop")).unwrap();
    symlink(dir.path().join("missing"), dir.path().join("broken")).unwrap();
    let listing =
        read_directory(&TestPlatform, dir.path(), &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(listing.entries.len(), 2 + usize::from(accepts_raw_name));
    if accepts_raw_name {
        assert!(listing.entries.iter().any(|entry| entry.name == raw));
    }
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| entry.name == "loop" && entry.symlink && entry.kind == Kind::Directory)
    );
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| entry.name == "broken" && entry.symlink && entry.kind == Kind::Unknown)
    );
}

#[cfg(windows)]
#[test]
fn accepts_windows_drive_roots_and_rejects_ambiguous_drive_relative_paths() {
    assert_eq!(
        resolve_typed(Path::new("D:\\Data"), "C:").unwrap(),
        Path::new("C:\\")
    );
    assert_eq!(
        resolve_typed(Path::new("D:\\Data"), "C:\\").unwrap(),
        Path::new("C:\\")
    );
    assert!(resolve_typed(Path::new("D:\\Data"), "C:folder").is_err());
}
