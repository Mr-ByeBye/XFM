//! 工作簿查找按需读取下一张可见表, 只保存当前表的命中坐标和已查过的空表编号
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Matches {
    hits: Vec<Pos>,
    current: usize,
    skipped: BTreeSet<usize>,
    pub partial: bool,
}

impl Matches {
    pub fn count(&self) -> String {
        let len = self.hits.len();
        let at = if len == 0 { 0 } else { self.current + 1 };
        let warning = if self.partial { "*" } else { "" };
        format!("{at}/{len}{warning}")
    }

    pub fn position(&self) -> Option<Pos> {
        self.hits.get(self.current).copied()
    }

    // 首次查找包含光标, 再次查找从相邻单元格开始. 到达表格边界再决定是否跨表
    pub fn advance(&mut self, cursor: Pos, reverse: bool, initial: bool) -> Option<Pos> {
        let index = if reverse {
            self.hits
                .partition_point(|&p| p < cursor || (initial && p == cursor))
                .checked_sub(1)?
        } else {
            self.hits
                .partition_point(|&p| p < cursor || (!initial && p == cursor))
        };
        let pos = self.hits.get(index).copied()?;
        self.current = index;
        Some(pos)
    }

    pub fn wrap(&mut self, reverse: bool) -> Option<Pos> {
        self.current = if reverse {
            self.hits.len().saturating_sub(1)
        } else {
            0
        };
        self.position()
    }
}

pub(super) struct Query {
    pub book: Option<Arc<Xlsx>>,
    pub digit_width: f32,
    pub index: usize,
    pub sheet: Arc<Sheet>,
    pub cursor: Pos,
    pub reverse: bool,
    pub text: String,
    pub previous: Option<Matches>,
}

pub(super) struct Answer {
    pub switch: Option<(usize, Sheet)>,
    pub matches: Matches,
}

