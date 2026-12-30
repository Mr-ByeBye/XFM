mod batch;
mod history;
mod metadata_batch;
pub use history::{Undo, UndoBatch, UndoIssue};
mod clip;
pub use batch::*;
pub use clip::{save_clip, save_new_file, save_with_undo};
mod conflict;
mod delete;
mod dissolve;
pub use delete::{DeletePlan, DeleteProtection, prepare_delete};
pub use dissolve::{DissolvePlan, DissolveRow};
mod copy;
pub use copy::moving::MovePlan;
mod creation;
mod error;
pub use creation::{CreateKind, CreationPlan};
#[cfg(windows)]
mod portable;
#[cfg(windows)]
pub use portable::{DeviceAction, PortableCopy};
mod progress;
mod safety;

use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
};

use xfm_platform::{FileOps, FileStamp, ObjectKind};

use self::{
    error::{At, Result},
    safety::{
        CheckedDirectory, changed, checked_source, optional_stamp, same_data, validate_with_rules,
    },
};
pub use conflict::*;
pub use error::{OperationError, operation_display_path};
pub use progress::*;
pub use safety::{rename_component, validate_component};

#[derive(Clone, Debug)]
pub enum Operation {
    #[cfg(windows)]
    Portable(PortableCopy),
    Delete(DeletePlan),
    Dissolve(DissolvePlan),
    CreatePaths {
        parent: PathBuf,
        plan: CreationPlan,
    },
    Create {
        parent: PathBuf,
        name: OsString,
        directory: bool,
    },
    Rename {
        source: PathBuf,
        name: OsString,
        expected: Option<FileStamp>,
    },
    Move(MovePlan),
    Copy {
        sources: Vec<PathBuf>,
        parent: PathBuf,
    },
}

