use std::{ffi::OsStr, fs, io, path::Path};

use tempfile::tempdir;
use xfm_filesystem::{
    Answer, CreateKind, CreationPlan, Decision, FileTask, Operation, TaskControl, execute,
    preview_rename, rename_component,
};
use xfm_platform::FileNameRules;

#[test]
fn rename_cleaning_preserves_characters_supported_by_the_selected_filesystem() {
    let name = OsStr::new("中文:?/名");
    assert_eq!(
        rename_component(name, None, FileNameRules::Posix, true).unwrap(),
        "中文:?名"
    );
    assert_eq!(
        rename_component(name, None, FileNameRules::Win32, true).unwrap(),
        "中文名"
    );
    assert_eq!(
        rename_component(name, None, FileNameRules::Fat, true).unwrap(),
        "中文名"
    );
    assert!(rename_component(name, None, FileNameRules::Posix, false).is_err());
    assert!(rename_component(OsStr::new("报告?"), None, FileNameRules::Win32, false).is_err());
}

#[test]
fn device_save_rejects_non_components_and_renames_extensionless_conflicts() {
    use xfm_platform::Platform;
    let d = tempdir().unwrap();
    let host = Host;
    let ops = host.file_ops().unwrap();
    let save = |name: &str, bytes: &[u8]| {
        xfm_filesystem::save_new_file(ops, d.path(), Path::new(name), bytes)
    };
    for name in ["", ".", "..", "../escape", "bad/part", "x:y", "a\\b"] {
        assert!(save(name, b"error").is_err(), "{name}");
    }
    #[cfg(windows)]
    for name in ["AUX.txt", "LPT2", "trailing.", "bad?"] {
        assert!(save(name, b"error").is_err(), "{name}");
    }
    let first = save("文件", b"first").unwrap();
    let second = save("文件", b"second").unwrap();
    assert_eq!(second.file_name().unwrap(), "文件 (2)");
    assert_eq!(fs::read(first).unwrap(), b"first");
    assert_eq!(fs::read(second).unwrap(), b"second");
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
}

#[test]
fn queued_copy_rejects_same_named_replacement_before_writing_any_root() {
    use xfm_filesystem::queued_copy_sources;
    let root = tempdir().unwrap();
    let target = root.path().join("out");
    fs::create_dir(&target).unwrap();
    let paths = [root.path().join("first"), root.path().join("second")];
    fs::write(&paths[0], "abc").unwrap();
    fs::write(&paths[1], "xyz").unwrap();
    assert!(
        queued_copy_sources(&Host, &paths, || true)
            .unwrap_err()
            .is_cancelled()
    );
    let stamps = queued_copy_sources(&Host, &paths, || false).unwrap();
    fs::rename(&paths[1], root.path().join("saved")).unwrap();
    fs::write(&paths[1], "new").unwrap();
    let (task, job) = FileTask::new(copy_to(&paths, &target));
    task.expect_queued_sources(stamps);
    let err = job.run(&Host).unwrap_err();
    assert!(err.action.contains("排队期间"));
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert_eq!(fs::read(&paths[1]).unwrap(), b"new");
    assert_eq!(fs::read(root.path().join("saved")).unwrap(), b"xyz");
    let (task, job) = FileTask::new(copy_to(&paths, &target));
    task.expect_queued_sources(queued_copy_sources(&Host, &paths, || false).unwrap());
    assert_eq!(job.run(&Host).unwrap().files, 2);
}

#[test]
fn rename_cleaning_rejects_empty_reserved_and_invalid_extensions() {
    let ext = Some(OsStr::new("TXT"));
    assert!(rename_component(OsStr::new("/"), ext, FileNameRules::Posix, true).is_err());
    assert!(rename_component(OsStr::new("C?ON"), ext, FileNameRules::Win32, true).is_err());
    assert!(
        rename_component(
            OsStr::new("报告?"),
            Some(OsStr::new("T?XT")),
            FileNameRules::Win32,
            true
        )
        .is_err()
    );
    assert!(
        rename_component(
            OsStr::new("报告"),
            Some(OsStr::new("T/XT")),
            FileNameRules::Posix,
            true
        )
        .is_err()
    );
    assert_eq!(
        rename_component(OsStr::new("报告/"), ext, FileNameRules::Posix, true).unwrap(),
        "报告.TXT"
    );
    assert_eq!(
        rename_component(OsStr::new("报告. "), None, FileNameRules::Win32, true).unwrap(),
        "报告"
    );
}

