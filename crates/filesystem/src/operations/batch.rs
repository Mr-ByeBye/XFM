mod tree;
use super::*;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::SystemTime,
};
pub use tree::*;
use xfm_core::rename::{Rule, Source};
use xfm_platform::{FileId, FileNameRules};

#[derive(Clone)]
struct Origin {
    parent: usize,
    stamp: FileStamp,
    created: Option<SystemTime>,
}
struct BatchDirectory {
    dir: CheckedDirectory,
    rules: FileNameRules,
    case_sensitive: bool,
}
impl BatchDirectory {
    fn key(&self, name: &str) -> (FileId, String) {
        (
            self.dir.id,
            if self.case_sensitive {
                name.to_owned()
            } else {
                name.to_lowercase()
            },
        )
    }
}
pub struct BatchSnapshot {
    pub(super) recursive: bool,
    paths: Vec<PathBuf>,
    dirs: Vec<Arc<BatchDirectory>>,
    origins: Vec<std::result::Result<Origin, String>>,
    now: SystemTime,
}
#[derive(Clone, Default)]
pub struct BatchSelection {
    pub order: Vec<usize>,
    pub excluded: HashSet<usize>,
    pub manual: HashMap<usize, String>,
}
pub struct BatchRow {
    pub name: String,
    pub issue: Option<String>,
    pub changed: bool,
}
pub struct BatchPlan {
    snapshot: Arc<BatchSnapshot>,
    rows: Vec<BatchRow>,
    changes: Vec<usize>,
    errors: usize,
}
#[derive(Clone, Copy)]
pub enum BatchSort {
    Original,
    Name,
    Created,
    Modified,
    Reverse,
}
impl BatchSnapshot {
    pub fn sort(&self, order: &mut [usize], how: BatchSort) {
        let source = |i: usize| self.origins.get(i).and_then(|o| o.as_ref().ok());
        match how {
            BatchSort::Original => order.sort_unstable(),
            BatchSort::Name => order.sort_by(|&a, &b| {
                let name = |i: usize| {
                    self.paths
                        .get(i)
                        .and_then(|p| p.file_name())
                        .unwrap_or_default()
                };
                xfm_core::compare_names_naturally(name(a), name(b))
            }),
            BatchSort::Created => order.sort_by_key(|&i| source(i).and_then(|o| o.created)),
            BatchSort::Modified => order.sort_by_key(|&i| source(i).and_then(|o| o.stamp.modified)),
            BatchSort::Reverse => order.reverse(),
        }
    }
    // 只在打开窗口时捕获身份, 修改规则或切换主窗口目录都不更新源文件
    pub fn capture(ops: &dyn FileOps, paths: Vec<PathBuf>, control: &TaskControl) -> Result<Self> {
        Self::rebuild(ops, paths, control, None)
    }

    // 增减行时保留已有项目的原始身份和规则时间, 防止同名替换的文件被当作原对象
    pub fn rebuild(
        ops: &dyn FileOps,
        paths: Vec<PathBuf>,
        control: &TaskControl,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let saved: HashMap<_, _> = previous
            .into_iter()
            .flat_map(|s| s.paths.iter().zip(&s.origins))
            .collect();
        let mut reused = HashMap::new();
        let mut parents = HashMap::new();
        let mut dirs = vec![];
        let mut origins = Vec::with_capacity(paths.len());
        for path in &paths {
            control.check(path)?;
            if let (Some(old), Some(origin)) = (previous, saved.get(path)) {
                let mut origin = (*origin).clone();
                if let Ok(item) = &mut origin {
                    item.parent = *reused.entry(item.parent).or_insert_with(|| {
                        dirs.push(old.dirs[item.parent].clone());
                        dirs.len() - 1
                    });
                }
                origins.push(origin);
                continue;
            }
            let read = (|| -> Result<Origin> {
                let parent = path
                    .parent()
                    .ok_or_else(|| changed(xfm_core::tr("缺少父目录"), path))?;
                let id = if let Some(&id) = parents.get(parent) {
                    id
                } else {
                    let dir = CheckedDirectory::resolve(ops, parent)?;
                    let rules = ops
                        .file_name_rules(&dir.path)
                        .at(xfm_core::tr("无法识别文件系统"), parent)?;
                    let id = dirs.len();
                    dirs.push(Arc::new(BatchDirectory {
                        case_sensitive: ops.case_sensitive_names(&dir.path),
                        dir,
                        rules,
                    }));
                    parents.insert(parent.to_owned(), id);
                    id
                };
                let name = path.file_name().and_then(OsStr::to_str).ok_or_else(|| {
                    OperationError::at(
                        xfm_core::tr("无法表示原名称"),
                        path,
                        io::ErrorKind::InvalidData.into(),
                    )
                })?;
                let file = ops
                    .inspect(&dirs[id].dir.path.join(name))
                    .at(xfm_core::tr("无法读取原项目"), path)?;
                Ok(Origin {
                    parent: id,
                    stamp: file.stamp,
                    created: file.metadata.created().ok(),
                })
            })();
            origins.push(read.map_err(|e| format!("{}: {}", e.action, e.reason)));
        }
        Ok(Self {
            recursive: false,
            origins,
            dirs,
            paths,
            now: previous.map_or_else(SystemTime::now, |s| s.now),
        })
    }

