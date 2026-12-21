#![cfg(windows)]
use std::{
    fs,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tempfile::tempdir;
use xfm_filesystem::{Answer, Decision, Operation, TaskControl, execute};
use xfm_platform::FileOps;
use xfm_platform_windows::Windows;

fn copy(file: &std::path::Path, dst: &std::path::Path) -> Operation {
    Operation::Copy {
        sources: vec![file.to_owned()],
        parent: dst.to_owned(),
    }
}
const SIZE: usize = 16 * 1024 * 1024 + 17;

#[test]
fn cancel_large_copy_keeps_original_and_publishes_nothing() {
    let root = tempdir().unwrap();
    let source = root.path().join("数据.bin");
    let dst = root.path().join("dst");
    fs::create_dir(&dst).unwrap();
    let data = vec![31; SIZE];
    fs::write(&source, &data).unwrap();
    let control = Arc::new_cyclic(|weak: &Weak<TaskControl>| {
        let task = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0 {
                task.upgrade().unwrap().cancel();
            }
        })
    });
    let err = execute(&Windows, copy(&source, &dst), &control, |_| {
        Answer::once(Decision::Cancel)
    })
    .unwrap_err();
    assert!(err.is_cancelled());
    assert_eq!(control.progress().completed_roots, 0);
    assert!(fs::read_dir(dst).unwrap().next().is_none());
    assert!(fs::read(source).unwrap() == data);
}

#[test]
fn large_file_resumes_without_double_counting_or_early_publication() {
    let root = tempdir().unwrap();
    let source = root.path().join("数据.bin");
    let dst = root.path().join("dst");
    fs::create_dir(&dst).unwrap();
    let data = vec![23; SIZE];
    fs::write(&source, &data).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let first = Mutex::new(Some(tx));
    let c = Arc::new_cyclic(|weak: &Weak<TaskControl>| {
        let task = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0
                && let Some(tx) = first.lock().unwrap().take()
            {
                task.upgrade().unwrap().pause(true);
                tx.send(p.processed_bytes).unwrap();
            }
        })
    });
    let op = copy(&source, &dst);
    let worker = c.clone();
    let run = std::thread::spawn(move || {
        execute(&Windows, op, &worker, |_| Answer::once(Decision::Cancel))
    });
    let n = rx.recv_timeout(Duration::from_secs(15)).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    let observed = c.progress().processed_bytes;
    let out = dst.join("数据.bin");
    let published = out.exists();
    c.pause(false);
    let done = run.join().unwrap().unwrap();
    assert!(!published);
    assert_eq!(observed, n);
    assert_eq!(done.files, 1);
    assert_eq!(c.progress().processed_bytes, SIZE as u64);
    assert_eq!(c.take_undo().items.len(), 1);
    assert!(fs::read(out).unwrap() == data);
}
#[test]
fn native_callback_cannot_overwrite_existing_data_and_keeps_ntfs_streams() {
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let dst = root.path().join("new");
    fs::write(&source, vec![90; SIZE]).unwrap();
    let marker = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    let stream = fs::write(root.path().join("source:Zone.Identifier"), marker).is_ok();
    let stamp = Windows.inspect(&source).unwrap().stamp;
    let mut last = 0;
    let mut update = |bytes| {
        last = bytes;
        true
    };
    Windows
        .begin_copy(&source, stamp, &dst, Some(&mut update))
        .unwrap()
        .finish(&Windows, stamp)
        .unwrap();
    assert!(last >= SIZE as u64);
    if stream {
        assert_eq!(
            fs::read(root.path().join("new:Zone.Identifier")).unwrap(),
            marker
        );
    }
    fs::write(&dst, b"keep").unwrap();
    assert!(
        Windows
            .begin_copy(&source, stamp, &dst, Some(&mut |_| true))
            .is_err()
    );
    assert_eq!(fs::read(dst).unwrap(), b"keep");
}
