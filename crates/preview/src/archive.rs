//! 只读压缩包目录模型. 不持有文件句柄, 不提取成员, 不依赖窗口或剪贴板
mod export;
use std::{borrow::Cow, collections::HashMap, sync::Arc};
use xfm_core::{format_size, write_size};
use xfm_filesystem::preview::archive::Index;

#[derive(Default)]
pub struct Node {
    pub member: usize,
    parent: usize,
    pub name: Arc<str>,
    children: Vec<usize>,
    pub folder: bool,
    pub open: bool,
    pub size: u64,
    packed: Option<u64>,
    pub depth: usize,
}

impl Node {
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }
}

pub struct Archive {
    staged: Option<Arc<xfm_filesystem::zip_edit::Plan>>,
    selected: std::collections::BTreeSet<usize>,
    anchor: Option<usize>,
    nodes: Vec<Node>,
    visible: Vec<usize>,
    summary: String,
    pub listing: String,
    expanded: bool,
}

struct Entry<'a> {
    name: Cow<'a, str>,
    directory: bool,
    size: u64,
    packed: Option<u64>,
}

fn label(c: char) -> char {
    match c {
        '\\' => '/',
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '�',
        c if c.is_control() => '�',
        c => c,
    }
}

impl Archive {
    pub fn file_indices(&self) -> Vec<usize> {
        self.selected
            .iter()
            .filter_map(|&i| self.nodes.get(i))
            .filter(|n| !n.folder)
            .map(|n| n.member)
            .collect()
    }
    pub fn selection_count(&self) -> usize {
        self.selected.len()
    }
    // 预览和编辑器分别在后台读取文件. 同大小同时间戳仍可能是不同的成员顺序
    pub fn matches_plan(&self, plan: &xfm_filesystem::zip_edit::Plan) -> bool {
        let mut count = 0;
        for (i, node) in self
            .nodes
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, n)| !n.folder)
        {
            let Some(item) = plan.items.get(node.member) else {
                return false;
            };
            if item.size != node.size || item.name != self.node_path(i) {
                return false;
            }
            count += 1;
        }
        count == plan.items.iter().filter(|i| !i.name.ends_with('/')).count()
    }
    pub fn anchor_folder(&self) -> String {
        let Some(mut i) = self.anchor.filter(|i| self.selected.contains(i)) else {
            return String::new();
        };
        if !self.nodes[i].folder {
            i = self.nodes[i].parent;
        }
        let mut names = Vec::new();
        while i != 0 {
            names.push(self.nodes[i].name.as_ref());
            i = self.nodes[i].parent;
        }
        names.reverse();
        if names.is_empty() {
            String::new()
        } else {
            format!("{}/", names.join("/"))
        }
    }
    pub fn opened_paths(&self) -> Vec<String> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.folder && n.open)
            .map(|(i, _)| self.node_path(i))
            .collect()
    }
    fn node_path(&self, mut i: usize) -> String {
        let mut names = Vec::new();
        while i != 0 {
            names.push(self.nodes[i].name.as_ref());
            i = self.nodes[i].parent;
        }
        names.reverse();
        names.join("/")
    }
    pub fn staged(
        plan: Arc<xfm_filesystem::zip_edit::Plan>,
        opened: Vec<String>,
        focus: Option<usize>,
    ) -> Option<Self> {
        let mut entries = plan.items.iter().map(|it| Entry {
            name: Cow::Borrowed(&it.name),
            directory: it.name.ends_with('/'),
            size: it.size,
            // 新增和替换项要到保存时才会压缩, 目录合计也应保留未知状态
            packed: it.packed,
        });
        let mut a = Self::tree("zip", &mut entries, None, &|| false)?;
        let open: std::collections::HashSet<_> = opened.into_iter().collect();
        for i in 1..a.nodes.len() {
            if a.nodes[i].folder {
                a.nodes[i].open = open.contains(&a.node_path(i));
            } else if Some(a.nodes[i].member) == focus {
                a.select(i, false, false);
                let mut j = a.nodes[i].parent;
                while j != 0 {
                    a.nodes[j].open = true;
                    j = a.nodes[j].parent;
                }
            }
        }
        a.refresh();
        a.staged = Some(plan);
        Some(a)
    }
    pub fn selected_member(&self) -> Option<(usize, String, u64)> {
        if self.selected.len() != 1 {
            return None;
        }
        let node = self.nodes.get(*self.selected.first()?)?;
        if node.folder {
            return None;
        }
        let mut parts = vec![node.name.as_ref()];
        let mut parent = node.parent;
        while parent != 0 {
            let dir = self.nodes.get(parent)?;
            parts.push(dir.name.as_ref());
            parent = dir.parent;
        }
        parts.reverse();
        Some((node.member, parts.join("/"), node.size))
    }
    pub fn from_index(ext: &str, index: Index, cancel: impl Fn() -> bool) -> Option<Self> {
        let mut entries = index.entries.into_iter().map(|item| Entry {
            name: Cow::Owned(item.name),
            directory: item.directory,
            size: item.size,
            packed: item.packed,
        });
        Self::tree(ext, &mut entries, Some(index.packed_total), &cancel)
    }
    fn tree(
        ext: &str,
        entries: &mut dyn ExactSizeIterator<Item = Entry<'_>>,
        packed_total: Option<u64>,
        cancel: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let count = entries.len().min(20_000);
        let mut nodes = Vec::with_capacity(count + count / 16 + 1);
        nodes.push(Node {
            packed: Some(0),
            ..Node::default()
        });
        // 按父目录查找同名子目录, 命中时直接借用路径片段, 叶子文件不参与去重
        let mut folders: HashMap<usize, HashMap<Arc<str>, usize>> = HashMap::new();
        let mut listing = String::with_capacity(count * 32);
        let mut files = 0usize;
        // 导出成员时需要保留压缩包内的原始序号
        let entries = entries.enumerate();
        // 目录可能只有隐式路径. 所有名字仅作为标签, 包括 .., 不构造磁盘路径或打开条目
        for entry in entries {
            let (member, entry) = entry;
            if cancel() || entry.name.is_empty() || entry.name.len() > 4096 {
                return None;
            }
            let path = if entry.name.chars().any(|c| c != label(c)) {
                Cow::Owned(entry.name.chars().map(label).collect::<String>())
            } else {
                entry.name
            };
            if path.len() > 4096 {
                return None;
            }
            let folder = entry.directory;
            if !folder && path.ends_with('/') {
                return None;
            }
            let (size, packed) = if folder {
                (0, Some(0))
            } else {
                (entry.size, entry.packed)
            };
            listing.push_str(&path);
            if !folder {
                files += 1;
                listing.push_str("    ");
                write_size(&mut listing, size);
            } else if !path.ends_with('/') {
                listing.push('/');
            }
            listing.push('\n');
            let mut parent = 0;
            let mut parts = path.split_terminator('/').enumerate().peekable();
            while let Some((depth, part)) = parts.next() {
                if depth >= 64 {
                    return None;
                }
                let dir = folder || parts.peek().is_some();
                let size_here = &mut nodes[parent];
                size_here.size = size_here.size.checked_add(size)?;
                size_here.packed = match (size_here.packed, packed) {
                    (Some(a), Some(b)) => Some(a.checked_add(b)?),
                    _ => None,
                };
                let index = nodes.len();
                let name = if part.is_empty() { "/" } else { part };
                let name = if dir {
                    let children = folders.entry(parent).or_default();
                    if let Some(&existing) = children.get(name) {
                        parent = existing;
                        continue;
                    }
                    let name = Arc::<str>::from(name);
                    children.insert(name.clone(), index);
                    name
                } else {
                    Arc::from(name)
                };
                // 约束恶意目录通过大量路径分隔符生成的隐式节点数量
                if index > (if ext == "zip" { 150_000 } else { 40_000 }) {
                    return None;
                }
                nodes[parent].children.push(index);
                nodes.push(Node {
                    member,
                    parent,
                    name,
                    folder: dir,
                    depth,
                    size: if dir { 0 } else { size },
                    packed: if dir { Some(0) } else { packed },
                    ..Default::default()
                });
                parent = index;
            }
        }
        drop(folders);
        if let Some(total) = packed_total {
            nodes[0].packed = Some(total);
        }
        for i in 0..nodes.len() {
            if nodes[i].children.len() < 2 {
                continue;
            }
            if cancel() {
                return None;
            }
            let mut children = std::mem::take(&mut nodes[i].children);
            children.sort_by(|&left, &right| {
                let (a, b) = (&nodes[left], &nodes[right]);
                b.folder
                    .cmp(&a.folder)
                    .then_with(|| {
                        xfm_core::compare_names_naturally(
                            std::ffi::OsStr::new(a.name.as_ref()),
                            std::ffi::OsStr::new(b.name.as_ref()),
                        )
                    })
                    .then_with(|| a.name.cmp(&b.name))
            });
            nodes[i].children = children;
        }
        if let [index] = nodes[0].children[..] {
            nodes[index].open = true;
        }
        let mut summary = xfm_core::i18n::render(
            "{}    {} 个文件夹    {files} 个文件",
            &[
                ext.to_ascii_uppercase().to_string(),
                format!("{}", nodes.len() - 1 - files),
                format!("{}", files),
            ],
        );
        if nodes.iter().any(|n| n.packed.is_none()) {
            summary.push_str(xfm_core::tr("    固实压缩, - 表示大小共享"));
        }
        let mut result = Self {
            staged: None,
            selected: Default::default(),
            anchor: None,
            nodes,
            visible: Vec::new(),
            summary,
            listing,
            expanded: false,
        };
        result.refresh();
        Some(result)
    }

    fn refresh(&mut self) {
        self.visible.clear();
        let mut todo: Vec<_> = self.nodes[0].children.iter().copied().rev().collect();
        while let Some(i) = todo.pop() {
            self.visible.push(i);
            if self.nodes[i].open {
                todo.extend(self.nodes[i].children.iter().copied().rev());
            }
        }
        self.expanded = self.visible.len() + 1 == self.nodes.len();
        // 收起目录后, 隐藏行不再是删除, 重命名或导出的操作目标
        if !self.selected.is_empty() || self.anchor.is_some() {
            let mut shown = vec![false; self.nodes.len()];
            for &i in &self.visible {
                shown[i] = true;
            }
            self.selected.retain(|&i| shown.get(i) == Some(&true));
            self.anchor = self.anchor.filter(|&i| shown.get(i) == Some(&true));
        }
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }
    pub fn can_expand(&self) -> bool {
        self.nodes.len() > self.nodes[0].children.len() + 1
    }
    pub fn expanded(&self) -> bool {
        self.expanded
    }
    // 行号会随折叠变化. 交接时保留隐藏在已折叠父目录里的展开状态, 不导出虚拟根.
    pub fn opened(&self) -> Vec<usize> {
        self.nodes
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(index, node)| (node.open && node.has_children()).then_some(index))
            .collect()
    }

    pub fn restore_opened(&mut self, indices: &[usize]) {
        for node in &mut self.nodes {
            node.open = false;
        }
        for &index in indices {
            if index != 0
                && let Some(node) = self.nodes.get_mut(index)
                && node.has_children()
            {
                node.open = true;
            }
        }
        self.refresh();
    }
    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }
    pub fn row(&self, row: usize) -> Option<(usize, &Node)> {
        let i = *self.visible.get(row)?;
        Some((i, &self.nodes[i]))
    }
    pub fn toggle(&mut self, index: usize) {
        if let Some(node) = self.nodes.get_mut(index)
            && node.has_children()
        {
            node.open = !node.open;
            self.refresh();
        }
    }
    pub fn toggle_all(&mut self) {
        for node in &mut self.nodes {
            node.open = !self.expanded;
        }
        self.refresh();
    }
    pub fn info(&self) -> String {
        xfm_core::i18n::render(
            "原始大小 {}    压缩后 {}",
            &[
                format_size(self.nodes[0].size).to_string(),
                Self::packed_text(&self.nodes[0]).to_string(),
            ],
        )
    }
    pub fn packed_text(node: &Node) -> String {
        node.packed.map(format_size).unwrap_or_else(|| "-".into())
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;
    #[test]
    fn shared_block_size_is_only_shown_for_archive_total() {
        use super::{Archive, Index};
        use xfm_filesystem::preview::archive::Member;
        let entries = ["目录/a", "目录/b"]
            .map(|name| Member {
                name: name.into(),
                size: 100,
                packed: None,
                directory: false,
            })
            .into();
        let tree = Archive::from_index(
            "7z",
            Index {
                entries,
                packed_total: 42,
            },
            || false,
        )
        .unwrap();
        assert_eq!(tree.nodes[0].size, 200);
        assert_eq!(tree.nodes[0].packed, Some(42));
        assert!(
            tree.nodes[1..]
                .iter()
                .all(|node| Archive::packed_text(node) == "-")
        );
        assert!(tree.summary.contains("固实压缩"));
    }
    #[test]
    fn implicit_folders_aggregate_without_extracting_or_losing_duplicates() {
        let bytes = block_on(async {
            let mut zip = async_zip::base::write::ZipFileWriter::new(Vec::new());
            for (name, data) in [
                ("file", "A"),
                ("dir/a/10.txt", ""),
                ("dir/a/2.txt", "abc"),
                ("dir/", ""),
                ("dir/a/2.txt", "de"),
                ("empty/", ""),
            ] {
                let entry =
                    async_zip::ZipEntryBuilder::new(name.into(), async_zip::Compression::Stored);
                zip.write_entry_whole(entry, data.as_bytes()).await.unwrap();
            }
            zip.close().await.unwrap()
        });
        let mut tree = super::super::package::directory("zip", bytes, || false).unwrap();
        assert_eq!(tree.visible.len(), 3);
        let i = tree.visible[0];
        assert_eq!(tree.nodes[i].name.as_ref(), "dir");
        assert_eq!(tree.nodes[i].size, 5);
        assert_eq!(tree.nodes[0].packed, Some(6));
        assert_eq!(tree.nodes[0].size, 6);
        tree.nodes[i].open = true;
        tree.refresh();
        assert_eq!(tree.visible.len(), 4);
        let j = tree.visible[1];
        tree.nodes[j].open = true;
        tree.refresh();
        assert!(tree.expanded);
        assert_eq!(tree.visible.len(), 7);
        assert_eq!(tree.nodes[tree.visible[2]].name.as_ref(), "2.txt");
        assert_eq!(tree.nodes[tree.visible[4]].name.as_ref(), "10.txt");
        tree.nodes[i].open = false;
        tree.refresh();
        assert_eq!(tree.visible.len(), 3);
        assert_eq!(tree.listing.matches("dir/a/2.txt").count(), 2);
    }

    #[test]
    fn swapped_same_size_members_cannot_reuse_preview_indices() {
        use async_zip::{Compression, ZipEntryBuilder, base::write::ZipFileWriter};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("members.zip");
        let write = |names: [&str; 2]| {
            let mut writer = ZipFileWriter::new(Vec::new());
            for name in names {
                block_on(writer.write_entry_whole(
                    ZipEntryBuilder::new(name.to_owned().into(), Compression::Stored),
                    b"data",
                ))
                .unwrap();
            }
            std::fs::write(&path, block_on(writer.close()).unwrap()).unwrap();
            xfm_filesystem::zip_edit::Plan::open(path.clone()).unwrap()
        };
        let plan = std::sync::Arc::new(write(["a", "b"]));
        let tree = super::Archive::staged(plan.clone(), vec![], None).unwrap();
        assert!(tree.matches_plan(&plan));
        assert!(!tree.matches_plan(&write(["b", "a"])));
    }
    #[test]
    fn unsaved_addition_has_no_compressed_size_or_total() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.zip");
        let writer = async_zip::base::write::ZipFileWriter::new(Vec::new());
        std::fs::write(&path, block_on(writer.close()).unwrap()).unwrap();
        let mut plan = xfm_filesystem::zip_edit::Plan::open(path).unwrap();
        let source = dir.path().join("new.txt");
        std::fs::write(&source, b"data").unwrap();
        plan.add_files("", vec![source]).unwrap();
        let tree = super::Archive::staged(plan.into(), vec![], None).unwrap();
        assert_eq!(tree.nodes[0].size, 4);
        assert_eq!(tree.nodes[0].packed, None);
        assert_eq!(tree.row(0).unwrap().1.packed, None);
    }
    #[test]
    fn collapsing_a_folder_clears_hidden_targets_but_keeps_visible_selection() {
        use super::{Archive, Index};
        use xfm_filesystem::preview::archive::Member;
        let entries = ["folder/file", "other"]
            .map(|name| Member {
                name: name.into(),
                directory: false,
                size: 1,
                packed: Some(1),
            })
            .into();
        let mut tree = Archive::from_index(
            "zip",
            Index {
                entries,
                packed_total: 2,
            },
            || false,
        )
        .unwrap();
        tree.toggle_all();
        tree.select(3, false, false);
        tree.select(2, true, false);
        tree.toggle(1);
        assert_eq!(tree.file_indices(), [1]);
        assert!(tree.anchor.is_none());
        tree.toggle_all();
        tree.select(2, false, false);
        tree.toggle_all();
        assert!(tree.selected_member().is_none());
        assert!(tree.file_indices().is_empty());
        assert!(tree.anchor.is_none());
    }

    #[test]
    fn folder_keys_scope_to_parent_and_clean_unsafe_display_characters() {
        use super::{Archive, Index};
        use xfm_filesystem::preview::archive::Member;
        let entries = [
            "left\\dir\\a",
            "right/dir/b",
            "left/dir/c\u{202e}.txt",
            "empty",
        ]
        .map(|name| Member {
            directory: name == "empty",
            name: name.into(),
            size: 1024,
            packed: Some(23),
        })
        .into();
        let mut tree = Archive::from_index(
            "rar",
            Index {
                entries,
                packed_total: 69,
            },
            || false,
        )
        .unwrap();
        assert_eq!(tree.summary(), "RAR    5 个文件夹    3 个文件");
        assert_eq!(
            tree.listing,
            "left/dir/a    1.0 KiB\nright/dir/b    1.0 KiB\nleft/dir/c�.txt    1.0 KiB\nempty/\n"
        );
        assert_eq!(tree.visible_len(), 3);
        tree.toggle_all();
        assert_eq!(tree.visible_len(), 8);
        assert!(tree.expanded());
        let (left, node) = tree.row(1).unwrap();
        assert_eq!(node.name.as_ref(), "left");
        assert_eq!(node.size, 2048);
        tree.toggle(left);
        assert_eq!(tree.visible_len(), 5);
        assert_eq!(tree.row(2).unwrap().1.name.as_ref(), "right");
        assert!(!tree.expanded());
        let opened = tree.opened();
        tree.restore_opened(&[]);
        assert_eq!(tree.visible_len(), 3);
        let mut mixed = opened.clone();
        mixed.extend([0, usize::MAX, tree.visible[0]]);
        tree.restore_opened(&mixed);
        assert_eq!(tree.opened(), opened);
        assert_eq!(tree.visible_len(), 5);
        tree.toggle(left);
        assert!(tree.expanded());
    }
}
