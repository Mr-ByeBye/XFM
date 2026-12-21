use crate::{
    icons::icon, operations::dialog_drag::DialogDrag, tab::Listing, theme, window::Workspace,
};
use gpui::{Context, Window, div, prelude::*, px};
use gpui_component::WindowExt;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use xfm_core::{FileMark, TabColor};

pub(crate) const COLORS: [(TabColor, &str); 7] = [
    (TabColor::Blue, "蓝色"),
    (TabColor::Purple, "紫色"),
    (TabColor::Teal, "青色"),
    (TabColor::Green, "绿色"),
    (TabColor::Orange, "橙色"),
    (TabColor::Red, "红色"),
    (TabColor::Pink, "粉色"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    pub pinned: bool,
    pub color: TabColor,
}
#[derive(Default, Clone)]
pub(crate) struct Priority {
    manual: HashSet<PathBuf>,
    usage: std::collections::HashMap<PathBuf, u32>,
}
#[derive(Default)]
pub(crate) struct Marks {
    pub recent: Arc<Vec<xfm_core::FileUse>>,
    items: BTreeMap<PathBuf, Mark>,
    pub pins: Arc<Priority>,
    reorder: Option<gpui::Task<()>>,
}
#[cfg(test)]
impl Priority {
    pub(crate) fn for_test(path: PathBuf) -> Self {
        Self {
            manual: HashSet::from([path]),
            ..Default::default()
        }
    }
}
impl Marks {
    pub fn restore_recent(
        &mut self,
        mut files: Arc<Vec<xfm_core::FileUse>>,
        view: &xfm_core::ViewOptions,
    ) {
        if !view.remember_files {
            files = Default::default();
        }
        if !files.is_empty() {
            let list = Arc::make_mut(&mut files);
            let mut seen = HashSet::new();
            list.retain(|f| f.path.is_absolute() && f.opens > 0 && seen.insert(f.path.clone()));
            list.truncate(256);
        }
        self.recent = files;
        self.refresh_usage(view.remember_files && view.frequent_first);
    }
    fn refresh_usage(&mut self, enabled: bool) {
        let use_map = &mut Arc::make_mut(&mut self.pins).usage;
        use_map.clear();
        if enabled {
            use_map.extend(self.recent.iter().map(|f| (f.path.clone(), f.opens)));
        }
    }
    pub fn opened(&mut self, path: PathBuf, frequent: bool) {
        if !path.is_absolute() {
            return;
        }
        let entries = Arc::make_mut(&mut self.recent);
        let opens = entries
            .iter()
            .position(|f| f.path == path)
            .map_or(1, |i| entries.remove(i).opens.saturating_add(1));
        entries.insert(0, xfm_core::FileUse { path, opens });
        entries.truncate(256);
        if frequent {
            self.refresh_usage(true);
        }
    }
    pub fn from_saved(saved: Vec<FileMark>) -> Self {
        let mut marks = Self::default();
        for entry in saved {
            marks.set(
                entry.path,
                Mark {
                    pinned: entry.pinned,
                    color: entry.color,
                },
            );
        }
        marks
    }
    pub fn saved(&self) -> Vec<FileMark> {
        self.items
            .iter()
            .map(|(path, m)| FileMark {
                path: path.clone(),
                pinned: m.pinned,
                color: m.color,
            })
            .collect()
    }
    pub fn get(&self, path: &Path) -> Mark {
        self.items.get(path).copied().unwrap_or_default()
    }
    pub fn all_pinned(&self, paths: &[PathBuf]) -> bool {
        !paths.is_empty() && paths.iter().all(|path| self.pins.manual.contains(path))
    }
    fn set(&mut self, path: PathBuf, mark: Mark) {
        if self.pins.manual.contains(&path) != mark.pinned {
            let pins = &mut Arc::make_mut(&mut self.pins).manual;
            if mark.pinned {
                pins.insert(path.clone());
            } else {
                pins.remove(&path);
            }
        }
        if mark == Mark::default() {
            self.items.remove(&path);
        } else {
            self.items.insert(path, mark);
        }
    }
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.items
            .keys()
            .chain(self.recent.iter().map(|item| &item.path))
    }
    fn apply(&mut self, changes: &xfm_filesystem::PathChanges) {
        if !self.recent.is_empty() {
            let enabled = !self.pins.usage.is_empty();
            let mut seen = HashSet::new();
            // 只应用已提交的路径映射, 先按原路径计算, 交换名称时不会串到另一个文件.
            Arc::make_mut(&mut self.recent).retain_mut(|item| {
                if let Some((base, to)) = item
                    .path
                    .ancestors()
                    .find_map(|p| changes.get(p).map(|to| (p, to)))
                {
                    let Some(to) = to else { return false };
                    let Ok(rest) = item.path.strip_prefix(base) else {
                        return false;
                    };
                    item.path = if rest.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(rest)
                    };
                }
                seen.insert(item.path.clone())
            });
            self.refresh_usage(enabled);
        }
        // 同时计算所有映射后再写入, 避免批量交换文件名时覆盖另一项的标记
        let updates: Vec<_> = self
            .items
            .iter()
            .filter_map(|(path, &mark)| {
                let (prefix, target) = path
                    .ancestors()
                    .find_map(|p| changes.get(p).map(|target| (p, target)))?;
                let suffix = path.strip_prefix(prefix).ok()?;
                let next = target.as_ref().map(|to| {
                    if suffix.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(suffix)
                    }
                });
                Some((path.clone(), next, mark))
            })
            .collect();
        for (old, _, _) in &updates {
            self.set(old.clone(), Mark::default());
        }
        for (_, new, mark) in updates {
            if let Some(path) = new {
                self.set(path, mark);
            }
        }
    }
}

