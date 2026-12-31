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
mod sidebar;
pub(crate) mod tags;
pub(crate) use sidebar::TagDrag;

pub(crate) const COLORS: [(TabColor, &str); 7] = [
    (TabColor::Blue, "蓝色"),
    (TabColor::Purple, "紫色"),
    (TabColor::Teal, "青色"),
    (TabColor::Green, "绿色"),
    (TabColor::Orange, "橙色"),
    (TabColor::Red, "红色"),
    (TabColor::Pink, "粉色"),
];

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    pub tags: Arc<[String]>,
    pub pinned: bool,
    pub color: TabColor,
}
#[derive(Default, Clone)]
pub(crate) struct Priority {
    manual: HashSet<PathBuf>,
    tags: std::collections::HashMap<PathBuf, String>,
}
type TagBounds = std::rc::Rc<std::cell::RefCell<Vec<(gpui::Bounds<gpui::Pixels>, String)>>>;
#[derive(Default)]
pub(crate) struct Marks {
    pub recent: Arc<Vec<xfm_core::FileUse>>,
    items: BTreeMap<PathBuf, Mark>,
    color_revision: u64,
    counts: BTreeMap<String, (String, usize)>,
    // 按直接父目录统计带标签的项目, 绘制表头时不扫描文件列表
    tagged_folders: BTreeMap<PathBuf, usize>,
    pending: Option<gpui::Task<()>>,
    pub(crate) brush: Option<String>,
    pub(crate) hover: Option<String>,
    pub(crate) targets: TagBounds,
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
    }
    #[cfg(test)]
    pub fn opened(&mut self, path: PathBuf) {
        self.opened_with_size(path, None)
    }
    pub fn opened_with_size(&mut self, path: PathBuf, size: Option<u64>) {
        if !path.is_absolute() {
            return;
        }
        let entries = Arc::make_mut(&mut self.recent);
        let opens = entries
            .iter()
            .position(|f| f.path == path)
            .map_or(1, |i| entries.remove(i).opens.saturating_add(1));
        entries.insert(
            0,
            xfm_core::FileUse {
                path,
                opens,
                size,
                last_opened: Some(std::time::SystemTime::now()),
            },
        );
        entries.truncate(256);
    }
    pub fn from_saved(saved: Vec<FileMark>) -> Self {
        let mut marks = Self::default();
        for entry in saved {
            marks.set(
                entry.path,
                Mark {
                    pinned: entry.pinned,
                    color: entry.color,
                    tags: entry.tags.into(),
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
                tags: m.tags.to_vec(),
            })
            .collect()
    }
    pub fn get(&self, path: &Path) -> Mark {
        self.items.get(path).cloned().unwrap_or_default()
    }
    pub fn has_tags(&self) -> bool {
        !self.counts.is_empty()
    }
    pub(crate) fn has_tags_in(&self, path: &Path) -> bool {
        self.tagged_folders.contains_key(path)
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
        let old = self.items.get(&path).map_or(&[][..], |m| m.tags.as_ref());
        if old != mark.tags.as_ref() {
            if old.is_empty() != mark.tags.is_empty()
                && let Some(parent) = path.parent()
            {
                if old.is_empty() {
                    *self.tagged_folders.entry(parent.to_owned()).or_default() += 1;
                } else if let Some(n) = self.tagged_folders.get_mut(parent) {
                    *n -= 1;
                    if *n == 0 {
                        self.tagged_folders.remove(parent);
                    }
                }
            }
            for name in old {
                let key = name.to_lowercase();
                if let Some((_, count)) = self.counts.get_mut(&key) {
                    *count -= 1;
                    if *count == 0 {
                        self.counts.remove(&key);
                    }
                }
            }
            for name in mark.tags.iter() {
                self.counts
                    .entry(name.to_lowercase())
                    .or_insert_with(|| (name.clone(), 0))
                    .1 += 1;
            }
            let keys = &mut Arc::make_mut(&mut self.pins).tags;
            if mark.tags.is_empty() {
                keys.remove(&path);
            } else {
                keys.insert(path.clone(), mark.tags.join(", ").to_lowercase());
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
        self.color_revision = self.color_revision.wrapping_add(1);
        if !self.recent.is_empty() {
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
        }
        // 同时计算所有映射后再写入, 避免批量交换文件名时覆盖另一项的标记
        let updates: Vec<_> = self
            .items
            .iter()
            .filter_map(|(path, mark)| {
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
                Some((path.clone(), next, mark.clone()))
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
        if self.sort.key == xfm_core::SortKey::Tags {
            let entries = &self.directory.entries;
            let key = |i: usize| priority.tags.get(&entries[i].path);
            let bucket = |i: usize| self.sort.extra.group_rank(&entries[i]);
            Arc::make_mut(&mut self.order).sort_by(|&a, &b| {
                bucket(a)
                    .cmp(&bucket(b))
                    .then_with(|| {
                        priority
                            .manual
                            .contains(&entries[b].path)
                            .cmp(&priority.manual.contains(&entries[a].path))
                    })
                    .then_with(|| self.sort.extra.folders.compare(&entries[a], &entries[b]))
                    .then_with(|| key(a).is_none().cmp(&key(b).is_none()))
                    .then_with(|| {
                        if self.sort.descending {
                            key(b).cmp(&key(a))
                        } else {
                            key(a).cmp(&key(b))
                        }
                    })
            });
            return self;
        }
        if priority.manual.is_empty() {
            return self;
        }
        let entries = &self.directory.entries;
        // 只为命中的文件保存行号. 分组仍是最外层, 先在各组置顶, 再调整非置顶文件的顺序.
        let hits: Vec<_> = self
            .normal_order
            .iter()
            .enumerate()
            .filter_map(|(row, &i)| priority.manual.contains(&entries[i].path).then_some(row))
            .collect();
        if hits.is_empty() {
            return self;
        }
        let bucket = |i: usize| self.sort.extra.group_rank(&entries[i]);
        let normal = &self.normal_order;
        let order = Arc::make_mut(&mut self.order);
        for group in hits.chunk_by(|&a, &b| bucket(normal[a]) == bucket(normal[b])) {
            let first = group[0];
            let key = bucket(normal[first]);
            let start = if key.is_some() {
                normal[..first].partition_point(|&i| bucket(i) < key)
            } else {
                0
            };
            let end = group[group.len() - 1] + 1;
            let mut dest = order[start..end].iter_mut();
            for (&row, slot) in group.iter().zip(&mut dest) {
                *slot = normal[row]
            }
            for (slot, i) in dest.zip(
                normal[start..end]
                    .iter()
                    .copied()
                    .filter(|&i| !priority.manual.contains(&entries[i].path)),
            ) {
                *slot = i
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
            self.marks.set(
                path.clone(),
                Mark {
                    pinned,
                    ..self.marks.get(path)
                },
            );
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

    fn apply_color(
        &mut self,
        paths: &[PathBuf],
        value: TabColor,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut undo = Vec::new();
        for path in paths {
            let mut mark = self.marks.get(path);
            if mark.color == value {
                continue;
            }
            undo.push((path.clone(), mark.color));
            mark.color = value;
            self.marks.set(path.clone(), mark);
        }
        if undo.is_empty() {
            return;
        }
        self.marks.color_revision = self.marks.color_revision.wrapping_add(1);
        let revision = self.marks.color_revision;
        self.remember(w);
        cx.notify();
        let owner = cx.weak_entity();
        w.push_notification(
            gpui_component::notification::Notification::info(xfm_core::tr(
                "名称颜色已更改, 点击撤销",
            ))
            .id::<Marks>()
            .on_click(move |_, w, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if this.marks.color_revision != revision || this.privacy.active() {
                        return;
                    }
                    for (path, color) in &undo {
                        let mut mark = this.marks.get(path);
                        if mark.color == value {
                            mark.color = *color;
                            this.marks.set(path.clone(), mark);
                        }
                    }
                    this.marks.color_revision = revision.wrapping_add(1);
                    this.remember(w);
                    cx.notify();
                });
            }),
            cx,
        );
    }

    pub(crate) fn file_color(&self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        use std::{cell::Cell, rc::Rc};
        use xfm_core::{TabLayout, tr};
        let Some(first) = paths.first() else { return };
        let color = self.marks.get(first).color;
        let selected = paths
            .iter()
            .all(|path| self.marks.get(path).color == color)
            .then_some(color);
        let title = if paths.len() == 1 {
            first
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| crate::tab::path_title(first))
        } else {
            xfm_core::i18n::render("已选 {} 项", &[paths.len().to_string()])
        };
        let paths = Rc::new(paths);
        let p = self.palette;
        let owner = cx.weak_entity();
        let mode = self.desktop.view.tab_layout();
        let direct = mode == TabLayout::Line;
        let drag = DialogDrag::layout("mark", "mark-side", mode, cx);
        let mut colors = COLORS.to_vec();
        colors.push((TabColor::Default, "默认"));
        let picked = Rc::new(Cell::new(
            colors.iter().position(|(v, _)| Some(*v) == selected),
        ));
        let hover = Rc::new(Cell::new(None::<usize>));
        let focus = cx.focus_handle();
        let keys = focus.clone();
        let revision = self.marks.color_revision;
        w.open_dialog(cx, move |d, w, _| {
            let width = if mode == TabLayout::Levels {
                370.
            } else {
                408.
            };
            let count = if mode == TabLayout::Tree || w.viewport_size().width < px(390.) {
                2
            } else {
                4
            };
            let height = if mode == TabLayout::Levels { 58. } else { 34. };
            let paint = |value| {
                if value == TabColor::Default {
                    p.text
                } else {
                    p.tab_color(value)
                }
            };
            let current = picked.get();
            let preview = hover.get().or(current);
            let sample = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .bg(p.chrome)
                .border_1()
                .border_color(p.border)
                .rounded(theme::RADIUS)
                .px(px(10.))
                .py(px(8.))
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(preview.map_or(tr("多种颜色"), |i| tr(colors[i].1))),
                )
                .child(
                    div()
                        .text_color(preview.map_or(p.text, |i| paint(colors[i].0)))
                        .child(title.clone()),
                );
            let mut grid = div()
                .id("color-grid")
                .track_focus(&keys)
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(sample);
            for (r, row) in colors.chunks(count).enumerate() {
                let mut line = div().flex().w_full().gap(px(6.));
                for (j, &(value, label)) in row.iter().enumerate() {
                    let i = r * count + j;
                    let checked = current == Some(i);
                    let pick = picked.clone();
                    let over = hover.clone();
                    let tint = paint(value);
                    let view = owner.clone();
                    let targets = paths.clone();
                    line = line.child(
                        div()
                            .id(("mark", i))
                            .flex_1()
                            .min_w_0()
                            .h(px(height))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(mode == TabLayout::Levels, |b| b.flex_col())
                            .gap(px(4.))
                            .cursor_pointer()
                            .text_color(p.text)
                            .rounded(theme::RADIUS)
                            .border_1()
                            .border_color(if checked { p.accent } else { p.border })
                            .bg(if checked {
                                p.selected
                            } else if hover.get() == Some(i) {
                                p.hover
                            } else {
                                p.header
                            })
                            .child(div().size(px(10.)).rounded_full().bg(tint))
                            .child(div().truncate().child(tr(label)))
                            .when(checked, |b| {
                                b.child(icon("check").text_color(p.accent).size(px(12.)))
                            })
                            .on_hover(move |hit, w, _| {
                                if *hit {
                                    over.set(Some(i))
                                } else if over.get() == Some(i) {
                                    over.set(None)
                                }
                                w.refresh()
                            })
                            .on_click(move |_, w, cx| {
                                if direct {
                                    let _ = view.update(cx, |this, cx| {
                                        if this.marks.color_revision == revision {
                                            this.apply_color(&targets, value, w, cx)
                                        }
                                    });
                                    w.close_dialog(cx);
                                } else {
                                    pick.set(Some(i));
                                    w.refresh();
                                }
                            }),
                    );
                }
                grid = grid.child(line);
            }
            let cursor = picked.clone();
            let over = hover.clone();
            let grid = grid.on_key_down(move |e, w, cx| {
                let step = match e.keystroke.key.as_str() {
                    "left" => 7,
                    "right" => 1,
                    "up" => 8 - count,
                    "down" => count,
                    _ => return,
                };
                cursor.set(Some(cursor.get().map_or(0, |i| (i + step) % 8)));
                over.set(None);
                w.refresh();
                cx.stop_propagation();
            });
            let owner = owner.clone();
            let paths = paths.clone();
            let pick = picked.clone();
            let estimate =
                142. + (8 / count) as f32 * (height + 6.) + if direct { 0. } else { 54. };
            let dialog = drag.standard(d, w, tr("设置名称颜色"), width, estimate);
            let dialog = if direct {
                dialog
            } else {
                dialog.confirm().button_props(
                    gpui_component::dialog::DialogButtonProps::default()
                        .ok_text(tr("应用"))
                        .cancel_text(tr("取消")),
                )
            };
            let color = current.map(|i| colors[i].0);
            dialog.child(grid).on_ok(move |_, w, cx| {
                let Some(value) = color else { return false };
                if pick.get() != current {
                    return false;
                }
                let _ = owner.update(cx, |this, cx| {
                    if this.marks.color_revision == revision {
                        this.apply_color(&paths, value, w, cx)
                    }
                });
                true
            })
        });
        w.on_next_frame(move |w, _| focus.focus(w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::{Directory, Entry, Kind, Sort};
    #[test]
    fn recording_alone_never_promotes_executables() {
        let mut marks = Marks::default();
        let path = std::env::temp_dir().join("ZProbe.exe");
        marks.opened(path.clone());
        marks.opened(path.clone());
        assert_eq!(marks.recent[0].opens, 2);
        assert!(marks.pins.manual.is_empty());
    }
    #[test]
    fn recent_is_bounded_and_opt_out_discards_history() {
        let root = std::env::temp_dir();
        let mut m = Marks::default();
        for i in 0..270 {
            m.opened(root.join(i.to_string()));
        }
        m.opened(root.join("200"));
        assert_eq!(m.recent.len(), 256);
        assert_eq!(m.recent[0].opens, 2);
        m.restore_recent(m.recent.clone(), &Default::default());
        assert!(m.recent.is_empty());
    }
    #[test]
    fn ranking_preserves_group_boundaries_and_manual_pins() {
        let entries = ["a.txt", "b.zip", "c.txt", "d.zip", "e.zip"].map(|name| Entry {
            path: name.into(),
            label: Default::default(),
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
            p.manual.insert("e.zip".into());
            let original = base.order.clone();
            let mut expected = original.to_vec();
            let index = expected.iter().position(|&i| i == 4).unwrap();
            expected.remove(index);
            expected.insert(2, 4);
            assert_eq!(&*base.ranked(&p).order, expected.as_slice());
        }
    }
    #[test]
    fn ranking_sparse_pins_in_large_grouped_list() {
        let entries = (0..100_000)
            .map(|i| {
                let name = format!("{i:06}.txt");
                Entry {
                    path: name.into(),
                    label: Default::default(),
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
                .manual
                .insert(format!("{:06}.txt", 99_999 - i).into());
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
                    .eq((99_744..100_000).chain(0..99_744))
            );
        }
        times.sort();
        eprintln!("100k entries, 256 pinned, median {:?}", times[2]);
    }
    #[test]
    fn usage_tracks_tree_moves_swaps_and_deleted_files() {
        let mut m = Marks::default();
        let a = std::env::temp_dir().join("src");
        let b = a.with_file_name("dst");
        let c = a.with_file_name("gone");
        m.opened(c.clone());
        m.opened(a.join("item"));
        m.opened(a.join("item"));
        m.opened(b.join("item"));
        assert_eq!(m.paths().count(), 3);
        m.apply(&BTreeMap::from([
            (a.clone(), Some(b.clone())),
            (b.clone(), Some(a.clone())),
            (c, None),
        ]));
        assert_eq!(m.recent.len(), 2);
        assert_eq!(m.recent[0].path, a.join("item"));
    }
    #[test]
    fn sort_tag_column_and_update_nested_counts_after_a_rename() {
        let mut marks = Marks::default();
        let entries = ["a", "b", "c"].map(|name| Entry {
            path: PathBuf::from("root").join(name),
            label: Default::default(),
            kind: Kind::File,
            hidden: false,
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        });
        let dir = Directory {
            entries: entries.into(),
            skipped: 0,
        };
        for (file, tag) in [("a", "Z"), ("b", "Blue")] {
            marks.set(
                PathBuf::from("root").join(file),
                Mark {
                    tags: vec![tag.to_owned()].into(),
                    ..Default::default()
                },
            );
        }
        marks.hover = Some("blue".to_owned());
        assert_eq!(
            marks.highlight(Path::new("root"), true, &[]),
            Some((false, 1))
        );
        let sort = Sort {
            key: xfm_core::SortKey::Tags,
            ..Default::default()
        };
        let list = Listing::new(dir, sort).ranked(&marks.pins);
        assert_eq!(&*list.order, &[1, 0, 2]);
        marks.apply(&BTreeMap::from([
            ("root".into(), Some("after".into())),
            ("root/b".into(), Some("after/name".into())),
        ]));
        assert_eq!(marks.counts["blue"].1, 1);
        assert_eq!(
            marks.highlight(Path::new("root"), true, &[]),
            Some((false, 0))
        );
        assert_eq!(marks.pins.tags[Path::new("after/name")], "blue");
    }

    #[test]
    fn tag_columns_follow_direct_children_moves_and_last_removal() {
        let mut m = Marks::default();
        let a = Path::new("root");
        let b = Path::new("root/sub");
        let tagged = |names: &[&str]| Mark {
            tags: names.iter().map(|n| n.to_string()).collect(),
            ..Default::default()
        };
        m.set(
            a.join("pinned"),
            Mark {
                pinned: true,
                ..Default::default()
            },
        );
        m.set(b.join("one"), tagged(&["work", "draft"]));
        assert!(!m.has_tags_in(a));
        assert!(m.has_tags_in(b));
        m.set(b.join("one"), tagged(&["work"]));
        m.set(b.join("two"), tagged(&["draft"]));
        m = Marks::from_saved(m.saved());
        m.apply(&BTreeMap::from([(b.join("one"), Some(a.join("moved")))]));
        assert!(m.has_tags_in(a) && m.has_tags_in(b));
        m.apply(&BTreeMap::from([(b.to_owned(), None)]));
        assert!(!m.has_tags_in(b));
        m.set(a.join("moved"), Mark::default());
        assert!(!m.has_tags_in(a));
    }

    #[test]
    fn pinning_preserves_sort_filters_and_restores_exact_order() {
        let entries = ["a", "y", "z", "h"].map(|name| Entry {
            path: PathBuf::from("a").join(name),
            label: Default::default(),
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

        assert_eq!(base.clone().ranked(&priority).order, base.order);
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
                tags: vec!["test".into()].into(),
            },
        );
        marks.set(
            "b/file".into(),
            Mark {
                pinned: false,
                color: TabColor::Green,
                ..Default::default()
            },
        );
        marks.set(
            "c".into(),
            Mark {
                pinned: true,
                color: TabColor::Default,
                ..Default::default()
            },
        );
        marks.apply(&BTreeMap::from([
            ("a".into(), Some("b".into())),
            ("b".into(), Some("a".into())),
            ("c".into(), None),
        ]));
        assert_eq!(marks.get(Path::new("a/file")).color, TabColor::Green);
        assert_eq!(marks.get(Path::new("b/file")).color, TabColor::Blue);
        assert_eq!(
            Marks::from_saved(marks.saved())
                .get(Path::new("b/file"))
                .tags
                .as_ref(),
            ["test"]
        );
        assert!(marks.all_pinned(&["b/file".into()]));
        assert_eq!(marks.pins.manual.len(), 1);
        assert_eq!(marks.saved().len(), 2);
    }
}
