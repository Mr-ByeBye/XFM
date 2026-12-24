//! 独立预览和固定窗格共享的电子书会话
use super::*;
use gpui::{Entity, Focusable, KeyDownEvent, Subscription, Task, UniformListScrollHandle, Window};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::tr;
use xfm_preview::reading::{Chapter, Opened, Position as Place, Progress, Publication, Target};
mod view;

#[derive(Clone, Copy)]
pub(super) struct Appearance {
    pub font: u8,
    pub spacing: u8,
    pub paragraph: u8,
    pub width: u8,
}
#[derive(Copy, Clone, PartialEq)]
enum Panel {
    None,
    Contents,
    Marks,
    Find,
    Style,
}
struct Search {
    field: Entity<InputState>,
    _events: Subscription,
    cancel: Arc<AtomicBool>,
    hits: Vec<(Place, String)>,
    skipped: usize,
    pending: bool,
    query: String,
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed)
    }
}
pub(in crate::preview) struct State {
    book: Arc<Publication>,
    chapter: Chapter,
    state: Progress,
    panel: Panel,
    folded: HashSet<usize>,
    visible: Vec<usize>,
    list: UniformListScrollHandle,
    history: Vec<Place>,
    search: Option<Search>,
    load: Option<Task<()>>,
    save: async_channel::Sender<Progress>,
    failed: Arc<AtomicBool>,
    last: std::cell::RefCell<Progress>,
}
impl Drop for State {
    fn drop(&mut self) {
        self.book.cancel()
    }
}
impl Reader {
    fn goto(&mut self, offset: usize) {
        let text = self.text();
        let at = text.body.floor_char_boundary(offset.min(text.body.len()));
        self.page = text
            .pages
            .partition_point(|p| p.range.end <= at)
            .min(text.pages.len().saturating_sub(1));
        self.link_hover = false;
        self.scroll = ScrollHandle::new();
        self.clear_selection();
        self.top.set(at - self.text().pages[self.page].range.start);
        self.restore.set(Some(self.top.get()));
        if offset == usize::MAX {
            self.scroll.scroll_to_bottom()
        }
    }
    fn abs_top(&self) -> usize {
        let page = &self.text().pages[self.page].range;
        if let Some(at) = self.restore.get() {
            return page.start + at.min(page.len());
        }
        let i = self.scroll.top_item();
        if i == 0 {
            return page.start;
        }
        self.text().body[page.clone()]
            .match_indices('\n')
            .nth(i - 1)
            .map_or(page.start + self.top.get(), |(at, _)| page.start + at + 1)
    }
}
impl State {
    pub(super) fn linked(&self, at: usize) -> bool {
        self.chapter
            .links
            .iter()
            .any(|(range, _)| range.contains(&at))
    }
    fn apply(&self, r: &mut Reader) {
        r.prefs = Some(Appearance {
            font: self.state.font,
            spacing: self.state.spacing,
            paragraph: self.state.paragraph,
            width: self.state.width,
        });
        r.zoom = self.state.zoom;
    }
    pub(in crate::preview) fn snapshot(&self, r: &Reader) -> Progress {
        let mut out = self.state.clone();
        out.at.offset = r.abs_top();
        out.zoom = r.zoom;
        out
    }
    fn persist(&self, r: &Reader) {
        let current = self.snapshot(r);
        if *self.last.borrow() != current {
            self.last.replace(current.clone());
            let _ = self.save.force_send(current);
        }
    }
    fn rows(&mut self) {
        self.visible.clear();
        let mut depth = None;
        for (i, e) in self.book.index.toc.iter().enumerate() {
            if depth.is_some_and(|d| e.depth > d) {
                continue;
            }
            depth = self.folded.contains(&i).then_some(e.depth);
            self.visible.push(i);
        }
    }
    fn label(&self, index: usize) -> String {
        self.book
            .index
            .toc
            .iter()
            .find(|e| e.target.as_ref().is_some_and(|t| t.index == index))
            .map_or_else(|| (index + 1).to_string(), |e| e.label.clone())
    }
    pub(in crate::preview) fn book_title(&self) -> &str {
        &self.book.index.title
    }
    fn info(&self, r: &Reader) -> String {
        if self.failed.load(Ordering::Relaxed) {
            return tr("阅读进度保存失败").into();
        }
        if self.load.is_some() {
            return tr("正在加载").into();
        }
        if let Some(w) = self.chapter.warning {
            return w.into();
        }
        format!(
            "{}  {} / {}",
            self.label(self.state.at.index),
            r.page + 1,
            r.text().pages.len()
        )
    }
}
impl Preview {
    pub(in crate::preview) fn start_reading(&mut self, opened: Opened, cx: &mut Context<Self>) {
        let Opened {
            book,
            chapter,
            progress,
        } = opened;
        let (save, rx) = async_channel::bounded(1);
        let writer = book.clone();
        let failed = Arc::<AtomicBool>::default();
        let error = failed.clone();
        cx.background_executor()
            .spawn(async move {
                while let Ok(state) = rx.recv().await {
                    error.store(writer.save(&state).is_err(), Ordering::Relaxed);
                }
            })
            .detach();
        let resume = self
            .resume
            .book
            .take()
            .filter(|s| s.at.index < book.index.count || book.index.cover == Some(s.at.index));
        let mut s = State {
            book,
            chapter,
            last: std::cell::RefCell::new(progress.clone()),
            state: progress,
            panel: Panel::None,
            folded: Default::default(),
            visible: vec![],
            list: UniformListScrollHandle::new(),
            history: vec![],
            search: None,
            load: None,
            save,
            failed,
        };
        s.rows();
        let target = if let Some(mut resumed) = resume {
            let target = resumed.at;
            resumed.at = s.state.at;
            s.state = resumed;
            target
        } else {
            s.state.at
        };
        let mut r = Reader::new(s.chapter.doc.clone());
        s.apply(&mut r);
        r.goto(s.state.at.offset);
        self.reader = Some(r);
        self.reading = Some(s);
        self.navigate(target, None, false, cx);
    }
    fn navigate(
        &mut self,
        at: Place,
        fragment: Option<String>,
        remember: bool,
        cx: &mut Context<Self>,
    ) {
        let (Some(s), Some(r)) = (&mut self.reading, &mut self.reader) else {
            return;
        };
        if at.index >= s.book.index.count && s.book.index.cover != Some(at.index) {
            return;
        }
        if remember {
            if s.history.len() >= 128 {
                s.history.remove(0);
            }
            s.history.push(s.snapshot(r).at)
        }
        s.state.zoom = r.zoom;
        s.load = None;
        let position = move |s: &mut State, r: &mut Reader| {
            s.state.at = at;
            let offset = fragment
                .as_ref()
                .and_then(|id| s.chapter.anchors.get(id))
                .copied()
                .unwrap_or(at.offset);
            r.goto(offset);
            if remember
                && fragment.is_none()
                && let Some(q) = &s.search
                && !q.query.is_empty()
                && q.hits.iter().any(|(p, _)| *p == at)
                && let Some(end) = offset.checked_add(q.query.len())
                && let Some(text) = r.text().body.get(offset..end)
                && text.to_lowercase() == q.query.to_lowercase()
            {
                r.head = offset;
                r.tail = end;
            }
            s.apply(r);
            s.persist(r);
        };
        if at.index == s.state.at.index {
            position(s, r);
        } else {
            let book = s.book.clone();
            let serial = self.serial;
            let read = cx
                .background_executor()
                .spawn(async move { book.read(at.index) });
            s.load = Some(cx.spawn(async move |weak, cx| {
                let chapter = read.await;
                let _ = weak.update(cx, |v, cx| {
                    if serial != v.serial {
                        return;
                    }
                    let Some(s) = &mut v.reading else { return };
                    let mut r = Reader::new(chapter.doc.clone());
                    s.chapter = chapter;
                    position(s, &mut r);
                    v.reader = Some(r);
                    s.load = None;
                    cx.notify()
                });
            }));
        }
        cx.notify();
    }
    pub(super) fn follow(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(s) = &self.reading
            && let Some((_, t)) = s.chapter.links.iter().find(|(r, _)| r.contains(&at))
        {
            self.target(t.clone(), cx)
        }
    }
    fn target(&mut self, t: Target, cx: &mut Context<Self>) {
        self.navigate(
            Place {
                index: t.index,
                offset: 0,
            },
            Some(t.fragment),
            true,
            cx,
        )
    }
    fn advance(&mut self, next: bool, chapter: bool, cx: &mut Context<Self>) {
        let (Some(s), Some(r)) = (&self.reading, &mut self.reader) else {
            return;
        };
        if s.load.is_some() {
            return;
        }
        let index = s.state.at.index;
        if !chapter && ((next && r.page + 1 < r.text().pages.len()) || (!next && r.page > 0)) {
            let page = if next { r.page + 1 } else { r.page - 1 };
            let range = &r.text().pages[page].range;
            r.goto(if next {
                range.start
            } else {
                range.end.saturating_sub(1)
            });
            if !next {
                r.scroll.scroll_to_bottom()
            }
            s.persist(r);
            cx.notify();
            return;
        }
        let index = if index == s.book.index.count {
            0
        } else if next {
            index + 1
        } else if index > 0 {
            index - 1
        } else {
            return;
        };
        if index >= s.book.index.count {
            return;
        }
        self.navigate(
            Place {
                index,
                offset: if next || chapter { 0 } else { usize::MAX },
            },
            None,
            false,
            cx,
        );
    }
    pub(super) fn book_scroll(&mut self, next: bool, key: bool, cx: &mut Context<Self>) {
        let Some(r) = &self.reader else { return };
        let pos = r.scroll.offset();
        let end = r.scroll.max_offset().height;
        if (next && -pos.y >= end - px(1.)) || (!next && pos.y >= px(-1.)) {
            self.advance(next, false, cx)
        } else if key {
            let d = r.scroll.bounds().size.height * 0.87;
            r.scroll.set_offset(gpui::point(
                px(0.),
                (pos.y + if next { -d } else { d }).clamp(-end, px(0.)),
            ));
            cx.notify()
        } else {
            cx.notify()
        }
    }
    pub(super) fn find_book(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.panel(Panel::Find, w, cx)
    }
    fn panel(&mut self, panel: Panel, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.reading else { return };
        s.panel = if s.panel == panel { Panel::None } else { panel };
        self.focus.focus(w);
        s.list = UniformListScrollHandle::new();
        if s.panel == Panel::Contents
            && let Some(i) = s.visible.iter().position(|&i| {
                s.book.index.toc[i]
                    .target
                    .as_ref()
                    .is_some_and(|t| t.index == s.state.at.index)
            })
        {
            s.list.scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
        if s.panel != Panel::Find
            && let Some(q) = &mut s.search
            && q.pending
        {
            q.cancel.store(true, Ordering::Relaxed);
            q.pending = false;
        }
        if s.panel == Panel::Find {
            let search = s.search.get_or_insert_with(|| {
                let field = cx.new(|cx| {
                    InputState::new(w, cx)
                        .placeholder(tr("全书搜索, Enter 查找"))
                        .validate(|s, _| s.len() <= 512)
                });
                let events = cx.subscribe_in(&field, w, |v, field, event, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        v.search_book(field.read(cx).value().to_string(), cx)
                    }
                });
                Search {
                    field,
                    _events: events,
                    cancel: Default::default(),
                    hits: vec![],
                    skipped: 0,
                    pending: false,
                    query: String::new(),
                }
            });
            search.field.update(cx, |f, cx| f.focus(w, cx));
        }
        cx.notify()
    }
    fn search_book(&mut self, q: String, cx: &mut Context<Self>) {
        let Some(s) = &mut self.reading else { return };
        let Some(search) = &mut s.search else { return };
        search.cancel.store(true, Ordering::Relaxed);
        search.cancel = Default::default();
        search.pending = true;
        search.query = q.trim().to_owned();
        search.hits.clear();
        search.skipped = 0;
        s.list = UniformListScrollHandle::new();
        let stop = search.cancel.clone();
        let book = s.book.clone();
        let worker = cx.background_executor().spawn(async move {
            let result = book.search(q.trim(), &stop);
            (stop, result)
        });
        cx.spawn(async move |weak, cx| {
            let (stop, (hits, skipped)) = worker.await;
            let _ = weak.update(cx, |v, cx| {
                if let Some(search) = v.reading.as_mut().and_then(|s| s.search.as_mut())
                    && Arc::ptr_eq(&stop, &search.cancel)
                {
                    search.hits = hits;
                    search.skipped = skipped;
                    search.pending = false;
                    cx.notify()
                }
            });
        })
        .detach();
        cx.notify()
    }
    pub(in crate::preview) fn resume_reading(
        &mut self,
        mut progress: Progress,
        cx: &mut Context<Self>,
    ) {
        let (Some(s), Some(r)) = (&mut self.reading, &mut self.reader) else {
            return;
        };
        let target = progress.at;
        if target.index >= s.book.index.count && Some(target.index) != s.book.index.cover {
            return;
        }
        progress.at = s.state.at;
        s.state = progress;
        s.apply(r);
        self.navigate(target, None, false, cx);
    }

    pub(crate) fn toggle_book_fullscreen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen_book {
            w.remove_window();
            return;
        }
        if self.reading.is_none() {
            return;
        }
        if self.pane.is_none() {
            w.toggle_fullscreen();
            return;
        }
        // 固定窗格使用主窗口的 Window, 这里只能让单独的预览窗口进入全屏
        let owner = self.owner.clone();
        let viewer = cx.weak_entity();
        let serial = self.serial;
        w.defer(cx, move |w, cx| {
            let _ = owner.update(cx, |ws, cx| {
                let Some(pane) = viewer.upgrade() else { return };
                let Some(current) = ws.pane_preview_item(cx) else {
                    return;
                };
                if !std::ptr::eq(current, pane.read(cx))
                    || current.serial != serial
                    || current.reading.is_none()
                    || ws.privacy.active()
                {
                    return;
                }
                let mut bookmark = current.bookmark();
                bookmark.return_book = Some((viewer, serial));
                ws.preview_entry(
                    current.entry.clone(),
                    current.origin.clone(),
                    Some(bookmark),
                    w,
                    cx,
                );
            });
        });
    }
    pub(super) fn reading_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(s) = &self.reading else { return false };
        let k = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        let primary = mods.control || (cfg!(target_os = "macos") && mods.platform);
        match k {
            "f11" if mods == Default::default() => {
                if !e.is_held {
                    self.toggle_book_fullscreen(w, cx)
                }
            }
            "escape" if s.panel != Panel::None => self.panel(Panel::None, w, cx),
            "f" if primary => self.panel(Panel::Find, w, cx),
            _ if s.panel == Panel::Find
                && s.search
                    .as_ref()
                    .is_some_and(|q| q.field.read(cx).focus_handle(cx).is_focused(w)) =>
            {
                return true;
            }
            "left" | "right" if mods == Default::default() => self.advance(k == "right", true, cx),
            "pageup" | "pagedown" if mods == Default::default() => {
                self.book_scroll(k == "pagedown", true, cx)
            }

            _ => return false,
        }
        cx.stop_propagation();
        true
    }
}

