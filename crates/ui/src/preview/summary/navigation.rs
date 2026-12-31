//! 目录树只存一份. 子目录是其中一个范围, 返回时继续使用原来的滚动句柄.
use super::*;
use crate::preview::{Layout, ZipLeave, preview_title, waterfall::Wall};
use gpui::{KeyDownEvent, UniformListScrollHandle, Window};
mod drop_target;
#[cfg(test)]
mod tests;
pub(crate) use drop_target::FolderTarget;
use std::path::{Path, PathBuf};
use xfm_core::{Kind, tr};

pub(in crate::preview) struct Parent {
    pub(in crate::preview) root: Entry,
    summary: Summary,
    wall: Option<Wall>,
    layout: Layout,
}

#[derive(Default)]
pub(super) struct Navigation {
    scroll: UniformListScrollHandle,
    parents: Vec<(PathBuf, UniformListScrollHandle)>,
    selected: Option<PathBuf>,
    hover: Option<PathBuf>,
    expand: Option<gpui::Task<()>>,
}

fn available(e: &Entry) -> bool {
    !e.symlink && !e.details.attributes().is_some_and(|a| a.link || a.offline)
}

impl Row {
    fn entry(&self) -> Option<&Entry> {
        if let Item::Entry(entry, _) = &self.item {
            Some(entry)
        } else {
            None
        }
    }
}

impl Tree {
    pub(in crate::preview) fn mixed(&self) -> bool {
        self.rows
            .iter()
            .filter_map(Row::entry)
            .any(|e| e.kind == Kind::File && !xfm_preview::album::local_media(&e.path))
    }
    pub(super) fn index(&self, path: &Path) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.entry().is_some_and(|e| e.path == path))
    }
    pub(super) fn shown_index(&self, entry: &Arc<Entry>) -> Option<usize> {
        self.visible()
            .find(|&i| matches!(&self.rows[i].item, Item::Entry(f,_) if Arc::ptr_eq(f,entry)))
    }
    fn index_for_selection(&self) -> Option<usize> {
        let index = self.index(self.nav.as_ref()?.selected.as_ref()?)?;
        let visible = self.visible();
        if visible.contains(&index) {
            Some(index - visible.start)
        } else {
            None
        }
    }
    fn scope(&self) -> Option<&Path> {
        self.nav.as_ref()?.parents.last().map(|p| p.0.as_path())
    }
    pub(super) fn level(&self) -> usize {
        self.nav.as_ref().map_or(0, |n| n.parents.len())
    }
    pub(super) fn scroll(&self) -> Option<UniformListScrollHandle> {
        self.nav.as_ref().map(|n| n.scroll.clone())
    }
    pub(super) fn visible(&self) -> Range<usize> {
        let Some(path) = self.scope() else {
            return 0..self.rows.len();
        };
        let Some(at) = self.index(path) else {
            return 0..0;
        };
        let start = at + 1;
        let count = self.rows[start..]
            .iter()
            .take_while(|r| r.depth > self.rows[at].depth)
            .count();
        start..start + count
    }
    pub(super) fn selected(&self, f: &Entry) -> bool {
        self.nav.as_ref().and_then(|n| n.selected.as_ref()) == Some(&f.path)
    }
    pub(super) fn highlight(&self, f: &Entry) -> bool {
        self.nav.as_ref().and_then(|n| n.hover.as_ref()) == Some(&f.path)
    }
    fn ascend(&mut self, root: bool) {
        let Some(n) = self.nav.as_mut() else { return };
        while let Some((path, scroll)) = n.parents.pop() {
            n.selected = Some(path);
            n.scroll = scroll;
            if !root {
                break;
            }
        }
    }
    fn enter(&mut self, root: &Path, path: &Path) {
        let Some(nav) = self.nav.as_mut() else { return };
        let from = nav.parents.last().map_or(root, |p| p.0.as_path());
        let Ok(rest) = path.strip_prefix(from) else {
            return;
        };
        let mut parent = from.to_owned();
        for part in rest {
            parent.push(part);
            nav.parents
                .push((parent.clone(), std::mem::take(&mut nav.scroll)));
        }
        nav.selected = None;
    }
    fn adjacent(&self, file: &Path, delta: isize) -> Option<&Entry> {
        let i = self.index(file)?;
        let mut iter = self.rows.iter().enumerate().filter_map(|(j, r)| {
            let f = r.entry()?;
            (f.kind == Kind::File
                && available(f)
                && f.path.parent() == file.parent()
                && if delta < 0 { j < i } else { j > i })
            .then_some(f)
        });
        let skip = delta.unsigned_abs().saturating_sub(1);
        if delta < 0 {
            iter.nth_back(skip)
        } else {
            iter.nth(skip)
        }
    }
    // 仅使用已展开的直接祖先, 不把前面另一条分支的目录身份带进来.
    pub(super) fn ancestors(
        &self,
        root: &Path,
        id: FileId,
        index: usize,
    ) -> Vec<(PathBuf, FileId)> {
        let mut chain = vec![(root.to_owned(), id)];
        for r in &self.rows[..index] {
            if let Item::Entry(parent, Some(id)) = &r.item {
                chain.truncate(r.depth + 1);
                chain.push((parent.path.clone(), *id));
            }
        }
        chain.truncate(self.rows[index].depth + 1);
        chain
    }
}

impl Preview {
    pub(in crate::preview) fn inside_folder(&self) -> bool {
        self.opened_folder.is_some() || self.folders.scope().is_some()
    }

