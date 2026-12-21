use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use xfm_filesystem::{
    Answer, Decision, MovePlan, Operation, OperationError, Report, TaskControl, execute,
};
use xfm_platform::{FileOps, InspectedFile, LinkKind};
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Native;
#[cfg(windows)]
use xfm_platform_windows::Windows as Native;

// 仅由显式验证脚本传入独立临时小卷. 源和目标均在新建的临时子目录中
#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires an isolated small test volume"]
fn small_volume_rejects_copy_and_cross_device_move() {
    use std::os::unix::fs::MetadataExt;
    let mount = PathBuf::from(std::env::var_os("XFM_TEST_SMALL_VOLUME").unwrap());
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir_in(&mount).unwrap();
    assert_ne!(
        source.path().metadata().unwrap().dev(),
        target.path().metadata().unwrap().dev()
    );
    let available = Native.available_bytes(target.path()).unwrap();
    assert!(available < 48 * 1024 * 1024);
    let file = source.path().join("small-volume.bin");
    fs::File::create_new(&file)
        .unwrap()
        .set_len(48 * 1024 * 1024)
        .unwrap();
    for moving in [false, true] {
        let result = if moving {
            run(&Native, &file, target.path(), Decision::Cancel)
        } else {
            execute(
                &Native,
                Operation::Copy {
                    sources: vec![file.clone()],
                    parent: target.path().into(),
                },
                &TaskControl::default(),
                |_| Answer::once(Decision::Cancel),
            )
        };
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::StorageFull);
        assert_eq!(file.metadata().unwrap().len(), 48 * 1024 * 1024);
        assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);
        eprintln!(
            "XFM_SMALL_VOLUME available={available} moving={moving} source_intact=true target_empty=true"
        );
    }
}

fn run(
    ops: &dyn FileOps,
    from: &Path,
    to: &Path,
    decision: Decision,
) -> Result<Report, OperationError> {
    let plan = MovePlan::prepare(ops, vec![from.to_owned()], to)?;
    execute(ops, Operation::Move(plan), &TaskControl::default(), |_| {
        Answer::once(decision)
    })
}

#[test]
fn same_volume_conflicts_skip_cancel_keep_both_and_no_overwrite() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("目标");
    let from = root.path().join("甲 乙.txt");
    fs::create_dir(&dir).unwrap();
    fs::write(&from, "源").unwrap();
    let dest = dir.join("甲 乙.txt");
    fs::write(&dest, "保留").unwrap();
    assert_eq!(
        run(&Native, &from, &dir, Decision::Skip).unwrap().skipped,
        1
    );
    for decision in [Decision::Cancel, Decision::Replace] {
        assert!(
            run(&Native, &from, &dir, decision)
                .unwrap_err()
                .is_cancelled()
        );
        assert!(from.exists());
    }
    assert_eq!(
        run(&Native, &from, &dir, Decision::KeepBoth).unwrap().files,
        1
    );
    assert!(!from.exists());
    assert_eq!(fs::read_to_string(dest).unwrap(), "保留");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[cfg(windows)]
#[test]
fn automatic_drag_stays_on_verified_volume_and_never_recycles_on_a_surprise_boundary() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("目标");
    let from = root.path().join("示例.pdf");
    fs::create_dir(&dir).unwrap();
    fs::write(&from, b"pdf").unwrap();
    assert!(MovePlan::same_volume_hint(
        &Native,
        std::slice::from_ref(&from),
        &dir
    ));
    assert!(!MovePlan::same_volume_hint(&Native, &[], &dir));
    assert!(!MovePlan::same_volume_hint(
        &Native,
        std::slice::from_ref(&from),
        &root.path().join("absent")
    ));
    let plan = MovePlan::prepare(&Native, vec![from.clone()], &dir).unwrap();
    assert!(plan.same_local_volume());
    assert_eq!(plan.cross_volume_count(), 0);
    let boundary = TwoVolumes {
        bin: root.path().join("bin"),
        fail_recycle: false,
        damage: false,
    };
    let plan = plan.local_only().unwrap();
    let result = execute(
        &boundary,
        Operation::Move(plan),
        &TaskControl::default(),
        |_| panic!(),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&from).unwrap(), b"pdf");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    assert!(!boundary.bin.exists());
}

