use super::*;
use xfm_core::DeleteMode;
use xfm_platform::FileId;

mod fast;

#[derive(Clone, Debug)]
pub struct DeletePlan {
    pub(super) parent: PathBuf,
    root: PathBuf,
    root_id: FileId,
    items: Vec<(PathBuf, FileStamp)>,
    mode: DeleteMode,
}

impl DeletePlan {
    pub fn recycling(&self) -> bool {
        self.mode == DeleteMode::Recycle
    }

    // 仅用户主动切换到独立的永久删除确认框时调用. 保留原来的文件身份和父目录检查.
    #[cfg(windows)]
    pub fn for_permanent_confirmation(mut self) -> Self {
        self.mode = DeleteMode::Permanent;
        self
    }
}

// 确认框展示前固定目录和每个项目的身份.只接收同一父目录中的直接子项.
pub fn prepare_delete(
    ops: &dyn FileOps,
    parent: &Path,
    paths: &[PathBuf],
    mode: DeleteMode,
) -> Result<DeletePlan> {
    if paths.is_empty() {
        return Err(OperationError::at(
            xfm_core::tr("未选中项目"),
            parent,
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    let root = CheckedDirectory::resolve(ops, parent)?;
    let root_id = ops
        .inspect(&root.path)
        .at(xfm_core::tr("无法确认目录"), parent)?
        .stamp
        .id;
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(name) = path.file_name().filter(|_| path.parent() == Some(parent)) else {
            return Err(OperationError::at(
                xfm_core::tr("不能删除根目录或其他目录中的项目"),
                path,
                io::ErrorKind::InvalidInput.into(),
            ));
        };
        validate_component(name).at(xfm_core::tr("不安全的文件名"), path)?;
        let path = root.path.join(name);
        let stamp = ops
            .inspect(&path)
            .at(xfm_core::tr("无法检查删除项目"), &path)?
            .stamp;
        #[cfg(target_os = "macos")]
        if stamp.kind == ObjectKind::Directory && stamp.id.0 != root_id.0 {
            return Err(changed(xfm_core::tr("不能删除挂载点"), &path));
        }
        if stamp.kind == ObjectKind::Unsupported {
            return Err(OperationError::at(
                xfm_core::tr("不支持删除此重解析点或特殊文件"),
                &path,
                io::ErrorKind::Unsupported.into(),
            ));
        }
        items.push((path, stamp));
    }
    Ok(DeletePlan {
        parent: parent.into(),
        root: root.path,
        root_id,
        items,
        mode,
    })
}

pub(super) fn run(ops: &dyn FileOps, plan: DeletePlan, control: &TaskControl) -> Result<Report> {
    let mut report = Report::default();
    control.check(&plan.parent)?;
    if fs::canonicalize(&plan.parent).at(xfm_core::tr("无法确认原目录"), &plan.parent)? != plan.root
    {
        return Err(changed(xfm_core::tr("原目录指向已改变"), &plan.parent));
    }
    // 保持父目录句柄至整批结束.Windows 限制重命名, macOS 以句柄为基准查找子项
    let guard = ops
        .guard_directory(&plan.root)
        .at(xfm_core::tr("无法锁定操作目录"), &plan.root)?;
    if ops
        .inspect_open_file(&guard)
        .at(xfm_core::tr("无法核实操作目录"), &plan.root)?
        .stamp
        .id
        != plan.root_id
    {
        return Err(changed(xfm_core::tr("原目录已改变"), &plan.parent));
    }
    control.update(|p| p.total_files = Some(plan.items.len() as u64));
    let workers = fast::worker_count(ops, &plan);
    // 永久删除没有反向凭据, 必须阻止下一次撤销越过它影响更早的项目.
    // 文件在成功后标记, 目录在开始递归前标记, 因为出错或取消时可能已经删掉部分后代.
    let boundary = std::sync::Once::new();
    let irreversible = || {
        boundary.call_once(|| {
            control
                .history
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .issue = Some(UndoIssue::PermanentDelete);
        })
    };
    let deleted = |path: &Path| {
        if plan.mode != DeleteMode::Recycle {
            irreversible();
        }
        if control.tracking_paths()
            && let Some(name) = path.file_name()
        {
            control.committed(&plan.parent.join(name), || None);
        }
    };
    let verify_item = |path: &Path, expected: FileStamp| {
        control.check(path)?;
        let root = ops
            .inspect(&plan.root)
            .at(xfm_core::tr("无法确认目录"), &plan.root)?
            .stamp;
        if root.kind != ObjectKind::Directory
            || root.id != plan.root_id
            || ops
                .inspect(path)
                .at(xfm_core::tr("删除项目已改变"), path)?
                .stamp
                != expected
        {
            return Err(changed(xfm_core::tr("确认后目标已改变, 已停止删除"), path));
        }
        Ok(())
    };
    if workers > 1
        && plan
            .items
            .iter()
            .all(|(_, stamp)| stamp.kind == ObjectKind::File)
    {
        fast::parallel(
            &plan.items,
            workers,
            &plan.root,
            |(path, expected), stop| {
                control.update(|p| p.current = Some(path.clone()));
                verify_item(path, *expected)?;
                stop.check(control, path)?;
                ops.remove_child(&guard, path, *expected)
                    .at(xfm_core::tr("永久删除失败"), path)?;
                deleted(path);
                control.update(|p| p.processed_files += 1);
                Ok(())
            },
        )?;
        report.files = plan.items.len() as u64;
        return Ok(report);
    }
    for (path, expected) in plan.items {
        control.update(|p| p.current = Some(path.clone()));
        verify_item(&path, expected)?;
        let directory = expected.kind == ObjectKind::Directory;
        if directory && plan.mode != DeleteMode::Recycle {
            irreversible();
        }
        match plan.mode {
            DeleteMode::Recycle => {
                let item = ops.recycle_tracked(&path).at(
                    if cfg!(windows) {
                        xfm_core::tr("无法移入回收站, 未尝试永久删除")
                    } else {
                        xfm_core::tr("无法移入废纸篓, 未尝试永久删除")
                    },
                    &path,
                )?;
                control.record_trash(ops, &path, item.as_deref(), expected);
                if optional_stamp(ops, &path)?.is_some() {
                    return Err(changed(xfm_core::tr("系统回收操作未完成"), &path));
                }
            }
            DeleteMode::Fast if directory && workers > 1 => {
                fast::remove(ops, &guard, &path, expected, control, workers)?
            }
            // 有寻道开销的设备和未知卷保留原来的串行路径
            #[cfg(windows)]
            DeleteMode::Fast if directory => {
                fs::remove_dir_all(&path).at(xfm_core::tr("快速删除失败"), &path)?
            }
            _ if directory => remove_tree(ops, &guard, &path, expected, |p| control.check(p))?,
            _ => ops
                .remove_child(&guard, &path, expected)
                .at(xfm_core::tr("永久删除失败"), &path)?,
        }
        deleted(&path);
        report.directories += u64::from(directory);
        report.files += u64::from(!directory);
        control.update(|p| p.processed_files += 1);
    }
    Ok(report)
}

fn guard_tree(
    ops: &dyn FileOps,
    parent: &fs::File,
    path: &Path,
    expected: FileStamp,
) -> Result<fs::File> {
    let guard = ops
        .guard_child_directory(parent, path)
        .at(xfm_core::tr("无法锁定目录"), path)?;
    let now = ops
        .inspect_open_file(&guard)
        .at(xfm_core::tr("无法确认目录"), path)?
        .stamp;
    if now.kind != ObjectKind::Directory || now.id != expected.id {
        return Err(changed(xfm_core::tr("目录已改变"), path));
    }
    Ok(guard)
}

fn remove_tree(
    ops: &dyn FileOps,
    parent: &fs::File,
    path: &Path,
    stamp: FileStamp,
    check: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    // 显式栈保留祖先句柄, 先处理子项再移除空目录
    let enter = |parent: &fs::File, path: &Path, expected: FileStamp| -> Result<_> {
        let guard = guard_tree(ops, parent, path, expected)?;
        Ok((
            path.to_owned(),
            expected,
            guard,
            fs::read_dir(path).at(xfm_core::tr("无法读取目录"), path)?,
        ))
    };
    let mut stack = vec![enter(parent, path, stamp)?];
    while let Some((dir, stamp, guard, entries)) = stack.last_mut() {
        check(dir)?;
        if let Some(entry) = entries.next() {
            let child = entry.at(xfm_core::tr("无法读取子项"), dir)?.path();
            let stamp = ops
                .inspect(&child)
                .at(xfm_core::tr("无法检查子项"), &child)?
                .stamp;
            if stamp.kind == ObjectKind::Directory {
                let next = enter(guard, &child, stamp)?;
                stack.push(next);
            } else {
                check(&child)?;
                ops.remove_child(guard, &child, stamp)
                    .at(xfm_core::tr("永久删除失败"), &child)?;
            }
        } else {
            let dir = dir.clone();
            let expected = *stamp;
            stack.pop();
            let owner = stack.last().map_or(parent, |frame| &frame.2);
            ops.remove_child(owner, &dir, expected)
                .at(xfm_core::tr("无法删除目录"), &dir)?;
        }
    }
    Ok(())
}
