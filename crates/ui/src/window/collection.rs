//! 文件保留路径引用, 主动粘贴的文字和图片仅存于当前窗口内存
mod clipboard;
#[cfg(feature = "perf-probe")]
mod probe;
use super::*;
pub(crate) use clipboard::StationDrag;
use gpui::{Bounds, Point};
#[cfg(feature = "perf-probe")]
pub(super) use probe::station_probe;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
};
use xfm_platform::{FileId, FileStamp, ObjectKind};
mod pictures;
#[cfg(test)]
mod tests;
mod view;

const LIMIT: usize = 10000;
type Target = Rc<Cell<Option<Bounds<Pixels>>>>;

#[derive(Default)]
pub(crate) struct Collection {
    items: Vec<Item>,
    focus: Option<FocusHandle>,
    selected: HashSet<PathBuf>,
    selection_summary: String,
    anchor: Option<usize>,
    serial: u64,
    scroll: gpui::UniformListScrollHandle,
    grid_columns: Cell<usize>,
    zoom: crate::display::ZoomWheel,
    checking: bool,
    copying: bool,
    done: usize,
    batch: CopySummary,
    pub(crate) panel: Target,
    pub(crate) button: Target,
    note: String,
}

// 同一窗口一次只有一批驿站复制. 重试只提交剩余来源, 已完成的数量仍属于原批次
#[derive(Default)]
struct CopySummary {
    files: usize,
    clips: usize,
    copied: usize,
    skipped: usize,
}

impl CopySummary {
    fn message(&self) -> String {
        let mut parts = Vec::new();
        if self.clips > 0 {
            parts.push(xfm_core::i18n::render(
                "已保存 {} 项剪贴板内容",
                &[format!("{}", self.clips)],
            ));
        }
        if self.copied > 0 {
            parts.push(if self.clips == 0 {
                xfm_core::i18n::render(
                    xfm_core::tr("本次已复制 {} 项"),
                    &[format!("{}", self.copied)],
                )
            } else {
                xfm_core::i18n::render("已复制 {} 项文件", &[format!("{}", self.copied)])
            });
        }
        if self.skipped > 0 {
            parts.push(xfm_core::i18n::render(
                "{} 项有跳过",
                &[format!("{}", self.skipped)],
            ));
        }
        let remaining = self.files.saturating_sub(self.copied + self.skipped);
        if remaining > 0 {
            parts.push(xfm_core::i18n::render(
                "{remaining} 项文件未复制",
                &[format!("{}", remaining)],
            ));
        }
        parts.join(", ")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Pending,
    Ready,
    Missing,
    Changed,
    Unsupported,
    Same,
    Nested,
    Done,
    Skipped,
    Failed,
}

struct Item {
    path: PathBuf,
    stamp: Option<FileStamp>,
    state: State,
    duplicate: bool,
    from_clipboard: bool,
    clip: Option<clipboard::Clip>,
}

impl Item {
    fn bytes(&self) -> Option<u64> {
        if let Some(clip) = &self.clip {
            return Some(clip.data.len() as u64);
        }
        if matches!(self.state, State::Missing | State::Changed) {
            return None;
        }
        self.stamp
            .filter(|s| s.kind == ObjectKind::File)
            .map(|s| s.bytes)
    }

    fn preview(&self) -> Option<(xfm_core::Entry, crate::preview::StationSource)> {
        use crate::preview::StationSource;
        use xfm_core::Kind;
        let (kind, source) = if let Some(clip) = &self.clip {
            (Kind::File, StationSource::Clipboard(clip.data.clone()))
        } else {
            let stamp = self.stamp?;
            if matches!(self.state, State::Changed | State::Missing) {
                return None;
            }
            let kind = match stamp.kind {
                ObjectKind::File => Kind::File,
                ObjectKind::Directory => Kind::Directory,
                _ => return None,
            };
            (kind, StationSource::Path(stamp.id))
        };
        Some((
            xfm_core::Entry {
                path: self.path.clone(),
                name: self.path.file_name()?.to_owned(),
                extension: self.path.extension().map(ToOwned::to_owned),
                kind,
                symlink: false,
                hidden: false,
                size: self.bytes(),
                modified: self.stamp.and_then(|s| s.modified),
                details: Default::default(),
            },
            source,
        ))
    }

