#![cfg(windows)]
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempfile::{TempDir, tempdir};
use xfm_filesystem::{Answer, Decision, Operation, TaskControl, execute};
use xfm_platform::FileOps;
use xfm_platform_windows::Windows;

fn samples(count: usize) -> (TempDir, PathBuf, PathBuf, Vec<PathBuf>) {
    let root = tempdir().unwrap();
    let src = root.path().join("小文件 & 数据");
    let dst = root.path().join("目标");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    let paths = (0..count)
        .map(|i| {
            let p = src.join(format!("{i:04}样本.txt"));
            fs::write(&p, format!("sample{i}")).unwrap();
            p
        })
        .collect();
    (root, src, dst, paths)
}
fn copy(parent: &Path, sources: Vec<PathBuf>) -> Operation {
    Operation::Copy {
        parent: parent.to_owned(),
        sources,
    }
}
fn cancel(_: &xfm_filesystem::Conflict) -> Answer {
    Answer::once(Decision::Cancel)
}

#[test]
fn optional_verification_checks_every_root_and_nested_file() {
    for folder in [false, true] {
        let (_root, src, dst, files) = samples(160);
        let expected: u64 = files.iter().map(|p| fs::metadata(p).unwrap().len()).sum();
        let inputs = if folder {
            let nested = src.join("嵌套");
            fs::create_dir(&nested).unwrap();
            fs::write(nested.join("empty"), b"").unwrap();
            vec![src]
        } else {
            files
        };
        let c = TaskControl::default();
        assert!(!c.progress().verify_copy);
        c.enable_copy_verification();
        let report = execute(&Windows, copy(&dst, inputs), &c, cancel).unwrap();
        assert_eq!(report.files, 160 + u64::from(folder));
        assert_eq!(c.progress().verified_bytes, expected * 2);
        assert_eq!(c.progress().copy_progress_bytes(), expected);
        assert_eq!(
            fs::read_dir(dst).unwrap().count(),
            if folder { 1 } else { 160 }
        );
    }
}

#[test]
fn optional_verification_blocks_same_length_corruption_before_publication() {
    use xfm_filesystem::TransferPhase;
    for phase in [TransferPhase::Verifying, TransferPhase::Publishing] {
        let (_root, src, dst, files) = samples(1);
        let folder = dst.clone();
        let once = AtomicBool::new(false);
        let task = TaskControl::with_observer(move |p| {
            if p.phase == phase && !once.swap(true, Ordering::Relaxed) {
                let entry = fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
                fs::write(entry.path().join("item/0000样本.txt"), b"changed").unwrap();
            }
        });
        task.enable_copy_verification();
        assert!(execute(&Windows, copy(&dst, vec![src]), &task, cancel).is_err());
        assert_eq!(fs::read(&files[0]).unwrap(), b"sample0");
        assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
    }
}

#[test]
fn optional_verification_can_cancel_before_publication() {
    let (_root, _, dst, files) = samples(1);
    let weak = Arc::new(Mutex::new(std::sync::Weak::<TaskControl>::new()));
    let callback = weak.clone();
    let c = Arc::new(TaskControl::with_observer(move |p| {
        if p.verified_bytes > 0 {
            callback.lock().unwrap().upgrade().unwrap().cancel();
        }
    }));
    *weak.lock().unwrap() = Arc::downgrade(&c);
    c.enable_copy_verification();
    assert!(
        execute(&Windows, copy(&dst, files.clone()), &c, cancel)
            .unwrap_err()
            .is_cancelled()
    );
    assert_eq!(fs::read(&files[0]).unwrap(), b"sample0");
    assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
}

#[test]
fn individual_copy_native_overwrite_hashes_existing_file_across_chunks() {
    let (_root, _, dst, files) = samples(1);
    let path = &files[0];
    let target = dst.join(path.file_name().unwrap());
    let new = vec![45; 2 * 1024 * 1024 + 43];
    fs::write(path, &new).unwrap();
    fs::write(&target, vec![9; 1024 * 1024 + 17]).unwrap();
    let c = TaskControl::default();
    let report = execute(&Windows, copy(&dst, files.clone()), &c, |_| {
        Answer::once(Decision::Replace)
    })
    .unwrap();
    assert_eq!(report.files, 1);
    assert!(report.retained_backups.is_empty());
    assert_eq!(fs::read(&target).unwrap(), new);
    assert_eq!(fs::read(path).unwrap(), new);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
}

