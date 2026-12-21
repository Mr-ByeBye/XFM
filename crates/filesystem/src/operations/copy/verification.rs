//! 在发布每个根项目之前核对暂存副本, 原生复制,并行复制和克隆共用此路径
use super::*;

impl<F: FnMut(&Conflict) -> Answer> Copier<'_, F> {
    pub(super) fn verify_staged(&mut self, node: &Node, path: &Path) -> Result<Vec<FileStamp>> {
        let mut stamps = Vec::new();
        self.compare_staged(node, path, &mut stamps)?;
        Ok(stamps)
    }

    fn compare_staged(
        &mut self,
        node: &Node,
        path: &Path,
        stamps: &mut Vec<FileStamp>,
    ) -> Result<()> {
        self.control.check(&node.source)?;
        let failed = xfm_core::tr("副本校验未通过, 已保留源项目");
        let copy = self.ops.inspect(path).at(failed, path)?.stamp;
        if copy.kind != node.stamp.kind || copy.id == node.stamp.id {
            return Err(changed(failed, &node.source));
        }
        stamps.push(copy);
        match copy.kind {
            ObjectKind::File => {
                self.control
                    .update(|p| p.current = Some(node.source.clone()));
                if copy.bytes != node.stamp.bytes
                    || self.fingerprint(&node.source, node.stamp, true)?
                        != self.fingerprint(path, copy, true)?
                {
                    return Err(changed(failed, &node.source));
                }
            }
            ObjectKind::Directory => {
                // 检查数量并按源树的名称逐个打开, 不递归进入暂存目录里意外出现的项目
                let mut count = 0;
                for entry in fs::read_dir(path).at(failed, path)? {
                    self.control.check(path)?;
                    entry.at(failed, path)?;
                    count += 1;
                    if count > node.children.len() {
                        return Err(changed(failed, &node.source));
                    }
                }
                if count != node.children.len() {
                    return Err(changed(failed, &node.source));
                }
                for child in &node.children {
                    self.compare_staged(child, &path.join(child.name()), stamps)?;
                }
            }
            ObjectKind::Link(_) => {
                if fs::read_link(&node.source).at(failed, &node.source)?
                    != fs::read_link(path).at(failed, path)?
                {
                    return Err(changed(failed, &node.source));
                }
            }
            ObjectKind::Unsupported => return Err(changed(failed, &node.source)),
        }
        Ok(())
    }

    // 目录内先完成校验的文件可能在核对后续文件期间发生变化, 发布前按相同顺序复查
    pub(super) fn confirm_staged(
        &self,
        node: &Node,
        path: &Path,
        stamps: &mut impl Iterator<Item = FileStamp>,
    ) -> Result<()> {
        self.control.check(path)?;
        let failed = xfm_core::tr("目标内容已改变");
        let stamp = stamps.next().ok_or_else(|| changed(failed, path))?;
        verify(self.ops, path, stamp, failed)?;
        for child in &node.children {
            self.confirm_staged(child, &path.join(child.name()), stamps)?;
        }
        Ok(())
    }
}
