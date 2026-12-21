use super::*;
use std::collections::HashMap;

// 只记录本次实际创建,提交的对象. 在已有目录中创建的项目各自成为根,
// 同一批创建的父子项目则共用一个根, 防止逐项回收后父目录凭据过期.
#[derive(Default)]
pub(in crate::operations) struct CreatedPaths {
    dirs: HashMap<PathBuf, usize>,
    roots: Vec<Root>,
}
struct Root {
    path: PathBuf,
    parent: FileId,
    stamp: Proof<FileStamp>,
    children: Tree,
}
impl CreatedPaths {
    pub(in crate::operations) fn directory(
        &mut self,
        ops: &dyn FileOps,
        parent: &CheckedDirectory,
        path: &Path,
    ) {
        self.add(parent, path, inspect(ops, path), ObjectKind::Directory);
    }
    pub(in crate::operations) fn file(
        &mut self,
        ops: &dyn FileOps,
        parent: &CheckedDirectory,
        path: &Path,
        file: &fs::File,
        expected_bytes: u64,
    ) {
        // 持有 create_new / persist_noclobber 返回的句柄, 不能把后来占用同一路径的文件认作原件.
        let stamp = ops
            .inspect_open_file(file)
            .map_err(|_| UndoIssue::Unverified)
            .and_then(|s| {
                (s.stamp.bytes == expected_bytes)
                    .then_some(s.stamp)
                    .ok_or(UndoIssue::Unverified)
            });
        self.add(parent, path, stamp, ObjectKind::File);
    }
    fn add(
        &mut self,
        parent: &CheckedDirectory,
        path: &Path,
        stamp: Proof<FileStamp>,
        kind: ObjectKind,
    ) {
        // 设备复制一次只采集一棵树. 达到子项上限后也停止扩展目录索引.
        // 批量新建的输入上限为 4096 项, 不会进入这个分支.
        if let [root] = self.roots.as_mut_slice()
            && root.children.len() >= MAX_CHILDREN
        {
            root.stamp = Err(UndoIssue::Limit);
            return;
        }
        let stamp = stamp.and_then(|s| {
            if s.kind == kind {
                Ok(s)
            } else {
                Err(UndoIssue::Unverified)
            }
        });
        let index = if let Some(&index) = self.dirs.get(&parent.path) {
            let root = &mut self.roots[index];
            if let (Ok(stamp), Ok(relative)) = (stamp, path.strip_prefix(&root.path)) {
                root.children.push((relative.to_owned(), stamp));
            } else {
                root.stamp = Err(UndoIssue::Unverified);
            }
            index
        } else {
            self.roots.push(Root {
                path: path.to_owned(),
                parent: parent.id,
                stamp,
                children: Vec::new(),
            });
            self.roots.len() - 1
        };
        if kind == ObjectKind::Directory {
            self.dirs.insert(path.to_owned(), index);
        }
    }
    pub(in crate::operations) fn finish(self, ops: &dyn FileOps, control: &TaskControl) {
        for root in self.roots {
            control.record(|| root.verify(ops, control));
        }
    }
}
impl Root {
    fn verify(mut self, ops: &dyn FileOps, control: &TaskControl) -> Proof<Undo> {
        let initial = self.stamp?;
        control
            .check(&self.path)
            .map_err(|_| UndoIssue::Cancelled)?;
        let item = Undo::capture(ops, &self.path, Reverse::Recycle, control)?;
        // 添加孩子会更新目录时间. 仅目录容许这种变化, 普通文件必须与初始凭据完全相同.
        let matches = |old: FileStamp, current: FileStamp| {
            if old.kind == ObjectKind::Directory {
                current.kind == old.kind
                    && current.id == old.id
                    && current.attributes == old.attributes
            } else {
                current == old
            }
        };
        self.children.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if item.parent != self.parent
            || !matches(initial, item.stamp)
            || self.children.len() != item.tree.len()
            || self
                .children
                .iter()
                .zip(item.tree.iter())
                .any(|((before, old), (after, now))| before != after || !matches(*old, *now))
        {
            return Err(UndoIssue::Unverified);
        }
        Ok(item)
    }
}