#[test]
fn explicit_same_directory_paste_keeps_sources_and_creates_numbered_copies() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("a.b");
    let file = root.join("file.part.txt");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("nested"), "nested data").unwrap();
    fs::write(&file, "plain").unwrap();
    for i in 1..=2 {
        let control = TaskControl::default();
        control.allow_same_directory_copy();
        execute(&Host, copy_to([&file, &folder], root), &control, |_| {
            panic!("unexpected conflict")
        })
        .unwrap();
        let suffix = if i == 1 { "" } else { " (2)" };
        let tag = xfm_core::tr("副本");
        assert_eq!(
            fs::read(root.join(format!("file.part - {tag}{suffix}.txt"))).unwrap(),
            b"plain"
        );
        assert_eq!(
            fs::read(root.join(format!("a.b - {tag}{suffix}/nested"))).unwrap(),
            b"nested data"
        );
    }
    assert_eq!(fs::read(&file).unwrap(), b"plain");
    assert_eq!(fs::read(folder.join("nested")).unwrap(), b"nested data");
}

#[test]
fn native_rename_preview_never_writes_and_rejects_cleaned_conflicts() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("源.TXT");
    fs::write(&source, b"source").unwrap();
    let existing = directory.path().join("报告.TXT");
    let preview = || {
        preview_rename(
            &Host,
            &source,
            OsStr::new("报/告"),
            Some(OsStr::new("TXT")),
            true,
        )
    };
    let proposed = preview().unwrap();
    assert_eq!(proposed.name, "报告.TXT");
    assert!(proposed.cleaned);
    assert!(!existing.exists());
    fs::write(&existing, b"original").unwrap();
    assert_eq!(
        preview().err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert_eq!(fs::read(&existing).unwrap(), b"original");
}

#[test]
fn confirmed_rename_refuses_source_changed_after_preview() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("源.txt");
    let target = directory.path().join("新名.txt");
    fs::write(&source, b"original").unwrap();
    let preview = preview_rename(
        &Host,
        &source,
        OsStr::new("新/名"),
        Some(OsStr::new("txt")),
        true,
    )
    .unwrap();
    fs::write(&source, b"the source changed").unwrap();
    let error = run(Operation::Rename {
        source: source.clone(),
        name: preview.name,
        expected: Some(preview.source_stamp),
    })
    .unwrap_err();
    assert_eq!(error.action, "预检后源项目已改变");
    assert_eq!(fs::read(source).unwrap(), b"the source changed");
    assert!(!target.exists());
}

#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Host;
#[cfg(windows)]
use xfm_platform_windows::Windows as Host;

fn run(operation: Operation) -> Result<xfm_filesystem::Report, xfm_filesystem::OperationError> {
    execute(&Host, operation, &TaskControl::default(), |_| {
        Answer::once(Decision::Skip)
    })
}

