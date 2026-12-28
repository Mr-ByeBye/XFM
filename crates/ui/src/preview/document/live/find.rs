use super::*;
use std::sync::Arc;
use xfm_preview::document::BookMatches;

#[derive(Default)]
pub(super) struct Search {
    matches: Option<BookMatches>,
    pending: Option<Arc<()>>,
}

impl Search {
    pub(super) fn count(&self, selection: Range<usize>) -> String {
        if let Some(hits) = &self.matches {
            let current = hits.index(selection).map_or(0, |i| i + 1);
            format!("{current}/{}", hits.count())
        } else if self.pending.is_some() {
            "...".into()
        } else {
            String::new()
        }
    }
}

impl Reader {
    fn search_selection(&self) -> bool {
        self.prompt
            .as_ref()
            .and_then(|p| p.office.as_ref()?.matches.as_ref())
            .is_some_and(|hits| hits.index(self.range()).is_some())
    }

    pub(super) fn reset_office_search(&mut self) {
        if self.search_selection() {
            self.clear_selection();
            if !self.reading_slides && self.has_layouts() {
                self.scroll = ScrollHandle::new();
                self.top.set(0);
                self.restore.set(None);
            }
        }
        if let Some(search) = self.prompt.as_mut().and_then(|p| p.office.as_mut()) {
            *search = Search::default();
        }
    }

    pub(super) fn dismiss_prompt(&mut self) {
        // 查找为了突出命中内容临时进入阅读视图. 关闭后保留页码, 恢复幻灯片布局
        if !self.reading_slides && self.has_layouts() {
            self.reset_office_search();
        }
        self.prompt = None;
        self.note = None;
    }

    fn next_office_match(&mut self, backwards: bool) {
        let Some(hits) = self
            .prompt
            .as_ref()
            .and_then(|p| p.office.as_ref()?.matches.as_ref())
        else {
            return;
        };
        if let Some(hit) = hits.locate(self.search_from(backwards), backwards) {
            self.show_hit(hit, false);
        } else {
            self.note = Some("未找到匹配内容");
        }
    }

    pub(super) fn find_office(
        &mut self,
        query: String,
        backwards: bool,
        cx: &mut Context<Preview>,
    ) {
        let Some(search) = self.prompt.as_mut().and_then(|p| p.office.as_mut()) else {
            return;
        };
        if search.pending.is_some() || query.is_empty() {
            return;
        }
        if search.matches.is_some() {
            self.next_office_match(backwards);
            cx.notify();
            return;
        }
        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        search.pending = Some(token);
        let doc = self.doc.clone();
        let job = cx.background_spawn(async move {
            let hits = doc.book_matches(&query, || weak.strong_count() == 0);
            (weak, hits)
        });
        cx.spawn(async move |view, cx| {
            let (weak, matches) = job.await;
            if weak.strong_count() != 0 {
                let _ = view.update(cx, |this, cx| {
                    if let Some(r) = &mut this.reader
                        && let Some(search) = r.prompt.as_mut().and_then(|p| p.office.as_mut())
                    {
                        search.pending = None;
                        search.matches = matches;
                        r.next_office_match(backwards);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_jump_keeps_layout_but_search_selects_the_hit() {
        let bytes = futures_lite::future::block_on(async {
            let mut zip = async_zip::base::write::ZipFileWriter::new(Vec::new());
            for i in [1, 2] {
                let path = format!("ppt/slides/slide{i}.xml");
                let entry =
                    async_zip::ZipEntryBuilder::new(path.into(), async_zip::Compression::Stored);
                let xml = format!("<sld><cSld><p><t>demo{i}</t></p></cSld></sld>");
                zip.write_entry_whole(entry, xml.as_bytes()).await.unwrap();
            }
            zip.close().await.unwrap()
        });
        let mut reader = Reader::new(xfm_preview::read_office("pptx", bytes, || false).unwrap());
        let page = reader.doc.locate(false, "2", true, 0, false).unwrap();
        reader.show_hit(page, true);
        assert_eq!(reader.page, 1);
        assert!(!reader.selected());
        let search = Search {
            matches: reader.doc.book_matches("demo", || false),
            ..Default::default()
        };
        let hit = search
            .matches
            .as_ref()
            .unwrap()
            .locate(reader.search_from(false), false)
            .unwrap();
        reader.show_hit(hit, false);
        assert!(reader.selected());
        assert_eq!(reader.page, 1);
        assert_eq!(search.count(reader.range()), "2/2");
        assert_eq!(&reader.text().body[reader.range()], "demo");
    }
}
