use super::*;
use crate::icons::icon;
use gpui::{Render, SharedString, UniformListScrollHandle, uniform_list};
use gpui_component::{
    menu::{DropdownMenu, PopupMenuItem},
    scroll::Scrollbar,
    tooltip::Tooltip,
};
use std::collections::HashSet;
use xfm_core::{i18n::render as msg, tr};
mod view;

impl Workspace {
    pub(super) fn file_notice_details(
        &self,
        focus: Option<Rc<Review>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let owner = cx.weak_entity();
        let parent = window.window_handle();
        if let Some((handle, existing)) = &self.operations.notices.panel
            && let Some(panel) = existing.upgrade()
        {
            let handle = *handle;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, w, cx| {
                    panel.update(cx, |this, cx| this.reveal(focus, w, cx));
                    w.activate_window();
                });
            });
            return;
        }
        crate::tool_window::open(
            "file-notice",
            "操作提示",
            [744., 560.],
            [510., 380.],
            window,
            cx,
            move |win, cx| {
                let main = owner.upgrade();
                let handle = win.window_handle();
                let panel = cx.new(|cx| {
                    let input = cx.new(|cx| {
                        InputState::new(win, cx).placeholder(tr("搜索文件名, 路径或原因"))
                    });
                    let mut events =
                        vec![
                            cx.subscribe(&input, |this: &mut NoticePanel, input, event, cx| {
                                if matches!(event, InputEvent::Change) {
                                    let query = input.read(cx).value().trim().to_lowercase();
                                    if this.query != query {
                                        this.query = query;
                                        this.filter(cx)
                                    }
                                }
                            }),
                        ];
                    if let Some(ws) = &main {
                        events.push(cx.observe(ws, |this, ws, cx| {
                            let h = &ws.read(cx).operations.notices;
                            if h.version != this.version {
                                this.sync(h);
                                this.rebuild();
                                cx.notify();
                            }
                        }));
                    }
                    let handle = cx.focus_handle();
                    handle.focus(win);
                    let mut panel = NoticePanel {
                        focus: handle,
                        owner,
                        parent,
                        input,
                        _events: events,
                        version: 0,
                        records: vec![],
                        selected: None,
                        action: None,
                        kind: 0,
                        query: String::new(),
                        asc: false,
                        folded: HashSet::new(),
                        groups: vec![],
                        matches: vec![],
                        lines: vec![],
                        counts: [0; 3],
                        actions: vec![],
                        undo: false,
                        scroll: UniformListScrollHandle::new(),
                        batches: 0,
                    };
                    if let Some(ws) = &main {
                        panel.sync(&ws.read(cx).operations.notices);
                    }
                    panel.reveal(focus, win, cx);
                    panel
                });
                if let Some(main) = main {
                    main.update(cx, |ws, _| {
                        ws.operations.notices.panel = Some((handle, panel.downgrade()))
                    });
                }
                panel
            },
        )
    }
}

#[derive(Clone, Copy)]
enum Line {
    Head(usize, usize, usize),
    Item(usize, bool),
}

pub(in crate::operations::notice) struct NoticePanel {
    focus: gpui::FocusHandle,
    parent: gpui::AnyWindowHandle,
    owner: gpui::WeakEntity<Workspace>,
    input: Entity<InputState>,
    _events: Vec<Subscription>,
    version: usize,
    records: Vec<Rc<Review>>,
    selected: Option<Rc<Review>>,
    action: Option<SharedString>,
    kind: usize,
    query: String,
    asc: bool,
    folded: HashSet<usize>,
    groups: Vec<usize>,
    matches: Vec<usize>,
    lines: Vec<Line>,
    counts: [usize; 3],
    actions: Vec<SharedString>,
    undo: bool,
    scroll: UniformListScrollHandle,
    batches: usize,
}

