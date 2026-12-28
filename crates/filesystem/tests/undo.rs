#![cfg(windows)]
// 只在独立临时目录中测试. 所有回收请求都由 Probe 截获, 不调用系统回收站.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_filesystem::{
    Answer, BatchSelection, BatchSnapshot, CreateKind, CreationPlan, Decision, MovePlan, Operation,
    PortableCopy, TaskControl, Undo, UndoBatch, UndoIssue, execute,
};
use xfm_platform::{ExportFiles, ExportItem, FileOps, InspectedFile, LinkKind, PortableEntry};
use xfm_platform_windows::Windows;

struct Probe {
    root: PathBuf,
    recycled: Mutex<Vec<PathBuf>>,
    cancel: Option<Arc<TaskControl>>,
    cancel_restore: Option<Arc<TaskControl>>,
    fail_stamp: bool,
    on_publish: Option<fn(&Path) -> io::Result<()>>,
    replace_on_recycle: bool,
    _tmp: tempfile::TempDir,
}

impl Probe {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        Self {
            root: tmp.path().canonicalize().unwrap(),
            recycled: Default::default(),
            cancel: None,
            cancel_restore: None,
            fail_stamp: false,
            on_publish: None,
            replace_on_recycle: false,
            _tmp: tmp,
        }
    }

    fn create(&self, names: &str, task: &TaskControl) -> UndoBatch {
        let op = Operation::CreatePaths {
            parent: self.root.clone(),
            plan: CreationPlan::parse(names, CreateKind::File).unwrap(),
        };
        let report = execute(self, op, task, |_| Answer::once(Decision::Cancel)).unwrap();
        assert_eq!(report.files as usize, names.lines().count());
        task.take_undo()
    }

    fn assert_blocked(&self, batch: UndoBatch) {
        assert_eq!(batch.issue, Some(UndoIssue::Unverified));
        assert!(batch.items.is_empty());
        assert!(Undo::replay(self, &batch.items, &TaskControl::default()).is_err());
        assert!(self.recycled.lock().unwrap().is_empty());
    }
}
impl FileOps for Probe {
    fn move_zone(
        &self,
        path: &Path,
        stamp: xfm_platform::FileStamp,
    ) -> io::Result<Option<Vec<u8>>> {
        Windows.move_zone(path, stamp)
    }
    fn check_move_attributes(&self, path: &Path) -> io::Result<()> {
        Windows.check_move_attributes(path)
    }
    fn guard_directory(&self, path: &Path) -> io::Result<File> {
        Windows.guard_directory(path)
    }
    fn inspect(&self, path: &Path) -> io::Result<InspectedFile> {
        if let Some(control) = &self.cancel
            && path.file_name().is_some_and(|name| name == "stop.txt")
        {
            control.cancel();
        }
        Windows.inspect(path)
    }
    fn inspect_open_file(&self, file: &File) -> io::Result<InspectedFile> {
        if self.fail_stamp {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Windows.inspect_open_file(file)
    }
    fn open_source(&self, path: &Path) -> io::Result<File> {
        Windows.open_source(path)
    }
    fn rename_exclusive(&self, a: &Path, b: &Path) -> io::Result<()> {
        assert!(a.starts_with(&self.root) && b.starts_with(&self.root));
        Windows.rename_exclusive(a, b)?;
        if let Some(hook) = self.on_publish
            && b.starts_with(self.root.join("output"))
        {
            hook(b)?;
        }
        Ok(())
    }
    fn create_link(&self, _: &Path, _: &Path, _: LinkKind) -> io::Result<()> {
        unreachable!()
    }
    fn recycle_tracked(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        if path.file_name().is_some_and(|n| n == "simulate-late") {
            fs::write(path.join("late.txt"), b"late")?;
        }
        let mut calls = self.recycled.lock().unwrap();
        let target = self.root.join(format!("bin-{}", calls.len()));
        self.rename_exclusive(path, &target)?;
        calls.push(path.to_owned());
        if self.replace_on_recycle {
            fs::write(path, b"replacement")?;
        }
        Ok(Some(target))
    }
    fn restore_recycled(&self, path: &Path, dest: &Path) -> io::Result<()> {
        self.rename_exclusive(path, dest)?;
        if let Some(stop) = &self.cancel_restore {
            stop.cancel();
        }
        Ok(())
    }
}

#[test]
fn small_nested_copy_snapshot_matches_handles_and_protects_later_edits() {
    for edit in [false, true] {
        let probe = Probe::new();
        let source = probe.root.join("源");
        let out = probe.root.join("output");
        let relative = Path::new("层 1/层 2/文件.bin");
        fs::create_dir_all(source.join(relative).parent().unwrap()).unwrap();
        fs::create_dir(&out).unwrap();
        fs::write(source.join(relative), b"first").unwrap();
        let task = TaskControl::default();
        execute(
            &Windows,
            Operation::Copy {
                sources: vec![source.clone()],
                parent: out.clone(),
            },
            &task,
            |_| Answer::once(Decision::Cancel),
        )
        .unwrap();
        let batch = task.take_undo();
        assert_eq!(batch.items.len(), 1);
        let target = out.join("源").join(relative);
        if edit {
            fs::write(&target, b"other").unwrap();
        }
        // Probe 用句柄复核 Windows 记录的快照, 所有回收请求只进入测试目录.
        let result = Undo::replay(&probe, &batch.items, &TaskControl::default());
        if edit {
            assert!(result.is_err());
            assert!(probe.recycled.lock().unwrap().is_empty());
            assert_eq!(fs::read(target).unwrap(), b"other");
        } else {
            result.unwrap();
            assert_eq!(probe.recycled.lock().unwrap().len(), 1);
            assert_eq!(
                fs::read(probe.root.join("bin-0").join(relative)).unwrap(),
                b"first"
            );
        }
        assert_eq!(fs::read(source.join(relative)).unwrap(), b"first");
    }
}

#[test]
fn changed_during_creation_invalidates_the_whole_batch() {
    for replacement in [false, true] {
        let p = Probe::new();
        let path = p.root.join("first.txt");
        let edited = path.clone();
        let once = AtomicBool::new(false);
        let task = TaskControl::with_observer(move |progress| {
            if progress.processed_files == 1 && !once.swap(true, Ordering::Relaxed) {
                let old = Windows.inspect(&edited).unwrap().stamp;
                if replacement {
                    fs::rename(&edited, edited.with_extension("original")).unwrap();
                    File::create_new(&edited).unwrap();
                } else {
                    fs::write(&edited, b"external change").unwrap();
                }
                let now = Windows.inspect(&edited).unwrap().stamp;
                assert_eq!(old.id != now.id, replacement);
                assert_ne!(old, now);
            }
        });
        let batch = p.create("first.txt\nother.txt", &task);
        assert_eq!((batch.committed, batch.captured), (2, 1));
        p.assert_blocked(batch);
        assert!(path.exists() && p.root.join("other.txt").exists());
    }
}

#[test]
fn missing_file_receipt_is_not_replaced_by_a_fresh_path_snapshot() {
    let mut p = Probe::new();
    p.fail_stamp = true;
    let batch = p.create("first.txt", &TaskControl::default());
    assert_eq!((batch.committed, batch.captured), (1, 0));
    p.assert_blocked(batch);
}

#[test]
fn creation_failure_only_captures_what_was_really_committed() {
    let p = Probe::new();
    let other = p.root.join("second");
    let racing_path = other.clone();
    let task = TaskControl::with_observer(move |progress| {
        if progress.processed_files == 1 {
            fs::write(&racing_path, b"already occupied").unwrap();
        }
    });
    let op = Operation::CreatePaths {
        parent: p.root.clone(),
        plan: CreationPlan::parse("first\nsecond", CreateKind::File).unwrap(),
    };
    assert!(execute(&p, op, &task, |_| Answer::once(Decision::Cancel)).is_err());
    let batch = task.take_undo();
    assert_eq!((batch.committed, batch.captured), (1, 1));
    Undo::replay(&p, &batch.items, &TaskControl::default()).unwrap();
    assert_eq!(
        p.recycled.lock().unwrap().as_slice(),
        [p.root.join("first")]
    );
    assert_eq!(fs::read(other).unwrap(), b"already occupied");
}

#[test]
fn copy_replay_uses_the_staged_tree_and_identity() {
    for change in ["none", "external", "replace"] {
        let mut p = Probe::new();
        let source = p.root.join("source");
        let parent = p.root.join("output");
        let target = parent.join("source");
        fs::create_dir_all(source.join("deep")).unwrap();
        fs::write(source.join("deep/original"), b"original").unwrap();
        fs::create_dir(&parent).unwrap();
        p.on_publish = match change {
            "external" => Some(|dst| fs::write(dst.join("deep/added"), b"external")),
            "replace" => Some(|dst| {
                fs::rename(dst, dst.with_extension("saved"))?;
                fs::create_dir_all(dst.join("deep"))?;
                fs::write(dst.join("deep/original"), b"replaced")
            }),
            _ => None,
        };
        let task = TaskControl::default();
        let op = Operation::Copy {
            sources: vec![source.clone()],
            parent,
        };
        execute(&p, op, &task, |_| Answer::once(Decision::Cancel)).unwrap();
        let batch = task.take_undo();
        if change == "none" {
            assert_eq!(batch.items.len(), 1, "{batch:?}");
            Undo::replay(&p, &batch.items, &task).unwrap();
            assert!(!target.exists());
            assert_eq!(p.recycled.lock().unwrap().as_slice(), [target]);
        } else {
            assert!(Undo::replay(&p, &batch.items, &task).is_err());
            assert!(p.recycled.lock().unwrap().is_empty());
            if change == "external" {
                assert_eq!(fs::read(target.join("deep/added")).unwrap(), b"external");
            } else {
                assert_eq!(batch.issue, Some(UndoIssue::Unverified));
                assert_eq!(fs::read(target.join("deep/original")).unwrap(), b"replaced");
            }
        }
        assert_eq!(fs::read(source.join("deep/original")).unwrap(), b"original");
    }
}

// 复制使用真实 Windows 实现, 仅在撤销阶段由 Probe 把回收请求限制在临时目录内.
#[test]
fn cached_directory_replay_after_writeback_checks_for_foreign_edits() {
    for count in [64, 1025] {
        let probe = Probe::new();
        let source = probe.root.join("source");
        fs::create_dir(&source).unwrap();
        if !Windows.supports_cached_copy(&source) {
            return;
        }
        for i in 0..count {
            fs::write(source.join(i.to_string()), [i as u8; 4096]).unwrap();
        }
        for action in ["normal", "added", "edited"] {
            let parent = probe.root.join(action);
            let target = parent.join("source");
            fs::create_dir(&parent).unwrap();
            let control = TaskControl::default();
            let copy = Operation::Copy {
                sources: vec![source.clone()],
                parent,
            };
            execute(&Windows, copy, &control, |_| Answer::once(Decision::Cancel)).unwrap();
            let batch = control.take_undo();
            assert_eq!(batch.items.len(), 1);
            let existing = target.join("0");
            File::options()
                .write(true)
                .open(&existing)
                .unwrap()
                .sync_all()
                .unwrap();
            let changed = if action == "added" {
                target.join("extra")
            } else {
                existing
            };
            if action != "normal" {
                fs::write(&changed, b"keep me").unwrap();
            }
            let calls = probe.recycled.lock().unwrap().len();
            let result = Undo::replay(&probe, &batch.items, &TaskControl::default());
            if action == "normal" {
                result.unwrap();
                assert!(!target.exists());
                assert_eq!(probe.recycled.lock().unwrap().len(), calls + 1);
            } else {
                assert!(result.is_err());
                assert_eq!(probe.recycled.lock().unwrap().len(), calls);
                assert_eq!(fs::read(changed).unwrap(), b"keep me");
            }
            assert_eq!(fs::metadata(source.join("0")).unwrap().len(), 4096);
        }
    }
}

#[test]
fn new_tree_and_empty_file_are_reversible_but_rechecked_before_replay() {
    for edit in [false, true] {
        let p = Probe::new();
        let task = TaskControl::default();
        let batch = p.create("a/b/c.txt\nsecond.txt", &task);
        assert_eq!(batch.items.len(), 2, "{batch:?}");
        let path = p.root.join("a/b/c.txt");
        if edit {
            fs::write(&path, b"after").unwrap();
            assert!(Undo::replay(&p, &batch.items, &task).is_err());
            assert_eq!(fs::read(path).unwrap(), b"after");
            assert!(p.recycled.lock().unwrap().is_empty());
        } else {
            Undo::replay(&p, &batch.items, &task).unwrap();
            assert!(!path.exists());
            let redo = task.take_undo();
            assert_eq!(redo.items.len(), 2, "{redo:?}");
            Undo::replay(&p, &redo.items, &task).unwrap();
            assert!(path.is_file() && p.root.join("second.txt").is_file());
            assert_eq!(task.take_history().len(), 2);
        }
    }
}

struct Folder {
    root: PathBuf,
    mutation: &'static str,
}
impl ExportFiles for Folder {
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        Ok([
            ("album", true),
            ("album\\sub", true),
            ("album\\sub\\one.txt", false),
            ("album\\two.txt", false),
        ]
        .iter()
        .enumerate()
        .map(|(i, &(relative, folder))| ExportItem {
            relative: relative.into(),
            entry: PortableEntry {
                id: i.to_string(),
                name: relative.rsplit('\\').next().unwrap().into(),
                folder,
                available: true,
                bytes: (!folder).then_some(1),
                modified: None,
                capacity: None,
                free: None,
            },
        })
        .collect())
    }
    fn stream(
        &self,
        item: &PortableEntry,
        _: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        if item.name == "two.txt" {
            let first = self.root.join("album/sub/one.txt");
            assert_eq!(fs::read(&first)?, b"A");
            match self.mutation {
                "extra" => fs::write(
                    self.root.join("album/sub/external.txt"),
                    b"not from manifest",
                )?,
                "missing" => fs::rename(&first, self.root.join("saved.txt"))?,
                "replace" => {
                    fs::rename(&first, self.root.join("saved.txt"))?;
                    fs::write(&first, b"B")?;
                }
                "edit" => fs::write(&first, b"changed")?,
                _ => {}
            }
        }
        out.write_all(b"A")
    }
}
#[test]
fn virtual_directory_requires_exact_committed_members() {
    for mutation in ["none", "extra", "missing", "replace", "edit"] {
        let p = Probe::new();
        let task = TaskControl::default();
        let files = Arc::new(Folder {
            root: p.root.clone(),
            mutation,
        });
        let op = Operation::Portable(PortableCopy::virtual_files(files, p.root.clone()));
        let report = execute(&p, op, &task, |_| Answer::once(Decision::Cancel)).unwrap();
        assert_eq!((report.directories, report.files), (2, 2));
        let batch = task.take_undo();
        if mutation == "none" {
            assert_eq!(batch.items.len(), 1, "{batch:?}");
            Undo::replay(&p, &batch.items, &task).unwrap();
            assert_eq!(
                p.recycled.lock().unwrap().as_slice(),
                [p.root.join("album")]
            );
        } else {
            p.assert_blocked(batch);
            assert!(p.root.join("album/two.txt").exists());
        }
    }
}

