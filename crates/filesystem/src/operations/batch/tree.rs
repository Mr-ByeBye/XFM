use super::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BatchScope {
    #[default]
    Selected,
    Files,
    Both,
    Folders,
}

#[derive(Clone, Copy, Default)]
pub struct BatchNode {
    pub folder: bool,
    pub context: bool,
    pub parent: Option<usize>,
    pub depth: usize,
}

pub struct BatchTree {
    pub paths: Vec<PathBuf>,
    pub nodes: Vec<BatchNode>,
    pub skipped: usize,
    pub snapshot: BatchSnapshot,
}

#[derive(Default)]
pub struct BatchRange {
    pub roots: Vec<PathBuf>,
    pub scope: BatchScope,
    pub depth: Option<usize>,
    pub removed: HashSet<PathBuf>,
}

impl BatchRange {
    pub fn read(
        self,
        ops: &dyn FileOps,
        control: &TaskControl,
        previous: Option<&BatchSnapshot>,
    ) -> Result<BatchTree> {
        let mut nodes = Vec::new();
        let mut paths = Vec::new();
        let mut skipped = 0;
        let recursive = self.scope != BatchScope::Selected;
        let mut seen = HashSet::new();
        let mut dirs = HashSet::new();
        let mut identities = Vec::new();
        // 先处理祖先, 显式拖入且超出深度的子项仍作为独立根保留
        let roots: HashSet<_> = self.roots.iter().map(PathBuf::as_path).collect();
        let mut stack: Vec<_> = self
            .roots
            .iter()
            .rev()
            .map(|p| {
                let nested = recursive && p.ancestors().skip(1).any(|q| roots.contains(q));
                (p.clone(), None, 0usize, nested)
            })
            .collect();
        stack.sort_by_key(|item| !item.3);
        while let Some((path, parent, depth, _)) = stack.pop() {
            control.check(&path)?;
            if self.removed.contains(&path) || !seen.insert(path.clone()) {
                continue;
            }
            if !recursive {
                paths.push(path);
                continue;
            }
            let stamp = ops
                .inspect(&path)
                .at(xfm_core::tr("无法读取原项目"), &path)?
                .stamp;
            let folder = stamp.kind == ObjectKind::Directory;
            if !folder && stamp.kind != ObjectKind::File {
                skipped += 1;
                continue;
            }
            if !folder && self.scope == BatchScope::Folders {
                continue;
            }
            if folder && !dirs.insert(stamp.id) {
                skipped += 1;
                continue;
            }
            if folder && self.depth.is_none_or(|limit| depth < limit) {
                let dir = CheckedDirectory {
                    path: path.clone(),
                    id: stamp.id,
                };
                dir.check(ops)?;
                let mut children = Vec::new();
                let error = xfm_core::tr("无法读取目录");
                for entry in fs::read_dir(&path).at(error, &path)? {
                    control.check_cancelled(&path)?;
                    children.push(entry.at(error, &path)?.file_name());
                }
                dir.check(ops)?;
                children.sort_by(|a, b| xfm_core::compare_names_naturally(b, a));
                stack.extend(
                    children
                        .into_iter()
                        .map(|n| (path.join(n), Some(paths.len()), depth + 1, false)),
                );
            }
            identities.push(stamp);
            nodes.push(BatchNode {
                folder,
                context: folder && self.scope == BatchScope::Files,
                parent,
                depth,
            });
            paths.push(path);
        }
        let mut snapshot = BatchSnapshot::rebuild(ops, paths.clone(), control, previous)?;
        snapshot.recursive = recursive;
        for (i, origin) in snapshot.origins.iter().enumerate() {
            if !recursive {
                nodes.push(BatchNode {
                    folder: origin
                        .as_ref()
                        .is_ok_and(|o| o.stamp.kind == ObjectKind::Directory),
                    ..Default::default()
                });
                continue;
            }
            control.check(&paths[i])?;
            // 遍历和快照之间不得把被替换的目录, 链接或同名文件纳入新计划
            let invalid = || changed(xfm_core::tr("打开窗口后源项目已改变"), &paths[i]);
            let item = origin.as_ref().map_err(|_| invalid())?;
            if item.stamp != identities[i]
                || ops
                    .inspect(&paths[i])
                    .at(xfm_core::tr("无法读取原项目"), &paths[i])?
                    .stamp
                    != item.stamp
                || nodes[i]
                    .parent
                    .is_some_and(|p| snapshot.dirs[item.parent].dir.id != identities[p].id)
            {
                return Err(invalid());
            }
        }
        Ok(BatchTree {
            paths,
            nodes,
            skipped,
            snapshot,
        })
    }
}

// 对每个源项只替换一次祖先名称, 交换同级目录时不会把结果再次映射
pub(super) fn destination(path: &Path, names: &HashMap<&Path, &OsStr>) -> PathBuf {
    let mut result = PathBuf::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        result.push(
            names
                .get(current.as_path())
                .copied()
                .unwrap_or(component.as_os_str()),
        );
    }
    result
}
