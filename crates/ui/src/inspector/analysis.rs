//! 分析标签页只保留统计快照, 不提供普通文件操作的源或目标.
use super::*;
use crate::tab::DirectoryTab;
use gpui_component::{
    menu::{ContextMenuExt, PopupMenuItem},
    scroll::Scrollbar,
};
use inspect::{Scan, Totals, Usage};
use xfm_core::Intent;
mod picker;
pub(super) use picker::command_target;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
const BACKGROUND_ROWS: usize = 4096;
const CACHE_LIMIT: usize = 8 * 1024 * 1024;
const CACHE_AGE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Name,
    Size,
    Share,
}

pub(crate) struct Analysis {
    cache: VecDeque<(PathBuf, Box<Analysis>)>,
    finished: Option<Instant>,
    cached: bool,
    bytes: usize,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    totals: Totals,
    rows: Arc<Vec<Usage>>,
    pending: Option<Arc<AtomicBool>>,
    queued: Vec<Usage>,
    shown: Vec<usize>,
    pub(crate) query: String,
    sort: Order,
    reverse: bool,
    busy: bool,
    error: String,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
}
impl Default for Analysis {
    fn default() -> Self {
        Self {
            cache: Default::default(),
            finished: None,
            cached: false,
            bytes: 0,
            stop: Arc::default(),
            paused: Arc::default(),
            totals: Totals::default(),
            rows: Arc::default(),
            pending: None,
            queued: Vec::new(),
            shown: vec![],
            query: String::new(),
            sort: Order::Size,
            reverse: true,
            busy: true,
            error: String::new(),
            selected: None,
            scroll: Default::default(),
        }
    }
}
impl Drop for Analysis {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(active) = &self.pending {
            active.store(true, Ordering::Release);
        }
    }
}
fn by_name(a: &Usage, b: &Usage) -> std::cmp::Ordering {
    xfm_core::compare_names_naturally(
        a.path.file_name().unwrap_or_default(),
        b.path.file_name().unwrap_or_default(),
    )
}
impl Analysis {
    // 缓存只属于当前标签. 移出旧页的缓存后再保存旧页, 避免递归持有历史
    fn navigate(previous: Option<Box<Self>>, from: PathBuf, to: &Path, refresh: bool) -> Box<Self> {
        let mut page = Box::<Self>::default();
        let Some(mut old) = previous else {
            return page;
        };
        page.sort = old.sort;
        page.reverse = old.reverse;
        if refresh {
            page.query = std::mem::take(&mut old.query);
            return page;
        }
        let mut cache = std::mem::take(&mut old.cache);
        let fresh = |p: &Self| {
            p.finished.is_some_and(|at| at.elapsed() < CACHE_AGE)
                && !p.busy
                && p.pending.is_none()
                && p.error.is_empty()
                && p.totals.denied == 0
                && !p.stop.load(Ordering::Acquire)
        };
        cache.retain(|(path, p)| path != &from && fresh(p));
        if let Some(i) = cache.iter().position(|(path, _)| path == to)
            && let Some((_, mut hit)) = cache.remove(i)
        {
            hit.cached = true;
            page = hit;
        }
        if fresh(&old) && from != to && old.bytes <= CACHE_LIMIT {
            cache.push_back((from, old));
        }
        while cache.len() > 8 || cache.iter().map(|(_, p)| p.bytes).sum::<usize>() > CACHE_LIMIT {
            cache.pop_front();
        }
        page.cache = cache;
        page
    }
    fn sort(&mut self) {
        Self::sort_rows(&self.rows, &mut self.shown, self.sort, self.reverse)
    }
    fn sort_rows(rows: &[Usage], shown: &mut [usize], sort: Order, reverse: bool) {
        shown.sort_unstable_by(|i, j| {
            let (a, b) = (&rows[*i], &rows[*j]);
            let order = if sort == Order::Name {
                by_name(a, b)
            } else {
                a.totals.bytes.cmp(&b.totals.bytes)
            };
            (if reverse { order.reverse() } else { order }).then_with(|| by_name(a, b))
        })
    }
    fn append(&mut self, rows: Vec<Usage>) {
        // 排序期间只暂存新一批, 避免写时复制整份路径列表
        if self.pending.is_some() {
            self.queued.extend(rows);
            return;
        }
        let base = self.rows.len();
        self.bytes += rows
            .iter()
            .map(|r| r.path.capacity() + std::mem::size_of::<Usage>() * 2 + 16)
            .sum::<usize>();
        Arc::make_mut(&mut self.rows).extend(rows);
        self.include_from(base);
    }
    fn include_from(&mut self, base: usize) {
        if self.query.is_empty() {
            self.shown.extend(base..self.rows.len());
        } else {
            let q = self.query.to_lowercase();
            self.shown.extend(
                (base..self.rows.len())
                    .filter(|&i| basename(&self.rows[i].path).to_lowercase().contains(&q)),
            );
        }
    }
    fn finish_rebuild(&mut self, shown: Vec<usize>) -> bool {
        let stale = self
            .pending
            .take()
            .is_some_and(|v| v.load(Ordering::Acquire));
        if !stale {
            self.shown = shown;
        }
        if !self.queued.is_empty() {
            let queued = std::mem::take(&mut self.queued);
            self.append(queued);
        }
        stale
    }
    fn rebuild(&mut self, cx: &mut Context<Workspace>) {
        if let Some(active) = &self.pending {
            // 同一标签只运行一个排序任务, 结束后合并处理最新筛选和排序
            active.store(true, Ordering::Release);
            return;
        }
        if self.rows.len() < BACKGROUND_ROWS {
            self.shown.clear();
            self.include_from(0);
            self.sort();
            return;
        }
        let token = Arc::new(AtomicBool::new(false));
        self.pending = Some(token.clone());
        let rows = self.rows.clone();
        let (sort, reverse) = (self.sort, self.reverse);
        let q = self.query.to_lowercase();
        let job = cx.background_spawn(async move {
            let mut shown = Vec::new();
            for (i, row) in rows.iter().enumerate() {
                if i % 256 == 0 && token.load(Ordering::Acquire) {
                    break;
                }
                if q.is_empty() || basename(&row.path).to_lowercase().contains(&q) {
                    shown.push(i);
                }
            }
            if !token.load(Ordering::Acquire) {
                Self::sort_rows(&rows, &mut shown, sort, reverse);
            }
            (token, shown)
        });
        cx.spawn(async move |weak, cx| {
            let (token, shown) = job.await;
            let _ = weak.update(cx, |ws, cx| {
                if let Some(page) = ws
                    .panes
                    .iter_mut()
                    .flat_map(|p| p.tabs.iter_mut())
                    .filter_map(|t| t.analysis.as_mut())
                    .find(|p| p.pending.as_ref().is_some_and(|v| Arc::ptr_eq(v, &token)))
                {
                    if page.finish_rebuild(shown) {
                        page.rebuild(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(crate) fn filter(&mut self, q: &str, cx: &mut Context<Workspace>) {
        if self.query == q {
            return;
        }
        self.query = q.into();
        self.selected = None;
        self.rebuild(cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    fn sort_by(&mut self, order: Order, cx: &mut Context<Workspace>) {
        self.reverse = if self.sort == order {
            !self.reverse
        } else {
            order != Order::Name
        };
        self.sort = order;
        self.rebuild(cx);
    }
}
impl Workspace {
    pub(crate) fn open_usage(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        self.open_usage_in(self.active, path, w, cx);
    }
    fn open_usage_in(&mut self, id: PaneId, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self
            .pane(id)
            .tabs
            .iter()
            .position(|t| t.analysis.is_some() && t.path() == path)
        {
            self.switch_tab(id, i, w, cx);
            return;
        }
        self.cancel_inline_rename(cx);
        self.activate_pane(id, w, cx);
        self.tools.maximized = false;
        self.leave_locked_path(id);
        let pane = &mut self.panes[id.index()];
        let tab = DirectoryTab::new(pane.next_id, path);
        pane.next_id += 1;
        let insert = pane.current + 1;
        pane.tabs.insert(insert, tab);
        pane.current = insert;
        self.run_usage(id, Intent::Refresh, w, cx);
    }
    pub(crate) fn run_usage(
        &mut self,
        id: PaneId,
        intent: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.panes[id.index()];
        let tab = pane.tab_mut();
        let refresh = matches!(intent, Intent::Refresh);
        let from = tab.path().to_owned();
        let Some(req) = tab.navigation.begin(intent) else {
            return;
        };
        tab.navigation.complete(req.id, true);
        let page = Analysis::navigate(tab.analysis.take(), from, &req.path, refresh);
        let cached = page.cached;
        let stop = page.stop.clone();
        let paused = page.paused.clone();
        tab.analysis = Some(page);
        pane.sync_address(w, cx);
        pane.sync_filter(w, cx);
        pane.list_focus.focus(w);
        self.sync_watch(id, w, cx);
        self.remember(w);
        cx.notify();
        if cached {
            return;
        }
        let api = self.browser.platform.clone();
        let start = cx.background_spawn(async move { Scan::open(api.as_ref(), &req.path) });
        cx.spawn(async move |weak, cx| {
            let mut state = start.await;
            loop {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                if paused.load(Ordering::Acquire) {
                    Timer::after(std::time::Duration::from_millis(120)).await;
                    continue;
                }
                let token = stop.clone();
                let (next, rows) = cx
                    .background_spawn(async move {
                        match state {
                            Ok(mut scan) => match scan.step(&token) {
                                Ok(rows) => (Ok(scan), rows),
                                Err(e) => (Err(e), Vec::new()),
                            },
                            Err(e) => (Err(e), Vec::new()),
                        }
                    })
                    .await;
                state = next;
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let done = state.as_ref().map_or(true, |scan| scan.done());
                let active = weak.update(cx, |ws, cx| {
                    let Some(page) = ws
                        .panes
                        .iter_mut()
                        .flat_map(|pane| pane.tabs.iter_mut())
                        .filter_map(|t| t.analysis.as_mut())
                        .find(|a| Arc::ptr_eq(&a.stop, &stop))
                    else {
                        return false;
                    };
                    page.busy = !done;
                    match &state {
                        Ok(scan) => {
                            if done {
                                page.finished = Some(Instant::now());
                            }
                            page.totals = scan.totals();
                            let changed = !rows.is_empty();
                            if changed {
                                page.append(rows);
                            }
                            if done && page.rows.len() >= BACKGROUND_ROWS {
                                page.rebuild(cx);
                            } else if changed
                                && page.pending.is_none()
                                && page.shown.len() < BACKGROUND_ROWS
                            {
                                page.sort()
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                            page.error = tr("仅支持本地目录统计").into()
                        }
                        Err(e) => page.error = e.to_string(),
                    }
                    cx.notify();
                    true
                });
                if !matches!(active, Ok(true)) || done {
                    return;
                }
            }
        })
        .detach()
    }
    fn usage_crumbs(&self, id: PaneId, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let tab = self.pane(id).tab();
        let mut bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(34.))
            .border_b_1()
            .border_color(p.border)
            .px_2()
            .bg(p.canvas);
        let mut crumbs = tab.path().ancestors().collect::<Vec<_>>();
        crumbs.reverse();
        let mut line = div()
            .id(("space-path", id.index()))
            .flex()
            .min_w_0()
            .flex_1()
            .items_center()
            .overflow_x_scroll();
        for (i, path) in crumbs.into_iter().enumerate() {
            let target = path.to_owned();
            let tip = target.display().to_string();
            if i > 0 {
                line = line.child(icon("chevron").size(px(12.)).text_color(p.muted))
            }
            line = line.child(
                div()
                    .id(i)
                    .flex_none()
                    .px_1()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .child(crate::tab::path_title(path))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        ws.run_usage(id, Intent::Open(target.clone()), w, cx)
                    })),
            );
        }
        let here = tab.path().to_path_buf();
        bar = bar
            .child(icon("disk").size(px(16.)).text_color(p.accent))
            .child(line);
        bar.child(
            button("usage-open", "打开文件夹")
                .ghost()
                .on_click(cx.listener(move |ws, _, w, cx| ws.new_tab_at(id, here.clone(), w, cx))),
        )
    }
    pub(crate) fn usage_view(
        &self,
        id: PaneId,
        page: &Analysis,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let totals = page.totals;
        let stopped = page.stop.load(Ordering::Acquire);
        let paused = page.paused.load(Ordering::Acquire);
        let mut actions = div()
            .flex()
            .items_center()
            .gap_2()
            .px(theme::INSET)
            .h(px(44.))
            .flex_none()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.accent)
                    .child(format!("{}  {}", tr("逻辑大小"), format_size(totals.bytes))),
            );
        if let Some(parent) = self.pane(id).tab().path().parent().map(Path::to_owned) {
            let (history, i) = self.pane(id).tab().navigation.history();
            let back = i > 0 && history[i - 1] == parent;
            actions = actions.child(
                div()
                    .id(("usage-up", id.index()))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .rounded(theme::RADIUS)
                    .p(px(4.))
                    .hover(move |d| d.bg(p.hover))
                    .child(icon("up").size(px(16.)))
                    .when(width > 550., |d| d.child(tr("返回上级")))
                    .tooltip(|w, cx| Tooltip::new(tr("返回上级")).build(w, cx))
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        ws.run_usage(
                            id,
                            if back {
                                Intent::Back
                            } else {
                                Intent::Open(parent.clone())
                            },
                            w,
                            cx,
                        )
                    })),
            );
        }
        actions = actions.child(
            div()
                .id(("usage-picker", id.index()))
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .rounded(theme::RADIUS)
                .p(px(4.))
                .hover(move |d| d.bg(p.hover))
                .child(icon("folder").size(px(16.)))
                .when(width > 650., |d| d.child(tr("切换位置")))
                .tooltip(|w, cx| Tooltip::new(tr("选择磁盘或文件夹")).build(w, cx))
                .on_click(cx.listener(move |ws, _, w, cx| ws.choose_usage(id, w, cx))),
        );
        if page.busy {
            actions = actions
                .child(
                    button("usage-pause", if paused { "继续" } else { "暂停" }).on_click(
                        cx.listener(move |ws, _, _, cx| {
                            if let Some(a) = &ws.pane(id).tab().analysis {
                                a.paused.fetch_xor(true, Ordering::AcqRel);
                                cx.notify()
                            }
                        }),
                    ),
                )
                .child(
                    button("usage-stop", "取消").on_click(cx.listener(move |ws, _, _, cx| {
                        if let Some(a) = &mut ws.panes[id.index()].tab_mut().analysis {
                            a.stop.store(true, Ordering::Release);
                            a.busy = false;
                            a.rebuild(cx);
                            cx.notify()
                        }
                    })),
                );
        } else {
            actions = actions.child(button("usage-refresh", "重新分析").on_click(
                cx.listener(move |ws, _, w, cx| ws.run_usage(id, Intent::Refresh, w, cx)),
            ));
        }
        let share = (width * 0.33).clamp(84., 300.);
        let size = if width >= 520. { 124. } else { 94. };
        let mut header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::ROW)
            .bg(p.header)
            .px(theme::INSET)
            .gap_3()
            .pr(px(20.));
        for (i, (order, label)) in [
            (Order::Name, "名称"),
            (Order::Size, "逻辑大小"),
            (Order::Share, "占比"),
        ]
        .into_iter()
        .enumerate()
        {
            let arrow = if page.sort != order {
                ""
            } else if page.reverse {
                " ↓"
            } else {
                " ↑"
            };
            header = header.child(
                div()
                    .id(("usage-sort", i))
                    .cursor_pointer()
                    .when(i == 0, |d| d.flex_1().min_w_0())
                    .when(i != 0, |d| {
                        d.w(px(if i == 1 { size } else { share })).flex_none()
                    })
                    .when(i == 1, |d| d.text_right())
                    .hover(move |d| d.text_color(p.accent))
                    .child(format!("{}{arrow}", tr(label)))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        if let Some(page) = &mut ws.panes[id.index()].tab_mut().analysis {
                            page.sort_by(order, cx);
                            cx.notify()
                        }
                    })),
            );
        }
        let status = if !page.error.is_empty() {
            page.error.clone()
        } else if page.pending.is_some() {
            tr("正在处理...").into()
        } else if stopped {
            tr("已取消, 仅显示已统计部分").into()
        } else if paused && page.busy {
            tr("已暂停").into()
        } else if page.busy {
            tr("正在统计...").into()
        } else {
            tr("统计完成").into()
        };
        let note = skipped(totals);
        let mut root = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .w_full()
            .track_focus(&self.pane(id).list_focus)
            .child(self.usage_crumbs(id, cx))
            .child(actions)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .px(theme::INSET)
                    .pb_2()
                    .text_color(p.muted)
                    .child(details_count(totals))
                    .when(page.cached, |d| {
                        d.child(div().text_color(p.muted).child(tr("缓存结果")))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.error)
                            .child(note),
                    ),
            )
            .child(header);
        if page.shown.is_empty() {
            root = root.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.muted)
                    .child(
                        if page.busy || stopped || page.pending.is_some() || !page.error.is_empty()
                        {
                            status.clone()
                        } else if page.rows.is_empty() && totals.denied == 0 && totals.skipped == 0
                        {
                            tr("此文件夹为空").into()
                        } else if page.query.is_empty() {
                            tr("没有可显示的项目").into()
                        } else {
                            tr("没有匹配项目").into()
                        },
                    ),
            );
        } else {
            let scroll = page.scroll.clone();
            let list = uniform_list(
                ("usage", id.index()),
                page.shown.len(),
                cx.processor(move |ws, range: std::ops::Range<usize>, _, cx| {
                    let Some(page) = &ws.pane(id).tab().analysis else {
                        return Vec::new();
                    };
                    range
                        .filter_map(|pos| {
                            let index = *page.shown.get(pos)?;
                            let row = &page.rows[index];
                            let folder = row.folder;
                            let ratio = row.totals.bytes as f32 / totals.bytes.max(1) as f32;
                            let path = row.path.clone();
                            let menu_path = path.clone();
                            let owner = cx.weak_entity();
                            let omitted = skipped(row.totals);
                            let tip = if omitted.is_empty() {
                                path.display().to_string()
                            } else {
                                format!("{}\n{}", path.display(), omitted)
                            };
                            let selected = page.selected == Some(index);
                            Some(
                                div()
                                    .id(index)
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .h(theme::ROW)
                                    .px(theme::INSET)
                                    .pr(px(20.))
                                    .when(pos % 2 == 1, |d| d.bg(p.alternate))
                                    .when(selected, |d| d.bg(p.selected))
                                    .hover(move |d| d.bg(p.hover))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                icon(if folder { "folder" } else { "file" })
                                                    .size(px(16.))
                                                    .text_color(if folder {
                                                        p.folder
                                                    } else {
                                                        p.muted
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(basename(&path)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(size))
                                            .flex_none()
                                            .text_right()
                                            .when(!omitted.is_empty(), |d| d.text_color(p.error))
                                            .child(if omitted.is_empty() {
                                                format_size(row.totals.bytes)
                                            } else if row.totals.files == 0 {
                                                "-".into()
                                            } else {
                                                format!("{} *", format_size(row.totals.bytes))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .w(px(share))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(div().flex_1().child(meter(ratio, p)))
                                            .child(
                                                div()
                                                    .w(px(52.))
                                                    .text_right()
                                                    .child(format!("{:.1}%", ratio * 100.)),
                                            ),
                                    )
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                    .on_click(cx.listener(move |ws, e: &ClickEvent, w, cx| {
                                        if let Some(a) =
                                            &mut ws.panes[id.index()].tab_mut().analysis
                                        {
                                            a.selected = Some(index);
                                            cx.notify()
                                        }
                                        if folder && e.click_count() == 2 {
                                            ws.run_usage(id, Intent::Open(path.clone()), w, cx)
                                        }
                                    }))
                                    .context_menu(move |m, _, _| {
                                        let owner = owner.clone();
                                        let path = menu_path.clone();
                                        m.item(PopupMenuItem::new(tr("打开所在位置")).on_click(
                                            move |_, w, cx| {
                                                let _ = owner.update(cx, |ws, cx| {
                                                    if let Some(parent) = path.parent() {
                                                        ws.new_tab_at(id, parent.into(), w, cx);
                                                        ws.panes[id.index()].tab_mut().reveal =
                                                            Some(path.clone());
                                                    }
                                                });
                                            },
                                        ))
                                    }),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(scroll.clone())
            .size_full();
            root = root.child(
                div()
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(Scrollbar::vertical(&scroll)),
            );
        }
        root.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .h(theme::FOOTER)
                .flex_none()
                .px(theme::INSET)
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .when(!page.error.is_empty(), |d| d.text_color(p.error))
                        .child(status),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.muted)
                        .child(tr("按文件长度统计, 非实际磁盘占用")),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{Analysis, CACHE_AGE, CACHE_LIMIT, Instant, Ordering, Path};
    fn complete() -> Box<Analysis> {
        let mut a = Box::<Analysis>::default();
        a.finished = Some(Instant::now());
        a.busy = false;
        a
    }
    #[test]
    fn usage_navigation_reuses_only_finished_snapshots_and_refresh_invalidates() {
        let mut old = complete();
        old.sort = super::Order::Name;
        old.reverse = false;
        old.query = "match".into();
        let mut child = Analysis::navigate(Some(old), "a".into(), Path::new("a/b"), false);
        assert!(child.busy && child.sort == super::Order::Name && !child.reverse);
        child.finished = Some(Instant::now());
        child.busy = false;
        let back = Analysis::navigate(Some(child), "a/b".into(), Path::new("a"), false);
        assert!(back.cached && !back.busy && back.sort == super::Order::Name && !back.reverse);
        assert_eq!(back.query, "match");
        let new = Analysis::navigate(Some(back), "a".into(), Path::new("a"), true);
        assert!(new.busy && !new.cached && new.cache.is_empty());
        for case in 0..7 {
            let mut a = complete();
            match case {
                0 => a.finished = Instant::now().checked_sub(CACHE_AGE),
                1 => a.error = "error".into(),
                2 => a.stop.store(true, Ordering::Release),
                3 => a.bytes = CACHE_LIMIT + 1,
                4 => a.totals.denied = 1,
                5 => a.pending = Some(Default::default()),
                _ => a.busy = true,
            }
            let next = Analysis::navigate(Some(a), "a".into(), Path::new("b"), false);
            assert!(next.cache.is_empty());
        }
    }
    #[test]
    fn active_sort_keeps_rows_shared_and_rejects_obsolete_filters() {
        let mut page = complete();
        let item = |name: &str| super::Usage {
            path: name.into(),
            folder: false,
            totals: Default::default(),
        };
        page.append(vec![item("a"), item("b")]);
        let snapshot = page.rows.clone();
        page.pending = Some(Default::default());
        page.append(vec![item("c")]);
        assert!(std::sync::Arc::ptr_eq(&snapshot, &page.rows));
        drop(snapshot);
        assert!(!page.finish_rebuild(vec![1, 0]));
        assert_eq!(page.shown, vec![1, 0, 2]);
        page.pending = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )));
        assert!(page.finish_rebuild(vec![0]));
        assert_eq!(page.shown, vec![1, 0, 2]);
        assert!(page.pending.is_none());
        assert!(page.queued.is_empty());
    }
    #[test]
    fn bounded_history_has_no_nested_caches() {
        let mut a = complete();
        for i in 0..12 {
            a.busy = false;
            a.finished = Some(Instant::now());
            a = Analysis::navigate(
                Some(a),
                i.to_string().into(),
                Path::new(&(i + 1).to_string()),
                false,
            );
        }
        assert_eq!(a.cache.len(), 8);
        assert!(a.cache.iter().all(|(_, p)| p.cache.is_empty()));
    }
}
