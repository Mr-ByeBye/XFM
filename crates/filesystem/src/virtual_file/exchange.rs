use super::*;
use std::collections::HashSet;
use xfm_platform::{ExportFiles, ExportItem, PortableIo, ShellName, ShellSelection};
pub struct DeviceExport {
    pub storage: String,
    pub compatibility: bool,
    pub platform: Arc<dyn Platform>,
    pub device: String,
    pub parent: String,
    pub items: Vec<PortableEntry>,
}
impl ExportFiles for DeviceExport {
    fn device_items(&self) -> Option<(&str, &str, &str, &[PortableEntry])> {
        Some((&self.device, &self.parent, &self.storage, &self.items))
    }
    fn compatibility(&self) -> bool {
        self.compatibility
            && self
                .items
                .iter()
                .try_fold(0u64, |n, e| n.checked_add(e.bytes.unwrap_or(0)))
                .is_some_and(|n| n <= 1 << 30)
    }
    fn stage(&self, items: &[ExportItem]) -> io::Result<xfm_platform::StagedFiles> {
        stage_export(self, items)
    }
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        let mut tree = Tree::default();
        if self.items.iter().any(|i| i.folder) {
            let mut result: io::Result<()> = Err(io::ErrorKind::NotConnected.into());
            self.platform
                .file_ops()
                .ok_or(io::ErrorKind::Unsupported)?
                .portable_session(&self.device, false, Default::default(), &mut |io| {
                    result = (|| {
                        for entry in &self.items {
                            io.confirm(&self.parent, entry)?;
                            tree.visit(Some(io), entry, "", 0)?;
                        }
                        Ok(())
                    })();
                })?;
            result?;
        } else {
            for entry in &self.items {
                tree.visit(None, entry, "", 0)?;
            }
        }
        Ok(tree.list)
    }
    fn stream(
        &self,
        item: &PortableEntry,
        cancel: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        DeviceFile {
            device: self.device.clone(),
            object: item.clone(),
        }
        .stream(self.platform.as_ref(), cancel, out)
    }
}
#[derive(Default)]
struct Tree {
    list: Vec<ExportItem>,
    ids: HashSet<String>,
    names: HashSet<String>,
}
impl Tree {
    fn visit(
        &mut self,
        io: Option<&dyn PortableIo>,
        entry: &PortableEntry,
        prefix: &str,
        depth: usize,
    ) -> io::Result<()> {
        crate::validate_component(entry.name.as_ref())?;
        let relative = format!("{prefix}{}", entry.name);
        if !entry.available
            || !entry.folder && entry.bytes.is_none()
            || depth > 96
            || self.list.len() >= 100_000
            || relative.encode_utf16().count() >= 260
            || !self.ids.insert(entry.id.clone())
            || !self.names.insert(relative.to_uppercase())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.list.push(ExportItem {
            relative: relative.clone(),
            entry: entry.clone(),
        });
        if entry.folder {
            let io = io.ok_or(io::ErrorKind::Unsupported)?;
            let prefix = format!("{relative}\\");
            for child in io.children(&entry.id)? {
                self.visit(Some(io), &child, &prefix, depth + 1)?;
            }
        }
        Ok(())
    }
}

// Shell 的显示名称可能隐藏扩展名. 只接受唯一的完整名称匹配.
fn lookup<'a>(list: &'a [PortableEntry], key: &ShellName) -> io::Result<&'a PortableEntry> {
    let mut hits = list.iter().filter(|v| {
        v.available
            && v.folder == key.folder
            && key.bytes.is_none_or(|b| v.bytes == Some(b))
            && key.names.contains(&v.name)
    });
    let first = hits.next().ok_or(io::ErrorKind::NotFound)?;
    if hits.next().is_some() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(first)
}
pub fn resolve_shell(
    p: &dyn Platform,
    s: ShellSelection,
    cancel: Arc<AtomicBool>,
) -> io::Result<(String, String, Vec<PortableEntry>)> {
    let mut id = None;
    let mut storage = None;
    for part in &s.parents {
        let list = p.portable_children(&s.device, id.as_deref(), cancel.clone())?;
        let next = lookup(&list, part)?.id.clone();
        storage.get_or_insert_with(|| next.clone());
        id = Some(next)
    }
    let parent = id.ok_or(io::ErrorKind::InvalidInput)?;
    let list = p.portable_children(&s.device, Some(&parent), cancel)?;
    // 同一层只建一次名称索引, 避免多选时为每个项目重新扫描整个目录.
    let mut names = std::collections::HashMap::<&str, Vec<&PortableEntry>>::new();
    for entry in &list {
        names.entry(&entry.name).or_default().push(entry);
    }
    let mut seen = HashSet::new();
    let items = s
        .items
        .iter()
        .map(|key| {
            let mut candidates = key
                .names
                .iter()
                .filter_map(|name| names.get(name.as_str()))
                .flatten()
                .copied()
                .filter(|e| {
                    e.available
                        && e.folder == key.folder
                        && key.bytes.is_none_or(|b| e.bytes == Some(b))
                });
            let e = candidates.next().ok_or(io::ErrorKind::NotFound)?;
            if candidates.next().is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if !seen.insert(&e.id) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(e.clone())
        })
        .collect::<io::Result<Vec<_>>>()?;
    Ok((storage.ok_or(io::ErrorKind::InvalidData)?, parent, items))
}

