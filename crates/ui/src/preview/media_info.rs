//! 媒体信息独立读取.自动摘要等播放器就绪, 不占用播放控件区域.
use super::*;
use gpui_component::tooltip::Tooltip;
use std::{
    ops::Range,
    time::{Duration, Instant},
};
use xfm_core::tr;
use xfm_preview::media_info::{Report, Standby, prepare};

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    pub(super) allowed: bool,
    standby: Option<(Task<Option<Standby>>, Task<()>)>,
    dismissed: bool,
    pending: Option<(Arc<()>, Task<()>)>,
    failed: bool,
    data: Option<Arc<Report>>,
    cache: std::collections::VecDeque<(Entry, Instant, Arc<Report>)>,
    rows: Vec<(usize, Option<usize>)>,
    folded: Vec<bool>,
}
impl State {
    pub(super) fn shows_report(&self, auto: bool) -> bool {
        self.data.is_some() && (self.open || (auto && !self.dismissed))
    }
    pub(super) fn reset(&mut self) {
        let cache = std::mem::take(&mut self.cache);
        *self = Self {
            cache,
            open: self.open,
            ..Self::default()
        };
    }
    pub(super) fn auto_changed(&mut self) {
        self.dismissed = false;
        if !self.open {
            let allowed = self.allowed;
            self.reset();
            self.allowed = allowed;
        }
    }
    fn close(&mut self) {
        self.standby = None;
        self.open = false;
        self.dismissed = true;
        self.pending = None;
        self.failed = false;
    }
    fn set(&mut self, data: Arc<Report>) {
        self.folded = vec![false; data.groups.len()];
        self.data = Some(data);
        self.rebuild();
    }
    fn rebuild(&mut self) {
        self.rows.clear();
        if let Some(report) = &self.data {
            for (i, g) in report.groups.iter().enumerate() {
                self.rows.push((i, None));
                if !self.folded[i] {
                    self.rows.extend((0..g.fields.len()).map(|j| (i, Some(j))));
                }
            }
        }
    }
    fn reuse(&mut self, e: &Entry) -> bool {
        self.cache
            .retain(|(_, t, _)| t.elapsed() < Duration::from_secs(30));
        if let Some((_, _, data)) = self
            .cache
            .iter()
            .find(|(f, _, _)| e.path == f.path && e.size == f.size && e.modified == f.modified)
        {
            self.set(data.clone());
            return true;
        }
        false
    }
}
impl Preview {
    pub(super) fn media_info_available(&self) -> bool {
        // 固定窗格沿用普通窗口布局, 媒体类型取自当前条目.
        matches!(
            if self.pane.is_some() {
                Layout::for_file(&self.entry, &self.origin)
            } else {
                self.layout
            },
            Layout::Video | Layout::Audio
        ) && !self.device_file()
            && !self.entry.symlink
            && !self
                .entry
                .details
                .attributes()
                .is_some_and(|a| a.offline || a.link)
            && !matches!(self.origin, Origin::Station(StationSource::Clipboard(_)))
    }
    pub(super) fn toggle_media_info(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(win);
        if self.media_info.open {
            self.close_media_info(win, cx);
        } else {
            if self.layout == Layout::Audio && self.pane.is_none() {
                self.expand_audio(win, cx);
            }
            self.media_info.open = true;
            self.media_info.failed = false;
        }
        cx.notify();
    }
    fn close_media_info(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.media_info.close();
        if let Some(old) = self.sizing.audio_restore.take()
            && self.sizing.at_target(win)
            && !win.is_maximized()
            && !win.is_fullscreen()
        {
            self.sizing.automatic = Some(old);
            self.resize_after_event(old, win, cx);
        }
    }
    // 鼠标指向信息按钮时只预启动空白进程, 不交付路径.切换预览时随 State 回收.
    fn prepare_media_info(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.media_info;
        if state.data.is_some()
            || state.pending.is_some()
            || state.open
            || state.standby.is_some()
            || self.network.remote
            || self.network.held
            || self.network.offer
            || !self
                .owner
                .read_with(cx, |o, _| !o.privacy.active())
                .unwrap_or(false)
        {
            return;
        }
        let proc = cx.background_spawn(async { prepare() });
        let expiry = cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = weak.update(cx, |this, _| this.media_info.standby = None);
        });
        state.standby = Some((proc, expiry));
    }
    fn request_media_info(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        let ready = self
            .media
            .as_ref()
            .is_some_and(|player| player.info_ready());
        #[cfg(target_os = "macos")]
        let ready = self.embedded.is_some();
        #[cfg(not(any(windows, target_os = "macos")))]
        let ready = false;
        let state = &mut self.media_info;
        if !state.allowed || state.failed || state.pending.is_some() || state.data.is_some() {
            return;
        }
        if !state.open && (self.network.remote || !ready) {
            return;
        }
        let local =
            !self.network.remote && self.entry.modified.is_some() && self.entry.size.is_some();
        if local && state.reuse(&self.entry) {
            state.standby = None;
            return;
        }
        let serial = self.serial;
        let owner = self.owner.clone();
        let entry = self.entry.clone();
        let token = Arc::new(());
        let check = Arc::downgrade(&token);
        let manual = state.open;
        let mut standby = state.standby.take().map(|(proc, _)| proc);
        let work = cx.spawn(async move |weak, cx| {
            if !manual {
                // 保留自动摘要的稳定期, 让进程启动时间与最后 40ms 重叠.
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                if standby.is_none() {
                    standby = Some(cx.background_spawn(async { prepare() }));
                }
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
            }
            let ready = if let Some(proc) = standby {
                proc.await
            } else {
                None
            };
            if check.strong_count() == 0
                || !owner
                    .read_with(cx, |o, _| !o.privacy.active())
                    .unwrap_or(false)
            {
                return;
            }
            let live = check.clone();
            let data = cx
                .background_spawn(async move {
                    xfm_preview::media_info::read(&entry.path, live, ready).map(Arc::new)
                })
                .await;
            if check.strong_count() == 0 {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                if serial != this.serial {
                    return;
                }
                let state = &mut this.media_info;
                state.pending = None;
                if let Some(data) = data {
                    if local {
                        state.cache.truncate(5);
                        state
                            .cache
                            .push_front((this.entry.clone(), Instant::now(), data.clone()));
                    }
                    state.set(data);
                } else {
                    state.failed = true;
                }
                cx.notify();
            });
        });
        state.pending = Some((token, work));
    }
    pub(super) fn media_info_button(
        &self,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id("media-info")
            .flex_none()
            .p(px(4.))
            .cursor_pointer()
            .rounded(theme::RADIUS)
            .when(self.media_info.open, |d| {
                d.bg(p.selected).text_color(p.accent)
            })
            .hover(move |d| d.bg(p.hover))
            .child(icon("info").size(px(15.)))
            .tooltip(|w, c| Tooltip::new(tr("媒体信息 (I)")).build(w, c))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered {
                    this.prepare_media_info(cx);
                }
            }))
            .on_click(cx.listener(|this, _, win, cx| this.toggle_media_info(win, cx)))
    }
    fn copy_media_info(
        &mut self,
        id: u64,
        group: Option<usize>,
        field: Option<usize>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.serial != id
            || self.dock_confirm
            || win.has_active_dialog(cx)
            || !self.media_info_available()
        {
            return;
        }
        let Some(data) = &self.media_info.data else {
            return;
        };
        let text = match group {
            None => data.full.clone(),
            Some(i) => {
                let Some(g) = data.groups.get(i) else {
                    return;
                };
                if let Some(j) = field {
                    let Some((_, s)) = g.fields.get(j) else {
                        return;
                    };
                    s.clone()
                } else {
                    g.text()
                }
            }
        };
        self.copy_metadata(text, win, cx);
    }
    fn media_row(
        &self,
        index: usize,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let serial = self.serial;
        let state = &self.media_info;
        let &(i, field) = state.rows.get(index)?;
        let g = state.data.as_ref()?.groups.get(i)?;
        let row = div()
            .id(("media-field", index))
            .flex()
            .w_full()
            .h(px(23.))
            .px(theme::GAP)
            .gap(theme::GAP)
            .items_center()
            .cursor_pointer()
            .hover(move |d| d.bg(p.hover));
        if let Some(j) = field {
            let (key, value) = g.fields.get(j)?;
            let tip = format!("{}\n{}", value, tr("点击复制此项"));
            return Some(
                row.child(
                    div()
                        .text_color(p.muted)
                        .w(px(112.))
                        .truncate()
                        .child(label(key)),
                )
                .child(div().flex_1().min_w_0().truncate().child(value.clone()))
                .tooltip(move |w, c| Tooltip::new(tip.clone()).build(w, c))
                .on_click(cx.listener(move |this, _, win, cx| {
                    this.copy_media_info(serial, Some(i), Some(j), win, cx)
                }))
                .into_any_element(),
            );
        }
        let collapsed = state.folded[i];
        let (name, num) = g.name.split_once(' ').unwrap_or((&g.name, ""));
        Some(
            row.bg(p.selected)
                .child(
                    div()
                        .id(("media-group", i))
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .flex_1()
                        .h_full()
                        .child(icon(if collapsed { "chevron" } else { "down" }).size(px(12.)))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("{} {num}", label(name))),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.serial == serial
                                && let Some(v) = this.media_info.folded.get_mut(i)
                            {
                                *v = !*v;
                                this.media_info.rebuild();
                                cx.notify();
                            }
                        })),
                )
                .child(
                    div()
                        .id(("copy-video-group", i))
                        .p(px(3.))
                        .hover(move |d| d.text_color(p.accent))
                        .child(icon("copy").size(px(13.)))
                        .tooltip(|w, c| Tooltip::new(tr("复制本组")).build(w, c))
                        .on_click(cx.listener(move |this, _, win, cx| {
                            this.copy_media_info(serial, Some(i), None, win, cx)
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn media_info_stage(
        &mut self,
        stage: gpui::Div,
        p: theme::Palette,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let full = self.media_info.open;
        if !full && (!self.prefs.auto_media_info || self.media_info.dismissed) {
            return stage;
        }
        if self.network.held
            || self.network.offer
            || !self
                .owner
                .read_with(cx, |o, _| !o.privacy.active())
                .unwrap_or(false)
        {
            return stage;
        }
        self.request_media_info(cx);
        let state = &self.media_info;
        if !full && state.data.is_none() {
            return stage;
        }
        let serial = self.serial;
        let right = full && self.pane.is_none() && win.viewport_size().width >= px(740.);
        let panel = div()
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.chrome)
            .border_color(p.line)
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .text_color(p.text)
            .text_size(px(12.))
            .when_else(
                right,
                |d| d.w(px(302.)).h_full().border_l_1(),
                |d| {
                    d.w_full().border_t_1().when_else(
                        full,
                        |d| d.h(gpui::relative(0.44)),
                        |d| d.h(px(30.)),
                    )
                },
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, win, cx| {
                    this.focus.focus(win);
                    cx.stop_propagation();
                }),
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let title = if let Some((message, _)) = &self.notice {
            (*message).to_owned()
        } else if full {
            "MediaInfo".to_owned()
        } else {
            state
                .data
                .as_ref()
                .map(|d| d.summary.join("  |  "))
                .unwrap_or_default()
        };
        let tip = if full {
            tr("媒体信息 (I)").to_owned()
        } else {
            format!("{title}\n{}", tr("媒体信息 (I)"))
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .px(theme::GAP)
            .gap(theme::GAP)
            .h(px(28.))
            .child(
                div()
                    .id("media-summary")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .when(full, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(title)
                    .hover(move |d| d.text_color(p.accent))
                    .tooltip(move |w, c| Tooltip::new(tip.clone()).build(w, c))
                    .on_click(cx.listener(|this, _, win, cx| this.toggle_media_info(win, cx))),
            )
            .when(state.data.is_some(), |d| {
                d.child(
                    div()
                        .id("copy-media-report")
                        .cursor_pointer()
                        .p(px(3.))
                        .hover(move |d| d.bg(p.hover))
                        .child(icon("copy").size(px(14.)))
                        .tooltip(|w, c| Tooltip::new(tr("复制完整 MediaInfo")).build(w, c))
                        .on_click(cx.listener(move |this, _, win, cx| {
                            this.copy_media_info(serial, None, None, win, cx)
                        })),
                )
            })
            .child(
                div()
                    .id("close-media-report")
                    .cursor_pointer()
                    .p(px(3.))
                    .hover(move |d| d.bg(p.hover))
                    .child(icon("close").size(px(14.)))
                    .tooltip(|w, c| Tooltip::new(tr("关闭")).build(w, c))
                    .on_click(cx.listener(|this, _, win, cx| {
                        this.close_media_info(win, cx);
                        cx.notify();
                    })),
            );
        let panel = panel.child(header).when(full, |d| {
            if state.data.is_none() {
                return d.child(div().px(theme::GAP).text_color(p.muted).child(tr(
                    if state.failed || (!state.allowed && self.reason != tr("正在加载")) {
                        "无法读取媒体信息"
                    } else {
                        "正在读取..."
                    },
                )));
            }
            d.child(
                gpui::uniform_list(
                    ("media-rows", serial as usize),
                    state.rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .filter_map(|row| this.media_row(row, p, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            )
        });
        div()
            .flex()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(!right, |d| d.flex_col())
            .child(stage.min_w_0().when(right, |d| d.h_full()))
            .child(panel)
    }
}

fn label(key: &str) -> String {
    match key {
        "General" => tr("常规").to_string(),
        "Video" => tr("视频").to_string(),
        "Audio" => tr("音频").to_string(),
        "Text" => tr("字幕").to_string(),
        "Menu" => tr("章节").to_string(),
        "Format" => tr("格式").to_string(),
        "Format profile" => tr("编码规格").to_string(),
        "File size" => tr("文件大小").to_string(),
        "Duration" => tr("时长").to_string(),
        "Overall bit rate" => tr("总码率").to_string(),
        "Resolution" => tr("分辨率").to_string(),
        "Rotation" => tr("旋转角度").to_string(),
        "Frame rate" => tr("帧率").to_string(),
        "Frame rate mode" => tr("帧率模式").to_string(),
        "Frame count" => tr("帧数").to_string(),
        "Bit rate" => tr("码率").to_string(),
        "Estimated bit rate" => tr("估算码率").to_string(),
        "Bit depth" => tr("位深").to_string(),
        "HDR format" => tr("HDR 格式").to_string(),
        "Color space" => tr("色彩空间").to_string(),
        "Chroma subsampling" => tr("色度采样").to_string(),
        "Color range" => tr("色彩范围").to_string(),
        "Color primaries" => tr("色彩原色").to_string(),
        "Transfer" => tr("传递特性").to_string(),
        "Matrix" => tr("矩阵系数").to_string(),
        "Scan type" => tr("扫描类型").to_string(),
        "Language" => tr("语言").to_string(),
        "Default" => tr("默认").to_string(),
        "Forced" => tr("强制").to_string(),
        "Channels" => tr("声道数").to_string(),
        "Channel layout" => tr("声道布局").to_string(),
        "Sampling rate" => tr("采样率").to_string(),
        _ => key.to_string(),
    }
}