    fn inspect(&mut self, stamp: Option<FileStamp>, dest: Option<&Path>) {
        let Some(stamp) = stamp else {
            self.state = State::Missing;
            return;
        };
        if self
            .stamp
            .is_some_and(|old| old.id != stamp.id || old.kind != stamp.kind)
        {
            self.state = State::Changed;
            return;
        }
        self.stamp = Some(stamp);
        self.state = if stamp.kind == ObjectKind::Unsupported {
            State::Unsupported
        } else if dest.is_some_and(|d| self.path.parent() == Some(d) || d.starts_with(&self.path)) {
            State::Same
        } else if dest.is_none() && matches!(self.state, State::Skipped | State::Failed) {
            self.state
        } else {
            State::Ready
        };
    }
}

impl Collection {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            focus: Some(focus),
            ..Default::default()
        }
    }
    fn reset_selection(&mut self) {
        self.selected.clear();
        self.selection_summary.clear();
        self.anchor = None;
    }

    pub(crate) fn scroll_handle(&self) -> gpui::ScrollHandle {
        self.scroll.0.borrow().base_handle.clone()
    }

    pub(crate) fn select_marquee(
        &mut self,
        range: impl IntoIterator<Item = usize>,
        additive: bool,
    ) {
        if !additive {
            self.reset_selection();
        }
        let mut indices = range
            .into_iter()
            .take_while(|&i| i < self.items.len())
            .peekable();
        if let Some(&first) = indices.peek() {
            self.anchor = Some(first);
            self.selected
                .extend(indices.map(|i| self.items[i].path.clone()));
        }
        self.note.clear();
        self.update_summary();
    }

    fn update_summary(&mut self) {
        self.selection_summary.clear();
        let count = self.selected.len();
        if count < 2 {
            return;
        }
        let mut unknown = 0;
        let mut bytes = 0_u64;
        for item in self
            .items
            .iter()
            .filter(|i| self.selected.contains(&i.path))
        {
            match item.bytes() {
                Some(n) => bytes = bytes.saturating_add(n),
                None => unknown += 1,
            }
        }
        let size = file_list::format_size(bytes);
        self.selection_summary = if unknown == 0 {
            xfm_core::i18n::render(
                "已选 {count} 项, 共 {size}",
                &[format!("{}", count), size.to_string()],
            )
        } else if unknown == count {
            xfm_core::i18n::render("已选 {count} 项, 大小未知", &[format!("{}", count)])
        } else {
            xfm_core::i18n::render(
                "已选 {count} 项, 已知 {size}, {unknown} 项未知",
                &[
                    format!("{}", count),
                    size.to_string(),
                    format!("{}", unknown),
                ],
            )
        };
    }

    fn select_context(&mut self, path: &Path) -> bool {
        let Some(idx) = self.items.iter().position(|i| i.path == path) else {
            return false;
        };
        if self.selected.contains(path) {
            self.anchor = Some(idx);
        } else {
            self.select(idx, false, false);
        }
        true
    }

    fn remove_selected(&mut self) {
        self.items.retain(|i| !self.selected.contains(&i.path));
        self.reset_selection();
        self.summarize(!cfg!(windows));
        self.note.clear();
    }

    pub(crate) fn selected_preview(
        &self,
    ) -> Option<(xfm_core::Entry, crate::preview::StationSource)> {
        self.anchor
            .and_then(|idx| self.items.get(idx))
            .filter(|i| self.selected.contains(&i.path))
            .or_else(|| self.items.iter().find(|i| self.selected.contains(&i.path)))?
            .preview()
    }

    #[cfg(test)]
    pub(crate) fn step_preview(
        &mut self,
        path: &Path,
        next: bool,
    ) -> Option<(xfm_core::Entry, crate::preview::StationSource)> {
        self.step_preview_matching(path, next, false)
    }

    pub(crate) fn step_preview_matching(
        &mut self,
        path: &Path,
        next: bool,
        images: bool,
    ) -> Option<(xfm_core::Entry, crate::preview::StationSource)> {
        let current = self.items.iter().position(|i| i.path == path)?;
        let mut idx = current;
        loop {
            idx = if next {
                idx.checked_add(1)?
            } else {
                idx.checked_sub(1)?
            };
            if let Some(preview) = self.items.get(idx)?.preview()
                && (!images || xfm_preview::is_image(&preview.0))
            {
                self.select(idx, false, false);
                self.scroll.scroll_to_item(
                    idx / self.grid_columns.get().max(1),
                    gpui::ScrollStrategy::Center,
                );
                return Some(preview);
            }
        }
    }
    fn add(&mut self, mut paths: Vec<PathBuf>) -> usize {
        paths.sort_unstable();
        paths.dedup();
        let existing: HashSet<_> = self.items.iter().map(|i| i.path.as_path()).collect();
        paths.retain(|p| {
            p.is_absolute() && p.file_name().is_some() && !existing.contains(p.as_path())
        });
        let count = paths.len().min(LIMIT - self.items.len());
        self.items
            .extend(paths.into_iter().take(count).map(|path| Item {
                path,
                stamp: None,
                state: State::Pending,
                duplicate: false,
                from_clipboard: false,
                clip: None,
            }));
        count
    }

    // 只提醒同名. 是否冲突最终由队列在目标文件系统中核对
    fn summarize(&mut self, sensitive: bool) {
        self.update_summary();
        if self.items.is_empty() {
            self.reset_selection();
            self.scroll = Default::default();
        }
        let mut names = HashMap::new();
        self.done = 0;
        for idx in 0..self.items.len() {
            let i = &mut self.items[idx];
            i.duplicate = false;
            if i.state == State::Done {
                self.done += 1;
                continue;
            }
            if let Some(name) = i.path.file_name() {
                let key = if sensitive {
                    name.to_owned()
                } else {
                    name.to_string_lossy().to_lowercase().into()
                };
                if let Some(other) = names.insert(key, idx) {
                    i.duplicate = true;
                    self.items[other].duplicate = true;
                }
            }
        }
    }

    fn plan(&mut self, selected: &HashSet<PathBuf>) -> (Vec<PathBuf>, Vec<FileId>) {
        let dirs: HashSet<_> = self
            .items
            .iter()
            .filter(|i| {
                selected.contains(&i.path)
                    && i.state == State::Ready
                    && i.stamp.is_some_and(|s| s.kind == ObjectKind::Directory)
            })
            .map(|i| i.path.clone())
            .collect();
        self.items
            .iter_mut()
            .filter_map(|i| {
                if i.state != State::Ready || !selected.contains(&i.path) {
                    return None;
                }
                if i.path.ancestors().skip(1).any(|p| dirs.contains(p)) {
                    i.state = State::Nested;
                    return None;
                }
                Some((i.path.clone(), i.stamp?.id))
            })
            .unzip()
    }

    pub(crate) fn finish(
        &mut self,
        paths: &[PathBuf],
        completed: usize,
        skipped: &[usize],
        failed: bool,
    ) {
        let indices: HashMap<_, _> = paths.iter().enumerate().map(|(idx, p)| (p, idx)).collect();
        let skipped: HashSet<_> = skipped.iter().copied().collect();
        for i in &mut self.items {
            if let Some(&idx) = indices.get(&i.path) {
                i.state = if idx < completed {
                    if skipped.contains(&idx) {
                        self.batch.skipped += 1;
                        State::Skipped
                    } else {
                        self.batch.copied += 1;
                        State::Done
                    }
                } else if failed {
                    State::Failed
                } else {
                    State::Ready
                };
            }
        }
        self.summarize(!cfg!(windows));
        self.note = self.batch.message();
    }

    pub(crate) fn copy_stopped(&mut self, reason: &str) {
        self.note = format!("{} | {reason}", self.batch.message());
    }
}

