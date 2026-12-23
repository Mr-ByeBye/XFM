#![cfg(any(windows, target_os = "macos"))]
use std::{fs, path::Path, sync::Arc};
use tempfile::tempdir;
use xfm_core::rename::{Mode, Rule};
use xfm_filesystem::{BatchPlan, BatchSelection, BatchSnapshot, TaskControl};
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Host;
#[cfg(windows)]
use xfm_platform_windows::Windows as Host;

fn plan(dir: &Path, names: &[&str], list: &str) -> BatchPlan {
    let c = TaskControl::default();
    let s = Arc::new(
        BatchSnapshot::capture(&Host, names.iter().map(|n| dir.join(n)).collect(), &c).unwrap(),
    );
    s.preview(
        &Host,
        &Rule {
            mode: Mode::List,
            protect: false,
            ..Default::default()
        },
        list,
        &BatchSelection::default(),
        &c,
    )
    .unwrap()
}
#[test]
fn independent_renames_and_undo_while_copy_is_in_flight() {
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };
    use xfm_filesystem::{Operation, Undo, execute};
    use xfm_platform::FileOps;
    let d = tempdir().unwrap();
    let root = d.path();
    fs::create_dir(root.join("folder")).unwrap();
    fs::create_dir(root.join("out")).unwrap();
    for n in ["one", "two", "folder/child", "source"] {
        fs::write(root.join(n), n).unwrap();
    }
    let (started, rx) = mpsc::channel();
    let (go, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    let once = AtomicBool::new(false);
    let timeout = Duration::from_secs(15);
    let copy = TaskControl::with_observer(move |p| {
        if p.current.is_some() && !once.swap(true, Ordering::Relaxed) {
            started.send(()).unwrap();
            resume.lock().unwrap().recv_timeout(timeout).unwrap();
        }
    });
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            execute(
                &Host,
                Operation::Copy {
                    sources: vec![root.join("source")],
                    parent: root.join("out"),
                },
                &copy,
                |_| panic!("unexpected conflict"),
            )
        });
        rx.recv_timeout(timeout).unwrap();
        let single = TaskControl::default();
        let source = root.join("one");
        let expected = Some(Host.inspect(&source).unwrap().stamp);
        execute(
            &Host,
            Operation::Rename {
                source,
                name: "new".into(),
                expected,
            },
            &single,
            |_| panic!("unexpected conflict"),
        )
        .unwrap();
        let batch = TaskControl::default();
        let changes = plan(root, &["two", "folder"], "second\ndir");
        assert_eq!(changes.rename_paths().count(), 2);
        assert_eq!(changes.execute(&Host, &batch).unwrap(), 2);
        assert_eq!(fs::read(root.join("new")).unwrap(), b"one");
        assert_eq!(fs::read(root.join("second")).unwrap(), b"two");
        assert_eq!(fs::read(root.join("dir/child")).unwrap(), b"folder/child");
        for task in [batch, single] {
            Undo::replay(&Host, &task.take_history(), &TaskControl::default()).unwrap();
        }
        go.send(()).unwrap();
        worker.join().unwrap().unwrap();
    });
    assert_eq!(copy.take_history().len(), 1);
    assert_eq!(fs::read(root.join("out/source")).unwrap(), b"source");
    for n in ["one", "two", "folder/child", "source"] {
        assert_eq!(fs::read(root.join(n)).unwrap(), n.as_bytes());
    }
}