#[test]
fn clip_save_preserves_bytes_and_never_replaces() {
    use xfm_platform::Platform;
    let d = tempdir().unwrap();
    let host = Host;
    let ops = host.file_ops().unwrap();
    let save =
        |name: &str, bytes: &[u8]| xfm_filesystem::save_clip(ops, d.path(), Path::new(name), bytes);
    let a = save("文字.txt", "中文\n".as_bytes()).unwrap();
    let b = save("文字.txt", b"next").unwrap();
    assert_eq!(fs::read(a).unwrap(), "中文\n".as_bytes());
    assert_eq!(fs::read(b).unwrap(), b"next");
    assert!(save("../escape.txt", b"x").is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
}

fn folders(parent: &Path, text: &str) -> Operation {
    Operation::CreatePaths {
        parent: parent.into(),
        plan: CreationPlan::parse(text, CreateKind::Folder).unwrap(),
    }
}
fn new_files(parent: &Path, text: &str) -> Operation {
    Operation::CreatePaths {
        parent: parent.into(),
        plan: CreationPlan::parse(text, CreateKind::File).unwrap(),
    }
}
#[test]
fn creates_nested_files_without_touching_existing_data() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("保留.txt"), b"private").unwrap();
    let names = "项目/src/main.rs\r\n项目\\src\\lib.rs\n项目/README.md\n项目/config.json\nLICENSE\n保留.txt\n\n项目/src/main.rs";
    let report = run(new_files(dir, names)).unwrap();
    assert_eq!(
        (report.files, report.directories, report.skipped),
        (5, 2, 1)
    );
    for name in [
        "项目/src/main.rs",
        "项目/src/lib.rs",
        "项目/README.md",
        "项目/config.json",
        "LICENSE",
    ] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"");
    }
    assert_eq!(run(new_files(dir, names)).unwrap().files, 0);
    assert_eq!(fs::read(dir.join("保留.txt")).unwrap(), b"private");
    run(folders(dir, "aaa.txt")).unwrap();
    assert!(dir.join("aaa.txt").is_dir());
    run(new_files(dir, "项目/aaa.txt")).unwrap();
    assert!(dir.join("项目/aaa.txt").is_file());
}
#[test]
fn new_files_reject_mixed_targets_and_preflight_before_writing() {
    for text in [
        #[cfg(windows)]
        "a\nA/sub",
        "a/sub\na",
        #[cfg(windows)]
        "a\nA",
        "a/",
        "../b",
        #[cfg(windows)]
        "a/nul",
        "a//x",
        r"D:\work",
        "x:y",
        "x\\",
    ] {
        assert!(
            CreationPlan::parse(text, CreateKind::File).is_err(),
            "{text}"
        );
    }
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("folder")).unwrap();
    fs::write(dir.join("file"), b"original").unwrap();
    for text in ["new/first\nfolder", "new/first\nfile/child"] {
        let err = run(new_files(dir, text)).unwrap_err();
        assert!(err.to_string().contains("第 2 行"));
        assert!(!dir.join("new").exists());
    }
}
#[test]
fn racing_creation_never_truncates_a_new_file() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let path = fs::canonicalize(dir).unwrap().join("new").join("item");
    let c = TaskControl::with_observer(move |p| {
        if p.current.as_ref() == Some(&path) && p.processed_files == 1 {
            fs::write(&path, b"late").unwrap();
        }
    });
    assert!(execute(&Host, new_files(dir, "new/item"), &c, |_| unreachable!()).is_err());
    assert_eq!(fs::read(dir.join("new/item")).unwrap(), b"late");
}
#[cfg(target_os = "macos")]
#[test]
fn native_batch_creation_respects_volume_case_and_posix_names() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    run(new_files(root, "aux.txt\n项目/nul")).unwrap();
    assert!(root.join("项目/nul").is_file());
    let result = run(new_files(root, "other\na\nA"));
    if root.join("AUX.txt").exists() {
        assert!(result.is_err());
        assert!(!root.join("other").exists());
    } else {
        assert_eq!(result.unwrap().files, 3);
    }
}

#[test]
fn nested_folders_share_parents_and_skip_duplicates() {
    let tmp = tempdir().unwrap();
    let batch = "项目 甲/123/123\r\n\n新建文件夹2\n新建文件夹3\\456\\444/44/111\n项目 甲/123/456\n项目 甲\\123\\123\\\n";
    let plan = CreationPlan::parse(batch, CreateKind::Folder).unwrap();
    assert_eq!((plan.targets(), plan.directories()), (4, 10));
    let result = run(folders(tmp.path(), batch)).unwrap();
    assert_eq!((result.directories, result.skipped), (10, 0));
    assert!(tmp.path().join("项目 甲/123/123").is_dir());
    assert!(tmp.path().join("项目 甲/123/456").is_dir());
    assert!(tmp.path().join("新建文件夹3/456/444/44/111").is_dir());
    let result = run(folders(tmp.path(), batch)).unwrap();
    assert_eq!((result.directories, result.skipped), (0, 10));
}
#[test]
fn nested_folders_reject_unsafe_paths_and_preflight_collisions() {
    for bad in [
        "..",
        "a/../escape",
        ".",
        "a/./b",
        "/root",
        r"C:\windows",
        "D:drive",
        r"\\server\share",
        "a//b",
        #[cfg(windows)]
        "a/aux.txt",
        #[cfg(windows)]
        "hi. ",
        #[cfg(windows)]
        "foo*",
        "b:stream",
        "a\0b",
    ] {
        let error =
            CreationPlan::parse(&format!("one\r\n\r\n{bad}"), CreateKind::Folder).unwrap_err();
        assert!(error.to_string().contains("第 3 行"), "{bad}");
    }
    let tmp = tempdir().unwrap();
    fs::create_dir(tmp.path().join("已有")).unwrap();
    fs::write(tmp.path().join("已有/冲突"), b"original").unwrap();
    let err = run(folders(tmp.path(), "前面/目录\n已有/冲突/子目录")).unwrap_err();
    assert!(err.to_string().contains("第 2 行"));
    assert!(!tmp.path().join("前面").exists());
    assert_eq!(fs::read(tmp.path().join("已有/冲突")).unwrap(), b"original");
}
#[test]
fn nested_folders_can_stop_without_removing_existing_or_new_directories() {
    use std::sync::Arc;
    let dir = tempdir().unwrap();
    let control: Arc<TaskControl> = Arc::new_cyclic(|weak: &std::sync::Weak<TaskControl>| {
        let weak = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_files == 1 {
                weak.upgrade().unwrap().cancel()
            }
        })
    });
    let error = execute(
        &Host,
        folders(dir.path(), "one/two\nthree"),
        &control,
        |_| unreachable!(),
    )
    .unwrap_err();
    assert!(error.is_cancelled());
    assert!(dir.path().join("one").is_dir());
    assert!(!dir.path().join("one/two").exists());
    assert!(!dir.path().join("three").exists());
}