#[test]
fn watched_folder_tracks_actual_keep_both_name_and_skips() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("资料");
    let to = root.path().join("目标");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(to.join("资料")).unwrap();
    let path = folder.join("notes");
    fs::write(&path, "marked").unwrap();
    let control = TaskControl::default();
    control.watch_paths(std::iter::once(&path));
    for choice in [Decision::Skip, Decision::KeepBoth] {
        let plan = MovePlan::prepare(&Native, vec![folder.clone()], &to).unwrap();
        execute(&Native, Operation::Move(plan), &control, |_| {
            Answer::once(choice)
        })
        .unwrap();
        let changes = control.take_changes();
        if choice == Decision::Skip {
            assert!(changes.is_empty());
        } else {
            let dest = changes[&folder].as_ref().unwrap();
            assert_ne!(dest, &to.join("资料"));
            assert_eq!(fs::read_to_string(dest.join("notes")).unwrap(), "marked");
        }
    }
}

#[test]
fn stale_source_nested_selection_and_self_move_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dst");
    let from = root.path().join("src");
    fs::create_dir(&from).unwrap();
    fs::create_dir(&dir).unwrap();
    let file = from.join("item");
    fs::write(&file, "a").unwrap();
    assert!(MovePlan::prepare(&Native, vec![file.clone(), from.clone()], &dir).is_err());
    assert!(MovePlan::prepare(&Native, vec![from.clone()], &from).is_err());
    let plan = MovePlan::prepare(&Native, vec![file.clone()], &dir).unwrap();
    fs::write(&file, "changed").unwrap();
    assert!(
        execute(
            &Native,
            Operation::Move(plan),
            &TaskControl::default(),
            |_| panic!()
        )
        .is_err()
    );
    assert!(file.exists());
    assert!(run(&Native, &from, &dir, Decision::Cancel).is_ok());
    assert_eq!(fs::read(dir.join("src/item")).unwrap(), b"changed");
}

#[test]
fn replaced_destination_is_rejected_while_queued() {
    let root = tempfile::tempdir().unwrap();
    let to = root.path().join("dest");
    let from = root.path().join("item");
    fs::create_dir(&to).unwrap();
    fs::write(&from, b"test").unwrap();
    let plan = MovePlan::prepare(&Native, vec![from.clone()], &to).unwrap();
    fs::rename(&to, root.path().join("old")).unwrap();
    fs::create_dir(&to).unwrap();
    assert!(
        execute(
            &Native,
            Operation::Move(plan),
            &TaskControl::default(),
            |_| panic!()
        )
        .is_err()
    );
    assert!(from.exists() && !to.join("item").exists());
}

#[test]
fn retry_position_accounts_for_duplicate_sources() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("to");
    fs::create_dir(&parent).unwrap();
    let a = root.path().join("a");
    let b = root.path().join("b");
    fs::write(&a, b"a").unwrap();
    fs::write(&b, b"b").unwrap();
    fs::write(parent.join("b"), b"keep").unwrap();
    let control = TaskControl::default();
    let copy = Operation::Copy {
        sources: vec![a.clone(), a, b],
        parent: parent.clone(),
    };
    assert!(
        execute(&Native, copy, &control, |_| Answer::once(Decision::Cancel))
            .unwrap_err()
            .is_cancelled()
    );
    assert_eq!(control.progress().completed_roots, 2);
    assert_eq!(fs::read(parent.join("a")).unwrap(), b"a");
    assert_eq!(fs::read(parent.join("b")).unwrap(), b"keep");
}

