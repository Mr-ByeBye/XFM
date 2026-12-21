use super::*;
use windows::Win32::{System::Com::*, UI::Shell::*};
use xfm_platform::BinItem;
pub(super) fn enumerate() -> Option<Vec<u8>> {
    // 回收站由系统按当前用户枚举, 所有接口只在隔离进程的 STA 内使用
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let result = (|| {
            let folder: IShellItem =
                SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).ok()?;
            let iter: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems).ok()?;
            let mut out = vec![1];
            loop {
                let mut items = [None];
                iter.Next(&mut items, None).ok()?;
                let Some(item) = items[0].take() else { break };
                let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
                CoTaskMemFree(Some(raw.as_ptr().cast()));
                let record = record(path)?;
                let bytes = serde_json::to_vec(&(
                    record.item.as_os_str().encode_wide().collect::<Vec<_>>(),
                    record
                        .original
                        .as_os_str()
                        .encode_wide()
                        .collect::<Vec<_>>(),
                    record.bytes,
                    record.deleted,
                    record.folder,
                ))
                .ok()?;
                if out.len() + bytes.len() + 4 > MAX_FRAME {
                    return None;
                }
                write_frame(&mut out, &bytes).ok()?;
            }
            Some(out)
        })();
        CoUninitialize();
        result
    }
}
fn record(item: PathBuf) -> Option<BinItem> {
    let mut name = item.file_name()?.encode_wide().collect::<Vec<_>>();
    if !name.starts_with(&[36, 82]) {
        return None;
    }
    name[1] = 73;
    let mut b = Vec::new();
    std::fs::File::open(item.with_file_name(OsString::from_wide(&name)))
        .ok()?
        .take(65568)
        .read_to_end(&mut b)
        .ok()?;
    let field = |p| Some(u64::from_le_bytes(b.get(p..p + 8)?.try_into().ok()?));
    let path = match field(0)? {
        1 => b.get(24..)?,
        2 => b.get(28..)?,
        _ => return None,
    };
    let units = path
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .take_while(|&c| c != 0)
        .collect::<Vec<_>>();
    let original = PathBuf::from(OsString::from_wide(&units));
    if !original.is_absolute()
        || original.file_name().is_none()
        || original.ancestors().last() != item.ancestors().last()
        || original
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    Some(BinItem {
        folder: std::fs::symlink_metadata(&item).ok()?.is_dir(),
        item,
        original,
        bytes: field(8)?,
        deleted: field(16)?,
    })
}
pub(crate) fn items() -> io::Result<Vec<BinItem>> {
    let raw = process::BIN.call(vec![12])?;
    let mut data = raw.strip_prefix(&[1]).ok_or(ErrorKind::InvalidData)?;
    let mut rows = Vec::new();
    while !data.is_empty() {
        let (a, b, bytes, deleted, folder): (Vec<u16>, Vec<u16>, u64, u64, bool) =
            serde_json::from_slice(&read_frame(&mut data)?)?;
        rows.push(BinItem {
            folder,
            item: OsString::from_wide(&a).into(),
            original: OsString::from_wide(&b).into(),
            bytes,
            deleted,
        })
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.deleted));
    Ok(rows)
}

// 先用当前用户的 Shell 枚举确认归属, 再逐项复核元数据和目标冲突
pub(crate) fn restore(
    expected: &[BinItem],
    stop: &std::sync::atomic::AtomicBool,
    restore_one: impl FnMut(&BinItem) -> io::Result<()>,
) -> (usize, io::Result<()>) {
    match items() {
        Ok(current) => restore_checked(
            expected,
            current,
            stop,
            |p| record(p.to_owned()),
            restore_one,
        ),
        Err(e) => (0, Err(e)),
    }
}

fn restore_checked(
    expected: &[BinItem],
    current: Vec<BinItem>,
    stop: &std::sync::atomic::AtomicBool,
    lookup: impl Fn(&std::path::Path) -> Option<BinItem>,
    mut restore_one: impl FnMut(&BinItem) -> io::Result<()>,
) -> (usize, io::Result<()>) {
    let mut known: std::collections::HashMap<_, _> = current.iter().map(|i| (&i.item, i)).collect();
    let mut count = 0;
    let result = expected.iter().try_for_each(|item| {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        if known.remove(&item.item) != Some(item) || lookup(&item.item).as_ref() != Some(item) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        match std::fs::symlink_metadata(&item.original) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
        }
        restore_one(item)?;
        count += 1;
        Ok(())
    });
    (count, result)
}

