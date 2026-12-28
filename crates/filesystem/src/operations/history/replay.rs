use super::*;

fn conflict(p: &Path) -> String {
    format!("{} {}", xfm_core::tr("项目已更改或目标已存在"), p.display())
}
fn absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path),Err(e) if e.kind()==io::ErrorKind::NotFound)
}
impl Undo {
    fn target(&self) -> Option<(&Path, FileId)> {
        match &self.action {
            Reverse::Recycle | Reverse::RecycleShell => None,
            Reverse::Rename(to, id) | Reverse::Restore(to, id) | Reverse::RestoreShell(to, id) => {
                Some((to, *id))
            }
            Reverse::Move { to, parent, .. } => Some((to, *parent)),
        }
    }

    // 首次预检和临提交复检共用同一组条件. 批量换名的占用冲突由 BatchPlan 核对.
    fn check(
        &self,
        ops: &dyn FileOps,
        control: &TaskControl,
        renaming: bool,
    ) -> std::result::Result<(), String> {
        self.check_dependencies(ops, control, renaming, false)
    }
    fn check_dependencies(
        &self,
        ops: &dyn FileOps,
        control: &TaskControl,
        renaming: bool,
        awaiting_parent: bool,
    ) -> std::result::Result<(), String> {
        let src = &self.path;
        if matches!(self.action, Reverse::RecycleShell) {
            // 回放移动会改变目录时间. 仅此种空目录凭据允许变化, 实际回收前再次检查为空
            if parent_id(ops, src) != Ok(self.parent)
                || !inspect(ops, src).is_ok_and(|v| {
                    v.id == self.stamp.id
                        && v.kind == ObjectKind::Directory
                        && v.attributes == self.stamp.attributes
                })
            {
                return Err(conflict(src));
            }
            return control.check(src).map_err(|e| e.to_string());
        }
        control.check(src).map_err(|e| e.to_string())?;
        if parent_id(ops, src) != Ok(self.parent) || inspect(ops, src) != Ok(self.stamp) {
            return Err(conflict(src));
        }
        if self.stamp.kind == ObjectKind::Directory {
            let tree = snapshot(ops, src, control)
                .map_err(|e| format!("{} {}", e.message(), src.display()))?;
            if &tree != self.tree.as_ref()
                || inspect(ops, src) != Ok(self.stamp)
                || parent_id(ops, src) != Ok(self.parent)
            {
                return Err(conflict(src));
            }
        }
        if let Some((dst, id)) = self.target()
            && ((!awaiting_parent && parent_id(ops, dst) != Ok(id)) || !renaming && !absent(dst))
        {
            return Err(conflict(dst));
        }
        control.check_cancelled(src).map_err(|e| e.to_string())
    }
    pub fn replay(
        ops: &dyn FileOps,
        items: &[Self],
        control: &TaskControl,
    ) -> std::result::Result<(), String> {
        Self::replay_pending(ops, &mut items.to_vec(), control)
    }

