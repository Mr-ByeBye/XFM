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
const BLOCK: usize = 4 * 1024 * 1024;
fn fixed(blocks: usize, tail: usize, key: u8) -> Vec<u8> {
    let mut buf = vec![key; blocks * BLOCK + tail];
    for (i, chunk) in buf.chunks_mut(BLOCK).enumerate() {
        chunk[0] = i as u8;
    }
    buf
}
#[test]
fn native_file_preserves_unaligned_tail_times_and_handles() {
    use std::os::windows::fs::MetadataExt;
    let root = tempdir().unwrap();
    let p = root.path().join("非对齐 tail.bin");
    let to = root.path().join("out");
    let data = fixed(5, 19, 90);
    fs::write(&p, &data).unwrap();
    let info = Windows.inspect(&p).unwrap();
    let mut updates = Vec::new();
    Windows
        .begin_copy(
            &p,
            info.stamp,
            &to,
            Some(&mut |n| {
                updates.push(n);
                true
            }),
        )
        .unwrap()
        .finish(&Windows, info.stamp)
        .unwrap();
    assert!(updates.contains(&(BLOCK as u64)));
    let meta = to.metadata().unwrap();
    assert_eq!(meta.modified().unwrap(), info.metadata.modified().unwrap());
    assert_eq!(meta.creation_time(), info.metadata.creation_time());
    assert_eq!(meta.len(), data.len() as u64);
    assert!(fs::read(to).unwrap() == data);
    assert!(fs::read(p).unwrap() == data);
}
#[test]
fn copy_group_with_more_than_two_large_roots_and_collision() {
    let root = tempdir().unwrap();
    let files = (0..5)
        .map(|i| {
            let p = root.path().join(format!("source-{i}"));
            fs::write(&p, fixed(4, i, i as u8 + 33)).unwrap();
            p
        })
        .collect::<Vec<_>>();
    let dst = root.path().join("target");
    fs::create_dir(&dst).unwrap();
    let keep = dst.join("source-2");
    fs::write(&keep, b"keep").unwrap();
    let control = TaskControl::default();
    let mut conflicts = 0;
    let report = execute(
        &Windows,
        Operation::Copy {
            sources: files.clone(),
            parent: dst.clone(),
        },
        &control,
        |_| {
            conflicts += 1;
            assert_eq!(control.progress().completed_roots, 2);
            Answer::once(Decision::Skip)
        },
    )
    .unwrap();
    assert_eq!((report.files, conflicts), (4, 1));
    assert_eq!(control.progress().processed_bytes, (16 * BLOCK + 8) as u64);
    assert_eq!(control.take_undo().items.len(), 4);
    for (i, file) in files.iter().enumerate() {
        let to = dst.join(file.file_name().unwrap());
        if i == 2 {
            assert_eq!(fs::read(to).unwrap(), b"keep")
        } else {
            assert!(fs::read(to).unwrap() == fs::read(file).unwrap());
        }
    }
}

#[test]
fn batch_snapshot_matches_handle_after_change_replacement_and_link() {
    let root = tempdir().unwrap();
    let path = root.path().join("空 格 한글.txt");
    let stamp = |p: &std::path::Path| {
        let by_name = Windows.batch_stamp(p).unwrap();
        assert_eq!(by_name, Windows.inspect(p).unwrap().stamp);
        by_name
    };
    stamp(root.path());
    fs::write(&path, b"one").unwrap();
    let nonempty = stamp(root.path());
    let sub = root.path().join("子目录");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("leaf"), b"child").unwrap();
    assert_eq!(stamp(root.path()).id, nonempty.id);
    assert_ne!(stamp(&sub).id, nonempty.id);
    let initial = stamp(&path);
    fs::write(&path, b"second").unwrap();
    let written = stamp(&path);
    assert_eq!(initial.id, written.id);
    assert_ne!(initial.bytes, written.bytes);
    let historical = std::time::UNIX_EPOCH - Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(historical)
        .unwrap();
    assert_eq!(stamp(&path).modified, Some(historical));
    let backup = root.path().join("keep");
    fs::rename(&path, &backup).unwrap();
    assert!(Windows.batch_stamp(&path).is_err());
    fs::write(&path, b"second").unwrap();
    let replacement = stamp(&path);
    assert_ne!(replacement.id, initial.id);
    let link = root.path().join("hardlink");
    fs::hard_link(&path, &link).unwrap();
    assert_eq!(stamp(&link).id, stamp(&path).id);
    assert_eq!(stamp(&backup).id, initial.id);
}

