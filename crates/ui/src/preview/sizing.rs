//! 仅打开时按内容定尺寸. 解码期间手动调整过, 或开始连续切图后都不再改动.
use super::*;
use xfm_core::Kind;

#[derive(Default)]
pub(super) struct Sizing {
    waiting: bool,
    pub(super) audio_restore: Option<gpui::Size<Pixels>>,
    opened: Option<gpui::Size<Pixels>>,
    pub(super) automatic: Option<gpui::Size<Pixels>>,
}

fn fit(request: (f32, f32), screen: gpui::Size<Pixels>) -> gpui::Size<Pixels> {
    let w = request.0.min(f32::from(screen.width) * 0.85).max(400.);
    let h = request.1.min(f32::from(screen.height) * 0.85).max(300.);
    size(px(w.round()), px(h.round()))
}

fn picture(
    source: (u32, u32),
    scale: f32,
    screen: gpui::Size<Pixels>,
    icon: bool,
) -> gpui::Size<Pixels> {
    let (w, h) = (
        source.0.max(1) as f32 / scale,
        source.1.max(1) as f32 / scale,
    );
    let pad = if icon { (76., 124.) } else { (40., 80.) };
    let k = ((f32::from(screen.width) * 0.85 - pad.0) / w)
        .min((f32::from(screen.height) * 0.85 - pad.1) / h)
        .clamp(0., 1.);
    fit((w * k + pad.0, h * k + pad.1), screen)
}

fn fitted_edge(
    source: (u32, u32),
    scale: f32,
    screen: Option<gpui::Size<Pixels>>,
    edge: u32,
    zoom: Option<f32>,
) -> u32 {
    let physical_scale = if let Some(zoom) = zoom {
        zoom * scale
    } else if let Some(screen) = screen {
        let mut area = picture(source, scale, screen, false);
        area.height -= px(FOOTER_HEIGHT);
        photo_info::layout::fit(area, source, scale) * scale
    } else {
        return edge;
    };
    if physical_scale * source.0.max(source.1) as f32 > edge as f32 * 1.05 {
        detail_edge(Some(source), physical_scale, zoom.is_some())
    } else {
        edge
    }
}

fn dimensions(entry: &Entry) -> (f32, f32) {
    if entry.kind == Kind::Directory {
        return (700., 540.);
    }
    let ext = entry
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "ttf" | "otf" | "ttc" | "otc" => (810., 490.),
        "ico" => (400., 300.),
        "pdf" => (800., 900.),
        "7z" | "rar" | "zip" | "jar" | "epub" | "cbz" | "apk" => (700., 540.),
        _ if xfm_core::office_family(&ext).is_some() => (850., 650.),
        _ if xfm_preview::is_image(entry) => (850., 610.),
        _ if xfm_preview::document::supports(&ext) => (850., 650.),
        _ => (480., 320.),
    }
}

impl Layout {
    pub(super) fn valid(self, state: WindowState) -> bool {
        let min = self.minimum();
        state.width >= f32::from(min.width)
            && state.height >= f32::from(min.height)
            && state.x > -30000.
            && state.y > -30000.
            && [state.x, state.y, state.width, state.height]
                .into_iter()
                .all(f32::is_finite)
    }

    pub(super) fn opening(
        self,
        saved: Option<WindowState>,
        auto: Option<&Entry>,
        window: &Window,
        cx: &gpui::App,
    ) -> WindowBounds {
        let displays = cx.displays();
        if let Some(d) = window.display(cx).or_else(|| cx.primary_display()) {
            self.restore(saved, auto, d.bounds(), displays.iter().map(|d| d.bounds()))
        } else {
            let (w, h) = self.default_size();
            WindowBounds::centered(size(px(w), px(h)), cx)
        }
    }

    fn restore(
        self,
        saved: Option<WindowState>,
        auto: Option<&Entry>,
        current: Bounds<Pixels>,
        mut screens: impl Iterator<Item = Bounds<Pixels>>,
    ) -> WindowBounds {
        let Some(s) = saved.filter(|s| self.valid(*s)) else {
            let (w, h) = self.default_size();
            let target = if let Some(file) = auto {
                fit(dimensions(file), current.size)
            } else if self == Self::Folder {
                fit((w, h), current.size)
            } else {
                size(
                    px(w).min(current.size.width),
                    px(h).min(current.size.height),
                )
            };
            return WindowBounds::Windowed(Bounds::centered_at(current.center(), target));
        };
        // 优先恢复到原屏幕. 拔掉显示器或 DPI 改变后保持整个窗口可见.
        let at = point(px(s.x), px(s.y));
        let screen = screens.find(|b| b.contains(&(at + point(px(80.), px(16.)))));
        let area = screen.unwrap_or(current);
        let size = size(
            px(s.width).min(area.size.width),
            px(s.height).min(area.size.height),
        );
        let origin = if screen.is_some() {
            point(
                at.x.clamp(area.left(), area.right() - size.width),
                at.y.clamp(area.top(), area.bottom() - size.height),
            )
        } else {
            Bounds::centered_at(area.center(), size).origin
        };
        let b = Bounds::new(origin, size);
        if s.maximized {
            WindowBounds::Maximized(b)
        } else {
            WindowBounds::Windowed(b)
        }
    }
}