impl Workspace {
    pub(crate) fn station_tab(&self) -> Option<PaneId> {
        if self.desktop.view.hide_collection || self.tools.maximized {
            return None;
        }
        [self.active, self.active.other()].into_iter().find(|&id| {
            (id == self.active || self.dual_visible())
                && xfm_core::is_station(self.pane(id).tab().path())
        })
    }
    pub(crate) fn open_station_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.view.hide_collection || self.privacy.active() {
            return;
        }
        for id in [self.active, self.active.other()] {
            if id != self.active && !self.dual_visible() {
                continue;
            }
            if let Some(index) = self
                .pane(id)
                .tabs
                .iter()
                .position(|t| xfm_core::is_station(t.path()))
            {
                self.switch_tab(id, index, w, cx);
                self.focus_station(w);
                return;
            }
        }
        self.new_tab_at(self.active, xfm_core::STATION.into(), w, cx);
    }

    pub(crate) fn over_collection(&self, point: Point<Pixels>) -> bool {
        if self.desktop.view.hide_collection {
            return false;
        }
        self.collection
            .button
            .get()
            .is_some_and(|b| b.contains(&point))
            || ((self.station_tab().is_some()
                || self.collection_in_sidebar()
                || (self.tools.collection() && self.tools.visible))
                && self
                    .collection
                    .panel
                    .get()
                    .is_some_and(|b| b.contains(&point)))
    }

    pub(crate) fn collection_busy(&self) -> bool {
        self.collection.copying || self.operations.collecting()
    }

    pub(super) fn station_pending(&self) -> bool {
        self.collection.checking || self.collection_busy()
    }

    pub(in crate::window) fn collect_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pane(self.file_target()).tab();
        if tab.selection_count() == 0 || tab.navigation.pending().is_some() {
            return;
        }
        let paths = tab.selection.paths().map(Path::to_owned).collect();
        self.collect_paths(paths, w, cx);
    }

    pub(crate) fn collect_paths(
        &mut self,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.view.hide_collection || paths.is_empty() {
            return;
        }
        if self.collection_busy() {
            self.shell_menu_feedback(xfm_core::tr("请等待文件驿站复制结束"), cx);
            return;
        }
        let total = paths.len();
        let empty = self.collection.items.is_empty();
        let added = self.collection.add(paths);
        if empty && added > 0 && !self.desktop.view.station_expanded() {
            self.desktop.view.set_station_expanded(true);
            self.remember(w);
        }
        self.collection.note = if added < total && self.collection.items.len() == LIMIT {
            xfm_core::i18n::render(
                "新增 {added} 项, 文件驿站已达 {LIMIT} 项上限",
                &[format!("{}", added), format!("{}", LIMIT)],
            )
        } else if added == 0 {
            xfm_core::tr("未新增, 请检查路径或重复项").into()
        } else {
            xfm_core::i18n::render("已加入 {added} 项", &[format!("{}", added)])
        };
        if self.collection.items.len() == LIMIT && added < total {
            self.shell_menu_feedback(&self.collection.note.clone(), cx);
        }
        if !self.collection.checking && added > 0 {
            self.check_collection(None, true, w, cx);
        }
        cx.notify();
    }

    pub(super) fn check_collection(
        &mut self,
        dest: Option<PathBuf>,
        new_only: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.collection.checking || self.collection_busy() {
            return;
        }
        let selected = self.collection.selected.clone();
        let paths: Vec<_> = self
            .collection
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                i.clip.is_none()
                    && if dest.is_some() {
                        selected.contains(&i.path)
                    } else {
                        i.state != State::Done && (!new_only || i.state == State::Pending)
                    }
            })
            .map(|(idx, i)| (idx, i.path.clone()))
            .collect();
        if paths.is_empty() {
            return;
        }
        self.collection.checking = true;
        self.collection.copying = dest.is_some();
        let platform = self.browser.platform.clone();
        let task = cx.background_spawn(async move {
            let ops = platform.file_ops();
            let sensitive = dest
                .as_ref()
                .zip(ops)
                .map_or(!cfg!(windows), |(p, ops)| ops.case_sensitive_names(p));
            let checked = paths
                .into_iter()
                .map(|(idx, path)| {
                    (
                        idx,
                        ops.and_then(|ops| ops.inspect(&path).ok()).map(|f| f.stamp),
                    )
                })
                .collect::<Vec<_>>();
            (checked, sensitive, dest)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (checked, sensitive, dest) = task.await;
            let _ = weak.update_in(cx, move |this, w, cx| {
                let c = &mut this.collection;
                c.checking = false;
                c.copying = false;
                let requested = checked.len();
                for (idx, stamp) in checked {
                    c.items[idx].inspect(stamp, dest.as_deref());
                }
                c.summarize(sensitive);
                if let Some(parent) = dest {
                    let (paths, ids) = c.plan(&selected);
                    if c.items
                        .iter()
                        .any(|i| selected.contains(&i.path) && i.state == State::Nested)
                    {
                        c.copy_stopped(xfm_core::tr("请先移除目录和内部项目的重叠项"));
                    } else if paths.is_empty() {
                        c.copy_stopped(xfm_core::tr("请检查来源和目标"));
                    } else if !this.operations.can_transfer() {
                        c.copy_stopped(xfm_core::tr("队列暂时不可用, 请稍后重试"));
                    } else {
                        c.note = xfm_core::i18n::render(
                            "复制 {} 项到 {}",
                            &[format!("{}", paths.len()), format!("{}", parent.display())],
                        );
                        let excluded = requested.saturating_sub(paths.len());
                        this.enqueue_collection(paths, parent, ids, excluded, w, cx);
                    }
                } else if c.items.iter().any(|i| i.state == State::Pending) {
                    this.check_collection(None, true, w, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn station_docked_in_sidebar(&self) -> bool {
        !self.desktop.view.hide_collection
            && self.sidebar_visible
            && !self.desktop.view.collection_in_tools
    }

    pub(crate) fn collection_in_sidebar(&self) -> bool {
        self.station_tab().is_none()
            && self.station_docked_in_sidebar()
            && self.desktop.view.station_visible()
    }

    // 重新显示侧边栏后收起临时工具面板, 不影响搜索结果或终端
    pub(crate) fn restore_collection_placement(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.view.hide_collection {
            self.collection.panel.set(None);
            self.collection.button.set(None);
            if self
                .collection
                .focus
                .as_ref()
                .is_some_and(|f| f.is_focused(w))
            {
                self.pane(self.active).list_focus.focus(w);
            }
        }
        if self.desktop.view.hide_collection || self.station_docked_in_sidebar() {
            let active = self.tools.visible && self.tools.collection();
            if active && self.station_docked_in_sidebar() {
                self.desktop.view.set_station_visible(true);
            }
            self.tools.forget(tools::ToolPage::Collection);
            if active {
                self.focus_after_close(self.tools.side(tools::ToolPage::Collection), w, cx);
            }
        }
    }

    // 显式移回时同时显示侧边栏, 仅调整偏好时仍保留用户的隐藏设置
    pub(in crate::window) fn return_collection_to_sidebar(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar_visible {
            self.sidebar_visible = true;
            self.refresh_space(cx);
        }
        self.place_collection(false, w, cx);
        self.focus_station(w);
    }

    pub(crate) fn place_collection(&mut self, tools: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.desktop.view.collection_in_tools = tools;
        if !tools {
            self.desktop.view.set_station_visible(true);
        }
        self.restore_collection_placement(w, cx);
        if tools && !(self.tools.visible && self.tools.collection()) {
            self.toggle_collection(w, cx);
        }
        self.remember(w);
        cx.notify();
    }

    fn toggle_station_fold(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let expand = !self.desktop.view.station_expanded();
        self.desktop.view.set_station_expanded(expand);
        self.station_layout_changed(w, cx);
    }

    fn station_layout_changed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember(w);
        if self.collection_in_sidebar() && self.desktop.view.station_expanded() {
            self.focus_station(w);
            self.check_collection(None, false, w, cx);
        } else {
            if !self.collection_in_sidebar() {
                self.collection.panel.set(None);
            }
            self.pane(self.active).list_focus.focus(w);
        }
        cx.notify();
    }

    pub(super) fn toggle_collection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.view.hide_collection {
            return;
        }
        if self.station_docked_in_sidebar() {
            let show = !self.desktop.view.station_visible();
            self.desktop.view.set_station_visible(show);
            self.station_layout_changed(w, cx);
            return;
        }
        if self.tools.visible && self.tools.collection() {
            self.close_tool_tab(tools::ToolPage::Collection, w, cx);
            return;
        }
        self.cancel_inline_rename(cx);
        self.tools.show(tools::ToolPage::Collection);
        self.tools.maximized = false;
        self.focus_station(w);
        self.check_collection(None, false, w, cx);
        cx.notify();
    }
}
