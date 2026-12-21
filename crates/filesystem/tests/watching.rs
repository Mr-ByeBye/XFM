use std::{
    fs,
    time::{Duration, Instant},
};

use tempfile::tempdir;
use xfm_filesystem::{ChangeSignal, WatchEpoch, watch_directory};

#[test]
fn burst_notifications_coalesce_to_a_single_pending_refresh() {
    let (signal, receiver) = ChangeSignal::channel();
    for _ in 0..100 {
        signal.changed();
    }
    assert!(receiver.try_recv().is_ok());
    assert!(receiver.try_recv().is_err());
    signal.changed();
    assert!(receiver.try_recv().is_ok());
}

#[test]
fn restored_snapshot_only_needs_refresh_when_directory_is_unavailable() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("原目录");
    fs::create_dir(&path).unwrap();
    let (signal, receiver) = ChangeSignal::channel();
    signal.verify_directory(&path);
    assert!(receiver.try_recv().is_err());
    fs::rename(&path, dir.path().join("已改名")).unwrap();
    signal.verify_directory(&path);
    assert!(receiver.try_recv().is_ok());
    assert!(!signal.failed());
    fs::write(&path, b"file").unwrap();
    signal.verify_directory(&path);
    assert!(receiver.try_recv().is_ok());
}

#[test]
fn old_watch_token_stops_matching_after_directory_switch() {
    let mut epoch = WatchEpoch::default();
    let first = epoch.advance();
    assert!(epoch.accepts(first));
    let second = epoch.advance();
    assert!(!epoch.accepts(first));
    assert!(epoch.accepts(second));
}

#[test]
fn native_watcher_reports_creation_and_rename_in_temporary_directory() {
    let dir = tempdir().unwrap();
    let (signal, receiver) = ChangeSignal::channel();
    let observer = signal.clone();
    let _watch = watch_directory(dir.path(), signal).unwrap();
    let wait = || {
        let until = Instant::now() + Duration::from_secs(4);
        while receiver.try_recv().is_err() {
            assert!(Instant::now() < until, "directory change was not delivered");
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(!observer.failed());
    };
    let original = dir.path().join("文件.txt");
    let renamed = dir.path().join("改名.txt");
    fs::write(&original, b"xfm").unwrap();
    wait();
    while receiver.try_recv().is_ok() {}
    fs::rename(&original, &renamed).unwrap();
    wait();
    fs::remove_file(renamed).unwrap();
    wait();
}
