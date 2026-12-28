use super::*;
use crate::{list_input::MarqueeArea, tab::Listing};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Weak},
};
use xfm_core::{Entry, Kind, format_size, tr};

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Count {
    folders: usize,
    files: usize,
    bytes: Option<u64>,
}
impl Count {
    fn empty() -> Self {
        Self {
            bytes: Some(0),
            ..Self::default()
        }
    }
    fn merge(&mut self, other: Count) {
        self.folders += other.folders;
        self.files += other.files;
        self.bytes = self
            .bytes
            .zip(other.bytes)
            .and_then(|(a, b)| a.checked_add(b));
    }
    fn add(&mut self, e: &Entry) {
        if e.kind == Kind::Directory {
            self.folders += 1;
        } else {
            self.files += 1;
            self.bytes = self.bytes.zip(e.size).and_then(|(a, b)| a.checked_add(b));
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Counts {
    selected: Count,
    total: Count,
}
const BLOCK: usize = 256;
struct Block {
    all: Count,
    unselected: Count,
}
struct Snapshot {
    counts: Counts,
    blocks: Vec<Block>,
}
fn count(list: &Listing, selected: &HashSet<PathBuf>) -> Snapshot {
    let mut counts = Counts {
        selected: Count::empty(),
        total: Count::empty(),
    };
    let mut blocks = Vec::with_capacity(list.order.len().div_ceil(BLOCK));
    for chunk in list.order.chunks(BLOCK) {
        let mut block = Block {
            all: Count::empty(),
            unselected: Count::empty(),
        };
        for &index in chunk {
            let entry = list.by_index(index);
            block.all.add(entry);
            if !selected.is_empty() && selected.contains(&entry.path) {
                counts.selected.add(entry);
            } else {
                block.unselected.add(entry);
            }
        }
        counts.total.merge(block.all);
        blocks.push(block);
    }
    Snapshot { counts, blocks }
}

impl Snapshot {
    // 跨屏框选时整段复用统计, 边缘和非连续网格沿用列表的命中判定
    fn preview(&self, list: &Listing, selected: &HashSet<PathBuf>, area: &MarqueeArea) -> Counts {
        let additive = area.additive();
        let mut result = if additive {
            self.counts.selected
        } else {
            Count::empty()
        };
        let range = area.candidates(list.order.len());
        let mut i = range.start;
        while i < range.end {
            if area.full_rows() && i.is_multiple_of(BLOCK) && range.end - i >= BLOCK {
                let block = &self.blocks[i / BLOCK];
                result.merge(if additive {
                    block.unselected
                } else {
                    block.all
                });
                i += BLOCK;
            } else {
                if area.contains(i) {
                    let entry = list.by_index(list.order[i]);
                    if !additive || !selected.contains(&entry.path) {
                        result.add(entry);
                    }
                }
                i += 1;
            }
        }
        Counts {
            selected: result,
            ..self.counts
        }
    }
}

// 弱引用只用于识别列表和选择快照, 切换目录后不持有旧条目
struct Key {
    order: Weak<[usize]>,
    entries: Weak<[Entry]>,
    snapshot: Weak<()>,
    selected: Weak<HashSet<PathBuf>>,
}
impl Key {
    fn new(list: &Listing, selected: &Arc<HashSet<PathBuf>>) -> Self {
        Self {
            order: Arc::downgrade(&list.order),
            entries: Arc::downgrade(&list.directory.entries),
            snapshot: Arc::downgrade(&list.snapshot),
            selected: Arc::downgrade(selected),
        }
    }
    fn same(&self, other: &Self) -> bool {
        self.order.ptr_eq(&other.order)
            && self.entries.ptr_eq(&other.entries)
            && self.snapshot.ptr_eq(&other.snapshot)
            && self.selected.ptr_eq(&other.selected)
    }
}
#[derive(Default)]
pub(super) struct Cache {
    key: Option<Key>,
    owner: Option<(usize, PathBuf)>,
    value: Option<Snapshot>,
    task: Option<gpui::Task<()>>,
}
impl Workspace {
    fn counts(&self, id: PaneId, cx: &mut Context<Self>) -> Option<Counts> {
        let tab = self.pane(id).tab();
        let list = tab.visible()?;
        let selected = tab.visible_selection().snapshot();
        let key = Key::new(list, &selected);
        let mut cache = self.counts[id.index()].borrow_mut();
        if cache.key.as_ref().is_some_and(|old| old.same(&key)) {
            let snapshot = cache.value.as_ref()?;
            if cache.task.is_none()
                && tab.preview.is_none()
                && let Some(drag) = self.marquee.as_ref()
            {
                let scroll = tab.scroll.0.borrow().base_handle.clone();
                if let Some(area) = drag.file_area(id, tab, scroll.bounds(), scroll.offset().y) {
                    return Some(snapshot.preview(list, &selected, &area));
                }
            }
            return Some(snapshot.counts);
        }
        cache.task = None;
        if !cache
            .owner
            .as_ref()
            .is_some_and(|(tid, path)| *tid == tab.id && path == tab.path())
        {
            cache.owner = Some((tab.id, tab.path().to_owned()));
            cache.value = None;
        }
        cache.key = Some(key);
        if list.order.len() <= 4096 {
            cache.value = Some(count(list, &selected));
        } else {
            let list = list.clone();
            let key = Key::new(&list, &selected);
            let job = cx.background_spawn(async move { count(&list, &selected) });
            cache.task = Some(cx.spawn(async move |weak, cx| {
                let result = job.await;
                let _ = weak.update(cx, |this, cx| {
                    let mut cache = this.counts[id.index()].borrow_mut();
                    if cache.key.as_ref().is_some_and(|k| k.same(&key)) {
                        cache.value = Some(result);
                        cache.task = None;
                        cx.notify();
                    }
                });
            }));
        }
        cache.value.as_ref().map(|s| s.counts)
    }
    pub(super) fn selection_count_for_bar(&self, id: PaneId, cx: &mut Context<Self>) -> usize {
        if self.marquee.is_some()
            && let Some(stats) = self.counts(id, cx)
        {
            return stats.selected.files + stats.selected.folders;
        }
        self.pane(id).tab().selection_count()
    }
    pub(super) fn count_bar(
        &self,
        id: PaneId,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let stats = self.counts(id, cx);
        let p = self.palette;
        let pair = |f: fn(Count) -> usize| {
            stats.map_or_else(
                || "...".to_string(),
                |s| format!("{} / {}", f(s.selected), f(s.total)),
            )
        };
        let folders = pair(|s| s.folders);
        let files = pair(|s| s.files);
        let size = |s: Count| s.bytes.map_or_else(|| "-".to_string(), format_size);
        let bytes = stats.map_or_else(
            || "...".to_owned(),
            |s| format!("{} / {}", size(s.selected), size(s.total)),
        );
        let mut tip = format!(
            "{}  {}    {}  {}    {}  {}\n{}",
            tr("文件夹"),
            folders,
            tr("文件"),
            files,
            tr("大小"),
            bytes,
            tr("已选 / 总计, 大小只统计当前列表中的文件")
        );
        if let Some(note) = self.transfer_tip(id) {
            tip.push('\n');
            tip.push_str(note);
        }
        let amount: f32 = if width < 340. { 55. } else { 76. };
        let cell = |symbol: &'static str, text: String| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .w(px(amount.max(24. + text.len() as f32 * 7.)))
                .child(icon(symbol).size(px(14.)))
                .child(text)
        };
        div()
            .id(("pane-stats", id.index()))
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .text_color(p.text)
            .child(cell("folder", folders))
            .child(
                cell("file", files)
                    .border_l_1()
                    .border_color(p.border)
                    .pl_1(),
            )
            .when(width >= 300., |d| {
                d.child(
                    div()
                        .border_l_1()
                        .border_color(p.border)
                        .pl_2()
                        .w(px(148.))
                        .truncate()
                        .child(bytes),
                )
            })
            .tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone())
                    .max_w(px(600.))
                    .build(w, cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(name: &str, kind: Kind, size: Option<u64>) -> Entry {
        Entry {
            path: name.into(),
            name: name.into(),
            extension: None,
            kind,
            hidden: false,
            symlink: false,
            size,
            modified: None,
            details: Default::default(),
        }
    }
    #[test]
    fn marquee_counts_track_highlights_without_mutating_selection() {
        let entries = (0..600)
            .map(|i| {
                entry(
                    &i.to_string(),
                    if i % 5 == 0 {
                        Kind::Directory
                    } else {
                        Kind::File
                    },
                    (i != 361).then_some(2),
                )
            })
            .collect::<Vec<_>>();
        let mut list = Listing::new(
            xfm_core::Directory {
                entries: entries.into(),
                skipped: 0,
            },
            Default::default(),
        );
        list.order = (0..600).rev().collect::<Vec<_>>().into();
        let selected = HashSet::from(["12".into(), "400".into(), "23".into()]);
        let snapshot = count(&list, &selected);
        for additive in [false, true] {
            for area in [
                MarqueeArea::test_range(0..900, 1, 0..=0, additive),
                MarqueeArea::test_range(10..517, 1, 0..=0, additive),
                MarqueeArea::test_range(31..59, 1, 0..=0, additive),
                MarqueeArea::test_range(3..560, 3, 1..=2, additive),
                MarqueeArea::test_range(0..0, 4, 0..=3, additive),
            ] {
                let expected = list
                    .order
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &index)| {
                        let path = &list.by_index(index).path;
                        area.selected(i, selected.contains(path))
                            .then(|| path.clone())
                    })
                    .collect();
                assert_eq!(
                    snapshot.preview(&list, &selected, &area),
                    count(&list, &expected).counts
                );
            }
        }
        assert_eq!(snapshot.counts.selected.files, 2);
        assert_eq!(snapshot.counts.selected.folders, 1);
    }

    #[test]
    fn visible_rows_only_and_folder_sizes_are_not_added() {
        let mut list = Listing::new(
            xfm_core::Directory {
                entries: vec![
                    entry("dir", Kind::Directory, Some(500)),
                    entry("one", Kind::File, Some(10)),
                    entry("two", Kind::File, Some(20)),
                    entry("unknown", Kind::File, None),
                ]
                .into(),
                skipped: 0,
            },
            Default::default(),
        );
        let mut selected = Arc::new(HashSet::from(["one".into(), "dir".into()]));
        let key = Key::new(&list, &selected);
        assert_eq!(count(&list, &selected).counts.total.bytes, None);
        list.order = Arc::from([0, 1, 2]);
        assert!(!key.same(&Key::new(&list, &selected)));
        let result = count(&list, &selected).counts;
        assert_eq!(
            result.total,
            Count {
                folders: 1,
                files: 2,
                bytes: Some(30)
            }
        );
        assert_eq!(
            result.selected,
            Count {
                folders: 1,
                files: 1,
                bytes: Some(10)
            }
        );
        let key = Key::new(&list, &selected);
        Arc::make_mut(&mut selected).clear();
        assert!(!key.same(&Key::new(&list, &selected)));
        assert_eq!(count(&list, &selected).counts.selected, Count::empty());
    }
}