#[test]
fn creates_empty_items_and_refuses_to_reuse_names() {
    let dir = tempdir().unwrap();
    run(Operation::Create {
        parent: dir.path().into(),
        name: "项目 资料".into(),
        directory: true,
    })
    .unwrap();
    let parent = dir.path().join("项目 资料");
    let create = Operation::Create {
        parent: parent.clone(),
        name: "说明.txt".into(),
        directory: false,
    };
    run(create.clone()).unwrap();
    fs::write(parent.join("说明.txt"), b"original").unwrap();
    assert_eq!(
        run(create).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(parent.join("说明.txt")).unwrap(), b"original");
    assert!(
        run(Operation::Create {
            parent,
            name: "../escape".into(),
            directory: false
        })
        .is_err()
    );
    assert!(!dir.path().join("escape").exists());
}

#[test]
fn rename_is_exclusive_for_files_and_directories() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("Source.TXT");
    fs::write(&source, "source").unwrap();
    let occupied = dir.path().join("existing.txt");
    fs::write(&occupied, "occupied").unwrap();
    assert!(
        run(Operation::Rename {
            source: source.clone(),
            name: "existing.txt".into(),
            expected: None,
        })
        .is_err()
    );
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert_eq!(fs::read(&occupied).unwrap(), b"occupied");
    run(Operation::Rename {
        source: source.clone(),
        name: "source.txt".into(),
        expected: None,
    })
    .unwrap();
    assert!(
        fs::read_dir(dir.path())
            .unwrap()
            .any(|entry| entry.unwrap().file_name() == "source.txt")
    );
    let folder = dir.path().join("旧目录");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("child"), "contents").unwrap();
    run(Operation::Rename {
        source: folder,
        name: "新 目录".into(),
        expected: None,
    })
    .unwrap();
    assert_eq!(
        fs::read(dir.path().join("新 目录/child")).unwrap(),
        b"contents"
    );
}

#[test]
fn task_keeps_only_one_pending_conflict_and_accepts_a_response() {
    let root = tempdir().unwrap();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    let source = root.path().join("file.txt");
    fs::write(&source, "new").unwrap();
    fs::write(target.join("file.txt"), "original").unwrap();
    let op = Operation::Copy {
        sources: vec![source],
        parent: target.clone(),
    };
    let (task, job) = FileTask::new(op);
    let worker = std::thread::spawn(move || job.run(&Host));
    let event = task.next_conflict_blocking().unwrap();
    assert_eq!(
        event.target.path,
        fs::canonicalize(&target).unwrap().join("file.txt")
    );
    assert!(task.answer(Answer::once(Decision::KeepBoth)));
    assert!(worker.join().unwrap().is_ok());
    assert_eq!(fs::read(target.join("file.txt")).unwrap(), b"original");
    assert_eq!(fs::read(target.join("file (2).txt")).unwrap(), b"new");
}

fn copy_to(sources: impl IntoIterator<Item = impl AsRef<Path>>, target: &Path) -> Operation {
    Operation::Copy {
        sources: sources
            .into_iter()
            .map(|path| path.as_ref().to_path_buf())
            .collect(),
        parent: target.to_path_buf(),
    }
}