    /// 返回时 pending 只留下未完成项. 已提交项的反向凭据由 control.take_undo() 取得.
    pub fn replay_pending(
        ops: &dyn FileOps,
        pending: &mut Vec<Self>,
        control: &TaskControl,
    ) -> std::result::Result<(), String> {
        let total = pending.len();
        if total == 0 || total > MAX_ROOTS {
            return Err(UndoIssue::Unverified.message().to_owned());
        }
        let renaming = pending.iter().all(Self::is_rename);
        control.update(|p| {
            p.total_files = Some(total as u64);
            p.processed_files = 0;
            p.completed_roots = 0;
            p.phase = TransferPhase::Preparing;
        });
        let mut restoring = std::collections::HashMap::new();
        for item in pending.iter().rev() {
            control.update(|p| p.current = Some(item.path.clone()));
            // 仅允许本批中先还原且标识一致的目标父目录暂缺, 实际移动仍要求父目录已存在且标识相同
            let awaiting_parent = match &item.action {
                Reverse::Move { to, parent, .. } | Reverse::RestoreShell(to, parent) => to
                    .parent()
                    .is_some_and(|dir| restoring.get(dir) == Some(parent) && absent(dir)),
                _ => false,
            };
            item.check_dependencies(ops, control, renaming, awaiting_parent)?;
            if let Reverse::RestoreShell(path, _) = &item.action {
                restoring.insert(path.as_path(), item.stamp.id);
            }
        }
        // 回放会移除已完成记录. 按目标路径保存原操作之前的变更时间, 包括批量互换名称.
        let before: std::collections::HashMap<_, _> = pending
            .iter()
            .filter_map(|i| Some((i.target()?.0.to_owned(), i.prior_changed?)))
            .collect();
        let result = if renaming {
            Self::replay_renames(ops, pending, control)
        } else {
            Self::replay_sequential(ops, pending, control)
        };
        let mut history = control
            .history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for inverse in &mut history.items {
            inverse.replayed_from = before.get(&inverse.path).copied();
        }
        result
    }
    fn replay_sequential(
        ops: &dyn FileOps,
        pending: &mut Vec<Self>,
        control: &TaskControl,
    ) -> std::result::Result<(), String> {
        let total = pending.len();
        while let Some(item) = pending.last() {
            control.update(|p| p.current = Some(item.path.clone()));
            let warning = item.replay_one(ops, control)?;
            pending.pop();
            control.update(|p| {
                p.completed_roots = total - pending.len();
                p.processed_files = p.completed_roots as u64;
                p.total_files = Some(total as u64);
            });
            if let Some(message) = warning {
                return Err(message);
            }
        }
        Ok(())
    }
    fn replay_renames(
        ops: &dyn FileOps,
        pending: &mut Vec<Self>,
        control: &TaskControl,
    ) -> std::result::Result<(), String> {
        let paths = pending.iter().map(|i| i.path.clone()).collect();
        let mut snapshot =
            BatchSnapshot::capture(ops, paths, control).map_err(|e| e.to_string())?;
        let sources: std::collections::HashSet<_> =
            pending.iter().map(|i| i.path.as_path()).collect();
        snapshot.recursive = pending
            .iter()
            .any(|i| i.path.ancestors().skip(1).any(|p| sources.contains(p)));
        let snap = Arc::new(snapshot);
        let mut selection = BatchSelection::default();
        for (idx, i) in pending.iter().enumerate() {
            let name = i
                .target()
                .and_then(|(p, _)| p.file_name()?.to_str())
                .ok_or_else(|| conflict(&i.path))?;
            selection.manual.insert(idx, name.to_owned());
        }
        let plan = snap.preview(ops, &Default::default(), "", &selection, control)?;
        if plan.errors() != 0 || plan.count() != pending.len() {
            return Err(conflict(&pending[0].path));
        }
        for item in pending.iter() {
            item.check(ops, control, true)?;
        }
        let mut done = vec![false; pending.len()];
        let result = plan.execute_tracked(ops, control, |i, restored| {
            if let Some(stamp) = restored {
                if same_data(pending[i].stamp, stamp) {
                    pending[i].stamp = stamp;
                }
            } else {
                done[i] = true;
            }
        });
        let total = pending.len();
        let mut done = done.into_iter();
        pending.retain(|_| done.next() != Some(true));
        control.update(|p| p.completed_roots = total - pending.len());
        result.map(|_| ())
    }
    // Err 表示尚未提交. 系统已完成回收或恢复后, 后置核验失败也不得再次处理该项.
    fn replay_one(
        &self,
        ops: &dyn FileOps,
        control: &TaskControl,
    ) -> std::result::Result<Option<String>, String> {
        let src = &self.path;
        self.check(ops, control, false)?;
        match &self.action {
            Reverse::RecycleShell => {
                if !fs::read_dir(src).is_ok_and(|mut entries| entries.next().is_none()) {
                    return Err(conflict(src));
                }
                self.check(ops, control, false)?;
                let receipt = dissolve::recycle_empty(ops, src, self.stamp, control)
                    .map_err(|e| e.to_string())?;
                control.record_shell(ops, src, Some(&receipt), self.stamp);
                control.committed(src, || None);
                if !absent(src) {
                    return Ok(Some(conflict(src)));
                }
            }
            Reverse::Recycle => {
                let receipt = ops.recycle_tracked(src).map_err(|e| e.to_string())?;
                if !absent(src) {
                    if inspect(ops, src) == Ok(self.stamp) {
                        return Err(conflict(src));
                    }
                    control.record(|| Err(UndoIssue::Unverified));
                    return Ok(Some(conflict(src)));
                }
                control.record_trash(ops, src, receipt.as_deref(), self.stamp);
            }
            Reverse::Restore(dst, _) | Reverse::RestoreShell(dst, _) => {
                ops.restore_recycled(src, dst).map_err(|e| e.to_string())?;
                if !ops.inspect(dst).is_ok_and(|s| s.stamp.id == self.stamp.id) {
                    control.record(|| Err(UndoIssue::Unverified));
                    return Ok(Some(conflict(dst)));
                }
                control.record(|| {
                    let item = if matches!(self.action, Reverse::RestoreShell(..)) {
                        Self::capture(ops, dst, Reverse::RecycleShell, &TaskControl::default())?
                    } else {
                        Self::capture(ops, dst, Reverse::Recycle, control)?
                    };
                    if !same_data(item.stamp, self.stamp) || item.tree != self.tree {
                        return Err(UndoIssue::Unverified);
                    }
                    Ok(item)
                });
            }
            Reverse::Move {
                to, crossed_volume, ..
            } => {
                let plan = MovePlan::prepare_replay(ops, src, to, *crossed_volume)
                    .map_err(|e| e.to_string())?;
                self.check(ops, control, false)?;
                execute(ops, Operation::Move(plan), control, |_| {
                    Answer::once(Decision::Cancel)
                })
                .map_err(|e| e.to_string())?;
            }
            Reverse::Rename(..) => return Err(conflict(src)),
        }
        Ok(None)
    }
}
