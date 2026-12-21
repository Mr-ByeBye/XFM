//! 固定窗格和独立窗口共用的 PDF 阅读器. 以页码和页内比例作为视口起点,
//! 不遍历整份文档, 也不需要把几十万页换算成一个低精度的浮点滚动距离.
use super::*;
use xfm_platform::PDF_MAX_EDGE;
use xfm_preview::PdfPage;

mod controls;
#[cfg(test)]
mod tests;

const GAP: f32 = 8.;
const TRACK: f32 = 10.;
const MAX_PAGES: usize = 12;
const MAX_PIXELS: u32 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq)]
enum Zoom {
    #[default]
    Width,
    Fit,
    Exact(f32),
}

#[derive(Clone, Copy, Default)]
pub(super) struct Position {
    page: u32,
    fraction: f32,
    pan: f32,
    single: bool,
    zoom: Zoom,
    turns: u8,
}

struct Page {
    request: PdfPage,
    // 保留失败页的占位, 避免不断提交同一坏页.
    image: Option<Arc<RenderImage>>,
    natural: Option<(u32, u32)>,
}

impl Page {
    fn pixels(&self) -> u32 {
        self.image.as_ref().map_or(0, |frame| {
            let s = frame.size(0);
            s.width.0 as u32 * s.height.0 as u32
        })
    }

    fn release(self, win: &mut Window) {
        if let Some(image) = self.image {
            let _ = win.drop_image(image);
        }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    index: u32,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    span: f32,
    scale: f32,
}

enum Drag {
    Page(Point<Pixels>),
    Thumb(f32),
}

pub(super) struct Pdf {
    pub(super) position: Position,
    pages: u32,
    tx: async_channel::Sender<PdfPage>,
    pending: Option<PdfPage>,
    cache: Vec<Page>,
    width: f32,
    height: f32,
    dpi: f32,
    drag: Option<Drag>,
    input: Option<String>,
    invalid: bool,
    displayed: bool,
}

impl Pdf {
    pub(super) fn new(
        pages: u32,
        tx: async_channel::Sender<PdfPage>,
        mut position: Position,
    ) -> Self {
        position.page = position.page.min(pages.saturating_sub(1));
        Self {
            position,
            pages,
            tx,
            pending: None,
            cache: vec![],
            width: 1.,
            height: 1.,
            dpi: 1.,
            drag: None,
            input: None,
            invalid: false,
            displayed: false,
        }
    }

    pub(super) fn displayed(&self) -> bool {
        self.displayed
    }

    pub(super) fn release(self, win: &mut Window) {
        self.tx.close();
        for page in self.cache {
            page.release(win);
        }
    }

    fn page(&self, index: u32) -> Option<&Page> {
        self.cache.iter().find(|p| p.request.index == index)
    }

    fn slot(&self, index: u32) -> Slot {
        let pos = self.position;
        let (w, h) = self
            .page(index)
            .and_then(|p| p.natural)
            .or_else(|| self.page(pos.page).and_then(|p| p.natural))
            .unwrap_or((794, 1123));
        let (w, h) = if pos.turns.is_multiple_of(2) {
            (w, h)
        } else {
            (h, w)
        };
        let (w, h) = (w.max(1) as f32, h.max(1) as f32);
        let avail = (self.width - TRACK - GAP * 2.).max(1.);
        let fit_width = avail / w;
        let scale = match pos.zoom {
            Zoom::Width => fit_width,
            Zoom::Fit => fit_width.min((self.height - GAP * 2.).max(1.) / h),
            Zoom::Exact(k) => k,
        }
        .min(65536. / w.max(h));
        let (width, height) = (w * scale, h * scale);
        let limit = ((width - avail) * 0.5).max(0.);
        let left = (self.width - TRACK - width) * 0.5 + (pos.pan * width).clamp(-limit, limit);
        // 只有极端长宽比的页面或很小的缩放才需拉开间距, 保证任一视口都能放进缓存.
        let span = (height + GAP).max(self.height / (MAX_PAGES - 3) as f32);
        let top = if pos.single {
            ((self.height - height) * 0.5).max(GAP)
        } else {
            GAP
        };
        Slot {
            index,
            left,
            top,
            width,
            height,
            span,
            scale,
        }
    }

    fn limit(&self, slot: Slot) -> f32 {
        if self.position.single || slot.index == self.pages - 1 {
            ((slot.height + GAP * 2. - self.height) / slot.span).clamp(0., 1.)
        } else {
            1.
        }
    }

    fn visible(&self) -> Vec<Slot> {
        let mut slots = Vec::with_capacity(4);
        let current = self.slot(self.position.page);
        let mut y = -self.position.fraction.min(self.limit(current)) * current.span;
        for index in self.position.page..self.pages {
            let mut slot = self.slot(index);
            slot.top += y;
            if !slots.is_empty() && (slot.top >= self.height || slots.len() >= MAX_PAGES - 2) {
                break;
            }
            y += slot.span;
            slots.push(slot);
            if self.position.single {
                break;
            }
        }
        slots
    }

    fn jump(&mut self, page: u32) {
        self.position.page = page.min(self.pages - 1);
        self.position.fraction = 0.;
        self.cancel_input();
    }

    fn turn(&mut self, next: bool) {
        let page = self.position.page;
        let target = if next {
            page + 1
        } else {
            page.saturating_sub(1)
        };
        if target < self.pages && target != page {
            self.jump(target);
        }
    }

