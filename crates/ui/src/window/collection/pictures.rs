//! 文件驿站只给可见单元格和实际打开的悬停提示保留图片
use super::*;
use crate::display::{Display, Grid};
use gpui::{Render, RenderImage, ScrollWheelEvent, Task, img};
use gpui_component::{WindowExt, tooltip::Tooltip};
use xfm_preview::{StationSource, thumbnails::Store};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub grid: Grid,
    pub edge: Option<u16>,
    pub dense: bool,
    pub tab: bool,
}

fn size(edge: u16) -> u16 {
    let value = if (68..=192).contains(&edge) {
        edge
    } else {
        xfm_core::ViewOptions::DEFAULT_STATION_THUMB_SIZE
    };
    Display::Thumbnails.at_size(value).icon_size() as u16
}

impl Layout {
    pub(super) fn new(width: f32, dense: bool, tab: bool, edge: Option<u16>) -> Self {
        let grid = if let Some(edge) = edge {
            let width = (width - 12.).max(1.);
            let cols = (width / (f32::from(edge) + 20.)).floor().max(1.) as usize;
            Grid {
                cols,
                cell: px(width / cols as f32),
                height: px(f32::from(edge) * 0.75 + 58.),
            }
        } else {
            let height = if dense {
                theme::ROW
            } else if width < 510. {
                px(44.)
            } else {
                px(27.)
            };
            Grid {
                cols: 1,
                height,
                cell: px(width.max(1.)),
            }
        };
        Self {
            grid,
            edge,
            dense,
            tab,
        }
    }
}

impl Workspace {
    pub(super) fn station_layout(&self, width: f32) -> Layout {
        let tab = self.station_tab().is_some();
        let v = &self.desktop.view;
        Layout::new(
            width,
            self.collection_in_sidebar() && v.compact_station,
            tab,
            (tab && v.station_thumbnails).then(|| size(v.station_thumb_size)),
        )
    }

    pub(super) fn set_station_view(
        &mut self,
        width: f32,
        thumbnails: bool,
        next: Option<u16>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.station_layout(width);
        if !old.tab
            || self.privacy.active()
            || self.marquee.is_some()
            || self.file_drag.is_some()
            || cx.has_active_drag()
        {
            return;
        }
        if old.edge.is_some() == thumbnails && next.is_none() {
            return;
        }
        let view = &mut self.desktop.view;
        view.station_thumbnails = thumbnails;
        if let Some(edge) = next {
            view.station_thumb_size = edge;
        } else {
            self.collection.zoom = Default::default();
        }
        let new = self.station_layout(width);
        let c = &mut self.collection;
        let scroll = c.scroll_handle();
        let top = -scroll.offset().y;
        let bottom = top + scroll.bounds().size.height;
        let first = old.grid.row(top) * old.grid.cols;
        let last = (old.grid.row(bottom) + 1) * old.grid.cols;
        let anchor = c
            .anchor
            .filter(|&i| i >= first && i < last && i < c.items.len());
        if first < c.items.len() {
            let header = |layout: Layout| {
                if layout.edge.is_none() && width >= 640. {
                    theme::ROW
                } else {
                    px(0.)
                }
            };
            let height = (scroll.bounds().size.height + header(old) - header(new)).max(px(1.));
            let at = c
                .zoom
                .reflow(old.grid, new.grid, top, height, c.items.len(), anchor);
            c.scroll.0.borrow_mut().deferred_scroll_to_item = None;
            scroll.set_offset(gpui::point(px(0.), -at));
        }
        self.remember(w);
        cx.notify();
    }

    pub(super) fn station_zoom(width: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                w.on_mouse_event(move |event: &ScrollWheelEvent, phase, w, cx| {
                    let m = event.modifiers;
                    if !phase.capture()
                        || !bounds.contains(&event.position)
                        || w.has_active_dialog(cx)
                        || !m.control
                        || m.alt
                        || m.shift
                        || m.platform
                    {
                        return;
                    }
                    let _ = owner.update(cx, |ws, cx| {
                        let Some(edge) = ws.station_layout(width).edge else {
                            return;
                        };
                        cx.stop_propagation();
                        if let Some(up) = ws
                            .collection
                            .zoom
                            .turn(event.delta, std::time::Instant::now())
                        {
                            let next = (Display::Thumbnails.at_size(edge).step(up).icon_size()
                                as u16)
                                .clamp(68, 192);
                            if next != edge {
                                ws.set_station_view(width, true, Some(next), w, cx);
                            }
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full()
    }
}

#[derive(Clone)]
pub(super) struct Picture {
    file: xfm_core::Entry,
    source: StationSource,
    store: Arc<Store>,
}

impl Picture {
    pub(super) fn new(item: &Item, store: &Arc<Store>) -> Option<Self> {
        let (file, source) = item.preview()?;
        xfm_preview::is_image(&file).then(|| Self {
            file,
            source,
            store: store.clone(),
        })
    }

    pub(super) fn cell(
        &self,
        idx: usize,
        stamp: Option<FileStamp>,
        edge: u16,
        w: &mut Window,
        cx: &mut App,
    ) -> Entity<Thumb> {
        let pixels = ((f32::from(edge) * w.scale_factor()).ceil() as u32)
            .next_multiple_of(32)
            .clamp(64, 384);
        // 排序和移除都会复用行号, 同一位置也要核对文件和缓存代次
        let key = (
            self.file.path.clone(),
            stamp,
            pixels,
            self.store.generation(),
        );
        let state = w.use_keyed_state(("station-thumb", idx), cx, |w, cx| {
            (key.clone(), self.load(pixels, w, cx))
        });
        if state.read(cx).0 != key {
            state.update(cx, |slot, cx| *slot = (key, self.load(pixels, w, cx)));
        }
        state.read(cx).1.clone()
    }

    fn load(&self, edge: u32, w: &Window, cx: &mut App) -> Entity<Thumb> {
        let Self {
            file,
            source,
            store,
        } = self.clone();
        cx.new(|cx: &mut Context<Thumb>| {
            cx.on_release_in(w, |thumb, w, _| {
                if let Some(image) = thumb.image.take() {
                    let _ = w.drop_image(image);
                }
            })
            .detach();
            let task = cx.spawn(async move |weak, cx| {
                if let Some(pixels) = store.station_image(file, source, edge).await {
                    let _ = weak.update(cx, |this, cx| {
                        this.image = Some(crate::preview::render(pixels));
                        cx.notify();
                    });
                }
            });
            Thumb {
                image: None,
                _task: task,
            }
        })
    }

    pub(super) fn tooltip(&self, text: &str, w: &mut Window, cx: &mut App) -> gpui::AnyView {
        let edge = (296. * w.scale_factor()).ceil() as u32;
        let thumb = self.load(edge.clamp(296, 512), w, cx);
        let text = text.to_owned();
        Tooltip::element(move |_, _| {
            div()
                .flex()
                .flex_col()
                .w(px(296.))
                .gap(theme::GAP)
                .child(div().w_full().h(px(198.)).child(thumb.clone()))
                .child(
                    div()
                        .truncate()
                        .text_size(theme::SMALL_TEXT)
                        .child(text.clone()),
                )
        })
        .build(w, cx)
    }
}

pub(super) struct Thumb {
    image: Option<Arc<RenderImage>>,
    _task: Task<()>,
}
impl Render for Thumb {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let cell = div().size_full().flex().items_center().justify_center();
        if let Some(image) = &self.image {
            cell.child(
                img(image.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
        } else {
            cell.child(icon("image").size(px(24.)))
        }
    }
}