#[test]
fn pause_can_be_cancelled_or_resumed() {
    for cancel in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("out");
        fs::create_dir(&dir).unwrap();
        let from = root.path().join("a");
        fs::write(&from, b"x").unwrap();
        let plan = MovePlan::prepare(&Native, vec![from.clone()], &dir).unwrap();
        let task = Arc::new(TaskControl::default());
        task.pause(true);
        let worker = task.clone();
        let job = std::thread::spawn(move || {
            execute(&Native, Operation::Move(plan), &worker, |_| panic!())
        });
        std::thread::sleep(Duration::from_millis(40));
        assert!(!job.is_finished() && from.exists());
        if cancel {
            task.cancel()
        } else {
            task.pause(false)
        }
        assert_eq!(job.join().unwrap().is_err(), cancel);
        assert_eq!(from.exists(), cancel);
    }
}

// 用临时目录模拟跨卷错误及回收站, 绝不写入用户回收站
struct TwoVolumes {
    bin: PathBuf,
    fail_recycle: bool,
    damage: bool,
}

#[test]
fn cross_volume_move_keeps_source_on_deep_changes_before_recycling() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use xfm_filesystem::{TransferPhase, Undo, UndoIssue};

    for change in ["none", "extra", "replace", "missing", "edit"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let source = root.join("album");
        let to = root.join("destination");
        let target = to.join("album (2)");
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::create_dir_all(to.join("album")).unwrap();
        fs::write(source.join("sub/first"), b"original").unwrap();
        fs::write(source.join("second"), b"second").unwrap();
        fs::write(to.join("album/existing"), b"keep").unwrap();
        let mut ops = TwoVolumes {
            bin: root.join("bin"),
            damage: false,
            fail_recycle: false,
        };
        let sub = target.join("sub");
        let saved = root.join("saved");
        let injected = AtomicBool::new(false);
        let task = TaskControl::with_observer(move |progress| {
            if progress.phase != TransferPhase::Recycling || injected.swap(true, Ordering::Relaxed)
            {
                return;
            }
            let first = sub.join("first");
            assert_eq!(fs::read(&first).unwrap(), b"original");
            match change {
                "extra" => fs::write(sub.join("external"), b"outside").unwrap(),
                "replace" => {
                    fs::rename(&first, &saved).unwrap();
                    fs::write(&first, b"replaced").unwrap();
                }
                "missing" => fs::rename(&first, &saved).unwrap(),
                "edit" => fs::write(&first, b"outside edit").unwrap(),
                _ => {}
            }
        });
        let plan = MovePlan::prepare(&ops, vec![source.clone()], &to).unwrap();
        let result = execute(&ops, Operation::Move(plan), &task, |_| {
            Answer::once(Decision::KeepBoth)
        });
        let batch = task.take_undo();
        assert_eq!(batch.committed, 1);
        if change == "none" {
            result.unwrap();
            assert_eq!(fs::read(ops.bin.join("sub/first")).unwrap(), b"original");
            ops.bin = root.join("undo-bin");
            let replay = Undo::replay(&ops, &batch.items, &TaskControl::default());
            assert_eq!(batch.issue, None);
            replay.unwrap();
            assert_eq!(fs::read(source.join("sub/first")).unwrap(), b"original");
            assert!(!target.exists());
        } else {
            assert_eq!(batch.issue, Some(UndoIssue::Unverified), "{change}");
            assert_eq!((batch.captured, batch.items.len()), (0, 0));
            assert!(result.is_err(), "{change}");
            assert_eq!(fs::read(source.join("sub/first")).unwrap(), b"original");
            assert!(target.is_dir() && !ops.bin.exists());
            if change == "extra" {
                assert_eq!(fs::read(target.join("sub/external")).unwrap(), b"outside");
            }
        }
        assert_eq!(fs::read(to.join("album/existing")).unwrap(), b"keep");
    }
}