#[test]
fn overwrite_rejects_damaged_staging_before_replacing_original() {
    use xfm_filesystem::TransferPhase;
    for damage in [b"x".as_slice(), b"changed"] {
        let (_root, _, dst, files) = samples(1);
        let target = dst.join(files[0].file_name().unwrap());
        fs::write(&target, b"original").unwrap();
        let folder = dst.clone();
        let flushed = AtomicBool::new(false);
        let damaged = Arc::new(AtomicBool::new(false));
        let seen = damaged.clone();
        let task = TaskControl::with_observer(move |p| {
            if p.phase == TransferPhase::Flushing {
                flushed.store(true, Ordering::Relaxed);
            } else if p.phase == TransferPhase::Copying && flushed.swap(false, Ordering::Relaxed) {
                for entry in fs::read_dir(&folder).unwrap() {
                    let path = entry.unwrap().path().join("item");
                    if path.is_file() {
                        fs::write(path, damage).unwrap();
                        seen.store(true, Ordering::Relaxed);
                    }
                }
            }
        });
        let result = execute(&Windows, copy(&dst, files.clone()), &task, |_| {
            Answer::once(Decision::Replace)
        });
        assert!(damaged.load(Ordering::Relaxed));
        assert!(result.is_err());
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(fs::read(&files[0]).unwrap(), b"sample0");
    }
}

#[test]
fn individual_copy_keeps_small_file_streams_and_undo() {
    let (_root, src, dst, paths) = samples(1);
    let stream = |path: &Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let tags: [(&str, &[u8]); 2] = [
        (":Zone.Identifier", b"[ZoneTransfer]\r\nZoneId=3\r\n"),
        (":xfm-sample", b"test data"),
    ];
    for (suffix, data) in tags {
        fs::write(stream(&paths[0], suffix), data).unwrap();
    }
    for input in [&paths[0], &src] {
        let parent = tempfile::tempdir_in(&dst).unwrap();
        let c = TaskControl::default();
        let report = execute(
            &Windows,
            copy(parent.path(), vec![input.clone()]),
            &c,
            cancel,
        )
        .unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(c.take_undo().items.len(), 1);
        let target = parent
            .path()
            .join(paths[0].strip_prefix(input.parent().unwrap()).unwrap());
        assert_eq!(fs::read(&target).unwrap(), b"sample0");
        for (suffix, data) in tags {
            assert_eq!(fs::read(stream(&paths[0], suffix)).unwrap(), data);
            assert_eq!(fs::read(stream(&target, suffix)).unwrap(), data);
        }
    }
}

fn sparse_sample(path: &Path, len: u64) {
    use std::{
        io::{Seek, SeekFrom, Write},
        os::windows::io::AsRawHandle,
    };
    use windows::Win32::{
        Foundation::HANDLE,
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE},
    };
    let mut file = fs::File::create_new(path).unwrap();
    let mut n = 0;
    // SAFETY: 仅设置此同步句柄独占新建的测试文件, 输出计数在调用期间有效.
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_SET_SPARSE,
            None,
            0,
            None,
            0,
            Some(&mut n),
            None,
        )
        .unwrap();
    }
    file.write_all(b"start").unwrap();
    file.seek(SeekFrom::Start(len - 3)).unwrap();
    file.write_all(b"end").unwrap();
    file.sync_all().unwrap();
}

fn allocated(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetCompressedFileSizeW, core::PCWSTR};
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut high = 0;
    // SAFETY: NUL 结尾的路径和高位输出均在同步查询期间有效.测试副本远小于 4 GiB.
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), Some(&mut high)) };
    assert_ne!(low, u32::MAX);
    (u64::from(high) << 32) | u64::from(low)
}

#[test]
fn individual_copy_keeps_sparse_data_and_holes() {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;
    let (_root, src, dst, _) = samples(0);
    let path = src.join("测试映像.bin");
    let len = 17 * 1024 * 1024 + 73;
    sparse_sample(&path, len);
    let stream = "测试映像.bin:xfm-extra";
    fs::write(src.join(stream), b"extra").unwrap();
    let c = TaskControl::default();
    let report = execute(&Windows, copy(&dst, vec![path.clone()]), &c, cancel).unwrap();
    let target = dst.join(path.file_name().unwrap());
    assert_eq!(report.files, 1);
    assert_eq!(c.take_undo().items.len(), 1);
    assert_eq!(c.progress().processed_bytes, len);
    assert_eq!(fs::read(&target).unwrap(), fs::read(&path).unwrap());
    assert_eq!(fs::read(dst.join(stream)).unwrap(), b"extra");
    assert_ne!(
        target.metadata().unwrap().file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE.0,
        0
    );
    assert!(allocated(&path) < len / 8);
    assert!(allocated(&target) < len / 8);
}

