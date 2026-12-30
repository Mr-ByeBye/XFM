#![cfg(any(windows, target_os = "macos"))]
use std::{fs, path::Path};
use xfm_core::DeleteMode;
use xfm_filesystem::{DeleteProtection, Operation, TaskControl, execute, prepare_delete};
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Host;
#[cfg(windows)]
use xfm_platform_windows::Windows as Host;

fn operation(path: &Path, mode: DeleteMode) -> Operation {
    Operation::Delete(
        prepare_delete(&Host, path.parent().unwrap(), &[path.to_owned()], mode).unwrap(),
    )
}

#[test]
fn skip_guard_rechecks_empty_directory_before_irreversible_delete() {
    for mode in DeleteMode::ALL {
        let tmp = tempfile::tempdir().unwrap();
        #[cfg(target_os = "macos")]
        let base = tmp.path().canonicalize().unwrap();
        #[cfg(windows)]
        let base = tmp.path().to_owned();
        let folder = base.join("empty");
        fs::create_dir(&folder).unwrap();
        let mut plan = prepare_delete(&Host, &base, std::slice::from_ref(&folder), mode).unwrap();
        assert!(plan.can_skip_prompt(true));
        let added = folder.join("keep");
        fs::write(&added, b"keep").unwrap();
        if mode != DeleteMode::Recycle {
            assert!(
                execute(
                    &Host,
                    Operation::Delete(plan),
                    &TaskControl::default(),
                    |_| unreachable!()
                )
                .is_err()
            );
            assert_eq!(fs::read(&added).unwrap(), b"keep");
        }
        let mut fresh = prepare_delete(&Host, &base, std::slice::from_ref(&folder), mode).unwrap();
        assert_eq!(
            fresh.prompt_reason(true),
            Some(DeleteProtection::NonemptyFolder)
        );
        assert!(!fresh.can_skip_prompt(true));
        assert_eq!(fresh.can_skip_prompt(false), mode == DeleteMode::Recycle);
        fs::remove_file(&added).unwrap();
        fs::create_dir(folder.join("nested")).unwrap();
        let mut nested = prepare_delete(&Host, &base, std::slice::from_ref(&folder), mode).unwrap();
        assert_eq!(nested.can_skip_prompt(false), mode == DeleteMode::Recycle);
    }
}

#[test]
fn batch_and_unreadable_folders_keep_distinct_confirmation_reasons() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let file = base.join("keep");
    fs::write(&file, b"keep").unwrap();
    for mode in DeleteMode::ALL {
        let folder = base.join("empty");
        fs::create_dir(&folder).unwrap();
        let mut batch =
            prepare_delete(&Host, &base, &[file.clone(), folder.clone()], mode).unwrap();
        assert_eq!(
            batch.prompt_reason(false),
            (mode != DeleteMode::Recycle).then_some(DeleteProtection::BatchWithFolders)
        );
        fs::remove_dir(&folder).unwrap();
        assert_eq!(
            batch.prompt_reason(false),
            Some(DeleteProtection::UnreadableFolder)
        );
    }
}

#[cfg(windows)]
#[test]
fn case_variant_of_the_same_local_directory_keeps_the_chosen_prompt_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("MixedCase");
    fs::create_dir(&base).unwrap();
    fs::write(base.join("keep.txt"), b"data").unwrap();
    fs::create_dir(base.join("folder")).unwrap();
    fs::write(base.join("folder/keep.txt"), b"child").unwrap();
    let entered = tmp.path().join("MIXEDCASE");
    // Windows 允许开启区分大小写的目录. 只有两种拼写实际解析到同一个目录时才适用
    if entered.canonicalize().ok() != base.canonicalize().ok() {
        return;
    }
    for mode in DeleteMode::ALL {
        let mut file = prepare_delete(&Host, &entered, &[entered.join("keep.txt")], mode).unwrap();
        assert!(file.can_skip_prompt(true), "{mode:?}");
        let mut folder = prepare_delete(&Host, &entered, &[entered.join("folder")], mode).unwrap();
        assert!(!folder.can_skip_prompt(true));
        assert_eq!(folder.can_skip_prompt(false), mode == DeleteMode::Recycle);
    }
}

#[test]
fn permanent_modes_remove_only_the_selected_tree() {
    for mode in [DeleteMode::Permanent, DeleteMode::Fast] {
        let test = tempfile::tempdir().unwrap();
        let dir = test.path().join("选中 目录");
        let child = dir.join("子");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("中.txt"), b"1").unwrap();
        let keep = test.path().join("保留");
        fs::write(&keep, b"2").unwrap();
        let control = TaskControl::default();
        control.watch_paths([child.join("中.txt"), keep.clone()].iter());
        execute(&Host, operation(&dir, mode), &control, |_| unreachable!()).unwrap();
        assert_eq!(
            control.take_undo().issue,
            Some(xfm_filesystem::UndoIssue::PermanentDelete)
        );
        let changes = control.take_changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[&dir], None);
        assert!(!dir.exists());
        assert_eq!(fs::read(keep).unwrap(), b"2");
    }
}