fn rename_batch(p: &Probe, task: &TaskControl, n: usize) -> UndoBatch {
    let mut selection = BatchSelection::default();
    let mut inputs = Vec::new();
    for i in 0..n {
        let path = p.root.join(format!("old_{i:04}"));
        File::create_new(&path).unwrap();
        inputs.push(path);
        selection.manual.insert(i, format!("new_{i:04}"));
    }
    let snapshot = Arc::new(BatchSnapshot::capture(p, inputs, task).unwrap());
    let plan = snapshot
        .preview(p, &Default::default(), "", &selection, task)
        .unwrap();
    assert_eq!(plan.execute(p, task).unwrap(), n);
    task.take_undo()
}
#[test]
fn batches_below_and_at_the_receipt_limit_remain_complete() {
    for n in [2047, 2048] {
        let probe = Probe::new();
        let names = (0..n)
            .map(|i| format!("entry-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let batch = probe.create(&names, &TaskControl::default());
        assert_eq!(batch.issue, None);
        assert_eq!(
            (batch.committed, batch.captured, batch.items.len()),
            (n, n, n)
        );
    }
}

#[test]
fn undo_rename_never_renews_proof_after_external_edit() {
    for edited in [false, true] {
        let probe = Probe::new();
        let source = probe.root.join("file");
        fs::write(&source, b"original").unwrap();
        let mut prior = Undo::created(&probe, &source).unwrap();
        if edited {
            let original = probe.inspect(&source).unwrap().stamp;
            std::thread::sleep(std::time::Duration::from_millis(20));
            fs::write(&source, b"modified").unwrap();
            fs::set_times(
                &source,
                fs::FileTimes::new().set_modified(original.modified.unwrap()),
            )
            .unwrap();
            assert_ne!(
                probe.inspect(&source).unwrap().stamp.changed,
                original.changed
            );
        }
        let task = TaskControl::default();
        execute(
            &probe,
            Operation::Rename {
                source: source.clone(),
                name: "renamed".into(),
                expected: None,
            },
            &task,
            |_| Answer::once(Decision::Cancel),
        )
        .unwrap();
        let forward = task.take_history();
        Undo::replay(&probe, &forward, &task).unwrap();
        let inverse = task.take_history();
        prior.follow_replay(&inverse[0]);
        let result = Undo::replay(&probe, &[prior], &task);
        assert_eq!(result.is_err(), edited);
        if edited {
            assert_eq!(fs::read(source).unwrap(), b"modified");
        }
    }
}

#[test]
fn directory_snapshot_over_limit_has_no_partial_receipt() {
    let probe = Probe::new();
    let source = probe.root.join("source");
    fs::create_dir(&source).unwrap();
    for i in 0..8193 {
        File::create_new(source.join(i.to_string())).unwrap();
    }
    let task = TaskControl::default();
    let operation = Operation::Rename {
        source,
        name: "renamed".into(),
        expected: None,
    };
    execute(&probe, operation, &task, |_| Answer::once(Decision::Cancel)).unwrap();
    let batch = task.take_undo();
    assert_eq!(batch.issue, Some(UndoIssue::Limit));
    assert_eq!(
        (batch.committed, batch.captured, batch.items.len()),
        (1, 0, 0)
    );
    assert_eq!(
        fs::read_dir(probe.root.join("renamed")).unwrap().count(),
        8193
    );
}

#[test]
fn same_volume_directory_changes_never_adopt_new_children_after_publish() {
    for operation in ["rename", "batch", "move"] {
        let mut p = Probe::new();
        let out = p.root.join("output");
        fs::create_dir(&out).unwrap();
        let source = if operation == "move" {
            p.root.join("after")
        } else {
            out.join("before")
        };
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::write(source.join("sub/original"), b"original").unwrap();
        p.on_publish = Some(|dst| {
            if dst.file_name().is_some_and(|n| n == "after") {
                fs::write(dst.join("sub/external"), b"outside")?;
            }
            Ok(())
        });
        let task = TaskControl::default();
        if operation == "batch" {
            let snapshot =
                Arc::new(BatchSnapshot::capture(&p, vec![source.clone()], &task).unwrap());
            let mut selection = BatchSelection::default();
            selection.manual.insert(0, "after".to_owned());
            let plan = snapshot
                .preview(&p, &Default::default(), "", &selection, &task)
                .unwrap();
            plan.execute(&p, &task).unwrap();
        } else {
            let op = if operation == "rename" {
                Operation::Rename {
                    source: source.clone(),
                    name: "after".into(),
                    expected: None,
                }
            } else {
                Operation::Move(MovePlan::prepare(&p, vec![source.clone()], &out).unwrap())
            };
            execute(&p, op, &task, |_| Answer::once(Decision::Cancel)).unwrap();
        }
        let batch = task.take_undo();
        assert_eq!(batch.committed, 1);
        p.on_publish = None;
        assert!(
            Undo::replay(&p, &batch.items, &task).is_err(),
            "{operation}"
        );
        assert!(!source.exists());
        assert_eq!(
            fs::read(out.join("after/sub/external")).unwrap(),
            b"outside"
        );
    }
}

#[test]
fn cancelled_snapshot_before_rename_preserves_source_and_records_no_commit() {
    let mut p = Probe::new();
    let source = p.root.join("before");
    let task = Arc::new(TaskControl::default());
    p.cancel = Some(task.clone());
    fs::create_dir(&source).unwrap();
    fs::write(source.join("stop.txt"), b"original").unwrap();
    let operation = Operation::Rename {
        source,
        name: "after".into(),
        expected: None,
    };
    let error = execute(&p, operation, &task, |_| Answer::once(Decision::Cancel)).unwrap_err();
    assert!(error.is_cancelled());
    let batch = task.take_undo();
    assert_eq!(batch.issue, None);
    assert_eq!(
        (batch.committed, batch.captured, batch.items.len()),
        (0, 0, 0)
    );
    assert_eq!(
        fs::read(p.root.join("before/stop.txt")).unwrap(),
        b"original"
    );
    assert!(!p.root.join("after").exists());
    assert!(p.recycled.lock().unwrap().is_empty());
}

#[test]
fn rename_2049_does_not_offer_silent_partial_replay() {
    let p = Probe::new();
    let task = TaskControl::default();
    let batch = rename_batch(&p, &task, 2049);
    assert_eq!((batch.committed, batch.captured), (2049, 2048));
    assert_eq!(batch.issue, Some(UndoIssue::Limit));
    assert!(batch.items.is_empty());
    assert!(Undo::replay(&p, &batch.items, &task).is_err());
    assert!(
        fs::read_dir(&p.root).unwrap().all(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("new_"))
    );
}

#[test]
fn cancellation_during_tree_validation_issues_no_recycle() {
    let mut p = Probe::new();
    let mut items = p
        .create("a/stop.txt\na/next.txt", &TaskControl::default())
        .items;
    let cancel = Arc::new(TaskControl::default());
    p.cancel = Some(cancel.clone());
    assert!(Undo::replay_pending(&p, &mut items, &cancel).is_err());
    assert_eq!((cancel.progress().completed_roots, items.len()), (0, 1));
    assert!(p.recycled.lock().unwrap().is_empty());
    p.cancel = None;
    Undo::replay_pending(&p, &mut items, &TaskControl::default()).unwrap();
    assert!(items.is_empty());
}

#[test]
fn cancelled_replay_keeps_only_unfinished_entries() {
    let p = Probe::new();
    let mut items = p.create("first\nsecond", &TaskControl::default()).items;
    let task = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |progress| {
            if progress.completed_roots == 1 {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    assert!(Undo::replay_pending(&p, &mut items, &task).is_err());
    assert_eq!((task.progress().completed_roots, items.len()), (1, 1));
    assert_eq!(items[0].path(), p.root.join("first"));
    assert_eq!(task.take_history().len(), 1);
    Undo::replay_pending(&p, &mut items, &TaskControl::default()).unwrap();
    assert!(items.is_empty());
    assert_eq!(p.recycled.lock().unwrap().len(), 2);
}

#[test]
fn error_after_one_recycle_does_not_retry_the_committed_item() {
    let p = Probe::new();
    let mut items = p.create("first\nsecond", &TaskControl::default()).items;
    let path = p.root.join("first");
    let task = TaskControl::with_observer(move |progress| {
        if progress.completed_roots == 1 {
            fs::write(&path, b"outside edit").unwrap();
        }
    });
    assert!(Undo::replay_pending(&p, &mut items, &task).is_err());
    assert_eq!((task.progress().completed_roots, items.len()), (1, 1));
    assert_eq!(items[0].path(), p.root.join("first"));
    assert_eq!(fs::read(items[0].path()).unwrap(), b"outside edit");
    assert_eq!(task.take_undo().items.len(), 1);
    assert!(Undo::replay_pending(&p, &mut items, &TaskControl::default()).is_err());
    assert_eq!(
        p.recycled.lock().unwrap().as_slice(),
        [p.root.join("second")]
    );
}

#[test]
fn post_commit_replacement_is_not_retried_or_offered_for_redo() {
    let mut p = Probe::new();
    let mut items = p.create("first\nsecond", &TaskControl::default()).items;
    p.replace_on_recycle = true;
    let task = TaskControl::default();
    assert!(Undo::replay_pending(&p, &mut items, &task).is_err());
    assert_eq!((task.progress().completed_roots, items.len()), (1, 1));
    assert_eq!(items[0].path(), p.root.join("first"));
    let inverse = task.take_undo();
    assert_eq!(inverse.issue, Some(UndoIssue::Unverified));
    assert_eq!((inverse.committed, inverse.items.len()), (1, 0));
    p.replace_on_recycle = false;
    Undo::replay_pending(&p, &mut items, &TaskControl::default()).unwrap();
    assert_eq!(fs::read(p.root.join("second")).unwrap(), b"replacement");
    assert_eq!(p.recycled.lock().unwrap().len(), 2);
}

#[test]
fn cancelled_batch_rename_restores_names_and_keeps_retryable_receipts() {
    let p = Probe::new();
    let mut items = rename_batch(&p, &TaskControl::default(), 3).items;
    let task = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |progress| {
            if progress.processed_files == 4 {
                weak.upgrade().unwrap().cancel();
            }
        })
    });
    assert!(Undo::replay_pending(&p, &mut items, &task).is_err());
    assert_eq!((task.progress().completed_roots, items.len()), (0, 3));
    assert!(task.take_history().is_empty());
    Undo::replay_pending(&p, &mut items, &TaskControl::default()).unwrap();
    assert!(items.is_empty());
    for i in 0..3 {
        assert!(p.root.join(format!("old_{i:04}")).is_file());
    }
}

#[test]
fn grouped_copy_captures_every_branch_and_refuses_changed_leaf() {
    for edit in [false, true] {
        let probe = Probe::new();
        let src = probe.root.join("分组 源");
        let out = probe.root.join("out");
        fs::create_dir_all(&out).unwrap();
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for i in 0..13 {
            let dir = src.join(format!("组{i}")).join("目录");
            fs::create_dir_all(dir.join("空")).unwrap();
            for n in 0..5 {
                fs::write(dir.join(format!("file{n}")), [i, n]).unwrap();
            }
            fs::set_times(&dir, fs::FileTimes::new().set_modified(time)).unwrap();
        }
        let stream = Path::new("组2/目录/file1:detail");
        fs::write(src.join(stream), b"aux").unwrap();
        // 非批量项与并行目录混排.
        fs::write(src.join("large"), vec![55; 1024 * 1024 + 7]).unwrap();
        let task = TaskControl::default();
        let r = execute(
            &Windows,
            Operation::Copy {
                sources: vec![src.clone()],
                parent: out.clone(),
            },
            &task,
            |_| Answer::once(Decision::Cancel),
        )
        .unwrap();
        assert_eq!((r.files, r.directories), (66, 40));
        let copied = out.join("分组 源");
        for i in 0..13 {
            let dir = copied.join(format!("组{i}")).join("目录");
            assert!(dir.join("空").is_dir());
            assert_eq!(dir.metadata().unwrap().modified().unwrap(), time);
            for n in 0..5 {
                assert_eq!(fs::read(dir.join(format!("file{n}"))).unwrap(), [i, n]);
            }
        }
        assert_eq!(fs::read(copied.join(stream)).unwrap(), b"aux");
        assert_eq!(
            fs::read(copied.join("large")).unwrap(),
            vec![55; 1024 * 1024 + 7]
        );
        let batch = task.take_undo();
        assert_eq!(batch.items.len(), 1);
        let leaf = Path::new("组9/目录/file4");
        if edit {
            fs::write(copied.join(leaf), b"changed").unwrap();
        }
        let result = Undo::replay(&probe, &batch.items, &TaskControl::default());
        if edit {
            assert!(result.is_err());
            assert_eq!(fs::read(copied.join(leaf)).unwrap(), b"changed");
            assert!(probe.recycled.lock().unwrap().is_empty());
        } else {
            result.unwrap();
            assert_eq!(
                fs::read(probe.root.join("bin-0").join(leaf)).unwrap(),
                [9, 4]
            );
        }
        assert_eq!(fs::read(src.join(leaf)).unwrap(), [9, 4]);
    }
}

#[test]
#[ignore = "仅在隔离目录使用 Windows 回收站验证"]
fn dissolve_shell_roundtrip() {
    let temp = tempfile::tempdir_in(std::env::var_os("XFM_SESSION_DIR").unwrap()).unwrap();
    let root = temp.path();
    let dir = root.join("empty-after-dissolve");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("file"), "original").unwrap();
    let task = TaskControl::default();
    let plan =
        xfm_filesystem::DissolvePlan::prepare(&Windows, root, vec![dir.clone()], || false).unwrap();
    execute(
        &Windows,
        Operation::Dissolve(plan),
        &task,
        |_| unreachable!(),
    )
    .unwrap();
    for restored in [true, false, true] {
        let history = task.take_undo();
        assert_eq!(history.items.len(), 2);
        Undo::replay(&Windows, &history.items, &task).unwrap();
        assert_eq!(dir.exists(), restored);
        assert_eq!(
            fs::read(if restored {
                dir.join("file")
            } else {
                root.join("file")
            })
            .unwrap(),
            b"original"
        );
    }
    assert_eq!(root.read_dir().unwrap().count(), 1);
}
#[test]
fn dissolve_keeps_download_zone_and_rejects_unknown_streams() {
    let mock = Probe::new();
    let root = mock._tmp.path();
    let dir = root.join("samples");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("font.ttf");
    fs::write(&file, b"test data").unwrap();
    fs::write(root.join("font.ttf"), b"existing").unwrap();
    let zone = dir.join("font.ttf:Zone.Identifier");
    let data = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    fs::write(&zone, data).unwrap();
    let plan =
        || xfm_filesystem::DissolvePlan::prepare(&Windows, root, vec![dir.clone()], || false);
    let stale = plan().unwrap();
    fs::write(&zone, b"changed").unwrap();
    assert!(
        execute(
            &mock,
            Operation::Dissolve(stale),
            &TaskControl::default(),
            |_| unreachable!()
        )
        .is_err()
    );
    assert!(file.exists());
    fs::write(&zone, data).unwrap();
    let extra = dir.join("font.ttf:custom");
    fs::write(&extra, b"other").unwrap();
    assert!(plan().is_err());
    assert_eq!(fs::read(&extra).unwrap(), b"other");
    fs::remove_file(&extra).unwrap();
    let task = TaskControl::default();
    let target = root.join("font (2).ttf:Zone.Identifier");
    execute(
        &mock,
        Operation::Dissolve(plan().unwrap()),
        &task,
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(fs::read(&target).unwrap(), data);
    assert_eq!(fs::read(root.join("font.ttf")).unwrap(), b"existing");
    Undo::replay(&mock, &task.take_undo().items, &task).unwrap();
    assert_eq!(fs::read(&zone).unwrap(), data);
    Undo::replay(&mock, &task.take_undo().items, &task).unwrap();
    assert_eq!(fs::read(&target).unwrap(), data);
}
#[test]
fn dissolve_depth_counts_from_each_root_and_stops_only_when_requested() {
    let mock = Probe::new();
    let root = mock._tmp.path();
    let paths = vec![root.join("A"), root.join("B")];
    for p in &paths {
        fs::create_dir_all(p.join("one/two/three/four")).unwrap();
        fs::write(p.join("one/two/three/four/leaf"), "keep").unwrap();
    }
    for depth in [0, 1, 2, 3, usize::MAX] {
        let plan = xfm_filesystem::DissolvePlan::prepare_depth(
            &Windows,
            root,
            paths.clone(),
            depth,
            || false,
        )
        .unwrap();
        assert_eq!(plan.folders().count(), 2 * (1 + depth.min(4)));
        assert_eq!(plan.rows().len(), 2);
        assert!(plan.rows().iter().all(|row| row.folder() == (depth < 4)));
        assert_eq!(plan.rows().iter().filter(|row| row.conflict).count(), 1);
    }
    assert!(
        xfm_filesystem::DissolvePlan::prepare_depth(
            &Windows,
            root,
            paths.clone(),
            usize::MAX,
            || true
        )
        .is_err()
    );
    for p in paths {
        assert_eq!(
            fs::read(p.join("one/two/three/four/leaf")).unwrap(),
            b"keep"
        );
    }
}

#[test]
fn dissolve_selected_branches_and_replay_nested_shells() {
    for skip in [true, false] {
        let mock = Probe::new();
        let root = mock._tmp.path();
        let a = root.join("A");
        fs::create_dir_all(a.join("one/deep")).unwrap();
        fs::create_dir_all(a.join("keep")).unwrap();
        fs::write(a.join("one/deep/note"), "new").unwrap();
        fs::write(a.join("one/part"), "part").unwrap();
        fs::write(a.join("keep/sub"), "keep").unwrap();
        fs::write(root.join("note"), "old").unwrap();
        let canonical = fs::canonicalize(&a).unwrap();
        let plan = |choices| {
            xfm_filesystem::DissolvePlan::prepare_selected(
                &Windows,
                root,
                vec![a.clone()],
                choices,
                || false,
            )
        };
        assert!(plan([canonical.join("one/deep")].into()).is_err());
        assert!(plan([canonical.join("../outside")].into()).is_err());
        let selected = plan([canonical.join("one"), canonical.join("one/deep")].into())
            .unwrap()
            .with_skip(skip);
        assert_eq!(selected.folders().count(), 3);
        let task = TaskControl::default();
        execute(
            &mock,
            Operation::Dissolve(selected),
            &task,
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(fs::read(root.join("note")).unwrap(), b"old");
        assert_eq!(fs::read(root.join("keep/sub")).unwrap(), b"keep");
        assert_eq!(fs::read(root.join("part")).unwrap(), b"part");
        let target = if skip {
            a.join("one/deep/note")
        } else {
            root.join("note (2)")
        };
        assert_eq!(a.exists(), skip);
        assert_eq!(fs::read(&target).unwrap(), b"new");
        Undo::replay(&mock, &task.take_undo().items, &task).unwrap();
        assert_eq!(fs::read(a.join("one/deep/note")).unwrap(), b"new");
        assert_eq!(fs::read(a.join("keep/sub")).unwrap(), b"keep");
        Undo::replay(&mock, &task.take_undo().items, &task).unwrap();
        assert_eq!(a.exists(), skip);
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }
}
#[test]
fn dissolve_preview_batch_conflict_and_safe_replay() {
    let mock = Probe::new();
    let root = mock._tmp.path();
    let left = root.join("A");
    let right = root.join("B");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    fs::create_dir(left.join("nested")).unwrap();
    fs::write(left.join("nested/sub"), "tree").unwrap();
    fs::write(left.join("note.txt"), "first").unwrap();
    fs::write(right.join("note.txt"), "second").unwrap();
    fs::write(root.join("note.txt"), "original").unwrap();
    let plan = xfm_filesystem::DissolvePlan::prepare(
        &Windows,
        root,
        vec![right.clone(), left.clone()],
        || false,
    )
    .unwrap();
    assert_eq!(plan.rows().iter().filter(|v| v.conflict).count(), 2);
    let task = TaskControl::default();
    let from = left.join("note.txt");
    let to = root.join("note (2).txt");
    task.watch_paths([&from, &to].into_iter());
    let op = Operation::Dissolve(plan);
    assert_eq!(op.affected_directory(), Some(root));
    let report = execute(&mock, op, &task, |_| unreachable!()).unwrap();
    assert_eq!(report.directories, 3);
    assert_eq!(task.take_changes().get(&from), Some(&Some(to.clone())));
    assert!(!left.exists() && !right.exists());
    assert_eq!(fs::read(root.join("note.txt")).unwrap(), b"original");
    assert_eq!(fs::read(root.join("note (2).txt")).unwrap(), b"first");
    assert_eq!(fs::read(root.join("note (3).txt")).unwrap(), b"second");
    assert_eq!(fs::read(root.join("nested/sub")).unwrap(), b"tree");
    let history = task.take_undo();
    assert_eq!(history.items.len(), 5);
    fs::create_dir(&left).unwrap();
    assert!(Undo::replay(&mock, &history.items, &task).is_err());
    assert!(!right.exists());
    fs::remove_dir(&left).unwrap();
    Undo::replay(&mock, &history.items, &task).unwrap();
    assert_eq!(task.take_changes().get(&to), Some(&Some(from.clone())));
    assert_eq!(fs::read(right.join("note.txt")).unwrap(), b"second");
    assert_eq!(fs::read(left.join("nested/sub")).unwrap(), b"tree");
    let redo = task.take_undo();
    assert_eq!(redo.items.len(), 5);
    Undo::replay(&mock, &redo.items, &task).unwrap();
    assert_eq!(task.take_changes().get(&from), Some(&Some(to)));
    assert!(!left.exists() && !right.exists());
    let again = task.take_undo();
    fs::write(root.join("note (2).txt"), "external change").unwrap();
    assert!(Undo::replay(&mock, &again.items, &task).is_err());
    assert!(!left.exists() && !right.exists());
}
#[test]
fn dissolve_keeps_skipped_items_and_refuses_races() {
    let mock = Probe::new();
    let root = mock._tmp.path();
    let dir = root.join("folder");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), "file").unwrap();
    fs::write(dir.join("b"), "other").unwrap();
    let prep = || {
        xfm_filesystem::DissolvePlan::prepare(&Windows, root, vec![dir.clone()], || false).unwrap()
    };
    let plan = prep();
    fs::write(root.join("b"), "conflict").unwrap();
    let task = TaskControl::default();
    assert!(execute(&mock, Operation::Dissolve(plan), &task, |_| unreachable!()).is_err());
    assert!(dir.join("a").exists());
    let stopped = TaskControl::default();
    stopped.cancel();
    assert!(
        execute(
            &mock,
            Operation::Dissolve(prep()),
            &stopped,
            |_| unreachable!()
        )
        .is_err()
    );
    let report = execute(
        &mock,
        Operation::Dissolve(prep().with_skip(true)),
        &task,
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(report.skipped, 1);
    assert!(mock.recycled.lock().unwrap().is_empty());
    assert_eq!(fs::read(root.join("b")).unwrap(), b"conflict");
    assert_eq!(fs::read(dir.join("b")).unwrap(), b"other");
    let undo = task.take_undo();
    assert_eq!(undo.items.len(), 1);
    Undo::replay(&mock, &undo.items, &task).unwrap();
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"file");
}