impl Listing {
    pub(crate) fn ranked(mut self, priority: &Priority) -> Self {
        if let Some(branches) = &self.branches {
            self.order = branches.project(&self, &priority.manual);
            return self;
        }
        self.order = self.normal_order.clone();
        if priority.manual.is_empty() && priority.usage.is_empty() {
            return self;
        }
        let entries = &self.directory.entries;
        // 只为命中的文件保存行号. 分组仍是最外层, 先在各组置顶, 再调整非置顶文件的顺序.
        let mut hits = Vec::new();
        for (row, &i) in self.normal_order.iter().enumerate() {
            let e = &entries[i];
            if priority.manual.contains(&e.path) {
                hits.push((row, None));
            } else if e.kind == xfm_core::Kind::File
                && let Some(&n) = priority.usage.get(&e.path)
            {
                hits.push((row, Some(std::cmp::Reverse(n))));
            }
        }
        if hits.is_empty() {
            return self;
        }
        let bucket = |i: usize| self.sort.extra.group.map(|k| entries[i].bucket(k));
        let normal = &self.normal_order;
        let order = Arc::make_mut(&mut self.order);
        for group in hits.chunk_by_mut(|a, b| bucket(normal[a.0]) == bucket(normal[b.0])) {
            let first = group[0].0;
            let key = bucket(normal[first]);
            let start = if key.is_some() {
                normal[..first].partition_point(|&i| bucket(i) < key)
            } else {
                0
            };
            let end = group[group.len() - 1].0 + 1;
            // 只改组头至最后一条命中的区间. 置顶优先, 相同次数按原排序.
            group.sort_unstable_by_key(|&(row, rank)| (rank, row));
            let count = group.partition_point(|p| p.1.is_none());
            let mut dest = order[start..end].iter_mut();
            for (&(row, _), slot) in group[..count].iter().zip(&mut dest) {
                *slot = normal[row];
            }
            let unpinned = normal[start..end]
                .iter()
                .copied()
                .filter(|&i| !priority.manual.contains(&entries[i].path));
            let mut files =
                group[count..]
                    .iter()
                    .map(|&(row, _)| normal[row])
                    .chain(unpinned.clone().filter(|&i| {
                        entries[i].kind == xfm_core::Kind::File
                            && !priority.usage.contains_key(&entries[i].path)
                    }));
            for (slot, i) in dest.zip(unpinned) {
                *slot = if entries[i].kind == xfm_core::Kind::File {
                    files.next().unwrap_or(i)
                } else {
                    i
                };
            }
        }
        self
    }
    #[cfg(test)]
    pub(crate) fn pinned(self, pins: &HashSet<PathBuf>) -> Self {
        self.ranked(&Priority {
            manual: pins.clone(),
            ..Default::default()
        })
    }
}

impl Workspace {
    pub(crate) fn toggle_pin(&mut self, paths: &[PathBuf], w: &Window, cx: &mut Context<Self>) {
        let pinned = !self.marks.all_pinned(paths);
        for path in paths {
            let color = self.marks.get(path).color;
            self.marks.set(path.clone(), Mark { pinned, color });
        }
        self.reorder_marks(cx);
        self.remember(w);
        cx.notify();
    }

    pub(crate) fn update_marks(
        &mut self,
        changes: xfm_filesystem::PathChanges,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if changes.is_empty() {
            return;
        }
        self.marks.apply(&changes);
        self.reorder_marks(cx);
        self.remember(w);
    }