#[test]
fn cancellation_replacement_and_wrong_parent_stop_deletion() {
    let test = tempfile::tempdir().unwrap();
    let path = test.path().join("old.txt");
    fs::write(&path, b"old").unwrap();
    for mode in DeleteMode::ALL {
        let task = operation(&path, mode);
        let cancel = TaskControl::default();
        cancel.watch_paths(std::iter::once(&path));
        cancel.cancel();
        assert!(
            execute(&Host, task.clone(), &cancel, |_| unreachable!())
                .unwrap_err()
                .is_cancelled()
        );
        assert!(cancel.take_changes().is_empty());
        fs::rename(&path, test.path().join(format!("saved-{mode:?}"))).unwrap();
        fs::write(&path, b"new").unwrap();
        assert!(execute(&Host, task, &TaskControl::default(), |_| unreachable!()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert!(prepare_delete(&Host, test.path(), &[test.path().into()], mode).is_err());
    }
}
#[cfg(windows)]
#[test]
fn bandizip_readonly_directory_and_sharing_violation_are_distinct() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    for mode in [DeleteMode::Permanent, DeleteMode::Fast] {
        let folder = temp.path().join("Bandizip");
        fs::create_dir(&folder).unwrap();
        let run = || {
            execute(
                &Host,
                operation(&folder, mode),
                &TaskControl::default(),
                |_| unreachable!(),
            )
        };
        let lock = fs::File::options()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000)
            .open(&folder)
            .unwrap();
        let error = run().unwrap_err();
        assert!(error.in_use(), "{error}");
        assert!(folder.exists());
        drop(lock);
        let mut permissions = fs::metadata(&folder).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&folder, permissions).unwrap();
        run().unwrap_or_else(|err| panic!("{err}"));
        assert!(!folder.exists());
    }
}

#[cfg(windows)]
#[test]
fn locked_file_survives_failed_recycling() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("正在使用.txt");
    fs::write(&path, b"keep").unwrap();
    let guard = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let op = operation(&path, DeleteMode::Recycle);
    assert!(execute(&Host, op, &TaskControl::default(), |_| unreachable!()).is_err());
    drop(guard);
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn fast_handles_wrappers_and_multiple_batches() {
    let test = tempfile::tempdir().unwrap();
    let outer = test.path().join("待删");
    let inner = outer.join("一层").join("第二层");
    fs::create_dir_all(&inner).unwrap();
    for index in 0..2050 {
        fs::File::create_new(inner.join(index.to_string())).unwrap();
    }
    let progress = TaskControl::default();
    let result = execute(
        &Host,
        operation(&outer, DeleteMode::Fast),
        &progress,
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(result.directories, 1);
    assert_eq!(progress.progress().processed_files, 1);
    assert!(!outer.try_exists().unwrap());
}

#[test]
fn fast_selection_stops_on_cancel_and_counts_only_completed_items() {
    use std::sync::{Arc, Weak};
    let test = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..256)
        .map(|i| {
            let path = test.path().join(format!("{i}.txt"));
            fs::write(&path, b"test").unwrap();
            path
        })
        .collect();
    let plan = prepare_delete(&Host, test.path(), &paths, DeleteMode::Fast).unwrap();
    let control = Arc::new_cyclic(|weak: &Weak<TaskControl>| {
        let control = weak.clone();
        TaskControl::with_observer(move |p| {
            if p.processed_files >= 10 {
                control.upgrade().unwrap().cancel();
            }
        })
    });
    let error = execute(&Host, Operation::Delete(plan), &control, |_| unreachable!()).unwrap_err();
    assert!(error.is_cancelled());
    let done = control.progress().processed_files as usize;
    assert!((10..paths.len()).contains(&done));
    assert_eq!(
        paths.iter().filter(|p| !p.try_exists().unwrap()).count(),
        done
    );
}

#[test]
fn fast_does_not_remove_replacements_in_large_selections() {
    let test = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..128)
        .map(|i| {
            let path = test.path().join(i.to_string());
            fs::write(&path, b"initial").unwrap();
            path
        })
        .collect();
    let plan = prepare_delete(&Host, test.path(), &paths, DeleteMode::Fast).unwrap();
    fs::rename(&paths[0], test.path().join("original")).unwrap();
    fs::write(&paths[0], b"replacement").unwrap();
    let error = execute(
        &Host,
        Operation::Delete(plan),
        &TaskControl::default(),
        |_| unreachable!(),
    )
    .unwrap_err();
    assert!(!error.is_cancelled());
    assert_eq!(fs::read(&paths[0]).unwrap(), b"replacement");
}