#[cfg(feature = "perf-probe")]
impl Preview {
    pub(crate) fn focus_book_probe(&self, w: &mut Window) {
        self.focus.focus(w)
    }
    pub(crate) fn check_book(&self, index: usize) -> bool {
        eprintln!(
            "XFM_BOOK chapter={:?} size={:?}",
            self.reading.as_ref().map(|s| (
                s.state.at.index,
                s.book.index.count,
                s.chapter.warning
            )),
            self.reader.as_ref().map(|r| r.scroll.bounds().size)
        );
        self.reading.as_ref().is_some_and(|s| {
            s.state.at.index == index
                && s.load.is_none()
                && s.chapter.warning.is_none()
                && s.book.index.count == 2
        }) && self
            .reader
            .as_ref()
            .is_some_and(|r| !r.text().body.is_empty() && r.scroll.bounds().size.width > px(0.))
    }
    pub(crate) fn probe_book(
        &mut self,
        stage: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match stage {
            "standalone" | "turn"
                if std::env::var_os("XFM_CLASSIC_PROBE").is_some() && self.check_book(0) =>
            {
                use gpui::{InputEvent, MouseUpEvent};
                let Some(r) = self.reader.as_ref() else {
                    return false;
                };
                let Some(row) = r.scroll.bounds_for_item(0) else {
                    return false;
                };
                let position = row.origin + gpui::point(px(22.), px(10.));
                let click = stage == "turn";
                if click {
                    eprintln!("XFM_BOOK hand={}", r.link_hover);
                    if !r.link_hover {
                        return false;
                    }
                }
                w.defer(cx, move |w, cx| {
                    let button = MouseButton::Left;
                    if click {
                        w.dispatch_event(
                            MouseDownEvent {
                                position,
                                button,
                                modifiers: Default::default(),
                                click_count: 1,
                                first_mouse: false,
                            }
                            .to_platform_input(),
                            cx,
                        );
                        w.dispatch_event(
                            MouseUpEvent {
                                position,
                                button,
                                modifiers: Default::default(),
                                click_count: 1,
                            }
                            .to_platform_input(),
                            cx,
                        );
                    } else {
                        w.dispatch_event(
                            MouseMoveEvent {
                                position,
                                modifiers: Default::default(),
                                pressed_button: None,
                            }
                            .to_platform_input(),
                            cx,
                        );
                    }
                });
            }
            "standalone" if self.check_book(0) => self.panel(Panel::Contents, w, cx),
            "turn" => {
                self.panel(Panel::None, w, cx);
                self.advance(true, true, cx)
            }
            "search" if self.check_book(1) => {
                if std::env::var_os("XFM_CLASSIC_PROBE").is_some() {
                    let Some(r) = self.reader.as_ref() else {
                        return false;
                    };
                    let Some(title) = r.scroll.bounds_for_item(1) else {
                        return false;
                    };
                    let error = title.top() + r.scroll.offset().y - r.scroll.bounds().top();
                    eprintln!("XFM_BOOK heading_delta={error:?}");
                    if error.abs() > px(1.) {
                        return false;
                    }
                }
                self.panel(Panel::Find, w, cx);
                self.search_book("second".into(), cx)
            }
            "found" => {
                let Some(at) = self
                    .reading
                    .as_ref()
                    .and_then(|s| s.search.as_ref())
                    .and_then(|q| q.hits.first())
                    .map(|v| v.0)
                else {
                    return false;
                };
                self.panel(Panel::None, w, cx);
                self.navigate(at, None, true, cx);
            }
            _ => return false,
        }
        true
    }
}
