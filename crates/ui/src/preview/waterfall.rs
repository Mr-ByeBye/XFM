//! 文件夹始终是外层选择和停靠来源. 单图只是文件夹内的阅读位置,
//! 进入单图时保留布局与缓存, 不改变外层文件列表的选择.
use super::*;
use gpui::{Div, ObjectFit};
use layout::{Layout, TRACK};
use std::{collections::HashMap, path::PathBuf};
use xfm_core::tr;
use xfm_preview::{
    album::Album,
    thumbnails::{Quality, Store},
};

mod controls;
mod selection;
use selection::Picks;
mod layout;
mod tiles;

#[derive(Clone)]
pub(super) struct Position {
    id: xfm_platform::FileId,
    anchor: Option<(layout::Anchor, PathBuf)>,
    end: bool,
    zoom: usize,
    tree: bool,
    single: Option<PathBuf>,
    manual: bool,
    pub(super) deferred: bool,
}

pub(super) struct Wall {
    #[cfg(windows)]
    pub(super) device: Option<device::Gallery>,
    pub(super) album: Arc<Album>,
    layout: Layout,
    cache: HashMap<usize, tiles::Frame>,
    store: Arc<Store>,
    pending: HashMap<usize, Task<()>>,
    settling: Option<Task<()>>,
    tried: Vec<bool>,
    generation: u64,
    embedded: bool,
    budget: usize,
    bytes: usize,
    clock: u64,
    stopped: bool,
    pub(super) single: Option<usize>,
    pub(super) menu_focus: Option<FocusHandle>,
    pub(super) picks: Picks,
    videos: bool,
    fonts: bool,
    pub(super) tree: bool,
    pub(super) deferred: bool,
    manual: bool,
    dragging: Option<f32>,
    wheel: picture::Wheel,
}

impl Wall {
    pub(super) fn new(
        album: Arc<Album>,
        store: Arc<Store>,
        settings: xfm_core::ThumbnailSettings,
        pos: Option<Position>,
        embedded: bool,
        manual: bool,
    ) -> Self {
        let settings = settings.bounded();
        let pos = pos.filter(|p| p.id == album.id);
        let find = |path: &PathBuf| album.images.iter().position(|e| e.path == *path);
        let single = pos.as_ref().and_then(|p| find(p.single.as_ref()?));
        let anchor = pos.as_ref().and_then(|p| {
            let (pin, path) = p.anchor.as_ref()?;
            let mut pin = *pin;
            pin.index = find(path)?;
            Some(pin)
        });
        let layout = Layout::new(
            album.images.len(),
            pos.as_ref().map(|p| p.zoom),
            anchor,
            pos.as_ref().is_some_and(|p| p.end),
        );
        Self {
            #[cfg(windows)]
            device: None,
            layout,
            tree: !album.remote && pos.as_ref().is_some_and(|p| p.tree),
            deferred: false,
            manual: album.remote && manual,
            tried: vec![false; album.images.len()],
            videos: album.images.iter().any(xfm_preview::album::video),
            fonts: album
                .images
                .iter()
                .any(|e| xfm_preview::font::supports(&e.path)),
            album,
            generation: store.generation(),
            store,
            embedded,
            settling: None,
            picks: Picks::new(single),
            single,
            menu_focus: None,
            dragging: None,
            budget: (if embedded {
                settings.pane_mib
            } else {
                settings.window_mib
            }) as usize
                * 1024
                * 1024,
            cache: HashMap::new(),
            pending: HashMap::new(),
            clock: 0,
            bytes: 0,
            stopped: false,
            wheel: Default::default(),
        }
    }
    pub(super) fn bookmark(&self) -> Position {
        Position {
            id: self.album.id,
            anchor: self
                .layout
                .anchor()
                .map(|pin| (pin, self.album.images[pin.index].path.clone())),
            end: self.layout.end,
            zoom: self.layout.zoom,
            tree: self.tree,
            single: self.single.map(|i| self.album.images[i].path.clone()),
            manual: self.manual,
            deferred: self.deferred,
        }
    }
    fn local(&self) -> bool {
        #[cfg(windows)]
        {
            self.device.is_none()
        }
        #[cfg(target_os = "macos")]
        {
            true
        }
    }

