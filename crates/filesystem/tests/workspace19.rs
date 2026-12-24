#![cfg(windows)]
use std::{fs, sync::atomic::AtomicBool};
use xfm_filesystem::{
    Answer, Decision, Operation, TaskControl, Undo,
    compare::{Diff, Mode, compare},
    execute, read_directory,
    search::{Request, Source, run},
};
use xfm_platform::Platform;
use xfm_platform_windows::Windows;
#[test]
fn compare_fast_recursive_hash_cancel() {
    let d = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let entries = |side: &str, value: &str| {
        let root = d.path().join(side);
        fs::create_dir_all(root.join("共有")).unwrap();
        fs::write(root.join("共有/test"), value).unwrap();
        fs::write(root.join(side), value).unwrap();
        fs::write(root.join("same"), value).unwrap();
        read_directory(&Windows, &root, &stop, |_| {})
            .unwrap()
            .entries
    };
    let a = entries("left", "AA");
    let b = entries("right", "BB");
    let check = |mode| compare(&Windows, &a, &b, mode, &stop).unwrap();
    assert_eq!(
        check(Mode::Quick)
            .values()
            .filter(|x| **x == Diff::Only)
            .count(),
        2
    );
    assert_eq!(
        check(Mode::Hash)
            .values()
            .filter(|x| **x == Diff::Content)
            .count(),
        4
    );
    assert!(compare(&Windows, &a, &b, Mode::Recursive, &AtomicBool::new(true)).is_err())
}
#[test]
fn folder_build_matches_unicode_wildcards_in_each_supported_scope() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("合同.mp4"), "1234").unwrap();
    fs::write(d.path().join("合同.txt"), "12345").unwrap();
    let stop = AtomicBool::new(false);
    let list = read_directory(&Windows, d.path(), &stop, |_| {}).unwrap();
    for source in [
        Source::List(list),
        Source::Folder(d.path().into()),
        Source::Tree(d.path().into()),
    ] {
        let hits = run(
            &Windows,
            Request {
                tags: None,
                source,
                text: "合?.MP4".into(),
                hidden: true,
                regex: false,
                exact: false,
                case_sensitive: false,
            },
            &stop,
            |_| {},
        )
        .unwrap();
        assert_eq!(hits.entries.len(), 1);
        assert_eq!(hits.entries[0].name, "合同.mp4")
    }
}
#[test]
fn folder_build_limits_scope_and_obeys_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("子目录");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("report.txt"), []).unwrap();
    let scan = |source, cancelled| {
        run(
            &Windows,
            Request {
                tags: None,
                source,
                text: r"^report\.txt$".into(),
                hidden: false,
                regex: true,
                exact: false,
                case_sensitive: true,
            },
            &AtomicBool::new(cancelled),
            |_| {},
        )
    };
    assert!(
        scan(Source::Folder(temp.path().into()), false)
            .unwrap()
            .entries
            .is_empty()
    );
    let tree = scan(Source::Tree(temp.path().into()), false).unwrap();
    assert_eq!(tree.entries.len(), 1);
    assert_eq!(tree.entries[0].path, dir.join("report.txt"));
    assert!(scan(Source::Local, false).is_err());
    assert!(
        matches!(scan(Source::Tree(temp.path().into()), true), Err(e) if e.kind() == std::io::ErrorKind::Interrupted)
    );
}
#[test]
fn undo_rename_redo_refuses_conflict_and_changed_copy() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let src = root.join("sample");
    let dst = root.join("new");
    fs::write(&src, "A").unwrap();
    let control = TaskControl::default();
    let ops = Windows.file_ops().unwrap();
    execute(
        ops,
        Operation::Rename {
            source: src.clone(),
            name: "new".into(),
            expected: None,
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    let undo = control.take_history();
    assert_eq!(undo.len(), 1);
    Undo::replay(ops, &undo, &control).unwrap();
    assert!(src.exists());
    let redo = control.take_history();
    assert_eq!(redo.len(), 1);
    fs::write(&dst, "B").unwrap();
    assert!(Undo::replay(ops, &redo, &control).is_err());
    assert_eq!(fs::read(&dst).unwrap(), b"B");
    let target = root.join("test");
    fs::create_dir(&target).unwrap();
    execute(
        ops,
        Operation::Copy {
            sources: vec![src],
            parent: target.clone(),
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    let history = control.take_history();
    assert_eq!(history.len(), 1);
    let copy = target.join("sample");
    fs::write(&copy, b"changed").unwrap();
    assert!(Undo::replay(ops, &history, &control).is_err());
    assert_eq!(fs::read(copy).unwrap(), b"changed");
}
#[test]
fn folder_tags_only_match_entries_in_the_selected_directory() {
    let root = tempfile::tempdir().unwrap();
    let selected = root.path().join("selected");
    fs::create_dir(&selected).unwrap();
    let wanted = selected.join("inside.txt");
    let other = root.path().join("outside.txt");
    for path in [&wanted, &other, &selected.join("untagged.txt")] {
        fs::write(path, b"").unwrap();
    }
    let tags = [wanted.clone(), other]
        .into_iter()
        .map(|path| (path, vec!["Read later".to_owned()].into()))
        .collect();
    let results = run(
        &Windows,
        Request {
            source: Source::Folder(selected),
            tags: Some(tags),
            text: "tag:\"read later\"".into(),
            hidden: true,
            regex: false,
            exact: false,
            case_sensitive: false,
        },
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(results.entries.len(), 1);
    assert_eq!(results.entries[0].path, wanted);
}