#[test]
fn cross_volume_keep_both_replays_the_original_name_only_after_verification() {
    use xfm_filesystem::Undo;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let from = root.join("from");
    let to = root.join("to");
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    let source = from.join("a.txt");
    let namesake = to.join("a.txt");
    fs::write(&source, b"source").unwrap();
    fs::write(&namesake, b"preserve").unwrap();
    let mut ops = TwoVolumes {
        bin: root.join("first-bin"),
        fail_recycle: false,
        damage: false,
    };
    let task = TaskControl::default();
    let plan = MovePlan::prepare(&ops, vec![source.clone()], &to).unwrap();
    execute(&ops, Operation::Move(plan), &task, |_| {
        Answer::once(Decision::KeepBoth)
    })
    .unwrap();
    let mut history = task.take_history();
    assert_eq!(history.len(), 1);
    let alternate = history[0].path().to_owned();
    assert_ne!(alternate, namesake);
    assert_eq!(fs::read(&alternate).unwrap(), b"source");
    ops.bin = root.join("undo-bin");

    // 原名重新被占用及已发布后回收失败时都必须保留移动后的原件.
    fs::write(&source, b"later").unwrap();
    assert!(Undo::replay_pending(&ops, &mut history, &task).is_err());
    assert_eq!(fs::read(&source).unwrap(), b"later");
    fs::rename(&source, from.join("later.txt")).unwrap();
    ops.fail_recycle = true;
    assert!(Undo::replay_pending(&ops, &mut history, &task).is_err());
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert!(!ops.bin.exists());
    assert_eq!(fs::read(&alternate).unwrap(), b"source");
    assert_eq!(history.len(), 1);
    fs::rename(&source, from.join("published.txt")).unwrap();
    ops.fail_recycle = false;
    Undo::replay_pending(&ops, &mut history, &task).unwrap();
    assert!(history.is_empty() && !alternate.exists());
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert_eq!(fs::read(&ops.bin).unwrap(), b"source");

    let redo = task.take_history();
    ops.bin = root.join("redo-bin");
    Undo::replay(&ops, &redo, &task).unwrap();
    assert_eq!(fs::read(&alternate).unwrap(), b"source");
    assert_eq!(fs::read(&namesake).unwrap(), b"preserve");
    assert!(!source.exists());
}
#[test]
fn space_shortfall_precedes_staging_and_respects_skip_and_rename() {
    let root = tempfile::tempdir().unwrap();
    let ops = TwoVolumes {
        bin: root.path().join("bin"),
        fail_recycle: true,
        damage: false,
    };
    let dir = root.path().join("quota-test");
    fs::create_dir(&dir).unwrap();
    let path = root.path().join("source");
    fs::write(&path, b"12345").unwrap();
    let copy = || Operation::Copy {
        sources: vec![path.clone()],
        parent: dir.clone(),
    };
    for error in [
        execute(&ops, copy(), &TaskControl::default(), |_| panic!()).unwrap_err(),
        run(&ops, &path, &dir, Decision::Cancel).unwrap_err(),
    ] {
        assert!(error.to_string().contains("还差 2 字节"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"12345");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }
    fs::write(dir.join("source"), b"keep").unwrap();
    assert_eq!(
        execute(&ops, copy(), &TaskControl::default(), |_| Answer::once(
            Decision::Skip
        ))
        .unwrap()
        .skipped,
        1
    );
    assert_eq!(fs::read(dir.join("source")).unwrap(), b"keep");
    let plan = MovePlan::prepare(&ops, vec![path.clone()], &dir).unwrap();
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    assert!(plan.retarget(&ops, &other).is_ok());
    fs::write(&path, b"changed").unwrap();
    assert!(plan.retarget(&ops, &other).is_err());
    let same = root.path().join("real-volume-source");
    fs::write(&same, b"12345").unwrap();
    run(&ops, &same, &dir, Decision::Cancel).unwrap();
    assert_eq!(fs::read(dir.join("real-volume-source")).unwrap(), b"12345");
}
impl FileOps for TwoVolumes {
    fn available_bytes(&self, path: &Path) -> Option<u64> {
        (path.file_name()? == "quota-test").then_some(3)
    }
    fn inspect(&self, path: &Path) -> io::Result<InspectedFile> {
        Native.inspect(path)
    }
    fn inspect_open_file(&self, file: &fs::File) -> io::Result<InspectedFile> {
        Native.inspect_open_file(file)
    }
    fn open_source(&self, path: &Path) -> io::Result<fs::File> {
        Native.open_source(path)
    }
    fn create_link(&self, value: &Path, path: &Path, kind: LinkKind) -> io::Result<()> {
        Native.create_link(value, path, kind)
    }
    #[cfg(target_os = "macos")]
    fn copy_move_metadata(&self, src: &Path, dst: &Path) -> io::Result<()> {
        Native.copy_move_metadata(src, dst)
    }
    fn check_move_attributes(&self, path: &Path) -> io::Result<()> {
        Native.check_move_attributes(path)
    }
    #[cfg(windows)]
    fn move_zone(
        &self,
        path: &Path,
        expected: xfm_platform::FileStamp,
    ) -> io::Result<Option<Vec<u8>>> {
        Native.move_zone(path, expected)
    }
    #[cfg(windows)]
    fn write_move_zone(
        &self,
        path: &Path,
        expected: xfm_platform::FileStamp,
        data: &[u8],
    ) -> io::Result<()> {
        Native.write_move_zone(path, expected, data)
    }
    fn rename_exclusive(&self, src: &Path, dst: &Path) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        if src.file_name().is_some_and(|s| s == "racing-target") {
            return Err(io::Error::from_raw_os_error(libc::EEXIST));
        }
        if src.file_name().is_some_and(|s| s == "real-volume-source") {
            return Native.rename_exclusive(src, dst);
        }
        if src.file_name().is_some_and(|s| s == "item") {
            Native.rename_exclusive(src, dst)?;
            if self.damage && dst.is_file() {
                #[cfg(windows)]
                fs::write(zone_path(dst), b"modified")?;
            } else if self.damage {
                fs::write(dst.join("file"), b"bad")?;
            }
            Ok(())
        } else {
            Err(io::ErrorKind::CrossesDevices.into())
        }
    }
    fn recycle(&self, path: &Path) -> io::Result<()> {
        if self.fail_recycle {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Native.rename_exclusive(path, &self.bin)
    }
}
#[test]
fn moving_folder_reports_chunk_progress_and_catches_same_size_corruption() {
    use xfm_filesystem::TransferPhase;
    for corrupt in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        let target = root.path().join("dest");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&target).unwrap();
        for i in 0..5 {
            fs::write(folder.join(i.to_string()), vec![i; 2 * 1024 * 1024]).unwrap();
        }
        let plan = MovePlan::prepare(&Native, vec![folder.clone()], &target).unwrap();
        let ops = TwoVolumes {
            bin: root.path().join("bin"),
            damage: false,
            fail_recycle: false,
        };
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = events.clone();
        let out = target.clone();
        let injected = std::sync::atomic::AtomicBool::new(false);
        let control = TaskControl::with_observer(move |p| {
            if corrupt
                && p.phase == TransferPhase::Verifying
                && !injected.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                let stage = fs::read_dir(&out).unwrap().next().unwrap().unwrap().path();
                fs::write(stage.join("item/0"), vec![9u8; 2 * 1024 * 1024]).unwrap();
            }
            log.lock()
                .unwrap()
                .push((p.phase, p.processed_bytes, p.verified_bytes, p.total_bytes));
        });
        let result = execute(&ops, Operation::Move(plan), &control, |_| panic!());
        assert_eq!(result.is_err(), corrupt);
        assert_eq!(folder.exists(), corrupt);
        assert_eq!(target.join("folder").exists(), !corrupt);
        let log = events.lock().unwrap();
        let mb = 1024 * 1024;
        assert!(log.contains(&(TransferPhase::Copying, mb, 0, Some(10 * mb))));
        assert!(log.contains(&(TransferPhase::Verifying, 10 * mb, mb, Some(10 * mb))));
        assert_eq!(
            log.contains(&(TransferPhase::Recycling, 10 * mb, 10 * mb, Some(10 * mb))),
            !corrupt
        );
    }
}

