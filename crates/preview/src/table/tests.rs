use super::*;

#[test]
fn excel_addresses_reject_out_of_bounds_or_partial_input() {
    for (s, p) in [
        ("A1", (1, 1)),
        ("Z12", (12, 26)),
        ("AA520", (520, 27)),
        ("XFD1048576", (MAX_ROW, MAX_COL)),
    ] {
        assert_eq!(position(s), Some(p));
        assert_eq!(address(p), s);
    }
    assert_eq!(position("  $bb$7 "), Some((7, 54)));
    for s in [
        "", "2", "1A", "🦀4", "A0", "A+4", "XFE1", "A1048577", "ABCD1", "A2:B3", "A1 2",
    ] {
        assert_eq!(position(s), None);
    }
}

fn sample() -> Sheet {
    let mut s = Sheet {
        rows: MAX_ROW,
        cols: MAX_COL,
        ..Default::default()
    };
    s.hidden_rows.insert(2);
    s.hidden_cols.insert(3);
    s.merges.push(((3, 2), (3, 4)));
    for (p, t) in [
        ((1, 1), "灯\t光"),
        ((1, 2), "=1+2"),
        ((1, 3), "skip"),
        ((1, 4), "-12.4"),
        ((2, 1), "skip"),
        ((3, 1), "b\"c\nd"),
        ((3, 2), "ALPHA"),
        ((MAX_ROW, MAX_COL), "Alpha"),
    ] {
        s.cells.insert(
            p,
            Cell {
                text: t.to_owned(),
                ..Default::default()
            },
        );
    }
    s
}

#[test]
fn sparse_search_and_selection_skip_invisible_values_and_reject_huge_rectangles() {
    let sheet = sample();
    assert_eq!(sheet.anchor((3, 4)), (3, 2));
    assert_eq!(sheet.matches("alPh", || false), [(3, 2), sheet.size()]);
    assert!(sheet.matches("skip", || false).is_empty());
    assert!(sheet.matches("a", || true).is_empty());
    assert!(sheet.tsv((1, 1), sheet.size()).is_none());
    let copy = sheet.tsv((3, 4), (1, 1)).unwrap();
    assert!(copy.protected);
    assert_eq!(
        copy.text,
        "\"灯\t光\"\t'=1+2\t-12.4\r\n\"b\"\"c\nd\"\tALPHA\t"
    );
}

#[test]
fn tsv_text_preserves_ids_but_does_not_create_live_formulas() {
    let s = parse(
        "csv",
        "ID,Price,Literal\n00012,+4,  @SUM(1)\n1234567890123456789,-1e6,ok",
        false,
        || false,
    )
    .unwrap();
    let a = s.tsv((2, 1), (3, 2)).unwrap();
    assert!(!a.protected);
    assert_eq!(a.text, "00012\t+4\r\n1234567890123456789\t-1e6");
    assert!(s.tsv((2, 3), (2, 3)).unwrap().protected);
}

#[test]
fn merged_range_can_end_on_a_hidden_column_and_row() {
    let sheet = sample();
    assert_eq!(sheet.tsv((1, 2), (2, 3)).unwrap().text, "'=1+2");
    assert_eq!(sheet.tsv((2, 3), (3, 4)).unwrap().text, "");
    assert!(sheet.tsv((2, 1), (2, 4)).is_none());
}