#[test]
fn collected_copy_records_partial_skips_and_rejects_replaced_sources() {
    use xfm_platform::FileOps;
    let root = tempdir().unwrap();
    let target = root.path().join("out");
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir(&target).unwrap();
    fs::write(&first, "a").unwrap();
    fs::write(&second, "b").unwrap();
    fs::write(target.join("second"), "original").unwrap();
    let ids = [&first, &second].map(|p| Host.inspect(p).unwrap().stamp.id);
    let control = TaskControl::default();
    control.expect_sources(ids.to_vec());
    let report = execute(&Host, copy_to([&first, &second], &target), &control, |_| {
        Answer::once(Decision::Skip)
    })
    .unwrap();
    assert_eq!(report.skipped, 1);
    assert_eq!(control.take_skipped_roots(), vec![1]);
    assert_eq!(control.progress().completed_roots, 2);
    assert_eq!(fs::read(target.join("second")).unwrap(), b"original");
    fs::rename(&second, root.path().join("saved")).unwrap();
    fs::write(&second, "new").unwrap();
    let (task, job) = FileTask::new(copy_to([&second], root.path()));
    task.expect_sources(vec![ids[1]]);
    let error = job.run(&Host).unwrap_err();
    assert_eq!(error.action, "来源已被替换, 请重新加入文件驿站");
    assert_eq!(fs::read(&second).unwrap(), b"new");
}

#[test]
fn copies_one_file_and_keeps_source_and_times() {
    let root = tempdir().unwrap();
    let target = root.path().join("副本");
    fs::create_dir(&target).unwrap();
    let path = root.path().join("中文 名称.txt");
    fs::write(&path, "payload").unwrap();
    assert_eq!(run(copy_to([&path], &target)).unwrap().files, 1);
    let copied = target.join("中文 名称.txt");
    assert_eq!(fs::read(&copied).unwrap(), b"payload");
    assert_eq!(fs::read(&path).unwrap(), b"payload");
    assert_eq!(
        fs::metadata(copied).unwrap().modified().unwrap(),
        fs::metadata(path).unwrap().modified().unwrap()
    );
}

#[test]
fn copies_multiple_sources_and_nested_empty_directories() {
    let root = tempdir().unwrap();
    let target = root.path().join("target");
    let source = root.path().join("示例.app");
    fs::create_dir(&target).unwrap();
    fs::create_dir_all(source.join("Contents/empty")).unwrap();
    fs::write(source.join("Contents/child"), "inside").unwrap();
    let file = root.path().join("sibling.txt");
    fs::write(&file, "sibling").unwrap();
    let result = run(copy_to([&source, &file], &target)).unwrap();
    assert_eq!(result.files, 2);
    assert_eq!(result.directories, 3);
    assert!(target.join("示例.app/Contents/empty").is_dir());
    assert_eq!(
        fs::read(target.join("示例.app/Contents/child")).unwrap(),
        b"inside"
    );
    assert_eq!(fs::read(target.join("sibling.txt")).unwrap(), b"sibling");
}

#[test]
fn rejects_self_copy_and_directory_copy_into_its_descendant() {
    let root = tempdir().unwrap();
    let nested = root.path().join("outer/inner");
    fs::create_dir_all(&nested).unwrap();
    let file = root.path().join("test.txt");
    fs::write(&file, "existing").unwrap();
    assert!(run(copy_to([&file], root.path())).is_err());
    assert!(run(copy_to([root.path().join("outer")], &nested)).is_err());
    assert!(fs::read_dir(&nested).unwrap().next().is_none());
    assert_eq!(fs::read(&file).unwrap(), b"existing");
}

#[test]
fn directory_merge_requests_a_separate_decision_for_existing_files() {
    use xfm_filesystem::ConflictKind;

    let root = tempdir().unwrap();
    let target = root.path().join("target");
    let source = root.path().join("project");
    fs::create_dir_all(target.join("project")).unwrap();
    fs::create_dir(&source).unwrap();
    fs::write(source.join("shared"), "new").unwrap();
    fs::write(source.join("fresh"), "fresh").unwrap();
    fs::write(target.join("project/shared"), "old").unwrap();
    let mut observed = Vec::new();
    let report = execute(
        &Host,
        copy_to([&source], &target),
        &TaskControl::default(),
        |conflict| {
            observed.push(conflict.kind);
            match conflict.kind {
                ConflictKind::Directories => Answer {
                    repeat: true,
                    ..Answer::once(Decision::Merge)
                },
                ConflictKind::Files => Answer::once(Decision::Skip),
                _ => Answer::once(Decision::Cancel),
            }
        },
    )
    .unwrap();
    assert_eq!(observed, [ConflictKind::Directories, ConflictKind::Files]);
    assert_eq!(report.skipped, 1);
    assert_eq!(fs::read(target.join("project/shared")).unwrap(), b"old");
    assert_eq!(fs::read(target.join("project/fresh")).unwrap(), b"fresh");
}