impl Sizing {
    // Windows 在物理像素边界取整, 分数 DPI 和内容缩放反算时允许不足一个像素的偏差.
    pub(super) fn at_target(&self, win: &Window) -> bool {
        self.automatic.is_some_and(|target| {
            let actual = win.viewport_size();
            let diff = (actual.width - target.width)
                .abs()
                .max((actual.height - target.height).abs());
            f32::from(diff) * win.scale_factor() <= 1.
        })
    }
}
impl Preview {
    pub(super) fn expanded_audio_size(
        &mut self,
        current: gpui::Size<Pixels>,
    ) -> gpui::Size<Pixels> {
        let min_height = if current.width >= px(740.) {
            320.
        } else {
            430.
        };
        if current.height >= px(min_height) {
            return current;
        }
        let expanded = size(current.width, px(min_height));
        self.sizing.audio_restore = Some(current);
        self.sizing.automatic = Some(expanded);
        expanded
    }

    pub(super) fn expand_audio(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if win.is_fullscreen() || win.is_maximized() {
            return;
        }
        let current = win.viewport_size();
        let target = self.expanded_audio_size(current);
        if current != target {
            self.resize_after_event(target, win, cx);
        }
    }

    pub(super) fn watch_size(&mut self, win: &Window, auto: bool) {
        self.sizing.opened = Some(win.viewport_size());
        self.sizing.waiting = auto
            && !win.is_maximized()
            && !win.is_fullscreen()
            && xfm_preview::is_image(&self.entry);
    }

    pub(super) fn resized(&mut self, win: &Window, cx: &mut Context<Self>) {
        let size = win.viewport_size();
        let changed = self
            .sizing
            .opened
            .replace(size)
            .is_some_and(|old| old != size);
        if changed || win.is_maximized() {
            self.sizing.waiting = false;
        }
        // 自动调整不覆盖用户在手动模式下保留的窗口尺寸.
        if self.sizing.at_target(win)
            && !win.is_maximized()
            && (changed || self.sizing.audio_restore.is_some())
        {
            return;
        }
        if changed {
            self.sizing.automatic = None;
            self.sizing.audio_restore = None;
        }
        self.layout.save(&self.owner, self.parent, win, cx);
    }

    fn automatic_screen(&self, win: &Window, cx: &Context<Self>) -> Option<gpui::Size<Pixels>> {
        if !self.sizing.waiting
            || !self.prefs.auto_size
            || self.pane.is_some()
            || win.is_maximized()
            || win.is_fullscreen()
        {
            return None;
        }
        let screen = win.display(cx)?.bounds().size;
        #[cfg(windows)]
        let screen = {
            let zoom = self
                .owner
                .read_with(cx, |owner, _| {
                    owner.desktop.view.zoom_percent() as f32 / 100.
                })
                .unwrap_or(1.);
            size(screen.width / zoom, screen.height / zoom)
        };
        Some(screen)
    }

    pub(super) fn image_fit(
        &self,
        win: &Window,
        cx: &Context<Self>,
    ) -> impl Fn((u32, u32)) -> u32 + use<> {
        // 工作线程只需要创建窗口时的数值快照. 不在后台访问窗口, 也不等待 UI 回调
        let screen = self.automatic_screen(win, cx);
        let scale = win.scale_factor();
        let edge = self.edge;
        let zoom = self.resume.zoom;
        move |source| fitted_edge(source, scale, screen, edge, zoom)
    }

    pub(super) fn fit_first_picture(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.opened_folder.is_some() {
            return;
        }
        let screen = self.automatic_screen(win, cx);
        self.sizing.waiting = false;
        let (Some(source), Some(screen)) = (self.source, screen) else {
            return;
        };
        let target = picture(
            source,
            win.scale_factor(),
            screen,
            !self.icon_sizes.is_empty(),
        );
        if win.viewport_size() != target {
            self.sizing.automatic = Some(target);
            self.resize_after_event(target, win, cx);
        }
    }