    pub fn preview(
        self: &Arc<Self>,
        ops: &dyn FileOps,
        rule: &Rule,
        list: &str,
        selection: &BatchSelection,
        control: &TaskControl,
    ) -> std::result::Result<BatchPlan, String> {
        let count = (0..self.paths.len())
            .filter(|i| !selection.excluded.contains(i))
            .count();
        let generator = rule.compile(list, count, self.now)?;
        let mut rows = vec![];
        let mut changes = vec![];
        let mut sources = HashMap::new();
        let mut targets = HashMap::new();
        let mut directories = HashSet::new();
        let mut serials = vec![0; self.paths.len()];
        let mut serial = 0;
        if !selection.order.is_empty() {
            for &i in &selection.order {
                if i >= serials.len() {
                    return Err(xfm_core::tr("无效的行号").into());
                }
                if !selection.excluded.contains(&i) {
                    serials[i] = serial;
                    serial += 1;
                }
            }
            serial = 0;
        }
        for (i, path) in self.paths.iter().enumerate() {
            control.check(path).map_err(|e| e.to_string())?;
            let old = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
            let mut row = BatchRow {
                name: old.into(),
                issue: None,
                changed: false,
            };
            if !selection.excluded.contains(&i) {
                let result = (|| -> std::result::Result<(), String> {
                    let origin = self.origins[i].as_ref().map_err(Clone::clone)?;
                    let parent = &self.dirs[origin.parent];
                    let dir = &parent.dir;
                    if origin.stamp.kind == ObjectKind::Unsupported {
                        return Err(xfm_core::tr("不支持的文件类型").into());
                    }
                    row.name = if let Some(manual) = selection.manual.get(&i) {
                        manual.clone()
                    } else {
                        generator.generate(
                            Source {
                                name: old,
                                directory: origin.stamp.kind == ObjectKind::Directory,
                                parent: path
                                    .parent()
                                    .and_then(Path::file_name)
                                    .and_then(OsStr::to_str),
                                created: origin.created,
                                modified: origin.stamp.modified,
                            },
                            if selection.order.is_empty() {
                                serial
                            } else {
                                serials[i]
                            },
                        )?
                    };
                    if old == row.name {
                        return Ok(());
                    }
                    row.changed = true;
                    validate_component(row.name.as_ref()).map_err(|e| e.to_string())?;
                    validate_with_rules(row.name.as_ref(), parent.rules)
                        .map_err(|e| e.to_string())?;
                    if row.name.encode_utf16().count() > 255
                        || dir.path.as_os_str().len() + row.name.len() + 2 >= 32767
                    {
                        return Err(xfm_core::tr("名称或路径过长").into());
                    }
                    let source = dir.path.join(old);
                    if origin.stamp.kind == ObjectKind::Directory {
                        directories.insert(source);
                    }
                    let key = parent.key(&row.name);
                    if let Some(prev) = targets.insert(key, i) {
                        let other: &mut BatchRow = &mut rows[prev];
                        other.issue = Some(xfm_core::tr("新名称重复").into());
                        return Err(xfm_core::tr("新名称重复").into());
                    }
                    if sources.insert(parent.key(old), origin.stamp.id).is_some() {
                        return Err(xfm_core::tr("源名称重复").into());
                    }
                    changes.push(i);
                    Ok(())
                })();
                row.issue = result.err();
                serial += 1;
            }
            rows.push(row);
        }
        for &i in &changes {
            if rows[i].issue.is_some() {
                continue;
            }
            let Ok(origin) = &self.origins[i] else {
                continue;
            };
            let parent = &self.dirs[origin.parent];
            let dir = &parent.dir;
            let target = dir.path.join(&rows[i].name);
            control.check(&target).map_err(|e| e.to_string())?;
            if !self.recursive && dir.path.ancestors().any(|p| directories.contains(p)) {
                rows[i].issue = Some(xfm_core::tr("请分开修改父目录和子项").into());
                continue;
            }
            rows[i].issue = match optional_stamp(ops, &target) {
                Ok(Some(found)) if sources.get(&parent.key(&rows[i].name)) != Some(&found.id) => {
                    Some(xfm_core::tr("名称已被占用").into())
                }
                Err(e) => Some(xfm_core::i18n::render(
                    "无法检查目标: {}",
                    &[format!("{}", e.reason)],
                )),
                _ => None,
            };
        }
        let errors = rows.iter().filter(|r| r.issue.is_some()).count();
        Ok(BatchPlan {
            snapshot: self.clone(),
            rows,
            changes,
            errors,
        })
    }
}
struct Step {
    index: usize,
    depth: usize,
    parent: usize,
    old: PathBuf,
    new: PathBuf,
    saved: PathBuf,
    stamp: FileStamp,
    original_changed: i128,
    tree: history::LocalTree,
    state: State,
}
#[derive(PartialEq)]
enum State {
    Original,
    Restored,
    Parked,
    Committed,
}
impl BatchPlan {
    pub fn rename_paths(&self) -> impl Iterator<Item = (&Path, PathBuf)> {
        let names: HashMap<_, _> = if self.snapshot.recursive {
            self.changes
                .iter()
                .map(|&i| {
                    (
                        self.snapshot.paths[i].as_path(),
                        OsStr::new(&self.rows[i].name),
                    )
                })
                .collect()
        } else {
            HashMap::new()
        };
        self.changes.iter().map(move |&index| {
            let old = self.snapshot.paths[index].as_path();
            let target = if self.snapshot.recursive {
                tree::destination(old, &names)
            } else {
                old.with_file_name(&self.rows[index].name)
            };
            (old, target)
        })
    }
    pub fn rows(&self) -> &[BatchRow] {
        &self.rows
    }
    pub fn errors(&self) -> usize {
        self.errors
    }
    pub fn count(&self) -> usize {
        self.changes.len()
    }
    pub fn execute(
        &self,
        ops: &dyn FileOps,
        control: &TaskControl,
    ) -> std::result::Result<usize, String> {
        self.execute_tracked(ops, control, |_, _| {})
    }

