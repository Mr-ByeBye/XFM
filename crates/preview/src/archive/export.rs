use super::*;
use std::{
    collections::HashSet,
    io::{self, ErrorKind::InvalidData, Write},
    sync::atomic::{AtomicBool, Ordering},
};
#[cfg(windows)]
use xfm_filesystem::virtual_file::LocalCopy;
use xfm_platform::{ExportFiles, ExportItem, ObjectKind, Platform, PortableEntry};
struct Selected {
    staged: Option<Arc<xfm_filesystem::zip_edit::Plan>>,
    api: Arc<dyn Platform>,
    source: xfm_core::Entry,
    #[cfg(windows)]
    _lease: Option<Arc<LocalCopy>>,
    items: Vec<ExportItem>,
}
impl ExportFiles for Selected {
    fn compatibility(&self) -> bool {
        true
    }
    #[cfg(windows)]
    fn stage(&self, items: &[ExportItem]) -> io::Result<xfm_platform::StagedFiles> {
        xfm_filesystem::virtual_file::stage_export(self, items)
    }
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        Ok(self.items.clone())
    }
    fn stream(
        &self,
        item: &PortableEntry,
        cancel: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        if let Some(plan) = &self.staged {
            return plan.stream_member(item.id.parse().map_err(|_| InvalidData)?, &cancel, out);
        }
        let e = &self.source;
        if e.symlink || !self.api.preview_access(&e.path).readable() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let ops = self.api.file_ops().ok_or(InvalidData)?;
        let file = ops.open_source(&e.path)?;
        let stamp = ops.inspect_open_file(&file)?.stamp;
        if stamp.kind != ObjectKind::File
            || !self.api.preview_attributes_allowed(stamp.attributes)
            || e.size != Some(stamp.bytes)
            || e.modified.is_some() && e.modified != stamp.modified
        {
            return Err(InvalidData.into());
        }
        let ext = e
            .extension
            .as_deref()
            .and_then(|s| s.to_str())
            .ok_or(InvalidData)?
            .to_ascii_lowercase();
        xfm_filesystem::preview::archive::read_member(file.try_clone()?, &ext, item, &cancel, out)?;
        if cancel.load(Ordering::Acquire)
            || ops.inspect_open_file(&file)?.stamp != stamp
            || ops.inspect(&e.path)?.stamp != stamp
        {
            return Err(InvalidData.into());
        }
        Ok(())
    }
}
impl Archive {
    pub fn selected_label(&self) -> Option<String> {
        if self.selected.len() > 1 {
            return Some(xfm_core::i18n::render(
                "已选 {} 项",
                &[self.selected.len().to_string()],
            ));
        }
        self.nodes
            .get(*self.selected.first()?)
            .map(|n| n.name.to_string())
    }
    pub fn chosen(&self, i: usize) -> bool {
        self.selected.contains(&i)
    }
    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }
    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    pub fn select(&mut self, i: usize, ctrl: bool, shift: bool) {
        if !ctrl {
            self.selected.clear()
        }
        if shift
            && let Some(anchor) = self.anchor
            && let Some(a) = self.visible.iter().position(|n| *n == anchor)
            && let Some(b) = self.visible.iter().position(|n| *n == i)
        {
            self.selected.extend(&self.visible[a.min(b)..=a.max(b)]);
        } else {
            if !self.selected.insert(i) {
                self.selected.remove(&i);
            }
            self.anchor = Some(i);
        }
    }
    pub fn export(
        &self,
        api: Arc<dyn Platform>,
        source: xfm_core::Entry,
        #[cfg(windows)] lease: Option<Arc<LocalCopy>>,
    ) -> io::Result<Arc<dyn ExportFiles>> {
        let items = self.selected_items()?;
        Ok(Arc::new(Selected {
            staged: self.staged.clone(),
            api,
            source,
            #[cfg(windows)]
            _lease: lease,
            items,
        }))
    }
    fn selected_items(&self) -> io::Result<Vec<ExportItem>> {
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut paths = HashSet::new();
        let mut total = 0u64;
        let mut queue = self
            .selected
            .iter()
            .rev()
            .map(|i| (*i, String::new()))
            .collect::<Vec<_>>();
        while let Some((i, prefix)) = queue.pop() {
            if !seen.insert(i) {
                continue;
            }
            let node = self.nodes.get(i).ok_or(InvalidData)?;
            if !node.folder
                && self
                    .staged
                    .as_ref()
                    .is_some_and(|p| node.member >= p.items.len())
            {
                continue;
            }
            xfm_filesystem::validate_component(node.name.as_ref().as_ref())?;
            let relative = format!("{prefix}{}", node.name);
            if relative.encode_utf16().count() >= 260 || !paths.insert(relative.to_uppercase()) {
                return Err(InvalidData.into());
            }
            if !node.folder {
                total = total.checked_add(node.size).ok_or(InvalidData)?;
                if total > 1 << 30 {
                    return Err(io::ErrorKind::FileTooLarge.into());
                }
            }
            for &child in node.children.iter().rev() {
                queue.push((child, format!("{relative}\\")))
            }
            items.push(ExportItem {
                relative,
                entry: PortableEntry {
                    name: node.name.to_string(),
                    id: node.member.to_string(),
                    available: true,
                    folder: node.folder,
                    bytes: (!node.folder).then_some(node.size),
                    modified: None,
                    capacity: None,
                    free: None,
                },
            })
        }
        if items.is_empty() {
            return Err(InvalidData.into());
        }
        Ok(items)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selecting_parent_and_child_emits_one_copy() {
        use xfm_filesystem::preview::archive::Member;
        let entries = ["a/b.txt", "a/empty/", "c.txt"]
            .into_iter()
            .map(|s| Member {
                name: s.into(),
                directory: s.ends_with('/'),
                size: 1,
                packed: Some(1),
            })
            .collect();
        let mut archive = Archive::from_index(
            "zip",
            Index {
                entries,
                packed_total: 2,
            },
            || false,
        )
        .unwrap();
        archive.select(2, false, false);
        assert_eq!(archive.selected_member(), Some((0, "a/b.txt".into(), 1)));
        archive.select(1, false, false);
        assert!(archive.selected_member().is_none());
        archive.select(2, true, false);
        archive.select(4, true, false);
        assert!(archive.selected_member().is_none());
        let mut names = archive
            .selected_items()
            .unwrap()
            .into_iter()
            .map(|v| v.relative)
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["a", "a\\b.txt", "a\\empty", "c.txt"]);
    }
}