    pub(super) fn resize_after_event(
        &self,
        target: gpui::Size<Pixels>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        if let Some(hwnd) = crate::native_handle(win) {
            let Ok(platform) = self
                .owner
                .read_with(cx, |owner, _| owner.browser.platform.clone())
            else {
                return;
            };
            let layout = self.layout;
            let serial = self.serial;
            let before = win.viewport_size();
            let scale = win.scale_factor();
            let auto = self.sizing.automatic;
            // SetWindowPos 同步触发 WM_SIZE, 在事件结束后检查窗口仍属于同一个预览.
            cx.spawn_in(win, async move |weak, cx| {
                let valid = weak
                    .update_in(cx, |this, win, _| {
                        this.layout == layout
                            && this.serial == serial
                            && !win.is_maximized()
                            && !win.is_fullscreen()
                            && win.viewport_size() == before
                            && win.scale_factor() == scale
                            && this.sizing.automatic == auto
                            && crate::native_handle(win) == Some(hwnd)
                    })
                    .unwrap_or(false);
                if valid
                    && let Err(e) = platform.resize_preview(
                        hwnd,
                        (
                            f32::from(target.width) * scale,
                            f32::from(target.height) * scale,
                        ),
                    )
                {
                    eprintln!("无法调整预览窗口: {e}");
                }
            })
            .detach();
            return;
        }
        #[cfg(not(windows))]
        let _ = cx;
        win.resize(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jpeg_plans_the_same_edge_as_the_resized_window() {
        let screen = size(px(3840.), px(2160.));
        let source = (7680, 4320);
        assert_eq!(fitted_edge(source, 1., Some(screen), 1024, None), 3328);
        assert_eq!(fitted_edge(source, 1., None, 1069, None), 1069);
        assert_eq!(fitted_edge(source, 1., Some(screen), 1024, Some(1.)), 4096);
        assert_eq!(fitted_edge((420, 240), 1., Some(screen), 1024, None), 1024);
        for scale in [1., 1.25, 2.] {
            for source in [(4320, 7680), (7680, 4320), (4096, 4096)] {
                let mut view = picture(source, scale, screen, false);
                view.height -= px(FOOTER_HEIGHT);
                let physical = photo_info::layout::fit(view, source, scale) * scale;
                assert_eq!(
                    fitted_edge(source, scale, Some(screen), 1024, None),
                    detail_edge(Some(source), physical, false)
                );
            }
        }
    }

    #[test]
    fn folder_restores_on_original_monitor_and_survives_disconnect() {
        let primary = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(720.)));
        let left = Bounds::new(point(px(-1920.), px(0.)), size(px(1920.), px(1080.)));
        let state = WindowState {
            x: -1600.,
            y: 61.,
            width: 1130.,
            height: 806.,
            maximized: true,
        };
        let both = Layout::Folder.restore(Some(state), None, primary, [primary, left].into_iter());
        assert!(matches!(both, WindowBounds::Maximized(_)));
        assert_eq!(
            both.get_bounds(),
            Bounds::new(point(px(-1600.), px(61.)), size(px(1130.), px(806.)))
        );
        let single = Layout::Folder
            .restore(Some(state), None, primary, [primary].into_iter())
            .get_bounds();
        assert_eq!(single.center(), primary.center());
        assert_eq!(single.size.height, px(720.));
        let init = Layout::Folder
            .restore(None, None, primary, [primary].into_iter())
            .get_bounds();
        assert_eq!(init.size, size(px(700.), px(540.)));
    }
    #[test]
    fn every_layout_keeps_user_bounds_and_rejects_invalid_positions() {
        let monitor = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
        let state = WindowState {
            x: 72.,
            y: 112.,
            width: 929.,
            height: 542.,
            maximized: false,
        };
        for mode in [
            Layout::Standard,
            Layout::Folder,
            Layout::Audio,
            Layout::Video,
            Layout::Compare,
        ] {
            let restored = mode.restore(Some(state), None, monitor, [monitor].into_iter());
            assert_eq!(
                restored.get_bounds(),
                Bounds::new(point(px(72.), px(112.)), size(px(929.), px(542.)))
            );
            for invalid in [
                WindowState {
                    x: f32::NAN,
                    ..state
                },
                WindowState {
                    x: -32000.,
                    ..state
                },
                WindowState {
                    height: 0.,
                    ..state
                },
            ] {
                assert!(!mode.valid(invalid));
            }
        }
        let small = WindowState {
            width: 421.,
            height: 180.,
            ..state
        };
        assert!(Layout::Standard.valid(small));
        assert!(!Layout::Compare.valid(small));
    }
    #[test]
    fn tiny_icons_large_photos_and_hidpi_fit_their_display() {
        let screen = size(px(1600.), px(1000.));
        assert_eq!(
            picture((16, 16), 1., screen, true),
            size(px(400.), px(300.))
        );
        assert_eq!(
            picture((640, 480), 1., screen, false),
            size(px(680.), px(560.))
        );
        assert_eq!(
            picture((1280, 960), 2., screen, false),
            size(px(680.), px(560.))
        );
        let portrait = picture((3000, 5000), 1., screen, false);
        assert_eq!(portrait.height, px(850.));
        assert!(portrait.width < portrait.height);
        assert_eq!(picture((6400, 2000), 1., screen, false).width, px(1360.));
    }
}