#[test]
fn restore_rechecks_each_identity_and_stops_between_items() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let items = ["first", "second"].map(|name| BinItem {
        item: dir.path().join(format!("recycled-{name}")),
        original: dir.path().join(name),
        bytes: 10,
        deleted: 10,
        folder: false,
    });
    let stop = AtomicBool::new(false);
    let lookup = |p: &std::path::Path| items.iter().find(|i| i.item == p).cloned();
    let (count, result) = restore_checked(&items, items.to_vec(), &stop, lookup, |_| {
        stop.store(true, Ordering::Relaxed);
        Ok(())
    });
    assert_eq!(count, 1);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    stop.store(false, Ordering::Relaxed);
    let mut changed = items[0].clone();
    changed.deleted += 1;
    let (count, result) = restore_checked(
        &items,
        items.to_vec(),
        &stop,
        |_| Some(changed.clone()),
        |_| unreachable!(),
    );
    assert_eq!(count, 0);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
    std::fs::write(&items[0].original, b"existing").unwrap();
    let (_, result) = restore_checked(&items, items.to_vec(), &stop, lookup, |_| unreachable!());
    assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
}

// 仅使用当前用户回收站重新枚举出来的 IShellItem, 不从原路径创建删除对象.
// 即使用户确认了清空, 确认后才进入回收站的项目也不在本次操作范围内.
pub(crate) fn erase(expected: &[BinItem]) -> io::Result<()> {
    if expected.is_empty() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let _guard = crate::diagnostics::recycle_guard();
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || -> io::Result<()> {
                // 专用 STA 上枚举并提交, 所有 Shell 对象都在释放 COM 之前销毁.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                    let result = (|| -> io::Result<()> {
                        let mut pending = expected
                            .iter()
                            .map(|v| (&v.item, v))
                            .collect::<std::collections::HashMap<_, _>>();
                        if pending.len() != expected.len() {
                            return Err(ErrorKind::InvalidInput.into());
                        }
                        let folder: IShellItem = SHGetKnownFolderItem(
                            &FOLDERID_RecycleBinFolder,
                            KF_FLAG_DEFAULT,
                            None,
                        )?;
                        let iter: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
                        let op: IFileOperation =
                            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                        op.SetOperationFlags(
                            FOF_NOCONFIRMATION
                                | FOF_NO_CONNECTED_ELEMENTS
                                | FOF_SILENT
                                | FOF_NOERRORUI
                                | FOFX_EARLYFAILURE,
                        )?;
                        while !pending.is_empty() {
                            let mut batch = [None];
                            iter.Next(&mut batch, None)?;
                            let shell = batch[0].take().ok_or(ErrorKind::NotFound)?;
                            let raw = shell.GetDisplayName(SIGDN_FILESYSPATH)?;
                            let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
                            CoTaskMemFree(Some(raw.as_ptr().cast()));
                            if let Some(saved) = pending.remove(&path) {
                                if record(path).as_ref() != Some(saved) {
                                    return Err(ErrorKind::InvalidData.into());
                                }
                                op.DeleteItem(&shell, None)?;
                            }
                        }
                        op.PerformOperations()?;
                        if op.GetAnyOperationsAborted()?.as_bool() {
                            return Err(ErrorKind::Interrupted.into());
                        }
                        for item in expected {
                            match std::fs::symlink_metadata(&item.item) {
                                Err(e) if e.kind() == ErrorKind::NotFound => (),
                                Err(e) => return Err(e),
                                Ok(_) => {
                                    return Err(io::Error::other(xfm_core::tr(
                                        "未能永久删除所选项目",
                                    )));
                                }
                            }
                        }
                        Ok(())
                    })();
                    CoUninitialize();
                    result
                }
            })?
            .join()
            .map_err(|_| io::Error::other(xfm_core::tr("回收站操作线程异常")))?
    })
}
