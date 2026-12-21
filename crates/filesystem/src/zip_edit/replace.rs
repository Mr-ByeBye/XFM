//! 新包和回退文件都在同卷的独占目录内. 一旦进入替换步骤, 禁止析构时自动删包.
use super::{Phase, Progress, stream};
use std::{fs, io, path::Path, sync::atomic::AtomicBool};
use tempfile::TempPath;

use super::stream::{Baseline, Signature};

fn matches(path: &Path, expected: Signature) -> bool {
    stream::verify(path, expected, &AtomicBool::new(false)).is_ok()
}

#[cfg(windows)]
fn swap(dest: &Path, new: &Path, old: &Path) -> io::Result<()> {
    use windows::{
        Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW},
        core::HSTRING,
    };
    // 三个 UTF-16 路径在同步调用期间保持有效. 每次都提供独立的回退路径,
    // 包括撤销及连续保存, 避免替换失败时 Windows 已移除原文件.
    unsafe {
        ReplaceFileW(
            &HSTRING::from(dest.as_os_str()),
            &HSTRING::from(new.as_os_str()),
            &HSTRING::from(old.as_os_str()),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn swap(dest: &Path, new: &Path, old: &Path) -> io::Result<()> {
    fs::set_permissions(new, fs::metadata(dest)?.permissions())?;
    fs::hard_link(dest, old)?;
    fs::rename(new, dest)
}

pub(super) struct Verified {
    pub guard: stream::Checked,
    pub signature: Signature,
}

pub(super) struct Original<'a> {
    pub guard: stream::Checked,
    pub baseline: &'a Baseline,
}
impl Original<'_> {
    pub fn confirm(&self, path: &Path, _stop: &AtomicBool, _progress: &Progress) -> io::Result<()> {
        #[cfg(not(windows))]
        {
            let Baseline::Full(signature) = self.baseline;
            stream::recheck(path, *signature, _stop, _progress)?;
        }
        self.guard.confirm(path)?;
        self.baseline.check_watch()
    }

    fn matches(&self, path: &Path) -> bool {
        match self.baseline {
            Baseline::Full(signature) => matches(path, *signature),
            #[cfg(windows)]
            Baseline::Watched { .. } => {
                self.guard.confirm(path).is_ok() && self.baseline.check_watch().is_ok()
            }
        }
    }
}
impl Verified {
    pub fn confirm(&self, path: &Path, _stop: &AtomicBool, _progress: &Progress) -> io::Result<()> {
        #[cfg(not(windows))]
        stream::recheck(path, self.signature, _stop, _progress)?;
        self.guard.confirm(path)
    }
}

pub(super) fn publish(
    temp: TempPath,
    dest: &Path,
    original: Original<'_>,
    updated: Verified,
    stop: &AtomicBool,
    progress: &Progress,
) -> io::Result<()> {
    replace_with(temp, dest, original, updated, stop, progress, swap)
}

