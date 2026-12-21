use super::*;
use std::{
    collections::HashMap,
    sync::{Arc, atomic::AtomicBool},
};
use xfm_platform::ExportFiles;
// 同进程拖放直接写入任务队列的受检目标. 不经过剪贴板临时目录.
#[derive(Clone)]
pub struct Batch {
    pub(super) source: Arc<dyn ExportFiles>,
    pub(super) skip: usize,
}
impl std::fmt::Debug for Batch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VirtualFiles")
    }
}
struct Tree<'a> {
    batch: &'a Batch,
    children: HashMap<String, Vec<PortableEntry>>,
    cancel: Arc<AtomicBool>,
}
impl Batch {
    pub(super) fn run(
        &self,
        ops: &dyn FileOps,
        control: &TaskControl,
        parent: &Path,
    ) -> Result<Report> {
        control.check(parent)?;
        let source = self.source.manifest().at(tr("无法读取源项目"), parent)?;
        let mut children = HashMap::<String, Vec<PortableEntry>>::new();
        let mut roots = vec![];
        for mut node in source {
            control.check(parent)?;
            if node.relative.bytes().filter(|b| *b == b'\\').count()
                > xfm_platform::PORTABLE_MAX_DEPTH
            {
                return Err(changed(tr("虚拟文件目录层级过深"), parent));
            }
            if node.entry.folder {
                node.entry.id = node.relative.clone()
            }
            if let Some((dir, _)) = node.relative.rsplit_once('\\') {
                children.entry(dir.to_owned()).or_default().push(node.entry)
            } else {
                roots.push(node.entry)
            }
        }
        if roots.len() <= self.skip {
            return Err(changed(tr("源项目已改变"), parent));
        }
        roots.drain(..self.skip);
        let tree = Tree {
            batch: self,
            children,
            cancel: control.cancelled.clone(),
        };
        copy(
            ops,
            &tree,
            control,
            &PortableCopy::Download {
                device: String::new(),
                items: roots,
                parent: parent.to_owned(),
            },
        )
    }
}
impl PortableIo for Tree<'_> {
    fn children(&self, parent: &str) -> io::Result<Vec<PortableEntry>> {
        Ok(self.children.get(parent).cloned().unwrap_or_default())
    }
    fn download(&self, item: &PortableEntry, sink: &mut (dyn Write + Send)) -> io::Result<()> {
        self.batch.source.stream(item, self.cancel.clone(), sink)
    }
    fn create_folder(&self, _: &str, _: &str) -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn upload(&self, _: &str, _: &str, _: u64, _: &mut dyn Read) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
