//! 结构化预览只在提交查找时建立一次索引. 按 UTF-8 字节位置定位, 不保留文档或查找词
use super::*;

pub(super) fn literal(query: &str) -> Result<regex::Regex, &'static str> {
    if query.is_empty() {
        return Err("未找到匹配内容");
    }
    regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
        .map_err(|_| "未找到匹配内容")
}

pub struct BookMatches(Vec<Range<u32>>);

impl Document {
    /// 仅用于已有正文上限的 Word 和 PPT 预览. 取消时丢弃部分结果
    pub fn book_matches(&self, query: &str, stop: impl Fn() -> bool) -> Option<BookMatches> {
        self.book()?;
        if stop() {
            return None;
        }
        let mut hits = Vec::new();
        if let Ok(re) = literal(query) {
            let body = &self.text(false).body;
            for hit in re.find_iter(body) {
                if hits.len().is_multiple_of(256) && stop() {
                    return None;
                }
                hits.push(hit.start() as u32..u32::try_from(hit.end()).ok()?);
            }
        }
        (!stop()).then_some(BookMatches(hits))
    }
}

impl BookMatches {
    pub fn count(&self) -> usize {
        self.0.len()
    }

    pub fn index(&self, selection: Range<usize>) -> Option<usize> {
        let i = self
            .0
            .binary_search_by_key(&selection.start, |r| r.start as usize)
            .ok()?;
        (self.0[i].end as usize == selection.end).then_some(i)
    }

    pub fn locate(&self, from: usize, backwards: bool) -> Option<Range<usize>> {
        let hits = &self.0;
        let range = if backwards {
            let end = hits.partition_point(|r| r.end as usize <= from);
            hits[..end].last().or_else(|| hits.last())
        } else {
            let start = hits.partition_point(|r| (r.start as usize) < from);
            hits.get(start).or_else(|| hits.first())
        }?;
        Some(range.start as usize..range.end as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_matches_cover_pages_notes_and_literal_unicode_in_both_directions() {
        let body = "例 [X].\n[另] [x].\n附注 [X].".to_owned();
        let next = body.find("[另]").unwrap();
        let note = body.find("附注").unwrap();
        let doc = Document::structured(
            body.clone(),
            "PPTX".into(),
            Book {
                breaks: vec![next],
                slides: vec![(1, 0), (3, next)],
                notes: std::iter::once(note..body.len()).collect(),
                ..Default::default()
            },
        );
        let hits = doc.book_matches("[x].", || false).unwrap();
        assert_eq!(hits.count(), 3);
        let first = hits.locate(0, false).unwrap();
        let second = hits.locate(first.end, false).unwrap();
        let last = hits.locate(first.start, true).unwrap();
        assert_eq!(&body[first.clone()], "[X].");
        assert_eq!(&body[second.clone()], "[x].");
        assert_eq!(hits.index(second.clone()), Some(1));
        assert!(doc.text(false).pages[1].range.contains(&second.start));
        assert!(last.start > note);
        assert_eq!(hits.locate(last.start, true), Some(second));
        assert_eq!(hits.locate(last.end, false), Some(first));
        assert_eq!(hits.index(0..0), None);
    }

    #[test]
    fn book_search_drops_interrupted_results_and_ignores_unstructured_text() {
        let doc = Document::structured("文".repeat(2048), "DOCX".into(), Book::default());
        let checks = std::cell::Cell::new(0);
        assert!(
            doc.book_matches("文", || {
                checks.set(checks.get() + 1);
                checks.get() > 2
            })
            .is_none()
        );
        for query in ["", "absent"] {
            let hits = doc.book_matches(query, || false).unwrap();
            assert_eq!(hits.count(), 0);
            assert_eq!(hits.locate(0, true), None);
            assert_eq!(hits.locate(0, false), None);
        }
        assert!(
            Document::plain("x".into(), String::new())
                .book_matches("x", || false)
                .is_none()
        );
    }
}
