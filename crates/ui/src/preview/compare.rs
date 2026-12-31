//! 两个预览视图共用独立窗口, 共享缩放但各自持有读取任务和焦点
use super::*;
mod lines;
mod selection;
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
mod word;
use gpui::{Entity, UniformListScrollHandle};
use gpui_component::scroll::{Scrollbar, ScrollbarShow};
use xfm_core::{Kind, tr};
use xfm_preview::document::compare::{Diff, LIMIT};

fn ext(item: &Entry) -> String {
    item.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn text_candidate(item: &Entry) -> bool {
    let suffix = ext(item);
    xfm_preview::document::supports(&suffix)
        || (!xfm_preview::is_image(item)
            && suffix != "pdf"
            && !xfm_preview::supports_package(&suffix)
            && xfm_core::office_family(&suffix).is_none()
            && !xfm_preview::font::supports(&item.path)
            && xfm_preview::media::playback_mime(&suffix).is_none())
}

pub(super) fn eligible(left: &Entry, right: &Entry) -> bool {
    let usable = |item: &Entry| {
        !item.symlink
            && item.path.is_absolute()
            && !item
                .details
                .attributes()
                .is_some_and(|a| a.link || a.offline)
    };
    if !usable(left) || !usable(right) || left.kind != right.kind {
        return false;
    }
    left.kind == Kind::Directory
        || (left.kind == Kind::File
            && ([left, right].iter().all(|item| {
                let suffix = ext(item);
                xfm_preview::is_image(item)
                    || xfm_preview::document::supports(&suffix)
                    || suffix == "pdf"
                    || xfm_core::office_family(&suffix).is_some()
            }) || [left, right].iter().all(|item| text_candidate(item))))
}

impl Workspace {
    pub(super) fn compare_selected(
        &mut self,
        files: [Entry; 2],
        origin: Origin,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resume = (files.clone(), origin.clone());
        if self.protect_zip(false, w, cx, move |ws, w, cx| {
            ws.compare_selected(resume.0, resume.1, w, cx)
        }) {
            return;
        }
        self.close_preview(cx);
        let parent = w.window_handle();
        let owner = cx.weak_entity();
        let platform = self.browser.platform.clone();
        let prefs = self.desktop.preview;
        let numbers = line_numbers(self);
        let initial = Layout::Compare.opening(Layout::Compare.saved(self), None, w, cx);
        cx.defer(move |cx| {
            let Some(main) = owner.upgrade() else { return };
            if main.read(cx).privacy.active() {
                return;
            }
            let title = tr("双文件比较");
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                window_bounds: Some(initial),
                window_min_size: Some(Layout::Compare.minimum()),
                ..Default::default()
            };
            let child = cx.open_window(options, move |win, cx| {
                let folders = files.iter().all(|e| e.kind == Kind::Directory);
                let images = !folders && files.iter().all(xfm_preview::is_image);
                let word = files
                    .iter()
                    .all(|e| xfm_core::office_family(&ext(e)) == Some("docx"));
                let texts = !word && !folders && !images && files.iter().all(text_candidate);
                let side = files.map(|entry| {
                    let view = cx.new(|cx| {
                        if let Some(lease) = xfm_filesystem::remote::object::cache::pin(&entry.path)
                        {
                            cx.on_release(move |_, _| drop(lease)).detach();
                        }
                        let mut view = Preview::new(
                            owner.clone(),
                            parent,
                            origin.clone(),
                            entry,
                            platform.clone(),
                            numbers,
                            cx,
                        );
                        view.prefs = prefs;
                        view.pane = Some(Default::default());
                        view.comparing = true;
                        view
                    });
                    if !texts {
                        view.update(cx, |v, cx| v.load(false, win, cx));
                    }
                    view
                });
                let pair = cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(win);
                    let mut watch: Vec<Subscription> = if images || word || folders {
                        (0..2)
                            .map(|i| {
                                cx.observe_in(
                                    &side[i],
                                    win,
                                    move |pair: &mut Pair, view, win, cx| {
                                        if word {
                                            pair.word_changed(i, cx);
                                        } else if view.read(cx).compare_gesture.replace(false) {
                                            pair.synchronize(i, win, cx);
                                        }
                                    },
                                )
                            })
                            .collect()
                    } else {
                        vec![]
                    };
                    watch.push(cx.observe_window_bounds(win, move |_: &mut Pair, win, cx| {
                        Layout::Compare.save(&owner, parent, win, cx);
                    }));
                    Pair {
                        side,
                        focus,
                        images,
                        folders,
                        word,
                        selection: Default::default(),
                        started: false,
                        followed: [None; 2],
                        last: Default::default(),
                        wrap: true,
                        columns: 0,
                        lines: Default::default(),
                        horizontal: Default::default(),
                        reflow: None,
                        life: Arc::new(()),
                        ticket: None,
                        linked: images || word || folders,
                        swapped: false,
                        _watch: watch,
                        diff: None,
                        loading: texts || word,
                        originals: !texts,
                        position: None,
                        scroll: Default::default(),
                        views_loaded: !texts,
                    }
                });
                if texts {
                    pair.update(cx, |pair, cx| pair.compare_text(platform, cx));
                }
                cx.new(|cx| gpui_component::Root::new(pair, win, cx))
            });
            main.update(cx, |ws, cx| match child {
                Ok(handle) => ws.preview_handle = Some(handle),
                Err(e) => ws.shell_menu_feedback(
                    &xfm_core::i18n::render("无法打开预览: {e}", &[e.to_string()]),
                    cx,
                ),
            });
        });
    }
}