impl Operation {
    pub fn affected_directory(&self) -> Option<&Path> {
        match self {
            #[cfg(windows)]
            Self::Portable(job) => job.destination(),
            Self::Move(plan) => Some(&plan.parent),
            Self::CreatePaths { parent, .. }
            | Self::Create { parent, .. }
            | Self::Copy { parent, .. } => Some(parent),
            Self::Delete(plan) => Some(&plan.parent),
            Self::Dissolve(plan) => Some(&plan.affected),
            Self::Rename { source, .. } => source.parent(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub files: u64,
    pub directories: u64,
    pub skipped: u64,
    pub retained_backups: Vec<PathBuf>,
}

/// 排队前只核对各个源根, 不展开目录.正式执行时复用复制层的逐项复查
pub fn queued_copy_sources(
    ops: &dyn FileOps,
    paths: &[PathBuf],
    cancel: impl Fn() -> bool,
) -> std::result::Result<Vec<FileStamp>, OperationError> {
    paths
        .iter()
        .map(|path| {
            if cancel() {
                return Err(OperationError::cancelled(path));
            }
            let source = checked_source(ops, path)?;
            Ok(ops
                .inspect(&source)
                .at(xfm_core::tr("无法读取源项目"), &source)?
                .stamp)
        })
        .collect()
}

pub fn execute(
    ops: &dyn FileOps,
    operation: Operation,
    control: &TaskControl,
    conflict: impl FnMut(&Conflict) -> Answer,
) -> Result<Report> {
    control.update(|progress| progress.started = Some(std::time::Instant::now()));
    match operation {
        Operation::CreatePaths { parent, plan } => creation::run(ops, &parent, plan, control),
        #[cfg(windows)]
        Operation::Portable(job) => portable::run(ops, job, control),
        Operation::Delete(plan) => delete::run(ops, plan, control),
        Operation::Dissolve(plan) => plan.run(ops, control),
        Operation::Create {
            parent,
            name,
            directory,
        } => {
            validate_component(&name).at(xfm_core::tr("名称无效"), Path::new(&name))?;
            let parent = CheckedDirectory::resolve(ops, &parent)?;
            let path = parent.path.join(name);
            control.check(&path)?;
            parent.check(ops)?;
            let mut created = history::CreatedPaths::default();
            if directory {
                fs::create_dir(&path).at(xfm_core::tr("无法新建文件夹"), &path)?;
                created.directory(ops, &parent, &path);
            } else {
                let file = fs::File::create_new(&path).at(xfm_core::tr("无法新建文件"), &path)?;
                created.file(ops, &parent, &path, &file, 0);
            }
            created.finish(ops, control);
            Ok(Report {
                files: u64::from(!directory),
                directories: u64::from(directory),
                ..Report::default()
            })
        }
        Operation::Rename {
            source,
            name,
            expected,
        } => {
            let report = rename(ops, &source, name.clone(), expected, control)?;
            control.committed(&source, || Some(source.with_file_name(name)));
            Ok(report)
        }
        Operation::Move(plan) => copy::moving::run(ops, plan, control, conflict),
        Operation::Copy { sources, parent } => copy::run(ops, sources, &parent, control, conflict),
    }
}

#[derive(Debug)]
pub struct RenamePreview {
    pub name: OsString,
    pub cleaned: bool,
    pub source_stamp: FileStamp,
}

pub fn preview_rename(
    ops: &dyn FileOps,
    source: &Path,
    stem: &OsStr,
    extension: Option<&OsStr>,
    clean: bool,
) -> Result<RenamePreview> {
    let source = checked_source(ops, source)?;
    let parent = source.parent().unwrap_or(Path::new(""));
    let rules = ops
        .file_name_rules(parent)
        .at(xfm_core::tr("无法识别文件系统"), parent)?;
    let name = rename_component(stem, extension, rules, clean)
        .at(xfm_core::tr("名称无效"), Path::new(stem))?;
    let target = parent.join(&name);
    let expected = ops
        .inspect(&source)
        .at(xfm_core::tr("无法读取要重命名的项目"), &source)?
        .stamp;
    check_rename_target(ops, &source, &target, &name, expected)?;
    let cleaned = clean
        && rename_component(stem, extension, rules, false)
            .as_ref()
            .ok()
            != Some(&name);
    Ok(RenamePreview {
        name,
        cleaned,
        source_stamp: expected,
    })
}

fn rename(
    ops: &dyn FileOps,
    source: &Path,
    name: OsString,
    preview_stamp: Option<FileStamp>,
    control: &TaskControl,
) -> Result<Report> {
    validate_component(&name).at(xfm_core::tr("名称无效"), Path::new(&name))?;
    let source = checked_source(ops, source)?;
    let parent =
        CheckedDirectory::existing(ops, source.parent().unwrap_or(Path::new("")).to_path_buf())?;
    let rules = ops
        .file_name_rules(&parent.path)
        .at(xfm_core::tr("无法识别文件系统"), &parent.path)?;
    validate_with_rules(&name, rules).at(xfm_core::tr("名称无效"), Path::new(&name))?;
    let target = parent.path.join(&name);
    let expected = ops
        .inspect(&source)
        .at(xfm_core::tr("无法读取要重命名的项目"), &source)?
        .stamp;
    if preview_stamp.is_some_and(|preview| preview != expected) {
        return Err(changed(xfm_core::tr("预检后源项目已改变"), &source));
    }
    if source == target {
        return Ok(Report::default());
    }
    control.check(&source)?;
    parent.check(ops)?;
    check_rename_target(ops, &source, &target, &name, expected)?;
    let tree = control.local_tree(ops, &source, expected, 0);
    control.check_cancelled(&source)?;
    let (backup, captured) = park(ops, &parent, &source, expected)?;
    let commit = control
        .check(&target)
        .and_then(|()| parent.check(ops))
        .and_then(|()| verify(ops, &backup, captured, xfm_core::tr("暂存的源项目已改变")))
        .and_then(|()| control.check_cancelled(&target))
        .and_then(|()| {
            ops.rename_exclusive(&backup, &target)
                .at(xfm_core::tr("无法重命名"), &target)
        });
    if let Err(error) = commit {
        return Err(restore(ops, &backup, &source, error));
    }
    remove_recovery_parent(&backup);
    control.record_local(
        ops,
        &source,
        &target,
        expected,
        tree,
        history::LocalChange::Rename,
    );
    let directory = expected.kind == ObjectKind::Directory;
    Ok(Report {
        files: u64::from(!directory),
        directories: u64::from(directory),
        ..Report::default()
    })
}

fn check_rename_target(
    ops: &dyn FileOps,
    source: &Path,
    target: &Path,
    name: &OsStr,
    expected: FileStamp,
) -> Result<()> {
    if source != target
        && let Some(found) = optional_stamp(ops, target)?
    {
        let case_change = found.id == expected.id
            && source.file_name().is_some_and(|old| {
                old.to_string_lossy().to_lowercase() == name.to_string_lossy().to_lowercase()
            });
        if !case_change {
            return Err(OperationError::at(
                xfm_core::tr("名称已存在"),
                target,
                io::ErrorKind::AlreadyExists.into(),
            ));
        }
    }
    Ok(())
}

fn verify(ops: &dyn FileOps, path: &Path, expected: FileStamp, action: &'static str) -> Result<()> {
    if ops.inspect(path).at(action, path)?.stamp != expected {
        return Err(changed(action, path));
    }
    Ok(())
}

// 将当前路径移入独立的恢复目录.目录不受临时文件析构器管理,崩溃也不会清理用户原件.
fn park(
    ops: &dyn FileOps,
    parent: &CheckedDirectory,
    path: &Path,
    expected: FileStamp,
) -> Result<(PathBuf, FileStamp)> {
    parent.check(ops)?;
    verify(ops, path, expected, xfm_core::tr("目标已改变"))?;
    let directory = tempfile::Builder::new()
        .prefix("XFM-recovery-")
        .tempdir_in(&parent.path)
        .at(xfm_core::tr("无法创建恢复目录"), &parent.path)?
        .keep();
    let backup = directory.join("original");
    if let Err(error) = ops
        .rename_exclusive(path, &backup)
        .at(xfm_core::tr("无法暂存原有项目"), path)
    {
        remove_recovery_parent(&backup);
        return Err(error);
    }
    if let Ok(Some(found)) = optional_stamp(ops, &backup)
        && same_data(found, expected)
    {
        return Ok((backup, found));
    }
    Err(restore(
        ops,
        &backup,
        path,
        changed(xfm_core::tr("目标已改变"), path),
    ))
}

fn restore(
    ops: &dyn FileOps,
    backup: &Path,
    original: &Path,
    mut error: OperationError,
) -> OperationError {
    if ops.rename_exclusive(backup, original).is_ok() {
        remove_recovery_parent(backup);
    } else {
        error.recovery = Some(backup.to_path_buf());
    }
    error
}

fn remove_recovery_parent(backup: &Path) {
    if let Some(parent) = backup.parent() {
        // 只删除空恢复目录.原有文件从来不会通过递归清理移除.
        let _ = fs::remove_dir(parent);
    }
}