impl Query {
    pub fn run(self, stop: impl Fn() -> bool) -> Option<Answer> {
        if stop() {
            return None;
        }
        let initial = self.previous.is_none();
        let mut matches = self.previous.unwrap_or_else(|| Matches {
            hits: self.sheet.matches(&self.text, &stop),
            partial: self.sheet.partial,
            ..Default::default()
        });
        if initial && matches.advance(self.cursor, self.reverse, true).is_some() {
            return (!stop()).then_some(Answer {
                switch: None,
                matches,
            });
        }
        // 同一工作簿的压缩数据已由预览器验证并固定. 每次只展开一张候选表,
        // 找到结果才切换视图, 用户取消或查询过期都不改变原来的工作表
        if let Some(book) = self.book {
            let count = book.names().len();
            for step in 1..count {
                if stop() {
                    return None;
                }
                let offset = if self.reverse { count - step } else { step };
                let index = (self.index + offset) % count;
                if matches.skipped.contains(&index) {
                    continue;
                }
                let Some(sheet) = book.load_with_digit_width(index, self.digit_width, &stop) else {
                    matches.partial = true;
                    matches.skipped.insert(index);
                    continue;
                };
                matches.partial |= sheet.partial;
                let hits = sheet.matches(&self.text, &stop);
                if hits.is_empty() {
                    matches.skipped.insert(index);
                    continue;
                }
                if matches.hits.is_empty() {
                    matches.skipped.insert(self.index);
                }
                matches.hits = hits;
                matches.wrap(self.reverse);
                return (!stop()).then_some(Answer {
                    switch: Some((index, sheet)),
                    matches,
                });
            }
        }
        matches.wrap(self.reverse);
        (!stop()).then_some(Answer {
            switch: None,
            matches,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_wraps_in_both_directions() {
        let mut hits = Matches {
            hits: vec![(2, 3), (7, 9), (7, 10)],
            ..Default::default()
        };
        assert_eq!(hits.advance((2, 3), false, true), Some((2, 3)));
        assert_eq!(hits.current, 0);
        assert_eq!(hits.advance((2, 3), false, false), Some((7, 9)));
        assert_eq!(hits.current, 1);
        assert_eq!(hits.advance((2, 3), true, false), None);
        assert_eq!(hits.wrap(true), Some((7, 10)));
        assert_eq!(hits.current, 2);
        assert_eq!(hits.advance((7, 10), false, false), None);
        assert_eq!(hits.wrap(false), Some((2, 3)));
        assert_eq!(hits.current, 0);
        assert_eq!(hits.advance((7, 9), true, true), Some((7, 9)));
        assert_eq!(hits.current, 1);
    }

    fn book_request(entries: &[(&str, &str)], reverse: bool) -> Query {
        let data = futures_lite::future::block_on(async {
            let mut zip = async_zip::base::write::ZipFileWriter::new(Vec::new());
            for &(path, sheet) in entries {
                let entry =
                    async_zip::ZipEntryBuilder::new(path.into(), async_zip::Compression::Stored);
                zip.write_entry_whole(entry, sheet.as_bytes())
                    .await
                    .unwrap();
            }
            zip.close().await.unwrap()
        });
        let book = Arc::new(Xlsx::open(data, || false).unwrap());
        Query {
            sheet: Arc::new(book.load(0, || false).unwrap()),
            book: Some(book),
            digit_width: 7.,
            index: 0,
            cursor: (1, 1),
            reverse,
            text: "sample".into(),
            previous: None,
        }
    }

    fn request(reverse: bool) -> Query {
        book_request(
            &[
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<sheet><row><c t="str"><v>Sample</v></c></row></sheet>"#,
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    r#"<sheet><row hidden="1"><c t="str"><v>sample</v></c></row></sheet>"#,
                ),
                ("xl/worksheets/sheet3.xml", "<damaged>"),
                (
                    "xl/worksheets/sheet4.xml",
                    r#"<sheet><row r="8"><c t="str"><v>SAMPLE</v></c><c t="str"><v>sample2</v></c></row></sheet>"#,
                ),
            ],
            reverse,
        )
    }

    #[test]
    fn hidden_sheets_are_not_searched_and_last_sparse_address_is_reachable() {
        let query = book_request(
            &[
                (
                    "xl/workbook.xml",
                    r#"<workbook xmlns:r="urn:r"><sheets>
                <sheet name="First" r:id="a"/><sheet name="Hidden" r:id="b" state="hidden"/>
                <sheet name="Private" r:id="c" state="veryHidden"/><sheet name="Last" r:id="d"/>
                </sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships>
                <Relationship Id="a" Type="test/worksheet" Target="a.xml"/>
                <Relationship Id="b" Type="test/worksheet" Target="b.xml"/>
                <Relationship Id="c" Type="test/worksheet" Target="c.xml"/>
                <Relationship Id="d" Type="test/worksheet" Target="d.xml"/>
                </Relationships>"#,
                ),
                ("xl/a.xml", "<worksheet><sheetData/></worksheet>"),
                (
                    "xl/b.xml",
                    "<worksheet><sheetData><row><c><v>sample</v></c></row></sheetData></worksheet>",
                ),
                (
                    "xl/c.xml",
                    "<worksheet><sheetData><row><c><v>sample</v></c></row></sheetData></worksheet>",
                ),
                (
                    "xl/d.xml",
                    r#"<worksheet><sheetData><row r="1048576"><c r="XFD1048576" t="str"><v>sample</v></c></row></sheetData></worksheet>"#,
                ),
            ],
            false,
        );
        assert_eq!(query.book.as_ref().unwrap().names(), ["First", "Last"]);
        let result = query.run(|| false).unwrap();
        assert_eq!(result.switch.unwrap().0, 1);
        assert_eq!(result.matches.position(), Some((1_048_576, 16_384)));
        assert_eq!(result.matches.count(), "1/1");
    }

    #[test]
    fn workbook_search_skips_hidden_and_broken_sheets_without_opening_unneeded_ones() {
        let first = request(false).run(|| false).unwrap();
        assert!(first.switch.is_none());
        assert_eq!(first.matches.count(), "1/1");
        let mut next = request(false);
        next.previous = Some(first.matches);
        let found = next.run(|| false).unwrap();
        assert_eq!(found.switch.unwrap().0, 3);
        assert_eq!(found.matches.position(), Some((8, 1)));
        assert_eq!(found.matches.count(), "1/2*");
        assert_eq!(found.matches.skipped, [1, 2].into());
        let mut reverse = request(true);
        reverse.previous = Some(request(true).run(|| false).unwrap().matches);
        let found = reverse.run(|| false).unwrap();
        assert_eq!(found.switch.unwrap().0, 3);
        assert_eq!(found.matches.position(), Some((8, 2)));
        assert_eq!(found.matches.count(), "2/2");
    }

    #[test]
    fn sheet_scope_wraps_locally_and_cancelled_workbook_does_not_move() {
        let mut local = request(false);
        local.book = None;
        local.cursor = (1, 2);
        let found = local.run(|| false).unwrap();
        assert!(found.switch.is_none());
        assert_eq!(found.matches.position(), Some((1, 1)));
        let mut missing = request(false);
        missing.text = "absent".into();
        let result = missing.run(|| false).unwrap();
        assert!(result.switch.is_none());
        assert_eq!(result.matches.count(), "0/0*");
        let checks = std::cell::Cell::new(0);
        let mut late = request(false);
        late.cursor = (1, 2);
        let result = late.run(|| {
            checks.set(checks.get() + 1);
            checks.get() > 3
        });
        assert!(result.is_none());
    }
}