struct Pair {
    side: [Entity<Preview>; 2],
    focus: FocusHandle,
    images: bool,
    folders: bool,
    word: bool,
    selection: selection::Selection,
    started: bool,
    followed: [Option<(usize, f32)>; 2],
    last: std::rc::Rc<std::cell::Cell<[Pixels; 2]>>,
    wrap: bool,
    columns: usize,
    lines: lines::Lines,
    horizontal: [gpui::ScrollHandle; 2],
    reflow: Option<Task<()>>,
    life: Arc<()>,
    ticket: Option<Arc<()>>,
    linked: bool,
    swapped: bool,
    _watch: Vec<Subscription>,
    diff: Option<Arc<Diff>>,
    loading: bool,
    originals: bool,
    views_loaded: bool,
    position: Option<usize>,
    scroll: UniformListScrollHandle,
}

impl Pair {
    fn synchronize(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.linked {
            return;
        }
        let src = self.side[i].read(cx);
        if self.folders {
            if let Some(progress) = src.wall_progress() {
                self.side[1 - i].update(cx, |v, cx| v.follow_wall(progress, cx));
            }
            return;
        }
        let Some((sw, sh)) = src.source else {
            return;
        };
        let dst = self.side[1 - i].read(cx);
        let Some((tw, th)) = dst.source else {
            return;
        };
        let zoom = src.zoom;
        let offset = point(
            src.offset.x * (tw as f32 / sw.max(1) as f32),
            src.offset.y * (th as f32 / sh.max(1) as f32),
        );
        if dst.zoom == zoom
            && (dst.offset.x - offset.x).abs() < px(0.5)
            && (dst.offset.y - offset.y).abs() < px(0.5)
        {
            return;
        }
        self.side[1 - i].update(cx, |dst, cx| {
            dst.zoom_to(zoom, w, cx);
            dst.offset = offset;
            dst.compare_gesture.set(false);
        });
    }