#[test]
fn three_large_roots_commit_in_order_with_uneven_tails() {
    let root = tempdir().unwrap();
    let dst = root.path().join("out");
    fs::create_dir(&dst).unwrap();
    let files = (0..3)
        .map(|i| {
            let path = root.path().join(format!("data-{i}"));
            fs::write(&path, fixed(4 + i, 13 + i, 91 + i as u8)).unwrap();
            path
        })
        .collect::<Vec<_>>();
    let observe = dst.clone();
    let control = TaskControl::with_observer(move |p| {
        if p.completed_roots > 0 {
            for i in 0..p.completed_roots {
                assert!(observe.join(format!("data-{i}")).is_file());
            }
        }
    });
    let report = execute(
        &Windows,
        Operation::Copy {
            sources: files.clone(),
            parent: dst.clone(),
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    assert_eq!(report.files, 3);
    let progress = control.progress();
    assert_eq!(progress.processed_bytes, 15 * BLOCK as u64 + 42);
    assert_eq!(progress.completed_roots, 3);
    for f in &files {
        let to = dst.join(f.file_name().unwrap());
        assert!(fs::read(f).unwrap() == fs::read(to).unwrap());
    }
    assert_eq!(control.take_undo().items.len(), 3);
}

#[test]
fn cancelling_paused_large_tree_drains_pending_writes_and_keeps_all_sources() {
    let root = tempdir().unwrap();
    let src = root.path().join("原件");
    let dst = root.path().join("target");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    for name in ["a", "b", "c"] {
        fs::write(src.join(name), fixed(6, 1, 24)).unwrap();
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let first = Mutex::new(Some(tx));
    let control = Arc::new_cyclic(|weak: &Weak<TaskControl>| {
        let task = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0
                && let Some(tx) = first.lock().unwrap().take()
            {
                task.upgrade().unwrap().pause(true);
                tx.send(()).unwrap();
            }
        })
    });
    let op = Operation::Copy {
        sources: vec![src.clone()],
        parent: dst.clone(),
    };
    let c = control.clone();
    let (done, finished) = std::sync::mpsc::channel();
    let run = std::thread::spawn(move || {
        done.send(execute(&Windows, op, &c, |_| {
            Answer::once(Decision::Cancel)
        }))
        .unwrap()
    });
    rx.recv_timeout(Duration::from_secs(15)).unwrap();
    std::thread::sleep(Duration::from_millis(70));
    control.cancel();
    assert!(
        finished
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .unwrap_err()
            .is_cancelled()
    );
    run.join().unwrap();
    assert!(fs::read_dir(&dst).unwrap().next().is_none());
    for name in ["a", "b", "c"] {
        assert!(fs::read(src.join(name)).unwrap() == fixed(6, 1, 24));
    }
}
#[test]
fn multiple_named_streams_and_auxiliary_bytes_survive() {
    let root = tempdir().unwrap();
    let src = root.path().join("large");
    let dst = root.path().join("new");
    fs::write(&src, fixed(4, 3, 49)).unwrap();
    fs::write(root.path().join("large:Zone.Identifier"), b"marker").unwrap();
    fs::write(root.path().join("large:private"), b"test").unwrap();
    let info = Windows.inspect(&src).unwrap();
    Windows
        .begin_copy(&src, info.stamp, &dst, Some(&mut |_| true))
        .unwrap()
        .finish(&Windows, info.stamp)
        .unwrap();
    assert_eq!(
        fs::read(root.path().join("new:Zone.Identifier")).unwrap(),
        b"marker"
    );
    assert_eq!(fs::read(root.path().join("new:private")).unwrap(), b"test");
    assert!(fs::read(&src).unwrap() == fs::read(&dst).unwrap());
}

#[test]
fn mixed_small_files_keep_data_streams_and_times() {
    use std::os::windows::fs::MetadataExt;
    let dir = tempdir().unwrap();
    let src = dir.path().join("source");
    let dst = dir.path().join("target");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    if !Windows.supports_parallel_copy(&dst) {
        return;
    }
    let sizes = [0, 1, 4095, 4096, 4097, 8192, 65536];
    for index in 0..1025 {
        let path = src.join(index.to_string());
        fs::write(&path, vec![index as u8; sizes[index % sizes.len()]]).unwrap();
    }
    fs::write(src.join("500:private"), b"keep").unwrap();
    let control = TaskControl::default();
    let report = execute(
        &Windows,
        Operation::Copy {
            sources: vec![src.clone()],
            parent: dst.clone(),
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    assert_eq!(report.files, 1025);
    let tree = dst.join("source");
    assert_eq!(fs::read_dir(&tree).unwrap().count(), 1025);
    assert_eq!(fs::read(tree.join("500:private")).unwrap(), b"keep");
    for index in 0..1025 {
        let name = index.to_string();
        let input = src.join(&name);
        let output = tree.join(&name);
        assert!(fs::read(&input).unwrap() == fs::read(&output).unwrap());
        let a = input.metadata().unwrap();
        let b = output.metadata().unwrap();
        assert_eq!(a.last_write_time(), b.last_write_time());
        assert_eq!(a.creation_time(), b.creation_time());
    }
}

#[test]
fn cancellation_after_preallocation_never_counts_as_a_full_copy() {
    let root = tempdir().unwrap();
    let src = root.path().join("large");
    let dst = root.path().join("stage");
    let bytes = fixed(12, 113, 84);
    fs::write(&src, &bytes).unwrap();
    let expected = Windows.inspect(&src).unwrap().stamp;
    let mut last = 0;
    let result = Windows.begin_copy(
        &src,
        expected,
        &dst,
        Some(&mut |n| {
            assert!(n >= last);
            last = n;
            n == 0
        }),
    );
    assert!(result.is_err());
    assert_eq!(last, BLOCK as u64);
    // 失败的暂存文件属于调用方, 返回后不得再有写入线程占用它.
    if dst.exists() {
        fs::remove_file(&dst).unwrap();
    }
    assert!(fs::read(src).unwrap() == bytes);
}

#[test]
fn tiny_directory_keeps_streams_and_flushes_the_last_batch() {
    let root = tempdir().unwrap();
    let src = root.path().join("source");
    let dst = root.path().join("target");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    if !Windows.supports_parallel_copy(&dst) {
        return;
    }
    let tiny = |n: usize| vec![n as u8; if n == 1024 { 4095 } else { n % 129 }];
    for i in 0..1025 {
        fs::write(src.join(format!("{i:04}")), tiny(i)).unwrap();
    }
    fs::write(src.join("0021:Zone.Identifier"), b"test").unwrap();
    let control = TaskControl::default();
    let report = execute(
        &Windows,
        Operation::Copy {
            sources: vec![src],
            parent: dst.clone(),
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    assert_eq!(report.files, 1025);
    let tree = dst.join("source");
    assert_eq!(
        fs::read(tree.join("0021:Zone.Identifier")).unwrap(),
        b"test"
    );
    for i in 0..1025 {
        assert!(fs::read(tree.join(format!("{i:04}"))).unwrap() == tiny(i));
    }
    assert_eq!(
        control.progress().processed_bytes,
        (0..1025).map(|i| tiny(i).len() as u64).sum::<u64>()
    );
}

#[test]
fn small_copy_boundaries_protect_target_source_and_bytes() {
    let root = tempdir().unwrap();
    let src = root.path().join("原始 文件");
    let boundary = xfm_platform::BATCH_COPY_LIMIT as usize;
    for bytes in [0, 1, 4095, 4096, 4097, boundary - 1, boundary, boundary + 1] {
        let data = (0..bytes).map(|i| (i ^ (i >> 7)) as u8).collect::<Vec<_>>();
        fs::write(&src, &data).unwrap();
        let stamp = Windows.inspect(&src).unwrap().stamp;
        let dest = root.path().join(bytes.to_string());
        let file = Windows.begin_copy(&src, stamp, &dest, None).unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&src).is_err());
        assert!(fs::OpenOptions::new().write(true).open(&dest).is_err());
        Windows.prepare_batch_flush(&file.output).unwrap();
        file.finish(&Windows, stamp).unwrap();
        assert!(fs::read(&dest).unwrap() == data);
        fs::write(&dest, b"existing").unwrap();
        assert!(Windows.begin_copy(&src, stamp, &dest, None).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert!(fs::read(&src).unwrap() == data);
    }
}

#[test]
fn same_volume_read_ahead_still_cancels_the_whole_batch() {
    let root = tempdir().unwrap();
    let dest = root.path().join("target");
    fs::create_dir(&dest).unwrap();
    let files = [root.path().join("first"), root.path().join("second")];
    let size = 128u64 * 1024 * 1024;
    for p in &files {
        fs::File::create_new(p).unwrap().set_len(size).unwrap();
    }
    let target = dest.join("first");
    assert!(!Windows.prefers_one_large_file(&files[0], &target, size - 1));
    assert!(!Windows.prefers_one_large_file(&files[0], std::path::Path::new("relative"), size));
    let ordered = Windows.prefers_one_large_file(&files[0], &target, size);
    assert_eq!(ordered, Windows.supports_cached_copy(&dest));
    let task = Arc::new_cyclic(|weak: &Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes >= BLOCK as u64 {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    let err = execute(
        &Windows,
        Operation::Copy {
            sources: files.to_vec(),
            parent: dest.clone(),
        },
        &task,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap_err();
    assert!(err.is_cancelled());
    assert_eq!(task.progress().completed_roots, 0);
    assert!(task.take_undo().items.is_empty());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
    for p in files {
        assert_eq!(p.metadata().unwrap().len(), size);
        fs::File::options().write(true).open(&p).unwrap();
    }
}
