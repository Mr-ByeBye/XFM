use super::access::Action;
use super::*;
use gpui::ScrollStrategy;
use std::ffi::OsStr;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Column {
    #[default]
    Name,
    Size,
    Modified,
    Permissions,
}
#[derive(Default, Clone, Copy)]
pub(super) struct Mode {
    pub by: Column,
    pub reverse: bool,
}
impl Mode {
    pub(super) fn sort(self, rows: &mut [Object]) {
        rows.sort_unstable_by(|a, b| {
            let names = || {
                xfm_core::compare_names_naturally(OsStr::new(&a.name), OsStr::new(&b.name))
                    .then_with(|| a.name.cmp(&b.name))
            };
            b.folder.cmp(&a.folder).then_with(|| {
                let result = match self.by {
                    Column::Name => names(),
                    Column::Modified => a.modified.cmp(&b.modified).then_with(names),
                    Column::Permissions => a.rights.mode.cmp(&b.rights.mode).then_with(names),
                    Column::Size => a.size.cmp(&b.size).then_with(names),
                };
                if self.reverse {
                    result.reverse()
                } else {
                    result
                }
            })
        });
    }
}

impl Panel {
    pub(super) fn ready(&self) -> bool {
        self.loading.is_none()
            && !self.failed
            && self.opening.is_none()
            && self.connection.connected()
    }
    pub(super) fn selected_item(&self) -> Option<&Object> {
        if !self.ready() || self.selected.len() != 1 {
            return None;
        }
        self.rows.get(*self.selected.first()?)
    }
}

impl Workspace {
    pub(super) fn bucket_mut(&mut self, id: PaneId) -> Option<&mut Panel> {
        self.panes[id.index()].tab_mut().network.bucket.as_mut()
    }
    pub(super) fn sort_bucket(
        &mut self,
        id: PaneId,
        by: Column,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = &mut self.panes[id.index()].tab_mut().network;
        let Some(b) = page.bucket.as_mut().filter(|b| b.ready()) else {
            return;
        };
        b.menu_row = None;
        b.mode.reverse = b.mode.by == by && !b.mode.reverse;
        b.mode.by = by;
        b.tiles.reset(w);
        let mode = b.mode;
        let mut rows = std::mem::take(&mut b.rows);
        let selected = std::mem::take(&mut b.selected);
        let origin = b.cursor.take();
        b.anchor = None;
        let ticket = Arc::new(());
        page.loading = Some(ticket.clone());
        b.loading = Some(Progress::default());
        let task = cx.background_spawn(async move {
            let identity = |r: &Object| (r.name.clone(), r.folder);
            let keys: std::collections::HashSet<_> = selected
                .iter()
                .filter_map(|i| rows.get(*i))
                .map(identity)
                .collect();
            let cursor = origin.and_then(|i| rows.get(i)).map(identity);
            mode.sort(&mut rows);
            let mut pos = None;
            let mut selected = BTreeSet::new();
            for (i, row) in rows.iter().enumerate() {
                let key = identity(row);
                if keys.contains(&key) {
                    selected.insert(i);
                }
                if cursor.as_ref() == Some(&key) {
                    pos = Some(i);
                }
            }
            (rows, selected, pos)
        });
        cx.spawn(async move |weak, cx| {
            let (rows, selected, pos) = task.await;
            let _ = weak.update(cx, |ws, cx| {
                let Some(page) = ws.pending_network(&ticket) else {
                    return;
                };
                page.loading = None;
                let Some(b) = page.bucket.as_mut() else {
                    return;
                };
                b.rows = rows;
                b.selected = selected;
                b.cursor = pos;
                b.anchor = pos;
                b.loading = None;
                b.scroll
                    .scroll_to_item(pos.unwrap_or(0) / b.cols, ScrollStrategy::Center);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn bucket_selection(&mut self, all: bool, cx: &mut Context<Self>) -> bool {
        let Some(b) = self.bucket_mut(self.file_target()) else {
            return false;
        };
        if !all && let Some(job) = &b.opening {
            job.cancel();
        }
        if b.ready() {
            b.selected.clear();
            b.anchor = None;
            b.cursor = None;
            if all {
                b.selected.extend(0..b.rows.len());
            }
            cx.notify();
        }
        true
    }
    pub(crate) fn move_bucket(
        &mut self,
        motion: RowMotion,
        extend: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let row: f32 = self
            .pane(self.file_target())
            .tab()
            .display
            .grid(0.)
            .height
            .into();
        let Some(b) = self.bucket_mut(self.file_target()) else {
            return false;
        };
        if b.rows.is_empty() || !b.ready() {
            return true;
        }
        let last = b.rows.len() - 1;
        let height: f32 = b.scroll.0.borrow().base_handle.bounds().size.height.into();
        let page = ((height / row) as usize).max(1) * b.cols;
        let i = match motion {
            RowMotion::First => 0,
            RowMotion::Last => last,
            RowMotion::Down => b.cursor.map_or(0, |i| (i + b.cols).min(last)),
            RowMotion::Up => b.cursor.map_or(last, |i| i.saturating_sub(b.cols)),
            RowMotion::PageDown => b.cursor.map_or(0, |i| (i + page).min(last)),
            RowMotion::PageUp => b.cursor.map_or(last, |i| i.saturating_sub(page)),
        };
        b.select(i, false, extend);
        b.scroll.scroll_to_item(i / b.cols, ScrollStrategy::Top);
        cx.notify();
        true
    }
    pub(crate) fn preview_bucket(
        &mut self,
        id: PaneId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pane(id).tab().network.bucket.is_none() {
            return false;
        }
        self.access_object(id, Action::Preview, w, cx);
        true
    }
    pub(crate) fn enter_bucket(
        &mut self,
        id: PaneId,
        folders_only: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(b) = self.bucket_mut(id) else {
            return false;
        };
        if let Some(item) = b.selected_item() {
            if let Some(prefix) = item.prefix() {
                let path = prefix.to_owned();
                self.enter_prefix(id, path, cx);
            } else if !folders_only {
                self.access_object(id, Action::Open, w, cx);
            }
        }
        true
    }
}