#[test]
fn repeated_merge_only_replaces_files_inside_merged_directories() {
    use xfm_filesystem::ConflictKind;

    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let target = root.path().join("target");
    for base in [&source, &target] {
        let text = if base == &source { "new" } else { "old" };
        for dir in ["first", "second"] {
            fs::create_dir_all(base.join(dir).join("nested")).unwrap();
            fs::write(base.join(dir).join("nested/shared.txt"), text).unwrap();
        }
        fs::write(base.join("outside.txt"), text).unwrap();
    }
    fs::write(source.join("first/other"), "file").unwrap();
    fs::create_dir(target.join("first/other")).unwrap();
    let mut observed = Vec::new();
    let sources = ["first", "second", "outside.txt"].map(|name| source.join(name));
    execute(
        &Host,
        copy_to(sources, &target),
        &TaskControl::default(),
        |conflict| {
            observed.push(conflict.kind);
            match conflict.kind {
                ConflictKind::Directories => Answer {
                    decision: Decision::Merge,
                    repeat: true,
                    merge_files: Some(Decision::Replace),
                },
                _ => Answer::once(Decision::Skip),
            }
        },
    )
    .unwrap();
    assert_eq!(
        observed,
        [
            ConflictKind::Directories,
            ConflictKind::Different,
            ConflictKind::Files
        ]
    );
    assert!(target.join("first/other").is_dir());
    assert_eq!(fs::read(target.join("outside.txt")).unwrap(), b"old");
    for dir in ["first", "second"] {
        assert_eq!(
            fs::read(target.join(dir).join("nested/shared.txt")).unwrap(),
            b"new"
        );
        assert_eq!(
            fs::read(source.join(dir).join("nested/shared.txt")).unwrap(),
            b"new"
        );
    }
}

#[test]
fn nested_merge_prompt_never_inherits_an_unrepeated_overwrite() {
    use xfm_filesystem::ConflictKind;

    let root = tempdir().unwrap();
    let source = root.path().join("folder");
    let target = root.path().join("target");
    let dest = target.join("folder");
    for base in [&source, &dest] {
        fs::create_dir_all(base.join("nested")).unwrap();
        for relative in ["direct", "nested/shared"] {
            fs::write(
                base.join(relative),
                if base == &source { "new" } else { "old" },
            )
            .unwrap();
        }
    }

    let mut observed = Vec::new();
    execute(
        &Host,
        copy_to([&source], &target),
        &TaskControl::default(),
        |conflict| {
            observed.push(conflict.kind);
            match conflict.kind {
                ConflictKind::Directories
                    if conflict.source.path.file_name() == source.file_name() =>
                {
                    Answer {
                        merge_files: Some(Decision::Replace),
                        ..Answer::once(Decision::Merge)
                    }
                }
                ConflictKind::Directories => Answer::once(Decision::Merge),
                ConflictKind::Files => Answer::once(Decision::Skip),
                _ => Answer::once(Decision::Cancel),
            }
        },
    )
    .unwrap();
    assert_eq!(
        observed,
        [
            ConflictKind::Directories,
            ConflictKind::Directories,
            ConflictKind::Files
        ]
    );
    assert_eq!(fs::read(dest.join("direct")).unwrap(), b"new");
    assert_eq!(fs::read(dest.join("nested/shared")).unwrap(), b"old");
    assert_eq!(fs::read(source.join("nested/shared")).unwrap(), b"new");
}

#[test]
fn one_merge_can_override_the_task_file_rule_without_changing_it() {
    use xfm_filesystem::ConflictKind;

    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let target = root.path().join("target");
    for base in [&source, &target] {
        fs::create_dir_all(base.join("folder")).unwrap();
        for name in ["before", "folder/shared.txt", "after"] {
            fs::write(base.join(name), if base == &source { "new" } else { "old" }).unwrap();
        }
    }
    let mut observed = Vec::new();
    let sources = ["before", "folder", "after"].map(|name| source.join(name));
    execute(
        &Host,
        copy_to(sources, &target),
        &TaskControl::default(),
        |conflict| {
            observed.push(conflict.kind);
            match conflict.kind {
                ConflictKind::Files => Answer {
                    repeat: true,
                    ..Answer::once(Decision::Skip)
                },
                ConflictKind::Directories => Answer {
                    merge_files: Some(Decision::KeepBoth),
                    ..Answer::once(Decision::Merge)
                },
                _ => Answer::once(Decision::Cancel),
            }
        },
    )
    .unwrap();
    assert_eq!(observed, [ConflictKind::Files, ConflictKind::Directories]);
    for name in ["before", "folder/shared.txt", "after"] {
        assert_eq!(fs::read(target.join(name)).unwrap(), b"old");
    }
    let mut copies: Vec<_> = fs::read_dir(target.join("folder"))
        .unwrap()
        .map(|e| fs::read(e.unwrap().path()).unwrap())
        .collect();
    copies.sort();
    assert_eq!(copies, [b"new".to_vec(), b"old".to_vec()]);
}