#[test]
fn readonly_files_keep_streams_attributes_and_sparse_ranges() {
    use std::os::windows::fs::MetadataExt;
    for (len, sparse, stream) in [
        (0, false, false),
        (7001, false, true),
        (16 * 1024 * 1024 + 17, false, false),
        (16 * 1024 * 1024 + 19, false, true),
        (17 * 1024 * 1024 + 73, true, true),
    ] {
        let (_root, src, dst, _) = samples(0);
        let file = src.join("只读.bin");
        let out = dst.join("只读.bin");
        let extra = "只读.bin:xfm-extra";
        let data = [0, 255, 7, 33, 0];
        if sparse {
            sparse_sample(&file, len);
        } else {
            fs::write(&file, vec![53; len as usize]).unwrap();
        }
        if stream {
            fs::write(src.join(extra), data).unwrap();
        }
        let original = file.metadata().unwrap().permissions();
        let mut ro = original.clone();
        ro.set_readonly(true);
        fs::set_permissions(&file, ro).unwrap();
        let before = file.metadata().unwrap();
        let c = TaskControl::default();
        let report = execute(&Windows, copy(&dst, vec![file.clone()]), &c, cancel).unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(c.progress().processed_bytes, len);
        assert_eq!(c.take_undo().items.len(), 1);
        assert_eq!(fs::read(&out).unwrap(), fs::read(&file).unwrap());
        for path in [&file, &out] {
            let info = path.metadata().unwrap();
            assert!(info.permissions().readonly());
            assert_eq!(info.last_write_time(), before.last_write_time());
            assert_eq!(info.creation_time(), before.creation_time());
            if sparse {
                assert!(allocated(path) < len / 8);
            }
            if stream {
                assert_eq!(fs::read(path.with_file_name(extra)).unwrap(), data);
            }
            fs::set_permissions(path, original.clone()).unwrap();
        }
    }
}