#[cfg(windows)]
#[test]
fn fast_failure_keeps_locked_file_and_stops_before_next_selection() {
    use std::os::windows::fs::OpenOptionsExt;
    let test = tempfile::tempdir().unwrap();
    let outer = test.path().join("first");
    fs::create_dir(&outer).unwrap();
    for index in 0..10 {
        fs::create_dir(outer.join(index.to_string())).unwrap();
    }
    let file = outer.join("0").join("locked");
    let next = test.path().join("next");
    fs::write(&file, b"locked").unwrap();
    fs::write(&next, b"keep").unwrap();
    let guard = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    let plan =
        prepare_delete(&Host, test.path(), &[outer, next.clone()], DeleteMode::Fast).unwrap();
    let control = TaskControl::default();
    let error = execute(&Host, Operation::Delete(plan), &control, |_| unreachable!()).unwrap_err();
    assert!(!error.is_cancelled());
    assert_eq!(control.progress().processed_files, 0);
    drop(guard);
    assert_eq!(fs::read(&file).unwrap(), b"locked");
    assert_eq!(fs::read(next).unwrap(), b"keep");
}

#[cfg(windows)]
#[test]
fn fast_never_enters_a_junction() {
    let test = tempfile::tempdir().unwrap();
    let tree = test.path().join("tree");
    let outside = test.path().join("outside");
    fs::create_dir(&tree).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"keep").unwrap();
    let result = std::process::Command::new("cmd.exe")
        .current_dir(test.path())
        .args(["/D", "/C", "mklink", "/J", r"tree\link", "outside"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let link = tree.join("link");
    for mode in DeleteMode::ALL {
        let mut redirected = prepare_delete(&Host, &link, &[link.join("keep")], mode).unwrap();
        assert_eq!(
            redirected.prompt_reason(false),
            Some(DeleteProtection::UnverifiedLocation)
        );
    }
    let result = execute(
        &Host,
        operation(&tree, DeleteMode::Fast),
        &TaskControl::default(),
        |_| unreachable!(),
    );
    if let Err(error) = result {
        assert!(!error.is_cancelled());
        assert!(tree.try_exists().unwrap());
    }
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"keep");
}

#[test]
#[ignore = "仅在交互环境中对临时文件验证真实系统回收操作"]
fn recycle_temporary_item() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("XFM 回收测试.txt");
    fs::write(&path, b"XFM temporary test").unwrap();
    execute(
        &Host,
        operation(&path, DeleteMode::Recycle),
        &TaskControl::default(),
        |_| unreachable!(),
    )
    .unwrap();
    assert!(!path.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn mac_delete_keeps_link_target_and_accepts_native_names() {
    use std::os::unix::{ffi::OsStringExt, fs::symlink};
    for mode in [DeleteMode::Permanent, DeleteMode::Fast] {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("目标");
        let tree = root.path().join("测试:文件夹");
        fs::create_dir(&tree).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"safe").unwrap();
        symlink(&outside, tree.join("link")).unwrap();
        symlink(&tree, tree.join("loop")).unwrap();
        fs::write(tree.join("带 空格?"), b"ok").unwrap();
        // 有些 macOS 卷不支持非 UTF-8 文件名, 不把该限制当作删除失败
        let raw = tree.join(std::ffi::OsString::from_vec(vec![0xfe]));
        if let Err(e) = fs::write(raw, b"raw") {
            assert!(matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::EILSEQ)
            ));
        }
        execute(
            &Host,
            operation(&tree, mode),
            &TaskControl::default(),
            |_| unreachable!(),
        )
        .unwrap();
        assert!(!tree.try_exists().unwrap());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"safe");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_delete_rejects_replaced_parent() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    let original = root.path().join("old");
    let outside = root.path().join("outside");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(parent.join("same"), b"original").unwrap();
    fs::write(outside.join("same"), b"external").unwrap();
    let op = operation(&parent.join("same"), DeleteMode::Fast);
    fs::rename(&parent, &original).unwrap();
    std::os::unix::fs::symlink(&outside, &parent).unwrap();
    assert!(execute(&Host, op, &TaskControl::default(), |_| unreachable!()).is_err());
    assert_eq!(fs::read(outside.join("same")).unwrap(), b"external");
    assert_eq!(fs::read(original.join("same")).unwrap(), b"original");
}
