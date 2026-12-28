use super::*;
use gpui::ScrollHandle;

type Reading = (usize, f32, ScrollHandle);
impl Pair {
    fn readings(&self, cx: &Context<Self>) -> Option<[Reading; 2]> {
        let [a, b] = self
            .side
            .each_ref()
            .map(|s| s.read(cx).reader.as_ref().map(|r| r.comparison()));
        Some([a?, b?])
    }
    pub(super) fn word_changed(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(pages) = self.readings(cx) else {
            let view = self.side[i].read(cx);
            if view.reader.is_none() && view.reason != tr("正在加载") && self.loading {
                self.loading = false;
                cx.notify();
            }
            return;
        };
        if !self.started {
            self.started = true;
            self.followed = pages.each_ref().map(|s| Some((s.0, s.1)));
            let [a, b] = self
                .side
                .each_ref()
                .map(|s| s.read(cx).reader.as_ref().map(|r| r.compare_doc()));
            let (Some(a), Some(b)) = (a, b) else { return };
            let life = Arc::downgrade(&self.life);
            let job = cx.background_spawn(async move {
                let stop = || life.strong_count() == 0;
                if stop() {
                    return None;
                }
                let left = a.text(false).body.replace('\u{fffc}', "").into_bytes();
                if stop() {
                    return None;
                }
                let right = b.text(false).body.replace('\u{fffc}', "").into_bytes();
                Diff::new_until(left, right, &stop).map(Arc::new)
            });
            cx.spawn(async move |weak, cx| {
                let diff = job.await;
                let _ = weak.update(cx, |v, cx| {
                    v.diff = diff;
                    v.loading = false;
                    v.jump(false, cx);
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        }
        if !self.linked || !self.originals {
            return;
        }
        let (page, zoom, _) = pages[i];
        if self.followed[i] == Some((page, zoom)) {
            return;
        }
        self.followed[i] = Some((page, zoom));
        let (other, scale, _) = pages[1 - i];
        if page != other || zoom != scale {
            self.followed[1 - i] = self.side[1 - i].update(cx, |v, cx| {
                if let Some(reader) = v.reader.as_mut() {
                    reader.follow(page, zoom);
                    cx.notify();
                    let (page, zoom, _) = reader.comparison();
                    return Some((page, zoom));
                }
                None
            });
        }
        cx.notify();
    }

    // 两个视图排版后再读取滚动位置, 滚轮, 拖动和键盘定位共用同一条同步路径
    pub(super) fn track_word(&self, body: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        let Some(pages) = self.readings(cx) else {
            return body;
        };
        let prev = self.last.clone();
        body.child(
            gpui::canvas(
                |_, _, _| {},
                move |_, (), w, _| {
                    let now = pages.each_ref().map(|p| p.2.offset().y);
                    let old = prev.replace(now);
                    let Some(i) = (0..2).find(|&i| old[i] != now[i]) else {
                        return;
                    };
                    let j = 1 - i;
                    let height = pages[i].2.max_offset().height;
                    let fraction = if height > px(0.) {
                        (now[i] / height).clamp(-1., 0.)
                    } else {
                        0.
                    };
                    let target = pages[j].2.max_offset().height * fraction;
                    if (now[j] - target).abs() >= px(0.5) {
                        pages[j].2.set_offset(point(px(0.), target));
                        let mut next = now;
                        next[j] = target;
                        prev.set(next);
                        w.on_next_frame(|w, _| w.refresh());
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }
}