#[test]
fn readonly_copy_cancel_does_not_publish_or_change_source() {
    let (_root, src, dst, _) = samples(0);
    let file = src.join("样本.bin");
    let data = vec![19; 17 * 1024 * 1024 + 29];
    fs::write(&file, &data).unwrap();
    let stream = src.join("样本.bin:xfm-extra");
    fs::write(&stream, b"extra").unwrap();
    let original = file.metadata().unwrap().permissions();
    let mut ro = original.clone();
    ro.set_readonly(true);
    fs::set_permissions(&file, ro).unwrap();
    let c = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0 {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    let err = execute(&Windows, copy(&dst, vec![file.clone()]), &c, cancel).unwrap_err();
    assert!(err.is_cancelled());
    assert!(c.take_undo().items.is_empty());
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    assert!(file.metadata().unwrap().permissions().readonly());
    assert_eq!(fs::read(&file).unwrap(), data);
    assert_eq!(fs::read(&stream).unwrap(), b"extra");
    fs::set_permissions(&file, original).unwrap();
}

#[test]
fn individual_copy_sparse_cancel_and_conflict_preserve_both_sides() {
    let (_root, src, dst, _) = samples(0);
    let path = src.join("空洞.bin");
    let target = dst.join("空洞.bin");
    sparse_sample(&path, 20 * 1024 * 1024 + 29);
    let before = fs::read(&path).unwrap();
    let c = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0 {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    let err = execute(&Windows, copy(&dst, vec![path.clone()]), &c, cancel).unwrap_err();
    assert!(err.is_cancelled());
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    assert!(c.take_undo().items.is_empty());
    fs::write(&target, b"original").unwrap();
    let stamp = Windows.inspect(&path).unwrap().stamp;
    assert!(
        Windows
            .begin_copy(&path, stamp, &target, Some(&mut |_| true))
            .is_err()
    );
    assert_eq!(fs::read(target).unwrap(), b"original");
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn short_batches_keep_progress_streams_and_correct_undo_granularity() {
    for count in [3, 4, 31, 32] {
        let (_root, src, dst, files) = samples(count);
        let extra = "0001样本.txt:xfm-test";
        fs::write(src.join(extra), b"extra").unwrap();
        for tree in [false, true] {
            let parent = tempfile::tempdir_in(&dst).unwrap();
            let (sources, output) = if tree {
                (
                    vec![src.clone()],
                    parent.path().join(src.file_name().unwrap()),
                )
            } else {
                (files.clone(), parent.path().to_owned())
            };
            let expected = sources.len();
            let c = TaskControl::default();
            let report = execute(&Windows, copy(parent.path(), sources), &c, cancel).unwrap();
            let progress = c.progress();
            assert_eq!(report.files, count as u64);
            assert_eq!(progress.processed_files, count as u64);
            assert_eq!(progress.total_bytes, Some(progress.processed_bytes));
            assert_eq!(c.take_undo().items.len(), expected);
            if Windows.supports_cached_copy(&dst) && Windows.supports_parallel_copy(&dst) {
                assert_eq!(
                    progress.staged_files,
                    if count < 4 { 0 } else { count as u64 }
                );
            }
            assert_eq!(fs::read(output.join(extra)).unwrap(), b"extra");
            for file in &files {
                assert_eq!(
                    fs::read(output.join(file.file_name().unwrap())).unwrap(),
                    fs::read(file).unwrap()
                );
            }
        }
    }
}

#[test]
fn batch_multiselect_commits_in_order_and_keeps_undo() {
    let (_root, _, dst, files) = samples(530);
    let c = TaskControl::default();
    let report = execute(&Windows, copy(&dst, files.clone()), &c, cancel).unwrap();
    let p = c.progress();
    assert_eq!(
        (report.files, p.completed_roots, p.processed_files),
        (530, 530, 530)
    );
    assert_eq!(p.total_bytes, Some(p.processed_bytes));
    if Windows.supports_parallel_copy(&dst) {
        assert_eq!(p.staged_files, 530);
    }
    assert_eq!(c.take_undo().items.len(), 530);
    for path in files {
        assert_eq!(
            fs::read(dst.join(path.file_name().unwrap())).unwrap(),
            fs::read(path).unwrap()
        );
    }
}

#[test]
fn cached_batch_holds_both_handles_until_validation_and_reports_duplicates() {
    use std::os::windows::fs::MetadataExt;
    let (_root, _, dst, paths) = samples(1);
    let source = &paths[0];
    let mut buffer = xfm_platform::CopyBuffer::default();
    for size in [
        0, 128, 4095, 4096, 65536, 131072, 131073, 524288, 17, 524289,
    ] {
        let payload = vec![0xab; size];
        fs::write(source, &payload).unwrap();
        let stamp = Windows.inspect(source).unwrap().stamp;
        let target = dst.join(size.to_string());
        let file = Windows
            .begin_cached_batch_file(source, stamp, &target, &mut buffer)
            .unwrap();
        assert!(fs::File::options().write(true).open(source).is_err());
        assert!(fs::File::options().write(true).open(&target).is_err());
        file.verify_source(&Windows, stamp).unwrap();
        let mut incorrect = stamp;
        incorrect.bytes += 1;
        assert!(file.verify_source(&Windows, incorrect).is_err());
        drop(file);
        assert!(fs::read(&target).unwrap() == payload);
        assert_eq!(
            source.metadata().unwrap().creation_time(),
            target.metadata().unwrap().creation_time()
        );
        assert_eq!(
            source.metadata().unwrap().last_write_time(),
            target.metadata().unwrap().last_write_time()
        );
        assert!(
            Windows
                .begin_cached_batch_file(source, stamp, &target, &mut buffer)
                .is_err()
        );
    }
}

#[test]
fn cached_batch_preserves_mixed_lengths_auxiliary_streams_and_undo() {
    // 奇数个句柄, 中间一项只应复核并计入进度一次.
    let (_root, src, dst, paths) = samples(65);
    let sizes = [131072, 7, 65537, 0, 4095, 4096, 131071, 65536];
    let mut expected_bytes = 0;
    for (i, path) in paths.iter().enumerate() {
        let size = sizes[i % sizes.len()];
        expected_bytes += size as u64;
        fs::write(path, vec![i as u8; size]).unwrap();
    }
    let name = "0000样本.txt:private";
    fs::write(src.join(name), b"keep stream").unwrap();
    let c = TaskControl::default();
    let report = execute(&Windows, copy(&dst, vec![src.clone()]), &c, cancel).unwrap();
    let dest = dst.join(src.file_name().unwrap());
    assert_eq!(report.files, paths.len() as u64);
    assert_eq!(c.progress().processed_bytes, expected_bytes);
    assert_eq!(c.take_undo().items.len(), 1);
    assert_eq!(fs::read(dest.join(name)).unwrap(), b"keep stream");
    for (i, path) in paths.iter().enumerate() {
        let expected = vec![i as u8; sizes[i % sizes.len()]];
        assert!(fs::read(path).unwrap() == expected);
        assert!(fs::read(dest.join(path.file_name().unwrap())).unwrap() == expected);
    }
}

#[test]
fn tree_combines_zero_large_and_small_files_without_losing_progress() {
    let (_root, src, dst, _) = samples(63);
    let sub = src.join("nested");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("empty"), []).unwrap();
    fs::write(sub.join("large"), vec![44u8; 1024 * 1024 + 1]).unwrap();
    let c = TaskControl::default();
    let r = execute(&Windows, copy(&dst, vec![src.clone()]), &c, cancel).unwrap();
    assert_eq!((r.files, r.directories), (65, 2));
    let p = c.progress();
    assert_eq!(p.total_bytes, Some(p.processed_bytes));
    let out = dst.join(src.file_name().unwrap()).join("nested");
    assert_eq!(fs::metadata(out.join("empty")).unwrap().len(), 0);
    assert_eq!(
        fs::read(out.join("large")).unwrap(),
        vec![44u8; 1024 * 1024 + 1]
    );
    assert_eq!(c.take_undo().items.len(), 1);
}

#[test]
fn late_destination_cannot_be_replaced_by_a_staged_root() {
    let (_root, _, dst, paths) = samples(64);
    let path = dst.join(paths[0].file_name().unwrap());
    let late = path.clone();
    let fired = AtomicBool::new(false);
    let c = TaskControl::with_observer(move |p| {
        if p.processed_bytes > 0 && !fired.swap(true, Ordering::SeqCst) {
            fs::write(&late, b"other").unwrap();
        }
    });
    assert!(execute(&Windows, copy(&dst, paths.clone()), &c, cancel).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"other");
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    assert_eq!(c.progress().completed_roots, 0);
    assert!(c.take_undo().items.is_empty());
}

#[test]
fn observer_cancels_tree_without_publishing_partial_files() {
    let (_root, src, dst, _) = samples(160);
    let c = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0 {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    let err = execute(&Windows, copy(&dst, vec![src.clone()]), &c, cancel).unwrap_err();
    assert!(err.is_cancelled());
    assert_eq!(fs::read_dir(src).unwrap().count(), 160);
    assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
}

#[test]
fn guarded_windows_copy_refuses_a_stale_source_and_existing_output() {
    let (_root, _, dst, paths) = samples(1);
    let src = &paths[0];
    let out = dst.join("leaf");
    let stamp = Windows.inspect(src).unwrap().stamp;
    fs::write(&out, b"kept").unwrap();
    assert!(Windows.begin_copy(src, stamp, &out, None).is_err());
    assert_eq!(fs::read(&out).unwrap(), b"kept");
    fs::write(src, b"changed source data").unwrap();
    let another = dst.join("new");
    assert!(Windows.begin_copy(src, stamp, &another, None).is_err());
    assert!(!another.exists());
}

#[test]
fn copying_a_tree_honors_pause_and_resumes() {
    let (_root, src, dst, _) = samples(100);
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = Mutex::new(Some(tx));
    let c = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0
                && let Some(tx) = tx.lock().unwrap().take()
            {
                weak.upgrade().unwrap().pause(true);
                tx.send(()).unwrap();
            }
        })
    });
    let op = copy(&dst, vec![src]);
    std::thread::scope(|s| {
        let worker = s.spawn(|| execute(&Windows, op, &c, cancel));
        let signal = rx.recv_timeout(Duration::from_secs(10));
        let visible = fs::read_dir(&dst)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name() == "小文件 & 数据");
        c.pause(false);
        signal.unwrap();
        assert!(!visible);
        assert_eq!(worker.join().unwrap().unwrap().files, 100);
    });
}