pub fn stage_export(
    source: &dyn ExportFiles,
    items: &[ExportItem],
) -> io::Result<xfm_platform::StagedFiles> {
    let total = items
        .iter()
        .filter(|i| !i.entry.folder)
        .try_fold(0u64, |sum, i| sum.checked_add(i.entry.bytes?));
    if !matches!(total, Some(0..=1_073_741_824)) {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let dir = tempfile::Builder::new().prefix("xfm-share-").tempdir()?;
    let mut paths = vec![];
    for item in items {
        let mut path = dir.path().to_owned();
        for part in item.relative.split('\\') {
            crate::validate_component(part.as_ref())?;
            path.push(part)
        }
        if item.entry.folder {
            fs::create_dir(&path)?
        } else {
            let mut file = fs::File::create_new(&path)?;
            source.stream(&item.entry, Default::default(), &mut file)?;
            file.flush()?;
            if Some(file.metadata()?.len()) != item.entry.bytes {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        if path.parent() == Some(dir.path()) {
            paths.push(path)
        }
    }
    Ok(xfm_platform::StagedFiles {
        paths,
        lease: Box::new(dir),
    })
}

pub struct MemoryExport(pub Vec<(String, Arc<[u8]>)>);
impl ExportFiles for MemoryExport {
    fn compatibility(&self) -> bool {
        true
    }
    fn stage(&self, items: &[ExportItem]) -> io::Result<xfm_platform::StagedFiles> {
        stage_export(self, items)
    }
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        let mut tree = Tree::default();
        for (idx, (name, data)) in self.0.iter().enumerate() {
            tree.visit(
                None,
                &PortableEntry {
                    id: idx.to_string(),
                    name: name.clone(),
                    folder: false,
                    available: true,
                    bytes: Some(data.len() as u64),
                    modified: None,
                    capacity: None,
                    free: None,
                },
                "",
                0,
            )?;
        }
        Ok(tree.list)
    }
    fn stream(
        &self,
        item: &PortableEntry,
        cancel: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        let (_, data) = self
            .0
            .get(
                item.id
                    .parse::<usize>()
                    .map_err(|_| io::ErrorKind::InvalidData)?,
            )
            .ok_or(io::ErrorKind::InvalidData)?;
        for block in data.chunks(256 * 1024) {
            if cancel.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            out.write_all(block)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staging_preserves_bytes_and_rejects_collisions_or_escape() {
        let src = MemoryExport(vec![
            ("测试.png".into(), Arc::from(&b"PNG"[..])),
            ("图.jpg".into(), Arc::from(&b"JPG"[..])),
        ]);
        let mut items = src.manifest().unwrap();
        let file = src.stage(&items).unwrap();
        assert_eq!(file.paths.len(), 2);
        let path = file.paths[1].clone();
        assert_eq!(fs::read(&path).unwrap(), b"JPG");
        drop(file);
        assert!(!path.exists());
        items[0].relative = "..\\escape".into();
        assert!(src.stage(&items).is_err());
        for name in ["A.PNG", "../bad", "a:b", "CON", "a."] {
            let bad = MemoryExport(vec![
                ("a.png".into(), Arc::from([])),
                (name.into(), Arc::from([])),
            ]);
            assert!(bad.manifest().is_err());
        }
    }
    #[test]
    fn shell_names_require_unique_matching_type_and_size() {
        let src = MemoryExport(vec![("a.png".into(), Arc::from([1u8, 2]))]);
        let e = src.manifest().unwrap().pop().unwrap().entry;
        let mut key = ShellName {
            names: vec![e.name.clone()],
            folder: false,
            bytes: Some(2),
        };
        assert!(lookup(std::slice::from_ref(&e), &key).is_ok());
        assert!(lookup(&[e.clone(), e.clone()], &key).is_err());
        key.bytes = Some(1);
        assert!(lookup(&[e], &key).is_err())
    }
}