impl NoticePanel {
    fn sync(&mut self, h: &NoticeHistory) {
        self.version = h.version;
        self.undo = h.can_undo();
        self.records = h.recent.iter().cloned().collect();
        self.actions.clear();
        for item in &self.records {
            if !self.actions.contains(&item.action) {
                self.actions.push(item.action.clone())
            }
        }
        if let Some(active) = self.action.as_ref().filter(|a| !self.actions.contains(a)) {
            self.actions.push(active.clone());
        }
        self.folded
            .retain(|id| self.records.iter().any(|r| r.batch == *id));
    }
    fn reveal(&mut self, focus: Option<Rc<Review>>, w: &mut Window, cx: &mut Context<Self>) {
        self.reset(w, cx);
        if let Some(r) = focus {
            if !self.records.iter().any(|item| Rc::ptr_eq(item, &r)) {
                self.records.insert(0, r.clone());
            }
            self.folded.remove(&r.batch);
            self.selected = Some(r);
            self.rebuild();
            self.scroll_selected();
        }
    }
    fn reset(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.action = None;
        self.kind = 0;
        self.query.clear();
        self.input
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.filter(cx)
    }
    fn filtered(&self) -> bool {
        !self.query.is_empty() || self.kind != 0 || self.action.is_some()
    }
    fn filter(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.folded.clear();
        if !self.filtered() {
            let first = self.records.first().map(|r| r.batch);
            self.folded.extend(
                self.records
                    .iter()
                    .map(|r| r.batch)
                    .filter(|b| Some(*b) != first),
            );
        }
        self.rebuild();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify()
    }
    fn rebuild(&mut self) {
        self.matches.clear();
        self.groups.clear();
        self.lines.clear();
        self.counts = [0; 3];
        self.batches = 0;
        let mut ranges = vec![];
        let mut start = 0;
        while start < self.records.len() {
            let id = self.records[start].batch;
            let mut end = start + 1;
            while end < self.records.len() && self.records[end].batch == id {
                end += 1
            }
            ranges.push(start..end);
            start = end;
        }
        if self.asc {
            ranges.reverse()
        }
        for range in ranges {
            let first = self.matches.len();
            let mut failed = 0;
            let multi = range.len() > 1;
            for i in range {
                let r = &self.records[i];
                if self.action.as_ref().is_some_and(|a| a != &r.action) || !r.matches(&self.query) {
                    continue;
                }
                let kind = if r.failed { 1 } else { 2 };
                self.counts[0] += 1;
                self.counts[kind] += 1;
                if self.kind == 0 || self.kind == kind {
                    self.matches.push(i);
                    failed += usize::from(r.failed)
                }
            }
            let batch = &self.matches[first..];
            if batch.is_empty() {
                continue;
            }
            self.batches += 1;
            if multi {
                let id = self.records[batch[0]].batch;
                self.groups.push(id);
                self.lines
                    .push(Line::Head(batch[0], failed, batch.len() - failed));
                if self.folded.contains(&id) {
                    continue;
                }
            }
            self.lines
                .extend(batch.iter().map(|i| Line::Item(*i, multi)));
        }
        if !self.selected.as_ref().is_some_and(|r| {
            self.matches
                .iter()
                .any(|i| Rc::ptr_eq(r, &self.records[*i]))
        }) {
            self.selected = self.matches.first().map(|i| self.records[*i].clone());
        }
    }
    fn selected_line(&self) -> Option<usize> {
        let r = self.selected.as_ref()?;
        self.lines
            .iter()
            .position(|l| matches!(l,Line::Item(i,_) if Rc::ptr_eq(&self.records[*i],r)))
    }
    fn scroll_selected(&self) {
        if let Some(i) = self.selected_line() {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center)
        }
    }
    fn key(&mut self, e: &gpui::KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        match k.key.as_str() {
            "f" if k.modifiers.control || k.modifiers.platform => {
                self.input.update(cx, |input, cx| input.focus(w, cx));
            }
            "escape" if self.filtered() => self.reset(w, cx),
            "up" | "down" => {
                let up = k.key == "up";
                let ix = self.selected_line();
                let next = if up {
                    (0..ix.unwrap_or(self.lines.len()))
                        .rev()
                        .find(|i| matches!(self.lines[*i], Line::Item(..)))
                } else {
                    (ix.map_or(0, |i| i + 1)..self.lines.len())
                        .find(|i| matches!(self.lines[*i], Line::Item(..)))
                };
                if let Some(i) = next
                    && let Line::Item(n, _) = self.lines[i]
                {
                    self.selected = Some(self.records[n].clone());
                    self.scroll.scroll_to_item(i, ScrollStrategy::Center);
                    cx.notify()
                }
            }
            _ => return,
        }
        cx.stop_propagation()
    }
    fn clear(&mut self, all: bool, cx: &mut Context<Self>) {
        let rows: Vec<_> = if all {
            self.matches
                .iter()
                .map(|i| self.records[*i].clone())
                .collect()
        } else {
            self.selected.iter().cloned().collect()
        };
        if rows.is_empty() {
            return;
        }
        if crate::tool_window::with_main(self.parent, &self.owner, cx, |ws, _, cx| {
            ws.operations.clear_reviews(&rows);
            cx.notify();
        })
        .is_some()
        {
            let cleared: HashSet<_> = rows.iter().map(Rc::as_ptr).collect();
            self.records.retain(|r| !cleared.contains(&Rc::as_ptr(r)));
            self.rebuild();
            cx.notify()
        }
    }
    fn undo(&mut self, cx: &mut Context<Self>) {
        crate::tool_window::with_main(self.parent, &self.owner, cx, |ws, _, cx| {
            ws.operations.notices.restore();
            cx.notify();
        });
    }
}