    fn listings_mut(&mut self) -> impl Iterator<Item = &mut Listing> {
        self.panes
            .iter_mut()
            .flat_map(|p| p.tabs.iter_mut())
            .flat_map(|t| t.listings_mut())
    }

    pub(crate) fn reorder_marks(&mut self, cx: &mut Context<Self>) {
        // 一次后台任务重排缓存列表, 不重新读盘或重新搜索 NAS
        let lists: Vec<_> = self.listings_mut().map(|l| l.clone()).collect();
        let pins = self.marks.pins.clone();
        let active = pins.clone();
        let task = cx.background_spawn(async move {
            lists
                .into_iter()
                .map(|l| l.ranked(&pins))
                .collect::<Vec<_>>()
        });
        self.marks.reorder = Some(cx.spawn(async move |weak, cx| {
            let updated = task.await;
            let _ = weak.update(cx, |this, cx| {
                if !Arc::ptr_eq(&this.marks.pins, &active) {
                    return;
                }
                for list in this.listings_mut() {
                    if let Some(new) = updated
                        .iter()
                        .find(|new| Arc::ptr_eq(&new.normal_order, &list.normal_order))
                    {
                        list.order = new.order.clone();
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn file_color(&self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = paths.first() else {
            return;
        };
        let color = self.marks.get(first).color;
        let selected = paths
            .iter()
            .all(|path| self.marks.get(path).color == color)
            .then_some(color);
        let title = if paths.len() == 1 {
            crate::tab::path_title(first)
        } else {
            xfm_core::i18n::render("已选 {} 项", &[format!("{}", paths.len())])
        };
        let paths = Arc::new(paths);
        let p = self.palette;
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("mark", true, cx);
        w.open_dialog(cx, move |d, w, _| {
            let header = div().id("mark-title").child(xfm_core::tr("设置名称颜色"));
            let mut choices = div().mt(theme::INSET).flex().flex_wrap().gap(theme::GAP);
            for (i, (value, label)) in COLORS
                .map(|(c, s)| (c, xfm_core::tr(s)))
                .into_iter()
                .chain([(TabColor::Default, xfm_core::tr("默认"))])
                .enumerate()
            {
                let weak = owner.clone();
                let targets = paths.clone();
                let tint = if value == TabColor::Default {
                    p.text
                } else {
                    p.tab_color(value)
                };
                let checked = Some(value) == selected;
                choices = choices.child(
                    div()
                        .id(("mark", i))
                        .w(px(80.))
                        .h(px(32.))
                        .rounded(theme::RADIUS)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(theme::GAP)
                        .cursor_pointer()
                        .bg(if checked { p.selected } else { p.header })
                        .hover(move |b| b.bg(p.hover))
                        .text_color(tint)
                        .when(checked, |b| b.child(icon("check").size(px(13.))))
                        .child(label)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                for path in targets.iter() {
                                    let pinned = this.marks.get(path).pinned;
                                    this.marks.set(
                                        path.clone(),
                                        Mark {
                                            pinned,
                                            color: value,
                                        },
                                    );
                                }
                                this.remember(w);
                                cx.notify();
                            });
                            w.close_dialog(cx);
                        }),
                );
            }
            drag.place(d, w, header, px(408.), px(196.))
                .child(div().truncate().text_color(p.muted).child(title.clone()))
                .child(choices)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::{Directory, Entry, Kind, Sort};
    #[test]
    fn recent_is_bounded_and_opt_out_discards_history() {
        let root = std::env::temp_dir();
        let mut m = Marks::default();
        for i in 0..270 {
            m.opened(root.join(i.to_string()), true);
        }
        m.opened(root.join("200"), true);
        assert_eq!(m.recent.len(), 256);
        assert_eq!(m.recent[0].opens, 2);
        assert_eq!(m.pins.usage.len(), 256);
        m.restore_recent(m.recent.clone(), &Default::default());
        assert!(m.recent.is_empty());
        assert!(m.pins.usage.is_empty());
    }
    #[test]
    fn ranking_preserves_group_boundaries_and_manual_pins() {
        let entries = ["a.txt", "b.zip", "c.txt", "d.zip", "e.zip"].map(|name| Entry {
            name: name.into(),
            path: name.into(),
            extension: Path::new(name).extension().map(ToOwned::to_owned),
            kind: Kind::File,
            hidden: false,
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        });
        let mut sort = Sort::default();
        sort.extra.group = Some(xfm_core::SortKey::Kind);
        for descending in [false, true] {
            sort.descending = descending;
            let base = Listing::new(
                Directory {
                    entries: entries.clone().into(),
                    skipped: 0,
                },
                sort,
            );
            let mut p = Priority::default();
            p.usage.insert("d.zip".into(), 9);
            p.usage.insert("c.txt".into(), 1);
            p.manual.insert("e.zip".into());
            assert_eq!(&*base.ranked(&p).order, &[2, 0, 4, 3, 1]);
        }
    }
    #[test]
    fn ranking_sparse_usage_in_large_grouped_list() {
        let entries = (0..100_000)
            .map(|i| {
                let name = format!("{i:06}.txt");
                Entry {
                    name: name.clone().into(),
                    path: name.into(),
                    extension: Some("txt".into()),
                    kind: Kind::File,
                    hidden: false,
                    symlink: false,
                    size: None,
                    modified: None,
                    details: Default::default(),
                }
            })
            .collect::<Vec<_>>();
        let mut sort = Sort::default();
        sort.extra.group = Some(xfm_core::SortKey::Kind);
        let list = Listing::new(
            Directory {
                entries: entries.into(),
                skipped: 0,
            },
            sort,
        );
        let mut priority = Priority::default();
        for i in 0..256 {
            priority
                .usage
                .insert(format!("{:06}.txt", 99_999 - i).into(), 256 - i);
        }
        let mut times = Vec::new();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let ranked = list.clone().ranked(&priority);
            times.push(start.elapsed());
            assert!(
                ranked
                    .order
                    .iter()
                    .copied()
                    .eq((99_744..100_000).rev().chain(0..99_744))
            );
        }
        times.sort();
        eprintln!("100k entries, 256 frequent, median {:?}", times[2]);
    }
    #[test]
    fn usage_tracks_tree_moves_swaps_and_deleted_files() {
        let mut m = Marks::default();
        let a = std::env::temp_dir().join("src");
        let b = a.with_file_name("dst");
        let c = a.with_file_name("gone");
        m.opened(c.clone(), true);
        m.opened(a.join("item"), true);
        m.opened(a.join("item"), true);
        m.opened(b.join("item"), true);
        assert_eq!(m.paths().count(), 3);
        m.apply(&BTreeMap::from([
            (a.clone(), Some(b.clone())),
            (b.clone(), Some(a.clone())),
            (c, None),
        ]));
        assert_eq!(m.recent.len(), 2);
        assert_eq!(m.recent[0].path, a.join("item"));
        assert_eq!(m.pins.usage[&b.join("item")], 2);
    }
    #[test]
    fn pinning_preserves_sort_filters_and_restores_exact_order() {
        let entries = ["a", "y", "z", "h"].map(|name| Entry {
            name: name.into(),
            path: PathBuf::from("a").join(name),
            extension: None,
            kind: if name == "y" {
                Kind::Directory
            } else {
                Kind::File
            },
            hidden: name == "h",
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        });
        let dir = Directory {
            entries: entries.into(),
            skipped: 0,
        };
        let pins = HashSet::from([
            PathBuf::from("a/z"),
            PathBuf::from("a/h"),
            PathBuf::from("b/a"),
        ]);
        let base = Listing::new(dir.clone(), Sort::default());
        let mut priority = Priority::default();
        priority.usage.insert("a/z".into(), 4);
        assert_eq!(&*base.clone().ranked(&priority).order, &[1, 2, 0]);
        priority.manual.insert("a/a".into());
        assert_eq!(&*base.clone().ranked(&priority).order, &[0, 1, 2]);
        let list = base.clone().pinned(&pins);
        assert_eq!(&*list.order, &[2, 1, 0]);
        assert_eq!(list.pinned(&HashSet::new()).order, base.order);
        let filtered = Listing::filtered(dir, Sort::default(), "a").pinned(&pins);
        assert_eq!(&*filtered.order, &[0]);
    }
    #[test]
    fn swaps_subtrees_and_deletes_only_committed_marks() {
        let mut marks = Marks::default();
        marks.set(
            "a/file".into(),
            Mark {
                pinned: true,
                color: TabColor::Blue,
            },
        );
        marks.set(
            "b/file".into(),
            Mark {
                pinned: false,
                color: TabColor::Green,
            },
        );
        marks.set(
            "c".into(),
            Mark {
                pinned: true,
                color: TabColor::Default,
            },
        );
        marks.apply(&BTreeMap::from([
            ("a".into(), Some("b".into())),
            ("b".into(), Some("a".into())),
            ("c".into(), None),
        ]));
        assert_eq!(marks.get(Path::new("a/file")).color, TabColor::Green);
        assert_eq!(marks.get(Path::new("b/file")).color, TabColor::Blue);
        assert!(marks.all_pinned(&["b/file".into()]));
        assert_eq!(marks.pins.manual.len(), 1);
        assert_eq!(marks.saved().len(), 2);
    }
}