#[test]
fn swaps_and_case_only_renames_preserve_contents() {
    let d = tempdir().unwrap();
    let root = d.path();
    for n in ["a", "b", "中文abc"] {
        fs::write(root.join(n), n).unwrap();
    }
    let p = plan(root, &["a", "b", "中文abc"], "b\na\n中文ABC");
    assert_eq!(fs::read(root.join("a")).unwrap(), b"a");
    let control = TaskControl::default();
    control.watch_paths([root.join("a"), root.join("b")].iter());
    assert_eq!(p.execute(&Host, &control).unwrap(), 3);
    let moved = control.take_changes();
    assert_eq!(moved.len(), 2);
    assert_eq!(moved[&root.join("a")], Some(root.join("b")));
    assert_eq!(moved[&root.join("b")], Some(root.join("a")));
    assert_eq!(fs::read(root.join("a")).unwrap(), b"b");
    assert_eq!(fs::read(root.join("b")).unwrap(), b"a");
    assert!(
        fs::read_dir(root)
            .unwrap()
            .any(|f| f.unwrap().file_name() == "中文ABC")
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}
#[test]
fn rejects_occupied_duplicate_invalid_and_nested_paths() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join("a")).unwrap();
    for n in ["b", "c", "a/sub"] {
        fs::write(d.path().join(n), n).unwrap();
    }
    for list in [
        "c\nz",
        "new\nnew",
        #[cfg(windows)]
        "CON\nb",
        "x/y\nb",
        "..\nb",
        "a\na",
    ] {
        let p = plan(d.path(), &["a", "b"], list);
        assert!(p.errors() > 0, "{list}");
        assert!(p.execute(&Host, &TaskControl::default()).is_err());
    }
    for list in ["new\nNEW", "a\nA"] {
        let p = plan(d.path(), &["a", "b"], list);
        assert_eq!(p.errors() > 0, d.path().join("A").exists(), "{list}");
    }
    assert!(plan(d.path(), &["a", "a/sub"], "dir\nfile").errors() > 0);
    assert!(d.path().join("a/sub").exists());
}
#[test]
fn cancellation_or_late_collision_restores_originals() {
    for trigger in [1, 3, 0] {
        let d = tempdir().unwrap();
        let root = d.path().to_owned();
        for n in ["a", "b"] {
            fs::write(root.join(n), n).unwrap();
        }
        let p = plan(&root, &["a", "b"], "x\ny");
        if trigger == 0 {
            fs::write(root.join("y"), "later").unwrap();
        }
        let c: Arc<TaskControl> = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
            let weak = weak.clone();
            TaskControl::with_observer(move |pr| {
                if trigger != 0 && pr.processed_files == trigger {
                    weak.upgrade().unwrap().cancel()
                }
            })
        });
        assert!(p.execute(&Host, &c).is_err());
        for n in ["a", "b"] {
            assert_eq!(fs::read_to_string(root.join(n)).unwrap(), n);
        }
        assert!(!root.join("x").exists());
        if trigger == 0 {
            assert_eq!(fs::read(root.join("y")).unwrap(), b"later");
        }
        assert_eq!(
            fs::read_dir(root).unwrap().count(),
            2 + usize::from(trigger == 0)
        );
    }
}
#[test]
fn rejects_stale_source_before_any_rename() {
    let d = tempdir().unwrap();
    for n in ["a", "b"] {
        fs::write(d.path().join(n), n).unwrap();
    }
    let p = plan(d.path(), &["a", "b"], "x\ny");
    fs::write(d.path().join("b"), "changed").unwrap();
    assert!(p.execute(&Host, &TaskControl::default()).is_err());
    assert_eq!(fs::read(d.path().join("b")).unwrap(), b"changed");
    assert_eq!(fs::read(d.path().join("a")).unwrap(), b"a");
}
#[test]
fn collision_during_commit_never_overwrites_a_new_file() {
    let d = tempdir().unwrap();
    for n in ["a", "b"] {
        fs::write(d.path().join(n), n).unwrap();
    }
    let p = plan(d.path(), &["a", "b"], "x\ny");
    let path = d.path().join("y");
    let c = TaskControl::with_observer(move |pr| {
        if pr.processed_files == 3 {
            fs::write(&path, "late").unwrap();
        }
    });
    assert!(p.execute(&Host, &c).is_err());
    assert_eq!(fs::read(d.path().join("y")).unwrap(), b"late");
    assert_eq!(fs::read(d.path().join("a")).unwrap(), b"a");
    assert_eq!(fs::read(d.path().join("b")).unwrap(), b"b");
}
#[test]
fn rollback_keeps_original_in_recovery_if_old_name_is_reused() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("a"), b"original").unwrap();
    fs::write(dir.join("b"), b"other").unwrap();
    let batch = plan(dir, &["a", "b"], "x\ny");
    let original_path = dir.join("a");
    let destination = dir.join("y");
    let control = TaskControl::with_observer(move |progress| {
        if progress.processed_files == 3 {
            // 已提交 x, 外部程序此时同时占用下一项的目标和第一项的原名
            for path in [&original_path, &destination] {
                use std::io::Write;
                fs::File::create_new(path)
                    .unwrap()
                    .write_all(b"external")
                    .unwrap();
            }
        }
    });
    let message = batch.execute(&Host, &control).unwrap_err();
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"external");
    assert_eq!(fs::read(dir.join("y")).unwrap(), b"external");
    assert_eq!(fs::read(dir.join("b")).unwrap(), b"other");
    assert!(!dir.join("x").exists());
    let recovery = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.is_dir())
        .unwrap();
    assert_eq!(fs::read(recovery.join("a")).unwrap(), b"original");
    assert!(message.contains(recovery.file_name().unwrap().to_str().unwrap()));
    assert!(!message.contains("未修改或已还原"));
}