#[test]
fn dissolve_preserves_late_arrivals_and_undo_for_moved_files() {
    let p = Probe::new();
    let root = p._tmp.path();
    let dir = root.join("simulate-late");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("first"), "first").unwrap();
    let plan =
        xfm_filesystem::DissolvePlan::prepare(&Windows, root, vec![dir.clone()], || false).unwrap();
    let task = TaskControl::default();
    assert!(execute(&p, Operation::Dissolve(plan), &task, |_| unreachable!()).is_err());
    assert_eq!(fs::read(dir.join("late.txt")).unwrap(), b"late");
    let undo = task.take_undo();
    assert_eq!(undo.items.len(), 1);
    Undo::replay(&p, &undo.items, &task).unwrap();
    assert_eq!(fs::read(dir.join("first")).unwrap(), b"first");
}
#[test]
fn dissolve_does_not_reserve_skipped_rename_candidates() {
    let p = Probe::new();
    let root = p._tmp.path();
    let dir = root.join("source");
    fs::create_dir(&dir).unwrap();
    fs::write(root.join("a"), "old").unwrap();
    fs::write(dir.join("a"), "keep").unwrap();
    fs::write(dir.join("a (2)"), "move").unwrap();
    let plan =
        xfm_filesystem::DissolvePlan::prepare(&Windows, root, vec![dir.clone()], || false).unwrap();
    let result = execute(
        &p,
        Operation::Dissolve(plan.with_skip(true)),
        &TaskControl::default(),
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(result.skipped, 1);
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"keep");
    assert_eq!(fs::read(root.join("a (2)")).unwrap(), b"move");
}
#[test]
fn dissolve_mid_batch_conflict_keeps_an_undo_receipt() {
    let mut mock = Probe::new();
    mock.on_publish = Some(|path| {
        if path.file_name().is_some_and(|n| n == "a") {
            fs::write(path.with_file_name("b"), "external")?;
        }
        Ok(())
    });
    let parent = mock._tmp.path().join("output");
    let dir = parent.join("source");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a"), "first").unwrap();
    fs::write(dir.join("b"), "second").unwrap();
    let plan =
        xfm_filesystem::DissolvePlan::prepare(&Windows, &parent, vec![dir.clone()], || false)
            .unwrap();
    let task = TaskControl::default();
    assert!(execute(&mock, Operation::Dissolve(plan), &task, |_| unreachable!()).is_err());
    let undo = task.take_undo();
    assert_eq!(undo.items.len(), 1);
    assert_eq!(fs::read(dir.join("b")).unwrap(), b"second");
    assert_eq!(fs::read(parent.join("b")).unwrap(), b"external");
    assert!(mock.recycled.lock().unwrap().is_empty());
    Undo::replay(&mock, &undo.items, &task).unwrap();
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"first");
}
#[test]
fn dissolve_can_resume_undo_after_restoring_the_empty_folder() {
    let mut mock = Probe::new();
    let dir = mock._tmp.path().join("folder");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("data"), "first").unwrap();
    let plan = xfm_filesystem::DissolvePlan::prepare(
        &Windows,
        mock._tmp.path(),
        vec![dir.clone()],
        || false,
    )
    .unwrap();
    let task = TaskControl::default();
    execute(&mock, Operation::Dissolve(plan), &task, |_| unreachable!()).unwrap();
    let mut pending = task.take_undo().items;
    let stop = Arc::new(TaskControl::default());
    mock.cancel_restore = Some(stop.clone());
    assert!(Undo::replay_pending(&mock, &mut pending, &stop).is_err());
    assert_eq!(pending.len(), 1);
    assert_eq!(stop.take_undo().items.len(), 1);
    assert!(dir.is_dir() && !dir.join("data").exists());
    Undo::replay_pending(&mock, &mut pending, &task).unwrap();
    assert!(pending.is_empty());
    assert_eq!(fs::read(dir.join("data")).unwrap(), b"first");
}