    fn scroll(&mut self, dy: f32, turn_at_edge: bool) {
        let position = self.position;
        let mut slot = self.slot(position.page);
        let mut offset = position.fraction.min(self.limit(slot)) * slot.span
            + dy.clamp(-3. * self.height, 3. * self.height);
        if position.single {
            let end = self.limit(slot);
            if turn_at_edge && dy > 0. && position.fraction >= end && position.page + 1 < self.pages
            {
                self.turn(true);
                return;
            }
            if turn_at_edge && dy < 0. && position.fraction <= 0. && position.page > 0 {
                self.turn(false);
                self.position.fraction = self.limit(self.slot(self.position.page));
                return;
            }
        } else {
            while offset >= slot.span && slot.index + 1 < self.pages {
                offset -= slot.span;
                slot = self.slot(slot.index + 1);
            }
            while offset < 0. && slot.index != 0 {
                slot = self.slot(slot.index - 1);
                offset += slot.span;
            }
        }
        self.position.page = slot.index;
        self.position.fraction = (offset / slot.span).clamp(0., self.limit(slot));
    }

    fn pan(&mut self, dx: f32) {
        let slot = self.slot(self.position.page);
        let limit = ((slot.width - self.width + TRACK + GAP * 2.) * 0.5).max(0.);
        let x = slot.left - (self.width - TRACK - slot.width) * 0.5;
        self.position.pan = (x + dx).clamp(-limit, limit) / slot.width;
    }

    fn zoom_at(&mut self, factor: f32, x: f32, y: f32) {
        let slots = self.visible();
        let Some(anchor) = slots
            .iter()
            .rev()
            .find(|slot| slot.top <= y)
            .or(slots.first())
        else {
            return;
        };
        let new_scale = (anchor.scale * factor).clamp(0.025, 16.);
        self.position.zoom = Zoom::Exact(new_scale);
        self.position.page = anchor.index;
        self.position.fraction = 0.;
        self.position.pan = 0.;
        let changed = self.slot(anchor.index);
        let k = changed.scale / anchor.scale;
        self.pan(x - (x - anchor.left) * k - changed.left);
        self.scroll(changed.top + (y - anchor.top) * k - y, false);
    }

    fn plan(&self, slots: &[Slot]) -> Vec<PdfPage> {
        let mut targets = slots.to_vec();
        if let Some(last) = slots.last()
            && last.index + 1 < self.pages
        {
            targets.push(self.slot(last.index + 1));
        }
        if self.position.page > 0 {
            targets.push(self.slot(self.position.page - 1));
        }
        // 先按最坏的正方形页面分配像素. 缩放按 128 像素分档, 连续缩放时沿用已绘制帧.
        let per_page = MAX_PIXELS / targets.len().max(1) as u32;
        let cap = ((per_page as f64).sqrt() as u32).min(PDF_MAX_EDGE);
        targets
            .into_iter()
            .map(|slot| {
                let edge = (slot.width.max(slot.height) * self.dpi).ceil() as u32;
                PdfPage {
                    index: slot.index,
                    edge: edge.next_multiple_of(128).clamp(256, cap),
                    turns: self.position.turns,
                }
            })
            .collect()
    }

    fn request(&mut self, slots: &[Slot]) {
        if self.pending.is_some() {
            return;
        }
        let targets = self.plan(slots);
        let needed = targets
            .iter()
            .enumerate()
            .filter_map(|(i, &want)| {
                let cached = self
                    .page(want.index)
                    .filter(|p| p.request.turns == want.turns);
                if cached.is_some_and(|p| p.image.is_none() || p.request.edge >= want.edge) {
                    None
                } else {
                    // 可见缺页 > 可见页提高清晰度 > 一页前后预取.
                    Some(((i >= slots.len(), cached.is_some(), i), want))
                }
            })
            .min_by_key(|(priority, _)| *priority);
        if let Some((_, request)) = needed
            && self.tx.try_send(request).is_ok()
        {
            self.pending = Some(request);
        }
    }

    fn evict(&mut self, targets: &[PdfPage], mut release: impl FnMut(Page)) {
        while self.cache.len() > MAX_PAGES
            || self.cache.iter().map(Page::pixels).sum::<u32>() > MAX_PIXELS
        {
            // 优先回收视口外的帧. 若缩小后同屏页数增多, 再用低分辨率替换超预算的旧大图.
            let victim = self.cache.iter().enumerate().max_by_key(|(_, p)| {
                let desired = targets
                    .iter()
                    .find(|t| t.index == p.request.index && t.turns == p.request.turns);
                (
                    desired.is_none(),
                    desired.map_or(0, |t| p.request.edge.saturating_sub(t.edge)),
                    p.request.index.abs_diff(self.position.page),
                )
            });
            let Some((i, _)) = victim else { break };
            release(self.cache.swap_remove(i));
        }
    }

    pub(super) fn receive(
        &mut self,
        request: PdfPage,
        result: Option<(Arc<RenderImage>, (u32, u32))>,
        win: &mut Window,
    ) -> bool {
        if self.pending != Some(request) {
            return false;
        }
        self.pending = None;
        if request.turns != self.position.turns {
            return false;
        }
        if let Some(i) = self
            .cache
            .iter()
            .position(|p| p.request.index == request.index)
        {
            self.cache.swap_remove(i).release(win);
        }
        let (image, natural) = result.unzip();
        self.cache.push(Page {
            request,
            image,
            natural,
        });
        let targets = self.plan(&self.visible());
        self.evict(&targets, |page| page.release(win));
        self.displayed |= self
            .page(self.position.page)
            .is_some_and(|p| p.request.turns == self.position.turns);
        self.displayed
    }
}
