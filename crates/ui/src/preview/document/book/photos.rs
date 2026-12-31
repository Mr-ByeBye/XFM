//! 图片归阅读器持有, 不把用户文档的解码帧放进全局资源缓存
use super::*;
use gpui::RenderImage;
use std::{cell::RefCell, collections::HashMap, sync::Arc};
type Key = (usize, [bool; 2]);
#[derive(Default)]
pub(in crate::preview::document) struct Photos {
    platform: Option<Arc<dyn xfm_platform::Platform>>,
    frames: RefCell<HashMap<Key, Option<Arc<RenderImage>>>>,
    last_page: RefCell<HashMap<Key, usize>>,
    pending: RefCell<HashMap<Key, Arc<()>>>,
}

impl Reader {
    pub(in crate::preview) fn prepare_pictures(
        &mut self,
        platform: Arc<dyn xfm_platform::Platform>,
        cover: Option<xfm_preview::document::Cover<Arc<RenderImage>>>,
        cx: &mut Context<Preview>,
    ) {
        let Some(book) = self.doc.book().filter(|b| !b.pictures.is_empty()) else {
            return;
        };
        self.pictures.platform = Some(platform);
        if let Some(cover) = cover {
            self.pictures
                .last_page
                .get_mut()
                .insert((cover.index, cover.flip), self.page);
            self.pictures
                .frames
                .get_mut()
                .insert((cover.index, cover.flip), Some(cover.frame));
        }
        // 从当前页开始, 不提前解码其他幻灯片
        if let Some(page) = self.text().pages.get(self.page)
            && let Ok(index) = book
                .layouts
                .binary_search_by_key(&page.range.start, |v| v.0)
        {
            let slide = &book.layouts[index].1;
            for (i, flip) in slide
                .image
                .map(|i| (i, [false; 2]))
                .into_iter()
                .chain(
                    slide
                        .shapes
                        .iter()
                        .filter_map(|s| Some((s.picture?, s.flip))),
                )
                .take(2)
            {
                self.queue_picture(i, flip, cx);
            }
        }
    }
    pub(in crate::preview) fn take_frames(
        &mut self,
    ) -> impl Iterator<Item = Arc<RenderImage>> + use<> {
        self.pictures.pending.get_mut().clear();
        std::mem::take(self.pictures.frames.get_mut())
            .into_values()
            .flatten()
    }

    pub(in crate::preview) fn trim_pictures(&mut self, win: &mut gpui::Window) {
        let page = self.page;
        let photos = &mut self.pictures;
        photos.last_page.get_mut().retain(|key, used| {
            if page.abs_diff(*used) <= 1 {
                return true;
            }
            photos.pending.get_mut().remove(key);
            if let Some(Some(frame)) = photos.frames.get_mut().remove(key) {
                let _ = win.drop_image(frame);
            }
            false
        });
    }

    pub(super) fn picture(
        &self,
        index: usize,
        flip: [bool; 2],
        cx: &mut Context<Preview>,
    ) -> gpui::Img {
        let key = (index, flip);
        self.pictures.last_page.borrow_mut().insert(key, self.page);
        if let Some(Some(data)) = self.pictures.frames.borrow().get(&key) {
            return img(data.clone());
        }
        self.queue_picture(index, flip, cx);
        img(|_: &mut gpui::Window, _: &mut gpui::App| None)
    }
    fn queue_picture(&self, index: usize, flip: [bool; 2], cx: &mut Context<Preview>) {
        let key = (index, flip);
        let mut pending = self.pictures.pending.borrow_mut();
        if pending.len() < 2
            && !pending.contains_key(&key)
            && !self.pictures.frames.borrow().contains_key(&key)
        {
            self.pictures.last_page.borrow_mut().insert(key, self.page);
            let token = Arc::new(());
            let weak = Arc::downgrade(&token);
            let current = weak.clone();
            pending.insert(key, token);
            let doc = self.doc.clone();
            let platform = self.pictures.platform.clone();
            let job = cx.background_spawn(async move {
                if weak.strong_count() == 0 {
                    return None;
                }
                let frame = doc
                    .book()?
                    .decode_picture(index, flip, platform.as_deref())?;
                Some(crate::preview::render(frame))
            });
            cx.spawn(async move |view, cx| {
                let frame = job.await;
                let _ = view.update(cx, |this, cx| {
                    if let Some(reader) = &this.reader
                        && current.strong_count() > 0
                    {
                        reader.pictures.pending.borrow_mut().remove(&key);
                        reader.pictures.frames.borrow_mut().insert(key, frame);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}