    pub(super) fn open_row(&mut self, shown: &Arc<Entry>, w: &mut Window, cx: &mut Context<Self>) {
        let path = &shown.path;
        let Some(i) = self.folders.shown_index(shown) else {
            return;
        };
        let Some(entry) = self.folders.rows[i].entry().filter(|e| available(e)) else {
            return;
        };
        self.focus.focus(w);
        if entry.kind == Kind::Directory {
            if !self.folders.expanded(i) {
                self.toggle_folder(i, cx)
            }
            if self.folders.expanded(i) && self.folders.rows[i].depth < 12 {
                self.folders.enter(&self.entry.path, path);
                cx.notify();
            }
        } else if entry.kind == Kind::File {
            let entry = entry.clone();
            if let Some(parent) = path.parent() {
                self.folders.enter(&self.entry.path, parent);
            }
            self.read_child(entry, w, cx);
        }
    }

    fn read_child(&mut self, entry: Entry, w: &mut Window, cx: &mut Context<Self>) {
        if self.opened_folder.is_none() {
            let Some(summary @ Summary::Folder { .. }) = self.summary.take() else {
                return;
            };
            if let Some(wall) = &mut self.wall {
                wall.pause_tree(w)
            }
            self.opened_folder = Some(Box::new(Parent {
                root: self.entry.clone(),
                summary,
                wall: self.wall.take(),
                layout: self.layout,
            }));
        }
        if let Some(n) = self.folders.nav.as_mut() {
            n.selected = Some(entry.path.clone());
        }
        self.entry = entry;
        self.layout = Layout::for_file(&self.entry, &self.origin);
        self.resume = Default::default();
        self.icon_size = 0;
        self.network.manual = false;
        self.focus.focus(w);
        self.load(false, w, cx);
        cx.notify();
    }

    pub(in crate::preview) fn folder_step(
        &mut self,
        delta: isize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opened_folder.is_none()
            || delta == 0
            || self.guard_leave(ZipLeave::Browse(delta, false), w, cx)
        {
            return;
        }
        if let Some(next) = self.folders.adjacent(&self.entry.path, delta) {
            self.read_child(next.clone(), w, cx);
        }
    }

    pub(in crate::preview) fn folder_back(
        &mut self,
        root: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.guard_leave(ZipLeave::FolderBack(root), w, cx) {
            return;
        }
        let file = self.opened_folder.take();
        let from_file = file.is_some();
        if let Some(parent) = file {
            self.reset_content(w);
            self.resume = Default::default();
            self.icon_size = 0;
            self.network.manual = false;
            self.entry = parent.root;
            self.layout = parent.layout;
            self.summary = Some(parent.summary);
            self.wall = parent.wall;
            self.reason = "";
            if self.pane.is_none() {
                w.set_window_title(&preview_title(&self.entry))
            }
        }
        if !from_file || root {
            self.folders.ascend(root)
        } else if let Some(index) = self.folders.index_for_selection()
            && let Some(scroll) = self.folders.scroll()
        {
            let base = scroll.0.borrow().base_handle.clone();
            let y = theme::ROW * (index as f32) + base.offset().y;
            if y < px(0.) || y + theme::ROW > base.bounds().size.height {
                scroll.scroll_to_item(index, gpui::ScrollStrategy::Center);
            }
        }
        self.focus.focus(w);
        cx.notify();
    }

    pub(in crate::preview) fn folder_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.inside_folder() || self.dock_confirm {
            return false;
        }
        let k = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if m == Default::default() && matches!(k, "escape" | "space" | "backspace") {
            if !e.is_held {
                self.folder_back(k == "escape", w, cx)
            }
        } else if self.opened_folder.is_some()
            && matches!(k, "left" | "right")
            && !m.platform
            && !m.shift
            && !m.control
            && (m.alt || (self.table.is_none() && self.pdf.is_none() && self.reader.is_none()))
        {
            self.folder_step(if k == "left" { -1 } else { 1 }, w, cx);
        } else {
            return false;
        }
        cx.stop_propagation();
        true
    }

    pub(in crate::preview) fn folder_bar(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        if !self.inside_folder() {
            return None;
        }
        let name = if self.opened_folder.is_some() {
            Some(self.entry.name())
        } else {
            self.folders.scope().and_then(Path::file_name)
        }?;
        let parent = if self.opened_folder.is_some() {
            self.entry.path.parent()
        } else {
            self.folders.scope()?.parent()
        };
        let btn = |id: &'static str, glyph: &'static str, tip: &'static str| {
            div()
                .id(id)
                .flex_none()
                .cursor_pointer()
                .p(px(4.))
                .rounded(theme::RADIUS)
                .hover(|d| d.bg(p.hover))
                .text_color(p.accent)
                .child(icon(glyph).size(px(15.)))
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tr(tip)).build(w, cx))
        };
        Some(
            div()
                .flex()
                .items_center()
                .flex_none()
                .h(theme::ROW)
                .px(theme::GAP)
                .gap(theme::GAP)
                .bg(p.chrome)
                .border_b_1()
                .border_color(p.line)
                .overflow_hidden()
                .child(
                    btn("tree-back", "back", "返回上级 (空格)")
                        .on_click(cx.listener(|v, _, w, cx| v.folder_back(false, w, cx))),
                )
                .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} / {}",
                        parent
                            .and_then(Path::file_name)
                            .unwrap_or_default()
                            .to_string_lossy(),
                        name.to_string_lossy()
                    )))
                .when(self.opened_folder.is_some(), |d| {
                    d.child(
                        btn("tree-prev", "back", "上一项")
                            .on_click(cx.listener(|v, _, w, cx| v.folder_step(-1, w, cx))),
                    )
                    .child(
                        btn("tree-next", "forward", "下一项")
                            .on_click(cx.listener(|v, _, w, cx| v.folder_step(1, w, cx))),
                    )
                }),
        )
    }
}