#[test]
fn preserves_download_marker_on_native_copy() {
    let (_root, _, dst, paths) = samples(1);
    let src = &paths[0];
    let out = dst.join("copy");
    let marker = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    if let Err(error) = fs::write(format!("{}:Zone.Identifier", src.display()), marker) {
        if matches!(
            error.kind(),
            io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
        ) {
            return;
        }
        panic!("{error}");
    }
    let stamp = Windows.inspect(src).unwrap().stamp;
    Windows
        .begin_copy(src, stamp, &out, None)
        .unwrap()
        .finish(&Windows, stamp)
        .unwrap();
    assert_eq!(
        fs::read(format!("{}:Zone.Identifier", out.display())).unwrap(),
        marker
    );
}

#[test]
fn a_conflict_splits_the_batch_without_overwriting_or_reordering() {
    let (_root, _, dst, paths) = samples(97);
    let existing = dst.join(paths[48].file_name().unwrap());
    fs::write(&existing, b"mine").unwrap();
    let c = TaskControl::default();
    let mut calls = 0;
    let report = execute(&Windows, copy(&dst, paths.clone()), &c, |_| {
        calls += 1;
        assert_eq!(c.progress().completed_roots, 48);
        assert!(dst.join(paths[47].file_name().unwrap()).is_file());
        assert!(!dst.join(paths[49].file_name().unwrap()).exists());
        Answer::once(Decision::Skip)
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(report.files, 96);
    assert_eq!(c.take_undo().items.len(), 96);
    assert_eq!(fs::read(existing).unwrap(), b"mine");
    if Windows.supports_parallel_copy(&dst) {
        assert_eq!(c.progress().staged_files, 96)
    }
}

#[test]
fn nested_same_length_change_with_restored_mtime_stops_publication() {
    let (_root, src, dst, _) = samples(0);
    if !Windows.supports_parallel_copy(&dst) {
        return;
    }
    for i in 0..8 {
        let leaf = src.join(format!("小目录 {i}"));
        fs::create_dir_all(leaf.join("empty")).unwrap();
        for j in 0..8 {
            fs::write(leaf.join(format!("{j}.txt")), b"first").unwrap();
        }
    }
    let edited = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&edited);
    let task = TaskControl::with_observer(move |p| {
        if p.staged_files > 0 && !seen.swap(true, Ordering::SeqCst) {
            let path = p.current.as_ref().unwrap();
            let before = Windows.inspect(path).unwrap().stamp;
            let mut file = fs::File::create(path).unwrap();
            io::Write::write_all(&mut file, b"other").unwrap();
            file.set_modified(before.modified.unwrap()).unwrap();
            drop(file);
            let after = Windows.inspect(path).unwrap().stamp;
            assert_eq!(before.id, after.id);
            assert_eq!(before.bytes, after.bytes);
            assert_eq!(before.modified, after.modified);
            assert_ne!(before.changed, after.changed);
        }
    });
    let err = execute(&Windows, copy(&dst, vec![src]), &task, cancel).unwrap_err();
    assert!(!err.is_cancelled());
    assert!(edited.load(Ordering::SeqCst));
    assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
    assert!(task.take_undo().items.is_empty());
}

#[test]
fn changed_completed_member_blocks_publication_of_whole_tree() {
    // 超过元数据分批阈值, 在并发写入和最终源复查之间修改已完成项.
    let count = 256;
    let (_root, src, dst, _) = samples(count);
    let changed = AtomicBool::new(false);
    let c = TaskControl::with_observer(move |p| {
        if p.staged_files > 0 && !changed.swap(true, Ordering::SeqCst) {
            fs::write(
                p.current.as_ref().unwrap(),
                b"the source changed after copying",
            )
            .unwrap();
        }
    });
    if !Windows.supports_parallel_copy(&dst) {
        return;
    }
    let err = execute(&Windows, copy(&dst, vec![src.clone()]), &c, cancel).unwrap_err();
    assert!(!err.is_cancelled());
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    assert_eq!(fs::read_dir(src).unwrap().count(), count);
    assert_eq!(c.progress().completed_roots, 0);
}

#[test]
fn held_source_causes_no_partial_directory_and_releases_all_handles() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_root, src, dst, paths) = samples(96);
    let file = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&paths[36])
        .unwrap();
    let c = TaskControl::default();
    assert!(execute(&Windows, copy(&dst, vec![src.clone()]), &c, cancel).is_err());
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    assert_eq!(c.progress().completed_roots, 0);
    drop(file);
    let ok = execute(
        &Windows,
        copy(&dst, vec![src]),
        &TaskControl::default(),
        cancel,
    )
    .unwrap();
    assert_eq!(ok.files, 96);
}