    pub(super) fn grid(&self) -> bool {
        self.single.is_none() && !self.tree
    }
    pub(super) fn pause_tree(&mut self, win: &mut Window) {
        self.pending.clear();
        self.settling = None;
        for (_, tile) in self.cache.drain() {
            tile.release(win);
        }
        self.bytes = 0;
        self.tried.fill(false);
    }
    pub(super) fn release(self, win: &mut Window) {
        for tile in self.cache.into_values() {
            tile.release(win);
        }
    }
    fn seek(&mut self, y: f32) {
        if let Some((_, h)) = self.layout.slider() {
            self.layout
                .scroll_to(y * self.layout.max / (self.layout.height - h));
        }
    }
}

impl Preview {
    pub(super) fn wall_progress(&self) -> Option<f32> {
        let wall = self.wall.as_ref().filter(|w| w.grid())?;
        let grid = &wall.layout;
        (grid.max > 0.).then(|| (grid.scroll / grid.max).clamp(0., 1.))
    }
    pub(super) fn follow_wall(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(wall) = self.wall.as_mut().filter(|w| w.grid()) else {
            return;
        };
        let grid = &mut wall.layout;
        let top = fraction * grid.max;
        if (grid.scroll - top).abs() >= 0.5 {
            grid.scroll_to(top);
            wall.scroll_pause(cx);
            cx.notify();
        }
    }
    pub(super) fn clear_wall(&mut self, win: &mut Window) {
        if let Some(wall) = self.wall.take() {
            wall.release(win);
        }
    }
    pub(super) fn folder_manual(&self) -> bool {
        self.network.manual || self.resume.wall.as_ref().is_some_and(|p| p.manual)
    }
    pub(super) fn manual_folder_identity(&self) -> Option<StationSource> {
        // 手动许可只跟随原目录. 窗口交接和刷新时, 在列举之前拒绝同名替换.
        let position = self
            .resume
            .wall
            .as_ref()
            .filter(|p| p.manual || p.deferred)?;
        Some(StationSource::Path(position.id))
    }
    pub(super) fn album_preferences(
        &mut self,
        previous: xfm_core::PreviewSettings,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.entry.kind != xfm_core::Kind::Directory {
            return;
        }
        if previous.network_folders == self.prefs.network_folders
            && previous.network.limit_mib == self.prefs.network.limit_mib
        {
            return;
        }
        if self.wall.as_ref().is_some_and(|w| !w.album.remote)
            || (self.wall.is_none() && self.summary.is_some())
        {
            return;
        }
        self.resume = Bookmark::default();
        self.network.manual = false;
        self.clear_wall(win);
        self.load(false, win, cx);
    }

    fn show_photo(&mut self, index: usize, win: &mut Window, cx: &mut Context<Self>) {
        let Some(wall) = self.wall.as_mut() else {
            return;
        };
        if index >= wall.album.images.len() {
            return;
        }
        wall.pending.clear();
        wall.settling = None;
        wall.dragging = None;
        wall.picks = Picks::new(Some(index));
        wall.single = Some(index);
        self.resume = Bookmark::default();
        self.icon_size = 0;
        self.wheel = Default::default();
        self.focus.focus(win);
        self.load(false, win, cx);
    }
    pub(super) fn photo_step(
        &mut self,
        delta: isize,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(wall) = &self.wall else {
            return false;
        };
        let Some(index) = wall.single else {
            return false;
        };
        let next = index
            .saturating_add_signed(delta)
            .min(wall.album.images.len() - 1);
        if next == index {
            self.flash(
                if delta > 0 {
                    tr("最后一张")
                } else {
                    tr("第一张")
                },
                cx,
            );
        } else {
            let leaving = self.take_picture(win, cx);
            let wheel = std::mem::take(&mut self.wheel);
            self.show_photo(next, win, cx);
            self.wheel = wheel;
            self.leaving = leaving;
        }
        true
    }
    pub(super) fn back_to_wall(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.reset_content(win);
        let Some(wall) = &mut self.wall else {
            return;
        };
        wall.single = None;
        self.icon_size = 0;
        self.network.remote = wall.album.remote;
        self.network.manual = wall.manual;
        self.resume = Bookmark::default();
        self.wheel = Default::default();
        self.reason = "";
        if self.pane.is_none() {
            win.set_window_title(&preview_title(&self.entry));
        }
        self.focus.focus(win);
        cx.notify();
    }

