//! 只为当前视口排队. 快速滚动时先出轻量小图, 停稳补清晰图, 离屏任务取消.
use super::*;
use futures_lite::future;
use std::time::Duration;

const MAX_FRAMES: usize = 4096;

pub(super) struct Frame {
    pub(super) image: Option<Arc<RenderImage>>,
    edge: u32,
    used: u64,
    bytes: usize,
}
impl Frame {
    pub(super) fn release(self, win: &mut Window) {
        if let Some(image) = self.image {
            let _ = win.drop_image(image);
        }
    }
}

fn request_edge(width: f32, scale: f32, targets: usize, budget: usize) -> u32 {
    let cap = ((budget / 4 / targets.max(1)) as f64).sqrt() as u32;
    ((width * scale * 1.28).ceil() as u32)
        .next_multiple_of(64)
        .clamp(64, cap.clamp(64, 1024))
}

impl Wall {
    pub(in crate::preview) fn trim_idle(&mut self, win: &mut Window, low: bool) {
        let keep = self
            .layout
            .range(if low { 0. } else { self.layout.height * 0.3 });
        let victims: Vec<_> = self
            .cache
            .keys()
            .filter(|i| !keep.contains(i))
            .copied()
            .collect();
        for i in victims {
            if let Some(tile) = self.cache.remove(&i) {
                self.bytes -= tile.bytes;
                tile.release(win);
                self.tried[i] = false;
            }
        }
    }

    fn next(&mut self, dpi: f32) -> Option<(usize, u32, Quality)> {
        let grid = &self.layout;
        let margin = grid.height * if self.album.remote { 0.15 } else { 0.8 };
        // 不让超大窗口的额外预读区和缓存相互挤占, 造成反复淘汰重读.
        let mut range = grid.range(margin);
        let capacity = MAX_FRAMES.min(self.budget / (64 * 64 * 4));
        if range.len() > capacity {
            range = grid.range(0.);
            if range.len() > capacity {
                let start = range.start + (range.len() - capacity) / 2;
                range = start..start + capacity;
            }
        }
        let edge = request_edge(grid.cell, dpi, range.len(), self.budget);
        let mut need = None;
        self.clock = self.clock.wrapping_add(1);
        let mut priority = (true, true, true, usize::MAX);
        for i in range {
            let t = grid.tiles[i];
            let top = t.top - grid.scroll;
            if top + t.height < -margin {
                continue;
            }
            let outside = top + t.height < 0. || top >= grid.height;
            let frame = self.cache.get_mut(&i);
            let upgrade = frame.is_some();
            if let Some(frame) = frame {
                frame.used = self.clock;
                if frame.image.is_none() || frame.edge >= edge {
                    continue;
                }
            }
            if self.pending.contains_key(&i) {
                continue;
            }
            let moving = self.settling.is_some();
            let draft = !outside
                && !self.tried[i]
                && !upgrade
                && (moving || !self.album.solid_state)
                && self.album.images[i]
                    .size
                    .is_some_and(|len| len > 128 * 1024)
                && self.album.images[i].extension().is_some_and(|e| {
                    ["jpg", "jpeg", "jpe"]
                        .iter()
                        .any(|ext| e.eq_ignore_ascii_case(std::ffi::OsStr::new(ext)))
                });
            if moving && !draft {
                continue;
            }
            let score = (outside, !draft, upgrade, i);
            if score < priority {
                priority = score;
                need = Some((
                    i,
                    edge,
                    if draft {
                        Quality::Draft
                    } else {
                        Quality::Final
                    },
                ));
            }
        }
        need
    }

    fn put(
        &mut self,
        index: usize,
        edge: u32,
        result: Option<(Arc<RenderImage>, (u32, u32))>,
        win: &mut Window,
    ) {
        let image = result.map(|(image, source)| {
            self.layout.dimension(index, source);
            image
        });
        let bytes = image.as_ref().map_or(0, |frame| {
            let s = frame.size(0);
            s.width.0 as usize * s.height.0 as usize * 4
        });
        if let Some(old) = self.cache.remove(&index) {
            self.bytes -= old.bytes;
            old.release(win);
        }
        // 视口外最久未使用的先退, 所有条目都可见时优先淘汰旧的过大分辨率.
        while (self.bytes + bytes > self.budget || self.cache.len() >= MAX_FRAMES)
            && !self.cache.is_empty()
        {
            let Some(key) = self
                .cache
                .iter()
                .min_by_key(|(_, f)| (f.used, std::cmp::Reverse(f.bytes)))
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(frame) = self.cache.remove(&key) {
                self.bytes -= frame.bytes;
                frame.release(win);
            }
        }
        self.bytes += bytes;
        self.cache.insert(
            index,
            Frame {
                image,
                edge,
                used: self.clock,
                bytes,
            },
        );
    }