#[test]
fn cached_native_copies_check_identity_times_streams_and_conflicts() {
    use std::os::windows::fs::MetadataExt;
    let (_root, _, dst, paths) = samples(1);
    let src = &paths[0];
    for len in [0, 1, 4095, 4096, 524288, 1048576] {
        let bytes = vec![len as u8; len];
        fs::write(src, &bytes).unwrap();
        fs::write(format!("{}:private", src.display()), b"sidecar").unwrap();
        let stamp = Windows.inspect(src).unwrap().stamp;
        let out = dst.join(format!("copy {len}"));
        Windows.copy_cached(src, stamp, &out).unwrap();
        assert_eq!(
            fs::read(format!("{}:private", out.display())).unwrap(),
            b"sidecar"
        );
        assert!(fs::read(&out).unwrap() == bytes);
        let from = src.metadata().unwrap();
        let to = out.metadata().unwrap();
        assert_eq!(from.creation_time(), to.creation_time());
        assert_eq!(from.last_write_time(), to.last_write_time());
        assert_ne!(Windows.inspect(&out).unwrap().stamp.id, stamp.id);
        fs::write(&out, b"mine").unwrap();
        assert!(Windows.copy_cached(src, stamp, &out).is_err());
        assert_eq!(fs::read(&out).unwrap(), b"mine");
        fs::write(src, b"changed").unwrap();
        assert!(Windows.copy_cached(src, stamp, &dst.join("late")).is_err());
        assert!(!dst.join("late").exists());
    }
}

#[test]
fn mixed_failure_and_cancellation_never_publish_partial_tree() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_root, src, dst, paths) = samples(129);
    let medium = src.join("medium");
    fs::write(&medium, vec![41; 2 * 1024 * 1024 + 3]).unwrap();
    let large = src.join("large");
    fs::write(&large, vec![27; 16 * 1024 * 1024 + 207]).unwrap();
    let operation = || copy(&dst, vec![src.clone()]);
    for path in [&paths[53], &medium, &large] {
        let held = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap();
        let c = TaskControl::default();
        assert!(execute(&Windows, operation(), &c, cancel).is_err());
        assert_eq!(c.progress().completed_roots, 0);
        assert!(c.take_undo().items.is_empty());
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
        drop(held);
    }
    let control = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let task = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_bytes > 0 {
                task.upgrade().unwrap().cancel();
            }
        })
    });
    assert!(
        execute(&Windows, operation(), &control, cancel)
            .unwrap_err()
            .is_cancelled()
    );
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&src).unwrap().count(), 131);
    let c = TaskControl::default();
    let report = execute(&Windows, operation(), &c, cancel).unwrap();
    assert_eq!(report.files, 131);
    assert_eq!(c.progress().total_bytes, Some(c.progress().processed_bytes));
    assert_eq!(c.take_undo().items.len(), 1);
    let tree = dst.join(src.file_name().unwrap());
    for p in paths.iter().chain([&medium, &large]) {
        assert!(fs::read(p).unwrap() == fs::read(tree.join(p.file_name().unwrap())).unwrap());
    }
}