#[test]
fn cancelling_after_publication_preserves_source_and_warns_about_both_copies() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("test.bin");
    let folder = root.path().join("dest");
    fs::write(&source, b"keep both").unwrap();
    fs::create_dir(&folder).unwrap();
    let ops = TwoVolumes {
        bin: root.path().join("bin"),
        damage: false,
        fail_recycle: false,
    };
    let plan = MovePlan::prepare(&ops, vec![source.clone()], &folder).unwrap();
    let control = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.phase == xfm_filesystem::TransferPhase::Recycling {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    let error = execute(&ops, Operation::Move(plan), &control, |_| panic!()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(error.action.contains("检查两处"));
    assert!(!error.is_cancelled());
    assert_eq!(fs::read(source).unwrap(), b"keep both");
    assert_eq!(fs::read(folder.join("test.bin")).unwrap(), b"keep both");
    assert!(!ops.bin.exists());
    assert_eq!(control.progress().processed_files, 0);
}

#[test]
fn cross_volume_recycles_only_verified_sources() {
    for (damage, fail_recycle) in [(false, false), (false, true), (true, false)] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("out");
        let from = root.path().join("src");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&from).unwrap();
        fs::write(from.join("file"), b"abc").unwrap();
        let ops = TwoVolumes {
            bin: root.path().join("bin"),
            damage,
            fail_recycle,
        };
        let result = run(&ops, &from, &dir, Decision::Cancel);
        assert_eq!(result.is_err(), damage || fail_recycle, "{result:?}");
        assert_eq!(from.exists(), damage || fail_recycle);
        assert_eq!(ops.bin.exists(), !damage && !fail_recycle);
        if !damage {
            assert_eq!(fs::read(dir.join("src/file")).unwrap(), b"abc");
        }
    }
}
#[cfg(target_os = "macos")]
#[test]
fn staged_move_preserves_mac_extended_attribute() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("out");
    let from = root.path().join("sample");
    fs::create_dir(&dir).unwrap();
    fs::write(&from, b"data").unwrap();
    let src = CString::new(from.as_os_str().as_bytes()).unwrap();
    let dst = CString::new(dir.join("sample").as_os_str().as_bytes()).unwrap();
    let key = c"com.xfm.test";
    let value = b"test-value";
    // 路径和属性名均以 NUL 结尾, 缓冲区长度与系统调用参数一致
    let status = unsafe {
        libc::setxattr(
            src.as_ptr(),
            key.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    assert_eq!(status, 0);
    let ops = TwoVolumes {
        bin: root.path().join("bin"),
        damage: false,
        fail_recycle: false,
    };
    run(&ops, &from, &dir, Decision::Cancel).unwrap();
    let mut actual = [0u8; 10];
    // 仅在系统成功返回完整长度后比较属性
    let count = unsafe {
        libc::getxattr(
            dst.as_ptr(),
            key.as_ptr(),
            actual.as_mut_ptr().cast(),
            actual.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    assert_eq!(count, 10);
    assert_eq!(&actual, value);
}

#[cfg(target_os = "macos")]
#[test]
fn mac_existing_target_error_does_not_trigger_copy_and_recycle() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("out");
    let from = root.path().join("racing-target");
    fs::create_dir(&dir).unwrap();
    fs::write(&from, b"abc").unwrap();
    let ops = TwoVolumes {
        bin: root.path().join("bin"),
        damage: false,
        fail_recycle: false,
    };
    assert!(run(&ops, &from, &dir, Decision::Cancel).is_err());
    assert!(from.exists() && !dir.join("racing-target").exists() && !ops.bin.exists());
}
#[cfg(windows)]
fn zone_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

#[cfg(windows)]
#[test]
fn downloaded_pdf_keeps_marker_and_does_not_recycle_on_marker_damage() {
    for damage in [false, true] {
        let source = tempfile::tempdir().unwrap();
        let dir = source.path().join("dest");
        fs::create_dir(&dir).unwrap();
        let file = source.path().join("下载 1.pdf");
        let marker = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        fs::write(&file, b"%PDF-1.4").unwrap();
        fs::write(zone_path(&file), marker).unwrap();
        let ops = TwoVolumes {
            bin: source.path().join("bin"),
            fail_recycle: false,
            damage,
        };
        let result = run(&ops, &file, &dir, Decision::Cancel);
        let dest = dir.join("下载 1.pdf");
        if damage {
            assert!(result.is_err() && !ops.bin.exists() && file.exists());
            assert_eq!(fs::read(zone_path(&file)).unwrap(), marker);
        } else {
            result.unwrap();
            assert!(ops.bin.exists() && !file.exists());
            assert_eq!(fs::read(zone_path(&dest)).unwrap(), marker);
        }
        assert_eq!(fs::read(&dest).unwrap(), b"%PDF-1.4");
    }
}

#[cfg(windows)]
#[test]
fn extra_data_stream_aborts_before_publication() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("out");
    let from = root.path().join("src");
    fs::create_dir(&dir).unwrap();
    fs::write(&from, b"abc").unwrap();
    if fs::write(root.path().join("src:tag"), b"extra").is_err() {
        return;
    }
    let ops = TwoVolumes {
        bin: root.path().join("bin"),
        damage: false,
        fail_recycle: false,
    };
    assert!(run(&ops, &from, &dir, Decision::Cancel).is_err());
    assert!(from.exists() && !dir.join("src").exists());
}
#[cfg(windows)]
#[test]
fn migration_archives_both_profiles_without_leaving_portable_files() {
    use xfm_filesystem::{SessionStore, profile::Profile};
    let source = tempfile::tempdir().unwrap();
    let target = match std::env::var_os("XFM_MOVE_TEST_TEMP") {
        Some(dir) => {
            let tmp = tempfile::tempdir_in(dir).unwrap();
            assert_ne!(
                Native.inspect(source.path()).unwrap().stamp.id.0,
                Native.inspect(tmp.path()).unwrap().stamp.id.0
            );
            tmp
        }
        None => tempfile::tempdir().unwrap(),
    };
    let exe = source.path().join("app");
    let portable = exe.join("config");
    let local = target.path().join("XFM");
    let (store, load) = SessionStore::open(&portable).unwrap();
    store.save(&load.session).unwrap();
    drop(store);
    fs::write(exe.join("XFM.exe"), b"fixture").unwrap();
    fs::create_dir_all(portable.join("search/deep")).unwrap();
    fs::create_dir_all(local.join("migration-backups/earlier")).unwrap();
    fs::write(local.join("migration-backups/earlier/keep"), b"retained").unwrap();
    fs::write(local.join("session.json"), b"old").unwrap();
    let cache = "search/deep/index.bin";
    let payload = vec![0x57; 128 * 1024 + 33];
    fs::write(portable.join(cache), &payload).unwrap();
    let resolve = || Profile::resolve(Some(local.clone()), Some(portable.clone()), None).unwrap();
    for fail in [true, false] {
        let profile = resolve();
        assert!(profile.portable && profile.inspect().unwrap());
        assert!(profile.request(load.session.clone(), true));
        // 回收仅用测试源卷的隔离目录, 不写入真实回收站.
        let ops = TwoVolumes {
            bin: source.path().join("bin"),
            damage: false,
            fail_recycle: fail,
        };
        let moved = profile.after_shutdown(&ops).unwrap();
        if fail {
            assert!(moved.is_err());
            assert_eq!(fs::read(local.join("session.json")).unwrap(), b"old");
            assert_eq!(fs::read(portable.join(cache)).unwrap(), payload);
        } else {
            moved.unwrap();
            assert!(!resolve().portable);
            assert_eq!(fs::read_dir(&exe).unwrap().count(), 1);
            assert_eq!(fs::read(exe.join("XFM.exe")).unwrap(), b"fixture");
            assert_eq!(fs::read(ops.bin.join(cache)).unwrap(), payload);
        }
    }
    let history = local.join("migration-backups");
    assert_eq!(fs::read(history.join("earlier/keep")).unwrap(), b"retained");
    let latest = fs::read_dir(&history)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|d| d.join("user/session.json").exists())
        .unwrap();
    assert_eq!(fs::read(latest.join("user/session.json")).unwrap(), b"old");
    assert_eq!(
        fs::read(latest.join("config").join(cache)).unwrap(),
        payload
    );
    assert!(!latest.join("user/migration-backups").exists());
}

