#![cfg(target_os = "macos")]

use std::{
    fs, io,
    sync::{Arc, atomic::AtomicBool},
};
use xfm_filesystem::{MovePlan, Operation, TaskControl, Undo, execute, promises};
use xfm_platform::{ExportFiles, ExportItem, FileOps, PortableEntry};
use xfm_platform_macos::Mac;

#[test]
fn auto_move_only_renames_on_the_verified_device() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("a");
    let parent = dir.path().join("b");
    fs::create_dir(&parent).unwrap();
    fs::write(&source, "safe").unwrap();
    let before = Mac.inspect(&source).unwrap().stamp.id;
    assert!(MovePlan::same_volume_hint(
        &Mac,
        std::slice::from_ref(&source),
        &parent
    ));
    assert!(!MovePlan::same_volume_hint(&Mac, &[], &parent));
    let plan = MovePlan::prepare(&Mac, vec![source.clone()], &parent)
        .unwrap()
        .local_only()
        .unwrap();
    let task = TaskControl::default();
    execute(&Mac, Operation::Move(plan), &task, |_| {
        panic!("unexpected conflict")
    })
    .unwrap();
    assert!(!source.exists());
    assert_eq!(Mac.inspect(&parent.join("a")).unwrap().stamp.id, before);
    Undo::replay(&Mac, &task.take_history(), &TaskControl::default()).unwrap();
    assert_eq!(fs::read(source).unwrap(), b"safe");
}

#[test]
fn restore_rejects_occupied_target_and_symlink_parent() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let from = dir.join("receipt");
    let to = dir.join("original");
    fs::write(&from, "saved").unwrap();
    fs::write(&to, "new").unwrap();
    assert!(Mac.restore_recycled(&from, &to).is_err());
    assert_eq!(fs::read(&to).unwrap(), b"new");
    std::os::unix::fs::symlink(&dir, dir.join("link")).unwrap();
    assert!(
        Mac.restore_recycled(&from, &dir.join("link/other"))
            .is_err()
    );
    assert_eq!(fs::read(&from).unwrap(), b"saved");
    Mac.restore_recycled(&from, &dir.join("restored")).unwrap();
    assert_eq!(fs::read(dir.join("restored")).unwrap(), b"saved");
}

struct Bundle(Vec<(&'static str, Option<u64>)>);
impl ExportFiles for Bundle {
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        Ok(self
            .0
            .iter()
            .map(|&(key, bytes)| ExportItem {
                relative: key.into(),
                entry: PortableEntry {
                    id: key.into(),
                    name: key.rsplit('\\').next().unwrap().into(),
                    folder: bytes.is_none(),
                    available: true,
                    bytes,
                    modified: None,
                    capacity: None,
                    free: None,
                },
            })
            .collect())
    }
    fn stream(
        &self,
        _: &PortableEntry,
        _: Arc<AtomicBool>,
        out: &mut (dyn io::Write + Send),
    ) -> io::Result<()> {
        out.write_all(b"abc")
    }
}

#[test]
fn archive_root_rename_empty_directory_and_clipboard_lifetime() {
    let bundle = Bundle(vec![
        ("目录", None),
        ("目录\\empty", None),
        ("目录\\x", Some(3)),
        ("y", Some(3)),
    ]);
    let items = promises::archive(Arc::new(Mac), Arc::new(bundle)).unwrap();
    assert_eq!(items.len(), 2);
    let dir = tempfile::tempdir().unwrap();
    let renamed = dir.path().join("new name");
    (items[0].write)(&renamed).unwrap();
    assert!(renamed.join("empty").is_dir());
    assert_eq!(fs::read(renamed.join("x")).unwrap(), b"abc");
    let (lease, paths) = promises::clipboard(items).unwrap();
    assert_eq!(fs::read(&paths[1]).unwrap(), b"abc");
    drop(lease);
    assert!(paths.iter().all(|p| !p.exists()));
}

#[test]
fn malformed_archive_paths_and_short_writes_are_not_published() {
    for bad in ["root\\..\\x", "root\\../x", "root\\", "other\\x", "/abs"] {
        let src = Bundle(vec![("root", None), (bad, Some(3))]);
        assert!(promises::archive(Arc::new(Mac), Arc::new(src)).is_err());
    }
    let src = Bundle(vec![("root", None), ("root\\file", Some(4))]);
    let items = promises::archive(Arc::new(Mac), Arc::new(src)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert!((items[0].write)(&dir.path().join("failed")).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
#[ignore = "使用一次性临时文件实测系统废纸篓, 仅在 Mac 专项回归中运行"]
fn trash_receipt_can_restore_and_redo_when_system_grants_access() {
    let dir = tempfile::Builder::new()
        .prefix("xfm-undo-test-")
        .tempdir()
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join(root.file_name().unwrap()).with_extension("txt");
    fs::write(&file, b"temporary XFM fixture").unwrap();
    let plan = xfm_filesystem::prepare_delete(
        &Mac,
        &root,
        std::slice::from_ref(&file),
        xfm_core::DeleteMode::Recycle,
    )
    .unwrap();
    let task = TaskControl::default();
    execute(&Mac, Operation::Delete(plan), &task, |_| {
        panic!("unexpected conflict")
    })
    .unwrap();
    assert!(!file.exists());
    let receipt = task.take_undo();
    if let Some(issue) = receipt.issue {
        // 受 TCC 限制的 SSH 会话有可能不能检查废纸篓, 此时不得捏造可撤销记录.
        assert!(receipt.items.is_empty());
        eprintln!("XFM_TRASH_NO_ACCESS {issue:?}");
        return;
    }
    println!("XFM_TRASH_ACCESS verified");
    let redo = TaskControl::default();
    fs::write(&file, b"collision").unwrap();
    assert!(Undo::replay(&Mac, &receipt.items, &redo).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"collision");
    fs::rename(&file, root.join("kept")).unwrap();
    Undo::replay(&Mac, &receipt.items, &redo).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"temporary XFM fixture");
    let again = TaskControl::default();
    Undo::replay(&Mac, &redo.take_history(), &again).unwrap();
    assert!(!file.exists());
    Undo::replay(&Mac, &again.take_history(), &TaskControl::default()).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"temporary XFM fixture");
}