#[test]
fn medium_batches_preserve_streams_and_commit_only_before_conflict() {
    let (_root, src, dst, files) = samples(13);
    for (i, file) in files.iter().enumerate() {
        fs::write(file, vec![i as u8; 1024 * 1024 + 1 + i]).unwrap();
    }
    let extra = "0008样本.txt:xfm-test";
    fs::write(src.join(extra), b"extra").unwrap();
    let occupied = dst.join(files[10].file_name().unwrap());
    fs::write(&occupied, b"keep").unwrap();
    let c = TaskControl::default();
    let err = execute(&Windows, copy(&dst, files.clone()), &c, |_| {
        assert_eq!(c.progress().completed_roots, 10);
        Answer::once(Decision::Cancel)
    })
    .unwrap_err();
    assert!(err.is_cancelled());
    assert_eq!(c.take_undo().items.len(), 10);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 11);
    assert_eq!(fs::read(occupied).unwrap(), b"keep");
    assert_eq!(fs::read(dst.join(extra)).unwrap(), b"extra");
    for (i, path) in files.iter().enumerate() {
        let contents = fs::read(path).unwrap();
        assert_eq!(contents, vec![i as u8; 1024 * 1024 + 1 + i]);
        if i < 10 {
            assert_eq!(
                fs::read(dst.join(path.file_name().unwrap())).unwrap(),
                contents
            );
        }
    }
}

#[test]
fn owned_reservation_cannot_be_read_or_replaced_before_publication() {
    let (root, _, dst, paths) = samples(1);
    let Some(guard) = Windows.guard_copy_destination(&dst) else {
        return;
    };
    assert!(fs::rename(&dst, root.path().join("moved")).is_err());
    let src = &paths[0];
    let target = dst.join("新副本.txt");
    let data = fs::read(src).unwrap();
    let info = src.metadata().unwrap();
    assert!(Windows.reserve_copy(&target, &info, &[]).is_err());
    assert!(!target.exists());
    let uncommitted = Windows.reserve_copy(&target, &info, &data).unwrap();
    assert!(fs::read(&target).is_err());
    assert!(fs::write(&target, b"other").is_err());
    assert!(Windows.reserve_copy(&target, &info, &data).is_err());
    drop(uncommitted);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    let committed = Windows.reserve_copy(&target, &info, &data).unwrap();
    Windows.publish_copy(&committed).unwrap();
    drop(committed);
    assert_eq!(fs::read(&target).unwrap(), data);
    assert!(Windows.reserve_copy(&target, &info, &data).is_err());
    assert_eq!(fs::read(&target).unwrap(), data);
    drop(guard);
}

#[test]
fn multi_selection_cancel_keeps_only_the_ordered_prefix_and_its_undo() {
    let (_root, _, dst, files) = samples(128);
    if !Windows.supports_cached_copy(&dst) || Windows.guard_copy_destination(&dst).is_none() {
        return;
    }
    for limit in [0, 17] {
        let task = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
            let weak = weak.clone();
            TaskControl::with_observer(move |p| {
                if p.staged_files >= 64 && p.completed_roots == limit {
                    weak.upgrade().unwrap().cancel();
                }
            })
        });
        let result = execute(&Windows, copy(&dst, files.clone()), &task, cancel);
        assert!(result.unwrap_err().is_cancelled());
        assert_eq!(task.progress().completed_roots, limit);
        assert_eq!(task.progress().processed_files, limit as u64);
        let history = task.take_undo();
        assert_eq!(
            (history.committed, history.items.len(), history.issue),
            (limit, limit, None)
        );
        assert_eq!(fs::read_dir(&dst).unwrap().count(), limit);
        for (index, source) in files.iter().enumerate() {
            let data = fs::read(source).unwrap();
            let target = dst.join(source.file_name().unwrap());
            if index < limit {
                assert_eq!(fs::read(target).unwrap(), data);
            } else {
                assert!(!target.exists());
            }
        }
    }
}

#[test]
fn multi_selection_checks_queued_identity_before_writing_and_preserves_streams() {
    use xfm_filesystem::{FileTask, queued_copy_sources};
    let (root, _, dst, paths) = samples(520);
    let stamps = queued_copy_sources(&Windows, &paths, || false).unwrap();
    let (task, job) = FileTask::new(copy(&dst, paths.clone()));
    task.expect_queued_sources(stamps);
    fs::rename(&paths[518], root.path().join("retained")).unwrap();
    fs::write(&paths[518], b"sample518").unwrap();
    assert!(job.run(&Windows).is_err());
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);

    let source = &paths[75];
    let stream = |p: &Path| {
        let mut value = p.as_os_str().to_owned();
        value.push(":xfm-test");
        PathBuf::from(value)
    };
    if let Err(err) = fs::write(stream(source), b"aux") {
        if matches!(
            err.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
        ) {
            return;
        }
        panic!("{err}");
    }
    let target = dst.join(source.file_name().unwrap());
    let control = TaskControl::default();
    let report = execute(&Windows, copy(&dst, paths), &control, cancel).unwrap();
    assert_eq!(report.files, 520);
    assert_eq!(
        control.progress().total_bytes,
        Some(control.progress().processed_bytes)
    );
    assert_eq!(control.take_undo().items.len(), 520);
    assert_eq!(fs::read(stream(&target)).unwrap(), b"aux");
}