#[test]
fn reject_invalid_merge_policy_before_touching_target() {
    let root = tempdir().unwrap();
    let source = root.path().join("folder");
    let target = root.path().join("target");
    fs::create_dir_all(target.join("folder")).unwrap();
    fs::create_dir(&source).unwrap();
    fs::write(source.join("shared"), "new").unwrap();
    fs::write(target.join("folder/shared"), "old").unwrap();
    let result = execute(
        &Host,
        copy_to([&source], &target),
        &TaskControl::default(),
        |_| Answer {
            merge_files: Some(Decision::Merge),
            ..Answer::once(Decision::Merge)
        },
    );
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(fs::read(target.join("folder/shared")).unwrap(), b"old");
}

#[test]
fn cancellation_during_overwrite_leaves_original_and_source() {
    use std::sync::{Arc, Mutex};

    let root = tempdir().unwrap();
    let source = root.path().join("test.bin");
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(&source, vec![42u8; 3 * 1024 * 1024]).unwrap();
    fs::write(target.join("test.bin"), "original").unwrap();
    let weak = Arc::new(Mutex::new(std::sync::Weak::<TaskControl>::new()));
    let callback = weak.clone();
    let control = Arc::new(TaskControl::with_observer(move |progress| {
        if progress.processed_bytes > 0 {
            callback.lock().unwrap().upgrade().unwrap().cancel();
        }
    }));
    *weak.lock().unwrap() = Arc::downgrade(&control);
    let error = execute(&Host, copy_to([&source], &target), &control, |_| {
        Answer::once(Decision::Replace)
    })
    .unwrap_err();
    assert!(error.is_cancelled());
    assert_eq!(fs::read(target.join("test.bin")).unwrap(), b"original");
    assert_eq!(fs::read(&source).unwrap(), vec![42u8; 3 * 1024 * 1024]);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn refuses_to_publish_when_source_changes_in_transfer() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let root = tempdir().unwrap();
    let source = root.path().join("test.bin");
    let altered = source.clone();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(&source, vec![1u8; 2 * 1024 * 1024]).unwrap();
    let injected = AtomicBool::new(false);
    let control = TaskControl::with_observer(move |progress| {
        if progress.processed_bytes > 0 && !injected.swap(true, Ordering::Relaxed) {
            fs::OpenOptions::new()
                .write(true)
                .open(&altered)
                .unwrap()
                .set_len(0)
                .unwrap();
        }
    });
    assert!(
        execute(&Host, copy_to([&source], &target), &control, |_| {
            Answer::once(Decision::Cancel)
        })
        .is_err()
    );
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(source.exists());
}

