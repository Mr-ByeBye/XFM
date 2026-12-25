#![cfg(any(windows, target_os = "macos"))]
use std::{fs, sync::Arc};
use tempfile::tempdir;
use xfm_core::rename::{Mode, Rule};
use xfm_filesystem::{BatchRange, BatchScope, BatchSelection, TaskControl, Undo};
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Host;
#[cfg(windows)]
use xfm_platform_windows::Windows as Host;

#[test]
fn recursive_scopes_number_the_preview_not_context_folders() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("Album");
    fs::create_dir_all(root.join("A")).unwrap();
    for path in ["A/10.jpg", "A/2.jpg", "1.jpg"] {
        fs::write(root.join(path), path).unwrap();
    }
    for (scope, depth, expected) in [
        (BatchScope::Files, None, 3),
        (BatchScope::Files, Some(1), 1),
        (BatchScope::Both, None, 5),
        (BatchScope::Folders, None, 2),
    ] {
        let c = TaskControl::default();
        let tree = BatchRange {
            roots: vec![root.clone()],
            scope,
            depth,
            ..Default::default()
        }
        .read(&Host, &c, None)
        .unwrap();
        let selection = BatchSelection {
            excluded: tree
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.context)
                .map(|(i, _)| i)
                .collect(),
            ..Default::default()
        };
        let rule = Rule {
            mode: Mode::Numbered,
            include_parent: true,
            ..Default::default()
        };
        let plan = Arc::new(tree.snapshot)
            .preview(&Host, &rule, "", &selection, &c)
            .unwrap();
        assert_eq!(plan.errors(), 0);
        assert_eq!(plan.count(), expected);
        if expected == 3 {
            let names: Vec<_> = plan
                .rename_paths()
                .map(|(p, n)| {
                    (
                        p.file_name().unwrap().to_owned(),
                        n.file_name().unwrap().to_owned(),
                    )
                })
                .collect();
            assert_eq!(names[1].0, "2.jpg");
            assert_eq!(names[1].1, "A (2).jpg");
        }
    }
}

#[test]
fn nested_rename_rollback_history_and_mark_paths() {
    for cancel_at in [0, 1, 3, 5] {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("before");
        let file = root.join("sub/photo.jpg");
        let after = tmp.path().join("after/set/new.jpg");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(&file, b"photo").unwrap();
        let c: Arc<TaskControl> = Arc::new_cyclic(|w: &std::sync::Weak<TaskControl>| {
            let weak = w.clone();
            TaskControl::with_observer(move |p| {
                if cancel_at > 0 && p.processed_files == cancel_at {
                    weak.upgrade().unwrap().cancel();
                }
            })
        });
        c.watch_paths([&file].into_iter());
        let tree = BatchRange {
            roots: vec![file.clone(), root.clone()],
            scope: BatchScope::Both,
            ..Default::default()
        }
        .read(&Host, &c, None)
        .unwrap();
        assert_eq!(tree.paths.len(), 3);
        let plan = Arc::new(tree.snapshot)
            .preview(
                &Host,
                &Rule {
                    mode: Mode::List,
                    protect: false,
                    ..Default::default()
                },
                "after\nset\nnew.jpg",
                &BatchSelection::default(),
                &c,
            )
            .unwrap();
        assert_eq!(plan.errors(), 0);
        let result = plan.execute(&Host, &c);
        if cancel_at == 0 {
            assert_eq!(result.unwrap(), 3);
            assert_eq!(c.take_changes()[&file], Some(after.clone()));
            assert_eq!(fs::read(&after).unwrap(), b"photo");
            let history = c.take_history();
            assert_eq!(history.len(), 3);
            let undo = TaskControl::default();
            Undo::replay(&Host, &history, &undo).unwrap();
            let redo = TaskControl::default();
            Undo::replay(&Host, &undo.take_history(), &redo).unwrap();
            assert_eq!(fs::read(&after).unwrap(), b"photo");
            Undo::replay(&Host, &redo.take_history(), &TaskControl::default()).unwrap();
        } else {
            assert!(result.is_err());
        }
        assert_eq!(fs::read(&file).unwrap(), b"photo");
        for p in [tmp.path(), &root, &root.join("sub")] {
            assert_eq!(fs::read_dir(p).unwrap().count(), 1);
        }
    }
}