    fn compare_text(&self, platform: Arc<dyn xfm_platform::Platform>, cx: &mut Context<Self>) {
        let known = self
            .side
            .each_ref()
            .map(|v| xfm_preview::document::supports(&ext(&v.read(cx).entry)));
        let paths = self.side.each_ref().map(|v| v.read(cx).entry.path.clone());
        let life = Arc::downgrade(&self.life);
        let job = cx.background_spawn(async move {
            let stop = || life.strong_count() == 0;
            let read = |path: &std::path::Path| {
                if stop()
                    || platform.preview_summary_access(path) != xfm_platform::PreviewAccess::Local
                {
                    return None;
                }
                xfm_filesystem::preview::read_preview(platform.as_ref(), path, LIMIT, stop).ok()
            };
            Diff::from_preview_until(read(&paths[0])?, read(&paths[1])?, known, &stop).map(Arc::new)
        });
        cx.spawn(async move |weak, cx| {
            let diff = job.await;
            let _ = weak.update(cx, |pair, cx| {
                pair.loading = false;
                pair.diff = diff;
                pair.jump(false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn jump(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(diff) = self.diff.as_ref().filter(|d| !d.changes.is_empty()) else {
            return;
        };
        let n = diff.changes.len();
        let pos = match (self.position, back) {
            (Some(i), true) => (i + n - 1) % n,
            (Some(i), false) => (i + 1) % n,
            (None, true) => n - 1,
            (None, false) => 0,
        };
        self.position = Some(pos);
        self.reveal();
        cx.notify();
    }

    fn row(&self, idx: usize, diff: &Diff, p: theme::Palette, cx: &Context<Self>) -> gpui::Div {
        let visual = &self.lines.rows[idx];
        let first = idx == self.lines.first[visual.logical];
        let changed = diff.changes.binary_search(&visual.logical).ok();
        let active = changed.is_some() && changed == self.position;
        let mut line = div().flex().w_full().h(px(24.)).text_size(px(13.));
        for side in self.order() {
            let content = diff.line(visual.logical, side);
            let color = if side == 0 { p.error } else { p.code };
            let n = content.unwrap_or_default().0;
            let offset = self.horizontal[side].offset().x;
            let (piece, shift, byte) = self.lines.piece(
                visual,
                side,
                diff,
                offset,
                self.horizontal[side].bounds().size.width,
            );
            let prefix = match (changed, side) {
                (None, _) => "",
                (Some(_), 0) => "- ",
                _ => "+ ",
            };
            let label = if first && n > 0 {
                format!("{prefix}{n}")
            } else {
                String::new()
            };
            line = line.child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .border_r_1()
                    .border_color(p.border)
                    .when(changed.is_some(), |d| {
                        d.bg(if n == 0 {
                            p.chrome
                        } else {
                            color.opacity(if active { 0.29 } else { 0.13 })
                        })
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(67.))
                            .pr(px(7.))
                            .text_right()
                            .text_color(if changed.is_some() { color } else { p.muted })
                            .child(label),
                    )
                    .when_some(diff.line_start(visual.logical, side), |d, base| {
                        d.child(self.selectable_piece(
                            selection::Span {
                                side,
                                start: base + byte,
                                text: piece,
                                left: px(8.) + offset + shift,
                            },
                            p,
                            cx,
                        ))
                    }),
            );
        }
        line
    }

    fn order(&self) -> [usize; 2] {
        if self.swapped { [1, 0] } else { [0, 1] }
    }
}
impl Render for Pair {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let action = |id: &'static str, name: &'static str, on: bool| {
            div()
                .id(id)
                .flex_none()
                .cursor_pointer()
                .px(px(8.))
                .py(px(3.))
                .rounded(theme::RADIUS)
                .when(on, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |d| d.bg(p.hover).text_color(p.accent))
                .child(tr(name))
        };
        let mut toolbar = div()
            .flex()
            .items_center()
            .w_full()
            .h(px(35.))
            .flex_none()
            .gap(px(3.))
            .px(px(8.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border);
        if self.folders {
            toolbar = toolbar.child(action("sync-folders", "同步滚动", self.linked).on_click(
                cx.listener(|v, _, w, cx| {
                    v.linked = !v.linked;
                    v.synchronize(v.order()[0], w, cx);
                    cx.notify();
                }),
            ));
        }
        if self.images {
            toolbar = toolbar
                .child(
                    action("link", "同步缩放", self.linked).on_click(cx.listener(|v, _, w, cx| {
                        v.linked = !v.linked;
                        v.synchronize(v.order()[0], w, cx);
                        cx.notify();
                    })),
                )
                .child(
                    action("fit", "适应窗口", false).on_click(cx.listener(|v, _, w, cx| {
                        for view in &v.side {
                            view.update(cx, |s, cx| s.zoom_to(None, w, cx));
                        }
                    })),
                );
        }
        if self.word && self.originals {
            toolbar = toolbar
                .child(
                    action("sync", "同步滚动", self.linked).on_click(cx.listener(|v, _, _, cx| {
                        v.linked = !v.linked;
                        v.followed = [None; 2];
                        if v.linked {
                            let i = v.order()[0];
                            v.last.set(if i == 0 {
                                [px(1.), px(0.)]
                            } else {
                                [px(0.), px(1.)]
                            });
                            v.word_changed(i, cx);
                        }
                        cx.notify();
                    })),
                )
                .child(
                    div()
                        .text_color(p.muted)
                        .child(if let Some(diff) = &self.diff {
                            format!("{}  {}", tr("差异行"), diff.changes.len())
                        } else if self.loading {
                            tr("正在加载").to_string()
                        } else {
                            tr("无法比较正文").to_string()
                        }),
                );
        }
        if !self.originals {
            self.layout_lines(f32::from(w.viewport_size().width), cx);
        }
        if !self.originals
            && let Some(diff) = &self.diff
        {
            let count = diff.changes.len();
            toolbar = toolbar
                .child(div().text_color(p.muted).child(if count == 0 {
                    tr("文本相同").into()
                } else {
                    format!(
                        "{}  {} / {}",
                        tr("差异行"),
                        self.position.map_or(0, |i| i + 1),
                        count
                    )
                }))
                .when(count > 0, |d| {
                    d.child(
                        action("prev", "上一处", false)
                            .on_click(cx.listener(|v, _, _, cx| v.jump(true, cx))),
                    )
                    .child(
                        action("next", "下一处", false)
                            .on_click(cx.listener(|v, _, _, cx| v.jump(false, cx))),
                    )
                });
        }
        toolbar = toolbar.child(div().flex_1());
        if !self.originals && self.diff.is_some() {
            if self.selection.selected() {
                toolbar = toolbar.child(
                    action("copy-selection", "复制", false)
                        .on_click(cx.listener(|v, _, _, cx| v.copy_selection(cx))),
                );
            }
            toolbar = toolbar.child(action("wrap", "自动换行", self.wrap).on_click(cx.listener(
                |v, _, _, cx| {
                    v.wrap = !v.wrap;
                    cx.notify();
                },
            )));
        }
        if self.diff.is_some() || (!self.originals && !self.loading) {
            toolbar = toolbar.child(
                action(
                    "text-mode",
                    if self.originals {
                        "显示差异"
                    } else {
                        "查看原文"
                    },
                    false,
                )
                .on_click(cx.listener(|v, _, win, cx| {
                    v.selection.dragging = false;
                    v.originals = !v.originals;
                    if !v.views_loaded {
                        for s in &v.side {
                            s.update(cx, |s, cx| s.load(false, win, cx));
                        }
                        v.views_loaded = true;
                    }
                    v.focus.focus(win);
                    cx.notify();
                })),
            );
        }
        let compact =
            self.originals && !self.folders && !self.word && !self.images && self.diff.is_none();
        let swap = action("swap", "交换位置", false).on_click(cx.listener(|v, _, _, cx| {
            v.swapped = !v.swapped;
            cx.notify();
        }));
        let mut header = div()
            .w_full()
            .h(px(33.))
            .flex_none()
            .flex()
            .border_b_1()
            .border_color(p.border);
        for side in self.order() {
            let entry = &self.side[side].read(cx).entry;
            let label = entry.name().to_string_lossy().into_owned();
            header = header.child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .border_r_1()
                    .border_color(p.border)
                    .child(crate::icons::file::entry(entry, p).size(px(16.)))
                    .child(
                        div()
                            .truncate()
                            .flex_1()
                            .min_w_0()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .when_some(entry.size, |d, s| {
                        d.child(div().text_color(p.muted).child(format_size(s)))
                    }),
            );
        }
        let mut body = div()
            .relative()
            .flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_hidden();
        if self.originals {
            for i in self.order() {
                body = body.child(
                    div()
                        .id(("comparison", i))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(p.border)
                        .child(self.side[i].clone()),
                );
            }
            if self.word && self.linked {
                body = self.track_word(body, cx);
            }
        } else if let Some(diff) = self.diff.clone()
            && !self.lines.rows.is_empty()
        {
            let list = gpui::uniform_list(
                "comparison-lines",
                self.lines.rows.len(),
                cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                    range.map(|i| v.row(i, &diff, p, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scroll.clone())
            .size_full();
            let weak = cx.weak_entity();
            let selected = self.selection.selected();
            body = body
                .flex_col()
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|v, _, _, _| v.selection.dragging = false),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .pr(px(11.))
                        .child(
                            div()
                                .size_full()
                                .child(list)
                                .context_menu(move |menu, _, _| {
                                    let weak = weak.clone();
                                    menu.item(
                                        PopupMenuItem::new(tr("复制"))
                                            .disabled(!selected)
                                            .on_click(move |_, w, cx| {
                                                let _ = weak.update(cx, |v, cx| {
                                                    v.focus.focus(w);
                                                    v.copy_selection(cx)
                                                });
                                            }),
                                    )
                                }),
                        )
                        .child(div().absolute().inset_0().child(
                            Scrollbar::vertical(&self.scroll).scrollbar_show(ScrollbarShow::Always),
                        )),
                );
            if !self.wrap {
                let mut bars = div()
                    .w_full()
                    .flex()
                    .flex_none()
                    .h(px(15.))
                    .pr(px(11.))
                    .bg(p.chrome);
                for side in self.order() {
                    let handle = &self.horizontal[side];
                    bars = bars.child(
                        div().flex_1().min_w_0().h_full().pl(px(67.)).child(
                            div()
                                .relative()
                                .size_full()
                                .child(
                                    div()
                                        .id(("pan", side))
                                        .size_full()
                                        .overflow_x_scroll()
                                        .track_scroll(handle)
                                        .child(div().h(px(1.)).w(px(
                                            20. + self.lines.widths[side] as f32 * lines::ADVANCE
                                        ))),
                                )
                                .child(
                                    div().absolute().inset_0().child(
                                        Scrollbar::horizontal(handle)
                                            .id(("pan-bar", side))
                                            .scrollbar_show(ScrollbarShow::Always),
                                    ),
                                ),
                        ),
                    );
                }
                body = body.child(bars);
            }
        } else {
            body = body
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .child(tr(if self.loading || self.diff.is_some() {
                    "正在加载"
                } else {
                    "仅比较本地文本, 每个文件最多 4 MiB 和 10 万行"
                }));
        }
        if compact {
            header = header.items_center().bg(p.chrome).child(swap);
        } else {
            toolbar = toolbar.child(swap);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.text)
            .font_family(theme::FONT)
            .text_size(theme::BODY_TEXT)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, win, cx| {
                if !v.focus.is_focused(win)
                    && !v.side.iter().any(|s| s.read(cx).focus.is_focused(win))
                {
                    return;
                }
                let key = e.keystroke.key.as_str();
                let mods = e.keystroke.modifiers;
                let primary = mods.control || cfg!(target_os = "macos") && mods.platform;
                if !v.originals
                    && primary
                    && !mods.alt
                    && !mods.shift
                    && let Some(diff) = v.diff.as_ref()
                {
                    match key {
                        "c" => v.copy_selection(cx),
                        "a" => {
                            v.selection.select_all(diff);
                            cx.notify();
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    return;
                }
                if !v.originals && key == "f3" {
                    v.jump(mods.shift, cx);
                    cx.stop_propagation();
                }
                if mods == Default::default() && matches!(key, "escape" | "space") && !e.is_held {
                    if v.folders
                        && let Some(side) = v
                            .side
                            .iter()
                            .find(|s| s.read(cx).focus.is_focused(win) && s.read(cx).album_single())
                    {
                        side.update(cx, |view, cx| view.back_to_wall(win, cx));
                    } else {
                        win.remove_window();
                    }
                    cx.stop_propagation();
                }
            }))
            .when(!compact, |d| d.child(toolbar))
            .child(header)
            .child(body)
    }
}