#[test]
fn reserved_sizes_keep_bytes_times_and_originals_across_batches() {
    use std::os::windows::fs::MetadataExt;
    let (_root, _, dst, paths) = samples(265);
    let sizes = [0, 3, 16_384, 16_385, 65_536, 131_073, 524_288, 1_048_576];
    for (index, p) in paths.iter().enumerate() {
        if index < sizes.len() || index == 129 || index == 264 {
            fs::write(p, vec![index as u8; sizes[index % sizes.len()]]).unwrap();
        }
    }
    let control = TaskControl::default();
    let result = execute(&Windows, copy(&dst, paths.clone()), &control, cancel).unwrap();
    let progress = control.progress();
    assert_eq!(result.files, paths.len() as u64);
    assert_eq!(progress.completed_roots, paths.len());
    assert_eq!(Some(progress.processed_bytes), progress.total_bytes);
    assert_eq!(control.take_undo().items.len(), paths.len());
    for source in paths {
        let target = dst.join(source.file_name().unwrap());
        assert!(fs::read(&source).unwrap() == fs::read(&target).unwrap());
        let (before, after) = (source.metadata().unwrap(), target.metadata().unwrap());
        assert_eq!(before.creation_time(), after.creation_time());
        assert_eq!(before.last_write_time(), after.last_write_time());
        assert_ne!(
            Windows.inspect(&source).unwrap().stamp.id,
            Windows.inspect(&target).unwrap().stamp.id
        );
    }
}

#[test]
fn tree_reservations_keep_nested_streams_times_and_one_undo_record() {
    let (_root, src, dst, _) = samples(32);
    let leaf = src.join("子目录");
    fs::create_dir_all(leaf.join("空目录")).unwrap();
    let sizes = [0, 1, 65537, 131073, 524288, 1048575, 1048576];
    for (i, n) in sizes.into_iter().enumerate() {
        fs::write(leaf.join(i.to_string()), vec![i as u8; n]).unwrap();
    }
    let marker = "3:Zone.Identifier";
    fs::write(leaf.join(marker), b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    let c = TaskControl::default();
    let r = execute(&Windows, copy(&dst, vec![src.clone()]), &c, cancel).unwrap();
    assert_eq!((r.files, r.directories), (39, 3));
    assert_eq!(c.progress().total_bytes, Some(c.progress().processed_bytes));
    assert_eq!(c.take_undo().items.len(), 1);
    let output = dst.join(src.file_name().unwrap()).join("子目录");
    assert!(output.join("空目录").is_dir());
    assert_eq!(
        fs::read(output.join(marker)).unwrap(),
        fs::read(leaf.join(marker)).unwrap()
    );
    for (i, n) in sizes.into_iter().enumerate() {
        let input = leaf.join(i.to_string());
        let target = output.join(i.to_string());
        let a = fs::metadata(&input).unwrap();
        let b = fs::metadata(&target).unwrap();
        assert_eq!(a.modified().unwrap(), b.modified().unwrap());
        assert_eq!(a.created().unwrap(), b.created().unwrap());
        assert!(fs::read(target).unwrap() == vec![i as u8; n]);
        assert!(fs::read(input).unwrap() == vec![i as u8; n]);
    }
}

#[test]
fn tree_conflict_after_last_staged_file_keeps_the_new_occupant() {
    let (_root, src, dst, paths) = samples(64);
    if !Windows.supports_parallel_copy(&dst) {
        return;
    }
    // 超过单批文件大小限制, 覆盖整树内按文件独立收尾的路径.
    fs::write(src.join("larger.bin"), vec![91; 131073]).unwrap();
    let out = dst.join(src.file_name().unwrap());
    let late = out.clone();
    let fired = AtomicBool::new(false);
    let task = TaskControl::with_observer(move |p| {
        if p.staged_files == 65 && !fired.swap(true, Ordering::SeqCst) {
            fs::create_dir(&late).unwrap();
            fs::write(late.join("保留"), b"other").unwrap();
        }
    });
    assert!(execute(&Windows, copy(&dst, vec![src.clone()]), &task, cancel).is_err());
    assert!(fs::read(src.join("larger.bin")).unwrap() == vec![91; 131073]);
    assert_eq!(fs::read(out.join("保留")).unwrap(), b"other");
    assert_eq!(fs::read_dir(out).unwrap().count(), 1);
    assert_eq!(fs::read_dir(dst).unwrap().count(), 1);
    assert_eq!(task.progress().completed_roots, 0);
    assert!(task.take_undo().items.is_empty());
    for (i, path) in paths.into_iter().enumerate() {
        assert_eq!(fs::read(path).unwrap(), format!("sample{i}").as_bytes());
    }
}