    // 回放失败时区分已提交项和已还原项. 已还原项的 ChangeTime 可能已经改变.
    pub(super) fn execute_tracked(
        &self,
        ops: &dyn FileOps,
        control: &TaskControl,
        mut outcome: impl FnMut(usize, Option<FileStamp>),
    ) -> std::result::Result<usize, String> {
        if self.errors != 0 || self.changes.is_empty() {
            return Err(xfm_core::tr("请先解决冲突并确认有需要修改的项目").into());
        }
        let mut stages = HashMap::<usize, CheckedDirectory>::new();
        let mut steps = vec![];
        let snapshot = &self.snapshot;
        let mut parents = HashMap::new();
        let mut moving = HashMap::new();
        let mut dirs = HashMap::new();
        let total = self.changes.len() as u64;
        control.update(|p| p.total_files = Some(total * 2));
        let run = (|| -> Result<()> {
            // 在首次写入之前重新核对整批源项目, 包括跨目录搜索结果
            for &i in &self.changes {
                let path = &snapshot.paths[i];
                control.check(path)?;
                let origin = snapshot.origins[i]
                    .as_ref()
                    .map_err(|_| changed(xfm_core::tr("源项目不可用"), path))?;
                let dir = &snapshot.dirs[origin.parent].dir;
                if parents.insert(origin.parent, path).is_none() {
                    dir.check(ops)?;
                }
                let old = dir
                    .path
                    .join(path.file_name().ok_or_else(|| changed("无效名称", path))?);
                verify(
                    ops,
                    &old,
                    origin.stamp,
                    xfm_core::tr("打开窗口后源项目已改变"),
                )?;
                if origin.stamp.kind == ObjectKind::Directory {
                    dirs.insert(origin.stamp.id, (old.clone(), path.clone()));
                }
                if let Some(name) = old.file_name().and_then(OsStr::to_str) {
                    moving.insert(snapshot.dirs[origin.parent].key(name), origin.stamp.id);
                }
                steps.push(Step {
                    index: i,
                    depth: if snapshot.recursive {
                        old.components().count()
                    } else {
                        0
                    },
                    parent: origin.parent,
                    old,
                    new: dir.path.join(&self.rows[i].name),
                    saved: PathBuf::new(),
                    stamp: origin.stamp,
                    original_changed: origin.stamp.changed,
                    tree: Err(UndoIssue::Unverified),
                    state: State::Original,
                });
            }
            for step in &steps {
                control.check(&step.new)?;
                if let Some(found) = optional_stamp(ops, &step.new)? {
                    let parent = &snapshot.dirs[step.parent];
                    let name = step
                        .new
                        .file_name()
                        .and_then(OsStr::to_str)
                        .ok_or_else(|| changed(xfm_core::tr("目标名称无效"), &step.new))?;
                    if moving.get(&parent.key(name)) != Some(&found.id) {
                        return Err(OperationError::at(
                            xfm_core::tr("目标已被占用"),
                            &step.new,
                            io::ErrorKind::AlreadyExists.into(),
                        ));
                    }
                }
            }
            for (&id, parent_path) in &parents {
                let dir = &snapshot.dirs[id].dir;
                if !dirs.is_empty() {
                    for p in dir.path.ancestors() {
                        if let Some((canonical, source)) =
                            dirs.get(&ops.inspect(p).at("无法检查目录边界", p)?.stamp.id)
                        {
                            if snapshot.recursive
                                && canonical == p
                                && parent_path.starts_with(source)
                            {
                                continue;
                            }
                            return Err(OperationError::at(
                                xfm_core::tr("请分开修改父目录和子项"),
                                p,
                                io::ErrorKind::InvalidInput.into(),
                            ));
                        }
                    }
                }
            }
            // 全批预检完成后才分层提交. 子项全部提交并清空暂存目录后再处理父项
            steps.sort_by_key(|s| std::cmp::Reverse(s.depth));
            let mut touched = HashMap::new();
            let mut start = 0;
            while start < steps.len() {
                let end = start + steps[start..].partition_point(|s| s.depth == steps[start].depth);
                for (index, step) in steps[start..end].iter_mut().enumerate() {
                    if let Some(now) = touched.get(&step.stamp.id).copied() {
                        step.stamp = now;
                    }
                    control.check(&step.old)?;
                    step.tree = control.local_tree(ops, &step.old, step.stamp, start + index);
                    control.check_cancelled(&step.old)?;
                    let dir = &snapshot.dirs[step.parent].dir;
                    dir.check(ops)?;
                    let stage = recovery(&mut stages, step.parent, dir, ops)?;
                    stage.check(ops)?;
                    step.saved = stage.path.join(
                        step.old
                            .file_name()
                            .ok_or_else(|| changed(xfm_core::tr("无效名称"), &step.old))?,
                    );
                    verify(ops, &step.old, step.stamp, xfm_core::tr("源项目已改变"))?;
                    control.check_cancelled(&step.old)?;
                    ops.rename_exclusive(&step.old, &step.saved)
                        .at(xfm_core::tr("无法暂存"), &step.old)?;
                    step.state = State::Parked;
                    step.stamp = verify_data(ops, &step.saved, step.stamp)?;
                    control.update(|p| p.processed_files += 1);
                }
                for step in &mut steps[start..end] {
                    control.check(&step.new)?;
                    snapshot.dirs[step.parent].dir.check(ops)?;
                    stages[&step.parent].check(ops)?;
                    verify(ops, &step.saved, step.stamp, xfm_core::tr("暂存项目已改变"))?;
                    control.check_cancelled(&step.new)?;
                    ops.rename_exclusive(&step.saved, &step.new)
                        .at(xfm_core::tr("无法重命名"), &step.new)?;
                    step.state = State::Committed;
                    step.stamp = verify_data(ops, &step.new, step.stamp)?;
                    control.update(|p| p.processed_files += 1);
                }
                if end < steps.len() || snapshot.recursive {
                    for parent in stages.keys().copied().collect::<Vec<_>>() {
                        let dir = &snapshot.dirs[parent].dir;
                        dir.check(ops)?;
                        let stage = &stages[&parent];
                        stage.check(ops)?;
                        fs::remove_dir(&stage.path)
                            .at(xfm_core::tr("无法移除恢复目录"), &stage.path)?;
                        stages.remove(&parent);
                        if dirs.contains_key(&dir.id) {
                            let current = ops
                                .inspect(&dir.path)
                                .at(xfm_core::tr("目标目录已改变"), &dir.path)?
                                .stamp;
                            if current.id != dir.id || current.kind != ObjectKind::Directory {
                                return Err(changed(xfm_core::tr("目标目录已改变"), &dir.path));
                            }
                            touched.insert(dir.id, current);
                        }
                    }
                }
                start = end;
            }
            Ok(())
        })();
        // 先撤回已提交项再恢复原名, 任何一步都不覆盖后来出现的文件
        let mut messages = vec![];
        if let Err(e) = run {
            messages.push(e.to_string());
            let mut end = steps.len();
            while end > 0 {
                let start = steps[..end].partition_point(|s| s.depth > steps[end - 1].depth);
                for state in [State::Committed, State::Parked] {
                    for step in steps[start..end]
                        .iter_mut()
                        .rev()
                        .filter(|s| s.state == state)
                    {
                        if state == State::Committed {
                            let dir = &snapshot.dirs[step.parent].dir;
                            match dir
                                .check(ops)
                                .and_then(|_| recovery(&mut stages, step.parent, dir, ops))
                            {
                                Ok(stage) => {
                                    step.saved =
                                        stage.path.join(step.old.file_name().unwrap_or_default())
                                }
                                Err(err) => {
                                    messages.push(err.to_string());
                                    continue;
                                }
                            }
                        }
                        let (from, to, next) = if state == State::Committed {
                            (&step.new, &step.saved, State::Parked)
                        } else {
                            (&step.saved, &step.old, State::Restored)
                        };
                        let result = snapshot.dirs[step.parent]
                            .dir
                            .check(ops)
                            .and_then(|_| stages[&step.parent].check(ops))
                            .and_then(|_| verify_data(ops, from, step.stamp))
                            .and_then(|_| {
                                ops.rename_exclusive(from, to)
                                    .at(xfm_core::tr("无法还原"), from)
                            });
                        if result.is_ok() {
                            step.state = next
                        } else {
                            messages.push(xfm_core::i18n::render(
                                "请检查 {} (原名 {})",
                                &[
                                    format!("{}", from.display()),
                                    format!("{}", step.old.display()),
                                ],
                            ))
                        }
                    }
                }
                end = start;
            }
            if messages.len() == 1 {
                messages.push(xfm_core::tr("未修改或已还原").into())
            }
        }
        for stage in stages.values() {
            if stage.check(ops).is_err() || fs::remove_dir(&stage.path).is_err() {
                messages.push(xfm_core::i18n::render(
                    "请检查恢复目录 {}",
                    &[format!("{}", stage.path.display())],
                ))
            }
        }
        let count = steps.len();
        let names: HashMap<_, _> = steps
            .iter()
            .filter(|s| s.state == State::Committed)
            .map(|s| {
                (
                    snapshot.paths[s.index].as_path(),
                    OsStr::new(&self.rows[s.index].name),
                )
            })
            .collect();
        for step in steps {
            let i = step.index;
            if step.state == State::Committed {
                let path = &snapshot.paths[i];
                let target = if snapshot.recursive {
                    tree::destination(path, &names)
                } else {
                    path.with_file_name(&self.rows[i].name)
                };
                // 逆操作仍在当前父目录内换名, 回放也先子后父
                let from = target.with_file_name(path.file_name().unwrap_or_default());
                control.record_local(
                    ops,
                    &from,
                    &target,
                    step.stamp,
                    step.tree,
                    history::LocalChange::BatchRename(step.original_changed),
                );
                control.committed(path, || Some(target));
                outcome(i, None);
            } else if step.state == State::Restored
                && let Ok(stamp) = verify_data(ops, &step.old, step.stamp)
            {
                outcome(i, Some(stamp));
            }
        }
        if messages.is_empty() {
            Ok(count)
        } else {
            Err(messages.join("\n"))
        }
    }
}
fn recovery<'a>(
    stages: &'a mut HashMap<usize, CheckedDirectory>,
    parent: usize,
    dir: &CheckedDirectory,
    ops: &dyn FileOps,
) -> Result<&'a CheckedDirectory> {
    Ok(match stages.entry(parent) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => {
            let path = tempfile::Builder::new()
                .prefix("XFM-recovery-")
                .tempdir_in(&dir.path)
                .at(xfm_core::tr("无法创建恢复目录"), &dir.path)?
                .keep();
            e.insert(CheckedDirectory::existing(ops, path)?)
        }
    })
}
fn verify_data(ops: &dyn FileOps, path: &Path, stamp: FileStamp) -> Result<FileStamp> {
    let current = ops
        .inspect(path)
        .at(xfm_core::tr("无法确认项目"), path)?
        .stamp;
    if !same_data(current, stamp) {
        return Err(changed(xfm_core::tr("项目已改变"), path));
    }
    Ok(current)
}
