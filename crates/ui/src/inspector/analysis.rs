//! 分析标签页只保留统计快照, 不提供普通文件操作的源或目标.
use super::*;
use crate::tab::DirectoryTab;
use gpui_component::{
    menu::{ContextMenuExt, PopupMenuItem},
    scroll::Scrollbar,
};
use inspect::{Scan, Totals, Usage};
use xfm_core::Intent;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Name,
    Size,
    Share,
}

pub(crate) struct Analysis {
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    totals: Totals,
    rows: Vec<Usage>,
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
            stop: Arc::default(),
            paused: Arc::default(),
            totals: Totals::default(),
            rows: vec![],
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
    }
}
fn by_name(a: &Usage, b: &Usage) -> std::cmp::Ordering {
    xfm_core::compare_names_naturally(
        a.path.file_name().unwrap_or_default(),
        b.path.file_name().unwrap_or_default(),
    )
}
impl Analysis {
    fn sort(&mut self) {
        let rows = &self.rows;
        self.shown.sort_unstable_by(|i, j| {
            let (a, b) = (&rows[*i], &rows[*j]);
            let order = if self.sort == Order::Name {
                by_name(a, b)
            } else {
                a.totals.bytes.cmp(&b.totals.bytes)
            };
            (if self.reverse { order.reverse() } else { order }).then_with(|| by_name(a, b))
        })
    }
    fn append(&mut self, rows: Vec<Usage>) {
        let base = self.rows.len();
        self.rows.extend(rows);
        self.include_from(base);
    }
    fn include_from(&mut self, base: usize) {
        let q = self.query.to_lowercase();
        self.shown.extend(
            (base..self.rows.len()).filter(|i| {
                q.is_empty() || basename(&self.rows[*i].path).to_lowercase().contains(&q)
            }),
        );
    }
    pub(crate) fn filter(&mut self, q: &str) {
        if self.query == q {
            return;
        }
        self.query = q.into();
        self.selected = None;
        self.shown.clear();
        self.include_from(0);
        self.sort();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    fn sort_by(&mut self, order: Order) {
        self.reverse = if self.sort == order {
            !self.reverse
        } else {
            order != Order::Name
        };
        self.sort = order;
        self.sort();
    }
}
impl Workspace {
    pub(crate) fn open_usage(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let id = self.active;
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
        let Some(req) = tab.navigation.begin(intent) else {
            return;
        };
        tab.navigation.complete(req.id, true);
        let mut page = Box::<Analysis>::default();
        if let Some(old) = &tab.analysis {
            page.sort = old.sort;
            page.reverse = old.reverse;
            if refresh {
                page.query = old.query.clone()
            }
        }
        let stop = page.stop.clone();
        let paused = page.paused.clone();
        tab.analysis = Some(page);
        pane.sync_address(w, cx);
        pane.sync_filter(w, cx);
        pane.list_focus.focus(w);
        self.sync_watch(id, w, cx);
        self.remember(w);
        cx.notify();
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
                            page.totals = scan.totals();
                            page.append(rows);
                            if done || page.shown.len() < 4096 {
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
                            a.sort();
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
                            page.sort_by(order);
                            cx.notify()
                        }
                    })),
            );
        }
        let status = if !page.error.is_empty() {
            page.error.clone()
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
                    .child(if page.busy || stopped || !page.error.is_empty() {
                        status.clone()
                    } else {
                        tr("没有匹配项目").into()
                    }),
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