fn replace_with(
    temp: TempPath,
    dest: &Path,
    original: Original<'_>,
    updated: Verified,
    stop: &AtomicBool,
    progress: &Progress,
    replace: impl FnOnce(&Path, &Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let after = updated.signature;
    let dir = temp.parent().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    let old = dir.join("original.zip");
    let new = dir.join("updated.zip");
    let recovery = |err: io::Error| {
        io::Error::other(format!(
            "{}  {}  ({err})",
            xfm_core::tr("请检查 ZIP 恢复目录"),
            dir.display()
        ))
    };
    // 清理只涉及已经确认的文件. 如果出现了其他项目, 不能递归删除目录.
    temp.persist_noclobber(&new).map_err(|e| e.error)?;
    let discard_new = || {
        if !stream::same_file(&new, after) {
            return Err(recovery(io::ErrorKind::InvalidData.into()));
        }
        fs::remove_file(&new).map_err(recovery)
    };
    let final_check = || {
        original.confirm(dest, stop, progress)?;
        updated.confirm(&new, stop, progress)?;
        original.guard.confirm(dest)?;
        progress.commit(stop)
    };
    if let Err(err) = final_check() {
        updated.guard.confirm(&new).map_err(recovery)?;
        discard_new()?;
        return Err(err);
    }
    let size = updated.guard.size();
    let total = size.saturating_add(if cfg!(windows) {
        0
    } else {
        original.guard.size()
    });
    // 在释放临时包的写保护前开始监视, 跨过 ReplaceFileW 独占
    // 打开新包的间隙. 文件系统拒绝或中断监视时, 回退到替换后完整回读.
    #[cfg(windows)]
    let watch = stream::Watch::start(&new, after.id);
    drop(updated);
    // 从此处到完成核验之间不能取消. 系统调用失败不代表原包仍在原路径.
    if let Err(err) = replace(dest, &new, &old) {
        if original.matches(dest) && matches(&new, after) && !old.try_exists().unwrap_or(true) {
            discard_new()?;
            return Err(err);
        }
        if fs::symlink_metadata(dest).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            && original.matches(&old)
        {
            // 不覆盖已被其他进程重新创建的目标, 失败也要留下两份恢复材料.
            fs::hard_link(&old, dest).map_err(recovery)?;
        }
        return Err(recovery(err));
    }
    let finish = AtomicBool::new(false);
    let verify_saved = || {
        #[cfg(windows)]
        if let Some(watch) = watch {
            let saved = stream::Checked::open(dest, after.id)?;
            if saved.size() == size && watch.intact() {
                return Ok(saved);
            }
        }
        progress.stage(Phase::Finalizing, total);
        stream::recheck(dest, after, &finish, progress)
    };
    let saved = verify_saved().map_err(recovery)?;
    original
        .confirm(&old, &finish, progress)
        .map_err(recovery)?;
    saved.confirm(dest).map_err(recovery)?;
    fs::remove_file(&old).map_err(recovery)?;
    drop(original);
    fs::remove_dir(&dir).map_err(recovery)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn run(dir: &Path, replace: impl FnOnce(&Path, &Path, &Path) -> io::Result<()>) -> io::Error {
        let dest = dir.join("sample.zip");
        fs::write(&dest, b"old").unwrap();
        let scratch = super::super::recovery::Scratch::create(&dest, None).unwrap();
        let mut temp = NamedTempFile::new_in(&scratch.dir).unwrap();
        temp.write_all(b"new").unwrap();
        let before = stream::signature(&dest, &AtomicBool::new(false)).unwrap().1;
        let after = stream::fingerprint(temp.as_file_mut(), &AtomicBool::new(false))
            .unwrap()
            .1;
        let temp = temp.into_temp_path();
        let original = Original {
            guard: stream::Checked::open(&dest, before.id).unwrap(),
            baseline: &Baseline::Full(before),
        };
        let updated = Verified {
            guard: stream::Checked::open(&temp, after.id).unwrap(),
            signature: after,
        };
        replace_with(
            temp,
            &dest,
            original,
            updated,
            &AtomicBool::new(false),
            &Progress::default(),
            replace,
        )
        .unwrap_err()
    }

    #[test]
    fn failed_before_swap_does_not_leave_files() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), |_, _, _| {
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(fs::read(dir.path().join("sample.zip")).unwrap(), b"old");
    }

    #[test]
    fn failed_after_displacing_original_keeps_both_and_restores_path() {
        let dir = tempfile::tempdir().unwrap();
        let err = run(dir.path(), |dest, _, old| {
            fs::rename(dest, old)?;
            Err(io::ErrorKind::PermissionDenied.into())
        });
        let recovery = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        assert!(err.to_string().contains(&*recovery.to_string_lossy()));
        assert_eq!(fs::read(dir.path().join("sample.zip")).unwrap(), b"old");
        assert_eq!(fs::read(recovery.join("original.zip")).unwrap(), b"old");
        assert_eq!(fs::read(recovery.join("updated.zip")).unwrap(), b"new");
    }

    #[test]
    fn post_swap_mismatch_preserves_original_and_external_file() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), |dest, new, old| {
            fs::rename(dest, old)?;
            fs::rename(new, dest)?;
            fs::write(dest, b"external")
        });
        assert_eq!(
            fs::read(dir.path().join("sample.zip")).unwrap(),
            b"external"
        );
        let recovery = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        assert_eq!(fs::read(recovery.join("original.zip")).unwrap(), b"old");
    }

    #[test]
    fn same_size_write_during_swap_cannot_bypass_readback() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), |dest, new, old| {
            let modified = fs::metadata(new)?.modified()?;
            swap(dest, new, old)?;
            let mut file = fs::File::options().write(true).open(dest)?;
            file.write_all(b"bad")?;
            file.set_modified(modified)
        });
        assert_eq!(fs::read(dir.path().join("sample.zip")).unwrap(), b"bad");
        let recovery = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap();
        assert_eq!(fs::read(recovery.join("original.zip")).unwrap(), b"old");
    }
}