#[test]
fn selection_order_and_manual_changes_across_directories() {
    let d = tempdir().unwrap();
    let c = TaskControl::default();
    fs::create_dir(d.path().join("sub")).unwrap();
    let paths = ["a.jpg", "skip.jpg", "sub/c.jpg", "d.jpg"].map(|n| d.path().join(n));
    for p in &paths {
        fs::write(p, "ok").unwrap();
    }
    let s = Arc::new(BatchSnapshot::capture(&Host, paths.into(), &c).unwrap());
    let mut order = [0, 1, 2, 3];
    s.sort(&mut order, xfm_filesystem::BatchSort::Name);
    assert_eq!(order, [0, 2, 3, 1]);
    s.sort(&mut order, xfm_filesystem::BatchSort::Reverse);
    assert_eq!(order, [1, 3, 2, 0]);
    let opts = BatchSelection {
        order: vec![2, 1, 0, 3],
        excluded: [1].into(),
        manual: [(3, "新名.jpg".into())].into(),
    };
    let plan = s
        .preview(
            &Host,
            &Rule {
                mode: Mode::Template,
                template: "{n:3}".into(),
                ..Default::default()
            },
            "",
            &opts,
            &c,
        )
        .unwrap();
    assert_eq!(plan.execute(&Host, &c).unwrap(), 3);
    for n in ["002.jpg", "skip.jpg", "sub/001.jpg", "新名.jpg"] {
        assert!(d.path().join(n).exists());
    }
}
#[test]
fn folder_rename_preserves_nested_files_and_handles_locks() {
    let d = tempdir().unwrap();
    let dir = d.path();
    fs::create_dir(dir.join("v1.0")).unwrap();
    fs::write(dir.join("v1.0/child"), b"inside").unwrap();
    fs::write(dir.join("b"), b"locked").unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join("b"))
            .unwrap();
        let p = plan(dir, &["v1.0", "b"], "版本\nx");
        assert!(p.execute(&Host, &TaskControl::default()).is_err());
        assert_eq!(fs::read(dir.join("v1.0/child")).unwrap(), b"inside");
        drop(file);
    }
    let p = plan(dir, &["v1.0", "b"], "版本\nx");
    assert_eq!(p.execute(&Host, &TaskControl::default()).unwrap(), 2);
    assert_eq!(fs::read(dir.join("版本/child")).unwrap(), b"inside");
}
#[test]
#[ignore = "Release 模式下测量批量重命名预览"]
fn batch_preview_timing() {
    use std::time::Instant;
    let d = tempdir().unwrap();
    let c = TaskControl::default();
    let paths: Vec<_> = (0..10000)
        .map(|i| d.path().join(format!("IMG_{i}.jpg")))
        .collect();
    for p in &paths {
        fs::File::create_new(p).unwrap();
    }
    let start = Instant::now();
    let s = Arc::new(BatchSnapshot::capture(&Host, paths, &c).unwrap());
    println!("snapshot {:?}", start.elapsed());
    for _ in 0..3 {
        let start = Instant::now();
        let p = s
            .preview(
                &Host,
                &Rule {
                    mode: Mode::Template,
                    template: "照片_{n:5}".into(),
                    ..Default::default()
                },
                "",
                &Default::default(),
                &c,
            )
            .unwrap();
        assert_eq!(p.count(), 10000);
        assert_eq!(p.errors(), 0);
        println!("preview {:?}", start.elapsed());
    }
}

#[test]
fn editing_list_does_not_adopt_a_replacement_file() {
    let d = tempdir().unwrap();
    let c = TaskControl::default();
    let a = d.path().join("a");
    let b = d.path().join("b");
    fs::write(&a, "original").unwrap();
    let first = BatchSnapshot::capture(&Host, vec![a.clone()], &c).unwrap();
    fs::rename(&a, d.path().join("old")).unwrap();
    fs::write(&a, "replacement").unwrap();
    fs::write(&b, "appended").unwrap();
    let next = Arc::new(
        BatchSnapshot::rebuild(&Host, vec![a.clone(), b.clone()], &c, Some(&first)).unwrap(),
    );
    let rule = Rule {
        mode: Mode::List,
        protect: false,
        ..Default::default()
    };
    let plan = next
        .preview(
            &Host,
            &rule,
            "third\nfourth",
            &BatchSelection::default(),
            &c,
        )
        .unwrap();
    assert!(plan.execute(&Host, &c).is_err());
    assert_eq!(fs::read_to_string(a).unwrap(), "replacement");
    assert_eq!(fs::read_to_string(b).unwrap(), "appended");
}

#[test]
fn edited_list_renames_files_and_folder_across_directories_without_numbering_exclusions() {
    let d = tempdir().unwrap();
    let c = TaskControl::default();
    let a = d.path().join("a.jpg");
    let b = d.path().join("b.jpg");
    let folder = d.path().join("folder");
    let other = d.path().join("other");
    let image = other.join("a.jpg");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(folder.join("keep.txt"), "child").unwrap();
    for path in [&a, &b, &image] {
        fs::write(path, "picture").unwrap();
    }
    let first = BatchSnapshot::capture(&Host, vec![a.clone(), b.clone()], &c).unwrap();
    let next = Arc::new(
        BatchSnapshot::rebuild(
            &Host,
            vec![a.clone(), b.clone(), folder, image],
            &c,
            Some(&first),
        )
        .unwrap(),
    );
    let selection = BatchSelection {
        order: vec![3, 1, 0, 2],
        excluded: [1].into(),
        ..Default::default()
    };
    let plan = next
        .preview(
            &Host,
            &Rule {
                mode: Mode::Template,
                template: "{n:3}".into(),
                ..Default::default()
            },
            "",
            &selection,
            &c,
        )
        .unwrap();
    assert_eq!(plan.count(), 3);
    assert_eq!(plan.execute(&Host, &c).unwrap(), 3);
    assert!(other.join("001.jpg").exists());
    assert!(b.exists());
    assert!(d.path().join("002.jpg").exists());
    assert!(d.path().join("003/keep.txt").exists());
}
