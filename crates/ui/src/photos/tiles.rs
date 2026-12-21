use super::*;
use futures_lite::future;
use gpui::RenderImage;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use xfm_preview::thumbnails::{Quality, Tile};

struct Frame {
    image: Option<Arc<RenderImage>>,
    bytes: usize,
    edge: u32,
    used: u64,
}
impl Frame {
    fn release(self, w: &mut Window) {
        if let Some(image) = self.image {
            let _ = w.drop_image(image);
        }
    }
}

#[derive(Default)]
pub(super) struct Frames {
    images: HashMap<usize, Frame>,
    pending: HashMap<usize, Task<()>>,
    clock: u64,
    bytes: usize,
    top: Option<usize>,
    pause: Option<Task<()>>,
    stopped: bool,
}
impl Frames {
    pub(super) fn release(&mut self, w: &mut Window) {
        for f in self.images.drain().map(|(_, f)| f) {
            f.release(w)
        }
        *self = Self::default();
    }
    pub(super) fn get(&self, key: usize) -> Option<Arc<RenderImage>> {
        self.images.get(&key)?.image.clone()
    }
    fn put(&mut self, key: usize, edge: u32, result: Option<Tile>, w: &mut Window) {
        let bytes = result.as_ref().map_or(0, |t| t.pixels.len());
        if let Some(prev) = self.images.remove(&key) {
            self.bytes -= prev.bytes;
            prev.release(w);
        }
        self.bytes += bytes;
        self.images.insert(
            key,
            Frame {
                image: result.map(|t| crate::preview::render(t.pixels)),
                bytes,
                edge,
                used: self.clock,
            },
        );
    }
    fn trim(&mut self, budget: usize, w: &mut Window) {
        while self.bytes > budget || self.images.len() > 4096 {
            let Some(key) = self
                .images
                .iter()
                .min_by_key(|(_, v)| (v.used, std::cmp::Reverse(v.bytes)))
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(f) = self.images.remove(&key) {
                self.bytes -= f.bytes;
                f.release(w);
            }
        }
    }
}

impl Workspace {
    pub(crate) fn request_photos(
        &mut self,
        id: PaneId,
        range: std::ops::Range<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_empty() {
            return;
        }
        let n = id.index();
        let tab = self.panes[n].tab();
        let Some(wall) = &tab.photos.wall else { return };
        let Some(list) = tab.visible() else { return };
        let engine = &mut self.photo_engines[n];
        let Some(album) = engine.album.as_ref() else {
            return;
        };
        let frames = &mut engine.tiles;
        if frames.stopped {
            return;
        }
        if frames
            .top
            .replace(range.start)
            .is_some_and(|old| old != range.start)
        {
            let wait = cx
                .background_executor()
                .timer(Duration::from_millis(if album.remote { 160 } else { 90 }));
            frames.pause = Some(cx.spawn(async move |weak, cx| {
                wait.await;
                let _ = weak.update(cx, |this, cx| {
                    this.photo_engines[n].tiles.pause = None;
                    cx.notify();
                });
            }));
        }
        let moving = frames.pause.is_some();
        let top = range.start as f32 * BAND;
        let end = range.end as f32 * BAND;
        let margin = if moving || album.remote {
            0.
        } else {
            (end - top) * 0.45
        };
        let budget = self.desktop.preview.thumbnails.bounded().pane_mib as usize * 1024 * 1024;
        let mut request = Vec::new();
        for row in wall.range(top - margin, end + margin) {
            let Some(&key) = list.order.get(row) else {
                continue;
            };
            let rect = wall.tiles[row];
            if rect.bottom() < px(top - margin) || !engine.info[key].photo {
                continue;
            }
            let outside = rect.bottom() < px(top) || rect.top() > px(end);
            request.push((outside, key, rect.size));
        }
        request.sort_by_key(|e| e.0);
        request.truncate((budget / (64 * 64 * 4)).clamp(1, 4096));
        let keys: HashSet<_> = request.iter().map(|r| r.1).collect();
        frames.pending.retain(|k, _| keys.contains(k));
        frames.clock = frames.clock.wrapping_add(1);
        let lanes = if album.solid_state { 3 } else { 1 };
        let cap = ((budget / 4 / request.len().max(1)) as f32).sqrt() as u32;
        for (_, key, size) in request {
            let edge = ((f32::from(size.width.max(size.height)) * w.scale_factor() * 1.15) as u32)
                .next_multiple_of(64)
                .clamp(64, cap.clamp(64, 1024));
            if let Some(f) = frames.images.get_mut(&key) {
                f.used = frames.clock;
                if f.edge >= edge || f.image.is_none() || moving {
                    continue;
                }
            }
            if frames.pending.len() >= lanes
                || frames.pending.contains_key(&key)
                || (moving && album.remote)
            {
                continue;
            }
            let edge = if moving { edge.min(96) } else { edge };
            let Some(rx) =
                self.thumbnails
                    .request(album.clone(), key, edge, engine.policy.1, Quality::Final)
            else {
                frames.stopped = true;
                break;
            };
            let source = Arc::downgrade(album);
            let deadline = cx.background_executor().timer(Duration::from_secs(12));
            frames.pending.insert(
                key,
                cx.spawn_in(w, async move |weak, cx| {
                    let result = future::or(async { Some(rx.recv().await) }, async {
                        deadline.await;
                        None
                    })
                    .await;
                    let _ = weak.update_in(cx, |this, w, cx| {
                        let engine = &mut this.photo_engines[n];
                        if !engine
                            .album
                            .as_ref()
                            .is_some_and(|a| source.ptr_eq(&Arc::downgrade(a)))
                        {
                            return;
                        }
                        engine.tiles.pending.remove(&key);
                        if engine.policy.2 == this.thumbnails.generation() {
                            match result {
                                Some(Ok(tile)) => {
                                    if let Some(t) = &tile {
                                        let (width, height) = t.source;
                                        if width > 0 && height > 0 {
                                            let ratio = height as f32 / width as f32;
                                            if (engine.info[key].ratio - ratio).abs() > 0.01
                                                && engine.reader.is_none()
                                            {
                                                engine.info[key].ratio = ratio;
                                                engine.refresh = true;
                                            }
                                        }
                                    }
                                    engine.tiles.put(key, edge, tile, w);
                                }
                                Some(Err(_)) => {}
                                None => engine.tiles.stopped = true,
                            }
                        }
                        cx.notify();
                    });
                }),
            );
        }
        frames.trim(budget, w);
    }
}
