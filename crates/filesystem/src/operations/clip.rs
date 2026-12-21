use super::*;
use std::io::{Read, Write};

// 在目标目录中写完再以不覆盖方式提交
pub fn save_clip(ops: &dyn FileOps, parent: &Path, name: &Path, bytes: &[u8]) -> Result<PathBuf> {
    save_new_file(ops, parent, name, bytes)
}

/// 外部设备的名称必须先作为单个文件名校验, 禁止路径穿越,设备名和备用数据流.
pub fn save_new_file(
    ops: &dyn FileOps,
    parent: &Path,
    name: &Path,
    bytes: &[u8],
) -> Result<PathBuf> {
    persist(ops, parent, name, bytes).map(|(path, ..)| path)
}

/// 文件已提交但凭据不足时保留保存结果, 由界面明确告知无法安全撤销
pub fn save_with_undo(
    ops: &dyn FileOps,
    parent: &Path,
    name: &Path,
    bytes: &[u8],
) -> Result<(PathBuf, Option<Undo>)> {
    let (path, file, dir) = persist(ops, parent, name, bytes)?;
    let undo = saved_undo(ops, &dir, &path, file, bytes);
    Ok((path, undo))
}

fn saved_undo(
    ops: &dyn FileOps,
    dir: &CheckedDirectory,
    path: &Path,
    file: fs::File,
    bytes: &[u8],
) -> Option<Undo> {
    // 持有提交句柄直到重新打开同一对象. Windows 最后一个写句柄关闭后再采集时间戳
    let id = ops.inspect_open_file(&file).ok()?.stamp.id;
    let mut reader = ops.open_source(path).ok()?;
    drop(file);
    let stamp = ops.inspect_open_file(&reader).ok()?.stamp;
    if stamp.id != id || stamp.kind != ObjectKind::File || stamp.bytes != bytes.len() as u64 {
        return None;
    }
    // 即使身份和长度相同, 原地修改也不能当作刚写入的内容
    let mut buf = [0u8; 16 * 1024];
    for chunk in bytes.chunks(buf.len()) {
        reader.read_exact(&mut buf[..chunk.len()]).ok()?;
        if &buf[..chunk.len()] != chunk {
            return None;
        }
    }
    let item = Undo::created_verified(ops, path, stamp)?;
    dir.check(ops).ok()?;
    Some(item)
}

fn persist(
    ops: &dyn FileOps,
    parent: &Path,
    name: &Path,
    bytes: &[u8],
) -> Result<(PathBuf, fs::File, CheckedDirectory)> {
    validate_component(name.as_os_str()).at(xfm_core::tr("名称无效"), name)?;
    let dir = CheckedDirectory::resolve(ops, parent)?;
    if name.file_name() != Some(name.as_os_str())
        || name.to_str().is_none_or(|s| s.contains(['/', '\\', ':']))
    {
        return Err(changed(xfm_core::tr("名称无效"), name));
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".xfm-clip-")
        .tempfile_in(&dir.path)
        .at(xfm_core::tr("无法新建临时文件"), parent)?;
    temp.write_all(bytes)
        .at(xfm_core::tr("无法写入文件"), temp.path())?;
    temp.as_file()
        .sync_all()
        .at(xfm_core::tr("无法完成写入"), temp.path())?;
    if temp
        .as_file()
        .metadata()
        .at(xfm_core::tr("无法核对长度"), temp.path())?
        .len()
        != bytes.len() as u64
    {
        return Err(changed(xfm_core::tr("写入长度不符"), temp.path()));
    }
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ext = name.extension().unwrap_or_default().to_string_lossy();
    let mut path = dir.path.join(name);
    for n in 2..=10001 {
        dir.check(ops)?;
        match temp.persist_noclobber(&path) {
            Ok(file) => return Ok((path, file, dir)),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                temp = e.file;
                let suffix = if ext.is_empty() {
                    String::new()
                } else {
                    format!(".{ext}")
                };
                path = dir.path.join(format!("{stem} ({n}){suffix}"));
            }
            Err(e) => {
                return Err(OperationError::at(
                    xfm_core::tr("无法保存文件"),
                    &path,
                    e.error,
                ));
            }
        }
    }
    Err(changed(xfm_core::tr("目标目录同名文件过多"), &path))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use xfm_platform::Platform;
    use xfm_platform_windows::Windows;

    #[test]
    fn saved_clip_proof_rejects_replacement_or_in_place_edit() {
        let temp = tempfile::tempdir().unwrap();
        let ops = Windows.file_ops().unwrap();
        let save = || persist(ops, temp.path(), Path::new("内容.txt"), b"old").unwrap();
        let (path, file, dir) = save();
        fs::rename(&path, temp.path().join("original.txt")).unwrap();
        fs::write(&path, b"old").unwrap();
        assert!(saved_undo(ops, &dir, &path, file, b"old").is_none());
        let (path, file, dir) = save();
        fs::write(&path, b"new").unwrap();
        assert!(saved_undo(ops, &dir, &path, file, b"old").is_none());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let (_, undo) = save_with_undo(ops, temp.path(), Path::new("ok.txt"), &[3; 16385]).unwrap();
        assert!(undo.is_some());
    }
}
