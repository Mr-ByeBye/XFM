use super::*;
use crate::document::Document;

fn csv(body: &str) -> Sheet {
    parse("csv", body, false, || false).unwrap()
}

#[test]
fn encoding_and_line_endings_match_the_source_reader() {
    let utf16: Vec<_> = "\u{feff}姓名,序号\r\n王,001"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for (bytes, value) in [
        (utf16, "王"),
        (b"\xef\xbb\xbfname,id\r\nMia,001".to_vec(), "Mia"),
        (b"name,id\r\xd6\xd0\xce\xc4,001".to_vec(), "中文"),
        (b"name,id\ncaf\xe9,001".to_vec(), "café"),
    ] {
        let doc = Document::parse_owned("csv", bytes).unwrap();
        let s = csv(&doc.text(true).body);
        assert_eq!(s.cells[&(2, 1)].text, value);
        assert_eq!(s.cells[&(2, 2)].text, "001");
        assert_eq!((s.rows, s.cols, s.partial), (2, 2, false));
    }
}

#[test]
fn no_numeric_coercion_or_formula_execution() {
    let s =
        csv(" 编号 ,备注,记录,日期\n00001234567890123456789,\" a,\"\"b\"\"\n中文 \",=2+2,3-04\n");
    assert_eq!((s.rows, s.cols, s.partial), (2, 4, false));
    assert_eq!(s.cells[&(1, 1)].text, " 编号 ");
    assert_eq!(s.cells[&(2, 1)].text, "00001234567890123456789");
    assert_eq!(s.cells[&(2, 2)].text, " a,\"b\"\n中文 ");
    assert_eq!(s.cells[&(2, 3)].text, "=2+2");
    assert_eq!(s.cells[&(2, 4)].text, "3-04");
    assert!(s.widths[&1] > s.widths[&4]);
}

#[test]
fn delimiter_detection_respects_quotes_and_explicit_directives() {
    let prices = csv("品名;金额\n苹果;3,50\n梨;4,10");
    assert_eq!((prices.rows, prices.cols, prices.partial), (3, 2, false));
    assert_eq!(prices.cells[&(2, 2)].text, "3,50");
    assert_eq!(prices.cells[&(3, 2)].text, "4,10");
    for (ext, body, expected) in [
        ("csv", "a,b\n\"x;y;z\",\"a;b;c;d\"", "a;b;c;d"),
        ("csv", "a\tb\nx\t\"1,2\n3,4\"", "1,2\n3,4"),
        ("csv", "SEP=|\na|b\nx|1,2,3", "1,2,3"),
        ("csv", "sep=;\na;b\nx;1,2,3", "1,2,3"),
        ("tsv", "a,b\tc,d,e\nx\t\"a\tb,c,d\"", "a\tb,c,d"),
    ] {
        let s = parse(ext, body, false, || false).unwrap();
        assert_eq!((s.rows, s.cols, s.partial), (2, 2, false), "{body:?}");
        assert_eq!(s.cells[&(2, 2)].text, expected);
    }
    assert_eq!(csv("sep=;xx,y\n").cells[&(1, 1)].text, "sep=;xx");
}

#[test]
fn sparse_cells_keep_leading_trailing_and_blank_positions() {
    let s = csv("\n,,id,\n\n\"\",x,,,\n");
    assert_eq!((s.rows, s.cols, s.cells.len()), (4, 5, 2));
    assert_eq!(s.cells[&(2, 3)].text, "id");
    assert_eq!(s.cells[&(4, 2)].text, "x");
    for (body, dims) in [
        ("", (0, 0)),
        ("\n", (1, 1)),
        (",,", (1, 3)),
        ("\"\"", (1, 1)),
    ] {
        let s = csv(body);
        assert_eq!((s.rows, s.cols), dims);
        assert!(s.cells.is_empty() && !s.partial);
    }
}

#[test]
fn truncated_and_broken_records_are_never_reported_as_complete() {
    for body in ["ok,1\nnew,123", "ok,1\nnew,\"abc\n", "ok,1\nnew,", "ok,1\n"] {
        let s = parse("csv", body, true, || false).unwrap();
        assert_eq!((s.rows, s.cols, s.partial), (1, 2, true));
        assert_eq!(s.cells.len(), 2);
    }
    for bad in ["\"unterminated", "\"bad\"suffix", "\"broken\"\"quote"] {
        let s = csv(&format!("id,body\n1,{bad}"));
        assert!(s.partial);
        assert_eq!(s.cells[&(2, 2)].text, bad);
    }
}

#[test]
fn dimensions_payload_and_cancellation_are_bounded() {
    let s = csv(&format!("{}x,y\nend", ",".repeat(MAX_COL - 1)));
    assert_eq!((s.rows, s.cols, s.partial), (2, MAX_COL, true));
    assert_eq!(s.cells[&(1, MAX_COL)].text, "x");
    let s = csv(&format!(
        "{}\n123,{}",
        "x".repeat(MAX_FIELD),
        "y".repeat(MAX_FIELD + 1)
    ));
    assert!(s.partial && s.cells.len() == 1 && s.rows == 1);
    assert_eq!(s.widths[&1], 320.0);
    let calls = std::cell::Cell::new(0);
    assert!(
        parse("csv", &"abc,def\n".repeat(4096), false, || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        })
        .is_none()
    );
    assert!(parse("tsv", "", false, || true).is_none());
}

#[test]
fn empty_fields_do_not_consume_the_cell_budget_but_rows_are_bounded() {
    let blank = csv(&"\n".repeat(MAX_ROW + 1));
    assert!(blank.partial && blank.cells.is_empty());
    assert_eq!((blank.rows, blank.cols), (MAX_ROW, 1));
    let dense = csv(&",x,\n".repeat(MAX_CELLS + 1));
    assert!(dense.partial);
    assert_eq!(dense.cells.len(), MAX_CELLS);
    assert_eq!(dense.rows, MAX_CELLS);
    assert_eq!(dense.cells[&(MAX_CELLS, 2)].text, "x");
}
