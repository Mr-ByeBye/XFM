use super::{Preview, render, theme};
use gpui::{
    Context, Entity, ObjectFit, RenderImage, Subscription, Window, div, img, prelude::*, px,
};
use gpui_component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use std::sync::Arc;
use xfm_platform::VideoFrame;
use xfm_platform::{MediaControl, PlaybackState, PreviewBitmap, Track};
use xfm_preview::media::{Controller, Event};
pub(super) use xfm_preview::media::{is_video, mime};

fn bitmap(image: PreviewBitmap) -> Option<Arc<RenderImage>> {
    image::RgbaImage::from_raw(image.width, image.height, image.bgra).map(render)
}
fn time(seconds: f64) -> String {
    let s = seconds as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

impl Preview {
    pub(super) fn release_media(&mut self, w: &mut Window) {
        if let Some(player) = self.media.take() {
            player.release(w);
        }
    }

    pub(super) fn receive_media(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Open(track, command) => {
                self.release_media(w);
                self.media = Some(Media::new(*track, command, cx));
                self.reason = "";
            }
            Event::Update(state, frame) => {
                if let Some(player) = &mut self.media {
                    player.set(state, w, cx);
                    if let Some(frame) = frame {
                        player.replace_frame(frame, w)
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
#[derive(Clone)]
struct Texture {
    handle: Arc<std::os::windows::io::OwnedHandle>,
    size: (u32, u32),
    id: u64,
}

pub(super) struct Media {
    #[cfg(windows)]
    texture: Option<Texture>,
    source: Option<(u32, u32)>,
    audible: f64,
    #[cfg(windows)]
    frame: Option<Arc<RenderImage>>,
    audio: Track,
    cover: Option<Arc<RenderImage>>,
    state: Option<PlaybackState>,
    command: Arc<Controller>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    _events: [Subscription; 2],
}
impl Media {
    pub(super) fn new(
        mut track: Track,
        command: Arc<Controller>,
        cx: &mut Context<Preview>,
    ) -> Self {
        let mut slider = |default: f32, send: fn(f64) -> MediaControl| {
            let model = cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(1.)
                    .step(0.001)
                    .default_value(default)
            });
            let tx = command.clone();
            let sub = cx.subscribe(&model, move |_, _, ev: &SliderEvent, _| {
                if let SliderEvent::Change(SliderValue::Single(value)) = ev {
                    tx.send(send(f64::from(*value)));
                }
            });
            (model, sub)
        };
        let (seek, seek_ev) = slider(0., MediaControl::Seek);
        let (volume, vol_ev) = slider(0.5, MediaControl::Volume);
        Self {
            cover: track.cover.take().and_then(bitmap),
            #[cfg(windows)]
            frame: None,
            #[cfg(windows)]
            texture: None,
            source: None,
            audible: 0.5,
            audio: track,
            command,
            state: None,
            seek,
            volume,
            _events: [seek_ev, vol_ev],
        }
    }
    pub(super) fn set(
        &mut self,
        state: PlaybackState,
        win: &mut Window,
        cx: &mut Context<Preview>,
    ) {
        let old = self.state.replace(state);
        if state.volume > 0. {
            self.audible = state.volume;
        }
        if old == Some(state) {
            return;
        }
        let fraction = if state.duration > 0. {
            (state.position / state.duration).clamp(0., 1.)
        } else {
            0.
        };
        self.seek
            .update(cx, |v, cx| v.set_value(fraction as f32, win, cx));
        if old.is_none_or(|s| s.volume != state.volume) {
            self.volume
                .update(cx, |v, cx| v.set_value(state.volume as f32, win, cx));
        }
    }
    fn replace_frame(&mut self, data: VideoFrame, w: &mut Window) {
        #[cfg(windows)]
        {
            if let Some(old) = self.frame.take() {
                let _ = w.drop_image(old);
            }
            match data {
                VideoFrame::Bitmap(image) => {
                    self.texture = None;
                    self.source = Some(image.source);
                    self.frame = bitmap(image);
                }
                VideoFrame::Texture {
                    handle,
                    size,
                    source,
                    id,
                } => {
                    self.source = Some(source);
                    self.texture = Some(Texture { handle, size, id });
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (data, w);
    }
    pub(super) fn release(self, win: &mut Window) {
        #[cfg(windows)]
        if let Some(frame) = self.frame {
            let _ = win.drop_image(frame);
        }
        self.command.close();
        if let Some(cover) = self.cover {
            let _ = win.drop_image(cover);
        }
    }
    #[cfg(windows)]
    pub(super) fn info_ready(&self) -> bool {
        !self.command.video || self.texture.is_some() || self.frame.is_some()
    }
    pub(super) fn view(
        &self,
        name: &str,
        ext: &str,
        size_label: &str,
        showing_info: bool,
        p: theme::Palette,
    ) -> impl IntoElement + use<> {
        let title = if self.audio.title.is_empty() {
            name.to_owned()
        } else {
            self.audio.title.clone()
        };
        let mut detail = vec![ext.to_uppercase()];
        // 系统播放器的估算值可能与实际流码率不同, 展示 MediaInfo 时只保留一处.
        if !showing_info && self.audio.bitrate > 0 {
            detail.push(format!("{} kbps", self.audio.bitrate / 1000));
        }
        if !size_label.is_empty() {
            detail.push(size_label.to_owned());
        }
        let byline = [self.audio.artist.as_str(), self.audio.album.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  /  ");
        let cover = div()
            .flex_none()
            .size(px(70.))
            .rounded(theme::RADIUS)
            .overflow_hidden()
            .bg(p.selected)
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.accent)
            .child(if let Some(data) = self.cover.clone() {
                img(data)
                    .object_fit(ObjectFit::Contain)
                    .size_full()
                    .into_any_element()
            } else {
                crate::icons::icon("preview-music")
                    .size(px(32.))
                    .into_any_element()
            });
        let meta = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(title),
            )
            .when(!byline.is_empty(), |d| {
                d.child(div().w_full().truncate().child(byline))
            })
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(detail.join("    ")),
            );
        let progress = div()
            .font(theme::numeric_font())
            .flex()
            .w_full()
            .gap(px(10.))
            .items_center()
            .text_color(p.muted)
            .text_size(px(12.));
        let progress = if let Some(state) = self.state {
            progress
                .child(time(state.position))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(state.seekable, |d| d.child(Slider::new(&self.seek))),
                )
                .child(time(state.duration))
        } else {
            progress.child(xfm_core::tr("正在加载媒体"))
        };
        #[cfg(windows)]
        if self.command.video {
            let texture = self.texture.clone();
            let control = self.command.clone();
            let tx = control.clone();
            let frame = gpui::canvas(
                |_, _, _| (),
                move |bounds, (), win, _| {
                    let scale = win.scale_factor();
                    control.resize(
                        (f32::from(bounds.size.width) * scale) as u32,
                        (f32::from(bounds.size.height) * scale) as u32,
                    );
                    if let Some(texture) = texture {
                        let (w, h) = texture.size;
                        let rect = ObjectFit::Contain.get_bounds(
                            bounds,
                            gpui::size(gpui::DevicePixels(w as i32), gpui::DevicePixels(h as i32)),
                        );
                        win.paint_video_texture(
                            rect,
                            texture.handle,
                            texture.size,
                            texture.id,
                            control.shared_failed.clone(),
                        );
                    }
                },
            )
            .absolute()
            .size_full();
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .id("media-surface")
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .bg(gpui::black())
                        .cursor_pointer()
                        .on_click(move |_, _, _| tx.send(MediaControl::Toggle))
                        .when_some(self.frame.clone(), |d, image| {
                            d.child(img(image).size_full().object_fit(ObjectFit::Contain))
                        })
                        .child(frame),
                )
                .child(progress.h(px(28.)).px(px(10.)).flex_none());
        }
        div()
            .flex()
            .flex_col()
            .justify_center()
            .size_full()
            .px(px(16.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(14.))
                    .child(cover)
                    .child(meta),
            )
            .child(progress)
    }
    pub(super) fn controls(
        &self,
        p: theme::Palette,
        embedded: bool,
        win: &Window,
        _cx: &Context<Preview>,
    ) -> impl IntoElement + use<> {
        let tx = self.command.clone();
        let mute = tx.clone();
        let restore = self.audible;
        let full = win.is_fullscreen();
        let player = div().flex().items_center().gap(px(9.)).flex_1().min_w_0();
        let Some(state) = self.state else {
            return player;
        };
        let (symbol, caption) = if state.playing {
            ("preview-pause", xfm_core::tr("暂停"))
        } else {
            ("preview-play", xfm_core::tr("播放"))
        };
        player
            .child(
                div()
                    .id("preview-play")
                    .cursor_pointer()
                    .rounded(theme::RADIUS)
                    .px(px(9.))
                    .h(px(27.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .bg(p.selected)
                    .text_color(p.accent)
                    .hover(move |d| d.bg(p.hover))
                    .child(crate::icons::icon(symbol))
                    .child(caption)
                    .on_click(move |_, _, _| {
                        tx.send(MediaControl::Toggle);
                    }),
            )
            .child(
                div()
                    .id("media-mute")
                    .cursor_pointer()
                    .flex_none()
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(xfm_core::tr(if state.volume == 0. {
                            "取消静音"
                        } else {
                            "静音"
                        }))
                        .build(w, cx)
                    })
                    .when(state.volume == 0., |d| d.opacity(0.42))
                    .child(crate::icons::icon("preview-volume"))
                    .on_click(move |_, _, _| {
                        mute.send(MediaControl::Volume(if state.volume > 0. {
                            0.
                        } else {
                            restore
                        }))
                    }),
            )
            .child(div().w(px(74.)).child(Slider::new(&self.volume)))
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .font(theme::numeric_font())
                    .w(px(34.))
                    .flex_none()
                    .text_right()
                    .child(format!("{:.0}%", state.volume * 100.)),
            )
            .when(!embedded, |d| {
                d.when_some(self.source, |d, (w, h)| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(format!("{w} x {h}")),
                    )
                })
            })
            .when(!embedded && self.command.video, |d| {
                d.child(
                    div()
                        .id("video-fullscreen")
                        .cursor_pointer()
                        .flex_none()
                        .p(px(4.))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(xfm_core::tr(if full {
                                "退出全屏"
                            } else {
                                "全屏"
                            }))
                            .build(w, cx)
                        })
                        .child(crate::icons::icon(if full {
                            "window-restore"
                        } else {
                            "window-maximize"
                        }))
                        .on_click(|_, w, _| w.toggle_fullscreen()),
                )
            })
    }
}