#[test]
fn rejects_a_target_that_changes_after_conflict_approval() {
    let root = tempdir().unwrap();
    let source = root.path().join("test.txt");
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(&source, "new").unwrap();
    let destination = target.join("test.txt");
    fs::write(&destination, "old").unwrap();
    let result = execute(
        &Host,
        copy_to([&source], &target),
        &TaskControl::default(),
        |_| {
            fs::write(&destination, "another program updated this").unwrap();
            Answer::once(Decision::Replace)
        },
    );
    assert!(result.is_err());
    assert_eq!(
        fs::read(&destination).unwrap(),
        b"another program updated this"
    );
    assert_eq!(fs::read(&source).unwrap(), b"new");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn replaces_an_approved_regular_file_only_after_full_copy() {
    let root = tempdir().unwrap();
    let source = root.path().join("test.txt");
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(&source, "complete copy").unwrap();
    fs::write(target.join("test.txt"), "old").unwrap();
    let report = execute(
        &Host,
        copy_to([&source], &target),
        &TaskControl::default(),
        |_| Answer::once(Decision::Replace),
    )
    .unwrap();
    assert_eq!(report.files, 1);
    assert!(report.retained_backups.is_empty());
    assert_eq!(fs::read(target.join("test.txt")).unwrap(), b"complete copy");
    assert_eq!(fs::read(&source).unwrap(), b"complete copy");
}

#[cfg(target_os = "macos")]
#[test]
fn copies_relative_symbolic_links_without_following_a_loop_or_a_broken_link() {
    use std::os::unix::fs::symlink;
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let destination = root.path().join("target");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();
    symlink(".", source.join("loop")).unwrap();
    symlink("absent", source.join("broken")).unwrap();
    let report = run(copy_to([&source], &destination)).unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(
        fs::read_link(destination.join("source/loop")).unwrap(),
        Path::new(".")
    );
    assert_eq!(
        fs::read_link(destination.join("source/broken")).unwrap(),
        Path::new("absent")
    );
    assert_eq!(fs::read_dir(destination.join("source")).unwrap().count(), 2);
}

#[cfg(windows)]
#[test]
fn rejects_a_junction_without_following_the_target() {
    let root = tempdir().unwrap();
    let external = root.path().join("external");
    let source = root.path().join("source");
    let destination = root.path().join("target");
    for path in [&external, &source, &destination] {
        fs::create_dir(path).unwrap();
    }
    fs::write(external.join("outside.txt"), "outside").unwrap();
    let link = source.join("junction");
    let status = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(&link)
        .arg(&external)
        .output()
        .unwrap();
    assert!(status.status.success(), "{:?}", status);
    assert!(run(folders(&source, "safe\njunction/no-write")).is_err());
    assert!(run(new_files(&source, "safe/test.txt\njunction/no-write")).is_err());
    assert!(!external.join("no-write").exists());
    assert!(!source.join("safe").exists());
    let result = run(copy_to([&source], &destination));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Unsupported);
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
    assert_eq!(fs::read(external.join("outside.txt")).unwrap(), b"outside");
}

struct FailCommit {
    racing_target: bool,
}

impl xfm_platform::FileOps for FailCommit {
    fn inspect(&self, path: &Path) -> io::Result<xfm_platform::InspectedFile> {
        Host.inspect(path)
    }
    fn inspect_open_file(&self, file: &fs::File) -> io::Result<xfm_platform::InspectedFile> {
        Host.inspect_open_file(file)
    }
    fn open_source(&self, path: &Path) -> io::Result<fs::File> {
        Host.open_source(path)
    }
    fn rename_exclusive(&self, source: &Path, target: &Path) -> io::Result<()> {
        if source.file_name().is_some_and(|name| name == "item") {
            if self.racing_target {
                fs::write(target, "another program created this")?;
                return Host.rename_exclusive(source, target);
            }
            return Err(io::ErrorKind::StorageFull.into());
        }
        Host.rename_exclusive(source, target)
    }
    fn create_link(
        &self,
        value: &Path,
        path: &Path,
        kind: xfm_platform::LinkKind,
    ) -> io::Result<()> {
        Host.create_link(value, path, kind)
    }
}

#[test]
fn simulated_commit_failure_restores_the_approved_original() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("file.bin");
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(&source, "new contents").unwrap();
    fs::write(target.join("file.bin"), "old contents").unwrap();
    let error = execute(
        &FailCommit {
            racing_target: false,
        },
        copy_to([&source], &target),
        &TaskControl::default(),
        |_| Answer::once(Decision::Replace),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    assert_eq!(fs::read(&source).unwrap(), b"new contents");
    assert_eq!(fs::read(target.join("file.bin")).unwrap(), b"old contents");
    assert_eq!(fs::read_dir(target).unwrap().count(), 1);
}

#[test]
fn concurrent_replacement_during_commit_keeps_both_existing_versions() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("file.bin");
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(&source, "new contents").unwrap();
    fs::write(target.join("file.bin"), "original contents").unwrap();
    let error = execute(
        &FailCommit {
            racing_target: true,
        },
        copy_to([&source], &target),
        &TaskControl::default(),
        |_| Answer::once(Decision::Replace),
    )
    .unwrap_err();
    assert_eq!(fs::read(&source).unwrap(), b"new contents");
    assert_eq!(
        fs::read(target.join("file.bin")).unwrap(),
        b"another program created this"
    );
    assert_eq!(
        fs::read(error.recovery.unwrap()).unwrap(),
        b"original contents"
    );
}