    pub(super) fn scroll_pause(&mut self, cx: &mut Context<Preview>) {
        let wait = cx
            .background_executor()
            .timer(Duration::from_millis(if self.album.remote {
                140
            } else {
                80
            }));
        self.settling = Some(cx.spawn(async move |weak, cx| {
            wait.await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(wall) = &mut this.wall {
                    wall.settling = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn schedule(
        &mut self,
        win: &mut Window,
        limit: u32,
        settings: xfm_core::ThumbnailSettings,
        cx: &mut Context<Preview>,
    ) {
        let token = self.store.generation();
        if self.generation != token {
            self.pending.clear();
            self.generation = token;
            self.stopped = false;
            let settings = settings.bounded();
            let cap = (if self.embedded {
                settings.pane_mib
            } else {
                settings.window_mib
            }) as usize
                * 1024
                * 1024;
            if cap < self.bytes {
                for tile in self.cache.drain().map(|(_, v)| v) {
                    tile.release(win);
                }
                self.bytes = 0;
            }
            self.budget = cap;
        }
        let view = self.layout.range(if self.settling.is_some() {
            0.
        } else {
            self.layout.height * if self.album.remote { 0.15 } else { 0.8 }
        });
        self.pending.retain(|index, _| view.contains(index));
        let lanes = if self.album.solid_state { 3 } else { 1 };
        while !self.stopped && self.pending.len() < lanes {
            let Some((index, edge, quality)) = self.next(win.scale_factor()) else {
                break;
            };
            #[cfg(windows)]
            let quality = if self.device.is_some() {
                Quality::Final
            } else {
                quality
            };
            #[cfg(windows)]
            let request = if let Some(device) = &self.device {
                device.request(index, edge, cx)
            } else {
                self.store
                    .request(self.album.clone(), index, edge, limit, quality)
            };
            #[cfg(not(windows))]
            let request = self
                .store
                .request(self.album.clone(), index, edge, limit, quality);
            let Some(rx) = request else {
                self.stopped = true;
                break;
            };
            let source = Arc::downgrade(&self.album);
            let deadline = cx.background_executor().timer(Duration::from_secs(12));
            let task = cx.spawn_in(win, async move |weak, cx| {
                let result = future::or(async { Some(rx.recv().await) }, async {
                    deadline.await;
                    None
                })
                .await;
                let _ = weak.update_in(cx, |this, win, cx| {
                    let Some(wall) = this.wall.as_mut() else {
                        return;
                    };
                    if !source.ptr_eq(&Arc::downgrade(&wall.album)) || !wall.grid() {
                        return;
                    }
                    wall.pending.remove(&index);
                    if token == wall.store.generation() {
                        match result {
                            None => wall.stopped = true,
                            Some(Err(_)) => {}
                            Some(Ok(tile)) => {
                                wall.tried[index] = true;
                                if let Some(tile) = tile {
                                    let edge = if tile.quality == Quality::Draft {
                                        0
                                    } else {
                                        edge
                                    };
                                    wall.put(
                                        index,
                                        edge,
                                        Some((render(tile.pixels), tile.source)),
                                        win,
                                    );
                                } else if quality == Quality::Final {
                                    if let Some(old) = wall.cache.get_mut(&index) {
                                        old.edge = edge;
                                    } else {
                                        wall.put(index, edge, None, win);
                                    }
                                }
                            }
                        }
                    }
                    // 立即补满工作队列, 不让解码速度受显示器刷新率限制.
                    wall.schedule(win, this.prefs.network.limit_mib, this.prefs.thumbnails, cx);
                    cx.notify();
                });
            });
            self.pending.insert(index, task);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn square_tiles_share_a_bounded_pixel_budget_on_high_dpi() {
        for budget in [64 << 20, 192 << 20] {
            for n in [1, 40, 200, 2500] {
                let edge = request_edge(300., 4., n, budget) as usize;
                assert!(edge <= 1024);
                assert!(edge * edge * 4 * n <= budget);
            }
        }
    }
}