    pub(super) fn wall_key(
        &mut self,
        e: &KeyDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(wall) = self.wall.as_mut() else {
            return false;
        };
        let key = e.keystroke.key.as_str();
        if wall.grid() && wall.local() {
            let m = e.keystroke.modifiers;
            let primary = m.control || (cfg!(target_os = "macos") && m.platform);
            if primary && !m.alt && !m.shift && key == "a" {
                wall.picks.all(wall.album.images.len());
                cx.stop_propagation();
                cx.notify();
                return true;
            }
            if primary && !m.alt && !m.shift && key == "c" && !wall.picks.set.is_empty() {
                if !e.is_held {
                    self.export_photos(None, false, win, cx);
                }
                cx.stop_propagation();
                return true;
            }
            if key == "escape" && !wall.picks.set.is_empty() {
                wall.picks = Picks::default();
                cx.stop_propagation();
                cx.notify();
                return true;
            }
        }
        if e.keystroke.modifiers != Default::default() {
            return false;
        }
        if wall.single.is_some() {
            match key {
                "escape" | "backspace" | "space" => {
                    if !e.is_held {
                        self.back_to_wall(win, cx);
                    }
                }
                "left" | "up" | "pageup" => {
                    self.photo_step(-1, win, cx);
                }
                "right" | "down" | "pagedown" => {
                    self.photo_step(1, win, cx);
                }
                "1" => self.zoom_to(Some(1. / win.scale_factor()), win, cx),
                "0" => self.zoom_to(None, win, cx),
                _ => return false,
            }
        } else if wall.grid() && matches!(key, "space" | "escape") {
            if !e.is_held {
                if self.pane.is_some() {
                    self.close_photo_pane(win, cx);
                } else {
                    win.remove_window();
                }
            }
        } else if wall.grid() {
            let grid = &mut wall.layout;
            let top = match key {
                "home" => 0.,
                "end" => grid.max,
                "up" => grid.scroll - 60.,
                "down" => grid.scroll + 60.,
                "pageup" => grid.scroll - grid.height * 0.9,
                "pagedown" => grid.scroll + grid.height * 0.9,
                "0" => {
                    grid.adjust(0, grid.width * 0.5, grid.height * 0.5);
                    grid.scroll
                }
                _ => return false,
            };
            grid.scroll_to(top);
            self.compare_gesture.set(self.comparing);
            wall.scroll_pause(cx);
            cx.notify();
        } else {
            return false;
        }
        cx.stop_propagation();
        true
    }
    fn wall_wheel(&mut self, e: &ScrollWheelEvent, win: &mut Window, cx: &mut Context<Self>) {
        if self.dock_confirm {
            return;
        }
        let at = e.position - self.stage_bounds(win).origin;
        let Some(wall) = &mut self.wall else {
            return;
        };
        let grid = &mut wall.layout;
        if e.modifiers.control {
            let turns = wall.wheel.turns(e.delta);
            if turns != 0 {
                grid.adjust(-turns.signum() as i32, at.x.into(), at.y.into());
            }
        } else {
            wall.wheel = Default::default();
            grid.scroll_to(grid.scroll - f32::from(e.delta.pixel_delta(theme::ROW).y));
            self.compare_gesture.set(self.comparing);
        }
        wall.scroll_pause(cx);
        cx.notify();
        cx.stop_propagation();
    }
    pub(super) fn wall_stage(
        &mut self,
        mut stage: Div,
        p: theme::Palette,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let area = self.stage_bounds(win).size;
        let Some(wall) = &mut self.wall else {
            return stage;
        };
        if area.width <= px(TRACK + 12.) || area.height <= px(0.) {
            return stage;
        }
        wall.layout.resize(area.width.into(), area.height.into());
        let limit = self.prefs.network.limit_mib;
        let grid = &wall.layout;
        stage = stage.bg(p.sidebar);
        // 菜单打开时撤销鼠标悬停后尚未显示的提示, 避免文件名盖住菜单首项.
        let menu_open = wall.menu_focus.as_ref().is_some_and(|f| f.is_focused(win));
        for i in grid.range(0.) {
            let rect = grid.tiles[i];
            if rect.top + rect.height < grid.scroll {
                continue;
            }
            let entry = &wall.album.images[i];
            let loaded = wall.cache.get(&i);
            let failed = loaded.is_some_and(|frame| frame.image.is_none());
            let name = entry.name().to_string_lossy().into_owned();
            let over_limit = wall.album.remote
                && entry
                    .size
                    .is_some_and(|bytes| bytes > u64::from(limit) * 1024 * 1024);
            let label = if over_limit {
                format!("{}\n{}", name, tr("超过网络自动预览大小上限"))
            } else if failed {
                format!("{}\n{}", name, tr("缩略图不可用, 单击尝试单图预览"))
            } else {
                name.clone()
            };
            let video = xfm_preview::album::video(entry);
            let font = xfm_preview::font::supports(&entry.path);
            let mut cell = div()
                .id(("folder-image", i))
                .absolute()
                .top(px(rect.top - grid.scroll))
                .left(px(rect.left))
                .w(px(grid.cell))
                .h(px(rect.height))
                .overflow_hidden()
                .bg(p.canvas)
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .when(!menu_open, |d| {
                    d.tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                    })
                })
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, win, cx| {
                    let m = event.modifiers();
                    if (m.control || m.platform || m.shift) && !this.device_file() {
                        if let Some(wall) = this.wall.as_mut() {
                            wall.picks.toggle(i, m.control || m.platform, m.shift);
                            this.focus.focus(win);
                            cx.notify();
                        }
                    } else {
                        this.show_photo(i, win, cx)
                    }
                }));
            if let Some(frame) = loaded.and_then(|v| v.image.clone()) {
                cell = if font {
                    // 使用确定的图像高度, 避免百分比高度按整格计算后被文件名遮住
                    let caption = 24.;
                    cell.child(
                        img(frame)
                            .flex_none()
                            .w(px(grid.cell))
                            .h(px((rect.height - caption).max(1.)))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .h(px(caption))
                            .line_height(px(caption))
                            .px(px(5.))
                            .truncate()
                            .text_size(px(12.))
                            .text_center()
                            .bg(p.header)
                            .child(name),
                    )
                } else {
                    cell.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                };
            } else {
                cell = cell
                    .child(
                        icon("image")
                            .size(px(20.))
                            .opacity(if failed { 1. } else { 0.32 }),
                    )
                    .when(failed || over_limit, |d| {
                        d.child(
                            div()
                                .px(theme::GAP)
                                .truncate()
                                .max_w_full()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child(name),
                        )
                        .when(over_limit, |d| {
                            d.child(
                                div()
                                    .truncate()
                                    .max_w_full()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(tr("超过网络自动预览大小上限")),
                            )
                        })
                    });
            }
            if video {
                cell = cell.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(px(4.))
                        .rounded(theme::RADIUS)
                        .bg(p.chrome)
                        .p(px(2.))
                        .child(icon("preview-video").size(px(15.))),
                );
            }
            let selected = wall.picks.set.contains(&i);
            cell = cell.child(
                div()
                    .absolute()
                    .size_full()
                    .top_0()
                    .left_0()
                    .rounded(theme::RADIUS)
                    .when(selected, |d| d.border_2().border_color(p.accent))
                    .hover(move |d| {
                        d.bg(p.accent.opacity(0.12))
                            .border_2()
                            .border_color(p.accent)
                    }),
            );
            let local = wall.local();
            if local {
                cell = Self::draggable(cell, super::export::Part::Photo(i), cx);
            }
            stage = stage.child(cell.when(local && (!video || cfg!(windows)), |c| {
                c.child(Self::photo_menu(Some(i), cx))
            }));
        }
        if let Some((top, h)) = grid.slider() {
            stage = stage.child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .h_full()
                    .w(px(TRACK))
                    .cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .top(px(top))
                            .left(px(2.))
                            .w(px(6.))
                            .h(px(h))
                            .rounded(theme::RADIUS)
                            .bg(p.muted.opacity(0.65)),
                    ),
            );
        }
        wall.schedule(win, limit, self.prefs.thumbnails, cx);
        stage
            .on_scroll_wheel(cx.listener(Self::wall_wheel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, win, cx| {
                    let at = e.position - this.stage_bounds(win).origin;
                    let Some(wall) = &mut this.wall else {
                        return;
                    };
                    win.prevent_default();
                    this.focus.focus(win);
                    if f32::from(at.x) >= wall.layout.width - TRACK
                        && let Some((top, h)) = wall.layout.slider()
                    {
                        let y = f32::from(at.y);
                        let grab = if (top..top + h).contains(&y) {
                            y - top
                        } else {
                            h / 2.
                        };
                        wall.dragging = Some(grab);
                        wall.seek(y - grab);
                        this.compare_gesture.set(this.comparing);
                        wall.scroll_pause(cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, win, cx| {
                let dy = f32::from(e.position.y - this.stage_bounds(win).origin.y);
                if let Some(wall) = &mut this.wall
                    && let Some(grab) = wall.dragging
                {
                    if e.pressed_button == Some(MouseButton::Left) {
                        wall.seek(dy - grab);
                        this.compare_gesture.set(this.comparing);
                        wall.scroll_pause(cx);
                        cx.notify();
                    } else {
                        wall.dragging = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(wall) = &mut this.wall {
                        wall.dragging = None;
                    }
                }),
            )
    }
}