#[cfg(windows)]
#[test]
#[ignore = "需要在不同卷上指定第二个临时目录"]
fn real_windows_volumes() {
    let source = tempfile::tempdir().unwrap();
    let second = std::env::var_os("XFM_MOVE_TEST_TEMP").unwrap();
    let target = tempfile::tempdir_in(second).unwrap();
    assert_ne!(
        Native.inspect(source.path()).unwrap().stamp.id.0,
        Native.inspect(target.path()).unwrap().stamp.id.0
    );
    let file = source.path().join("real-volume-source");
    let size = if std::env::var_os("XFM_MOVE_BENCH").is_some() {
        256
    } else {
        3
    };
    let payload = vec![0x57; size * 1024 * 1024 + 301];
    fs::write(&file, &payload).unwrap();
    let marker = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    fs::write(zone_path(&file), marker).unwrap();
    let plan = MovePlan::prepare(&Native, vec![file.clone()], target.path()).unwrap();
    assert_eq!(plan.cross_volume_count(), 1);
    assert!(!plan.same_local_volume());
    assert!(!MovePlan::same_volume_hint(
        &Native,
        std::slice::from_ref(&file),
        target.path()
    ));
    let ops = TwoVolumes {
        bin: source.path().join("recover"),
        damage: false,
        fail_recycle: false,
    };
    let start = std::time::Instant::now();
    run(&ops, &file, target.path(), Decision::Cancel).unwrap();
    eprintln!("move-{size}MiB: {:?}", start.elapsed());
    assert_eq!(
        fs::read(target.path().join("real-volume-source")).unwrap(),
        payload
    );
    assert_eq!(fs::read(ops.bin).unwrap(), payload);
    assert_eq!(
        fs::read(zone_path(&target.path().join("real-volume-source"))).unwrap(),
        marker
    );
    assert!(!file.exists());

    // 保留同名目标, 真实跨卷移回原名. 只把回收站替换为源文件所在卷的临时目录
    let existing = target.path().join("real-volume-source");
    let second_payload = b"second source";
    fs::write(&file, second_payload).unwrap();
    fs::write(zone_path(&file), marker).unwrap();
    let mut ops = TwoVolumes {
        bin: source.path().join("second-bin"),
        damage: false,
        fail_recycle: false,
    };
    let task = TaskControl::default();
    let plan = MovePlan::prepare(&ops, vec![file.clone()], target.path()).unwrap();
    assert_eq!(plan.cross_volume_count(), 1);
    execute(&ops, Operation::Move(plan), &task, |_| {
        Answer::once(Decision::KeepBoth)
    })
    .unwrap();
    let undo = task.take_history();
    assert_eq!(undo.len(), 1);
    let alternate = undo[0].path().to_owned();
    assert_ne!(alternate, existing);
    assert_eq!(fs::read(&alternate).unwrap(), second_payload);
    ops.bin = target.path().join("undo-bin");
    xfm_filesystem::Undo::replay(&ops, &undo, &task).unwrap();
    assert!(!alternate.exists());
    assert_eq!(fs::read(&file).unwrap(), second_payload);
    assert_eq!(fs::read(zone_path(&file)).unwrap(), marker);
    let redo = task.take_history();
    assert_eq!(redo.len(), 1);
    ops.bin = source.path().join("redo-bin");
    xfm_filesystem::Undo::replay(&ops, &redo, &task).unwrap();
    assert!(!file.exists());
    assert_eq!(fs::read(&alternate).unwrap(), second_payload);
    assert_eq!(fs::read(zone_path(&alternate)).unwrap(), marker);
    assert_eq!(fs::read(&existing).unwrap(), payload);
}
