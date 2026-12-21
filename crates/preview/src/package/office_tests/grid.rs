use super::*;
use crate::table::{Align, MAX_COL, MAX_ROW, MAX_TEXT, Style};

fn legacy(body: &str) -> Xlsx {
    Xlsx::open(make(&[("xl/worksheets/sheet1.xml", body)]), || false).unwrap()
}

#[test]
fn uncached_prices_use_numeric_text_and_raw_values_before_formatting() {
    let body = r#"<worksheet><sheetData>
        <row r="3"><c r="D3" t="s"><v>0</v></c></row>
        <row><c r="D4"><f>D3*0.8</f></c><c r="E4"><f>$D$3*65%</f><v/></c></row>
        <row><c r="D5"><f>D3*0.7</f></c><c r="E5"><f>D3*0.6</f></c></row>
        <row><c r="D6" s="1"><f>8000/6.45</f></c><c r="E6"><f>D7*2</f></c></row>
        <row><c r="D7" s="1"><v>1.233</v></c><c r="E7"><f>(D4+1)*2</f></c></row>
        </sheetData></worksheet>"#;
    let book = Xlsx::open(
        make(&[
            ("xl/worksheets/sheet1.xml", body),
            ("xl/sharedStrings.xml", "<sst><si><t>149</t></si></sst>"),
            (
                "xl/styles.xml",
                r#"<styleSheet><cellXfs><xf/><xf numFmtId="2"/></cellXfs></styleSheet>"#,
            ),
        ]),
        || false,
    )
    .unwrap();
    let sheet = book.load(0, || false).unwrap();
    assert_eq!(sheet.cells[&(4, 4)].text, "119.2");
    assert_eq!(sheet.formulas[&(4, 4)], "=D3*0.8");
    assert_eq!(
        sheet.tsv((4, 4), (7, 5)).unwrap().text,
        "119.2\t96.85\r\n104.3\t89.4\r\n1240.31\t2.466\r\n1.23\t240.4"
    );
}

#[test]
fn formula_prices_keep_currency_prefix_and_default_digit_width() {
    let styles = r#"<styleSheet><numFmts><numFmt numFmtId="301" formatCode="&quot;US$&quot;#,##0;\-&quot;US$&quot;#,##0"/></numFmts>
        <fonts><font><name val="Arial"/><sz val="12"/></font></fonts>
        <cellXfs><xf/><xf numFmtId="301"/></cellXfs></styleSheet>"#;
    let body = r#"<worksheet><cols><col min="1" max="1" width="20"/></cols><sheetData>
        <row><c s="1"><f>8000/6.45</f></c><c s="1"><v>-1240.31</v></c></row>
        </sheetData></worksheet>"#;
    let book = Xlsx::open(
        make(&[
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", body),
        ]),
        || false,
    )
    .unwrap();
    assert_eq!(book.default_font(), Some(("Arial", 16.)));
    let sheet = book.load_with_digit_width(0, 8., || false).unwrap();
    assert_eq!(sheet.widths[&1], 165.);
    assert_eq!(sheet.cells[&(1, 1)].text, "US$1,240");
    assert_eq!(sheet.cells[&(1, 2)].text, "-US$1,240");
}

#[test]
fn shared_and_inline_rich_text_keep_each_font_and_utf8_range() {
    let rich = r#"<r><rPr><b/><sz val="24"/><rFont val="Arial"/></rPr><t>标题</t></r>
        <r><rPr><b val="0"/><sz val="11"/><color rgb="FFFF0000"/></rPr><t>&#10;正文</t></r>"#;
    let shared = format!("<sst><si>{rich}</si></sst>");
    let body = format!(
        r#"<worksheet><sheetData><row><c t="s"><v>0</v></c>
        <c t="inlineStr"><is>{rich}</is></c></row></sheetData></worksheet>"#
    );
    let book = Xlsx::open(
        make(&[
            ("xl/sharedStrings.xml", &shared),
            ("xl/worksheets/sheet1.xml", &body),
        ]),
        || false,
    )
    .unwrap();
    let sheet = book.load(0, || false).unwrap();
    for pos in [(1, 1), (1, 2)] {
        let spans = &sheet.spans[&pos];
        let text = &sheet.cells[&pos].text;
        assert_eq!(&text[..spans[0].end], "标题");
        assert_eq!(&text[spans[0].end..spans[1].end], "\n正文");
        let title = spans[0].style.unwrap();
        assert!(title.bold);
        assert_eq!(title.half_points, 48);
        assert_eq!(sheet.family(title), Some("Arial"));
        let body = spans[1].style.unwrap();
        assert_eq!(body.half_points, 22);
        assert!(!body.bold);
        assert_eq!(body.fg, Some(0xff0000));
    }
}

#[test]
fn missing_formulas_never_override_saved_values_or_read_hidden_and_external_data() {
    let body = r#"<worksheet><sheetData><row>
      <c r="A1"><f>2*3</f><v>17</v></c><c r="B1"><f>2*C1</f></c>
      <c r="C1"><f>B1/2</f></c><c r="D1"><f>1/0</f></c>
      <c r="E1"><f>A2*2</f></c><c r="F1"><f>[other]Sheet!A1</f></c>
      <c r="G1"><f>1+2 garbage</f></c><c r="H1"><f>2*I1</f></c>
      <c r="I1"><f>1+2*(3-1)</f></c></row>
      <row hidden="1"><c r="A2"><v>42</v></c></row></sheetData></worksheet>"#;
    let sheet = legacy(body).load(0, || false).unwrap();
    assert_eq!(sheet.cells[&(1, 1)].text, "17");
    for col in 2..=7 {
        assert_eq!(sheet.cells[&(1, col)].text, xfm_core::tr("[公式无缓存值]"));
    }
    assert_eq!(sheet.cells[&(1, 8)].text, "10");
}

#[test]
fn scientific_notation_and_empty_string_formula_use_saved_values_at_real_addresses() {
    let styles = r#"<styleSheet><cellXfs><xf/><xf numFmtId="11"/>
        <xf numFmtId="11" applyNumberFormat="0"/></cellXfs></styleSheet>"#;
    let body = r#"<worksheet><sheetData><row>
        <c r="D1" s="1"><v>0</v></c>
        <c r="A1" s="1"><v>9.995</v></c>
        <c r="C1" s="1"><v>0.0000333</v></c>
        <c r="B1" s="1"><v>-12345e-8</v></c>
        <c r="E1" s="2"><v>12345</v></c>
        <c r="F1" t="str"><f>IF(TRUE,"",123)</f><v/></c>
        <c r="G1"><f>SUM(A1:D1)</f><v/></c>
        </row></sheetData></worksheet>"#;
    let book = Xlsx::open(
        make(&[
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", body),
        ]),
        || false,
    )
    .unwrap();
    let sheet = book.load(0, || false).unwrap();
    assert!(!sheet.partial);
    assert_eq!(sheet.cells[&(1, 1)].text, "1.00E+01");
    assert_eq!(sheet.formulas[&(1, 7)], "=SUM(A1:D1)");
    assert_eq!(sheet.cells[&(1, 2)].text, "-1.23E-04");
    assert_eq!(sheet.cells[&(1, 3)].text, "3.33E-05");
    assert_eq!(sheet.cells[&(1, 4)].text, "0.00E+00");
    assert_eq!(sheet.cells[&(1, 5)].text, "12345");
    assert!(!sheet.cells.contains_key(&(1, 6)));
    assert_eq!(sheet.cells[&(1, 7)].text, xfm_core::tr("[公式无缓存值]"));
}

#[test]
fn malformed_order_repeats_and_oversized_entries_cannot_override_existing_content() {
    let duplicate = r#"<worksheet><sheetData><row><c r="A1"><v>first</v></c>
        <c r="A1"><v>replacement</v></c></row></sheetData></worksheet>"#;
    let sheet = legacy(duplicate).load(0, || false).unwrap();
    assert!(sheet.partial);
    assert_eq!(sheet.cells[&(1, 1)].text, "first");
    let repeated = r#"<worksheet><sheetData><row r="1" hidden="1"/>
        <row r="1"><c><v>private</v></c></row></sheetData></worksheet>"#;
    assert!(legacy(repeated).load(0, || false).is_none());
    let mut bytes = make(&[
        ("xl/worksheets/sheet1.xml", SIMPLE),
        ("xl/worksheets/sheet2.xml", SIMPLE),
    ]);
    let record = bytes.windows(4).position(|r| r == b"PK\x01\x02").unwrap();
    bytes[record + 24..record + 28].copy_from_slice(&(12_u32 * 1024 * 1024 + 1).to_le_bytes());
    let book = Xlsx::open(bytes, || false).unwrap();
    assert!(book.load(0, || false).is_none());
    assert_eq!(book.load(1, || false).unwrap().cells.len(), 1);
}

#[test]
fn worksheet_projection_keeps_visible_order_real_addresses_and_only_saved_results() {
    fn thread_safe<T: Send + Sync>() {}
    thread_safe::<Xlsx>();
    let bytes = make(&[
        ("_rels/.rels", ROOT),
        ("custom/book.xml", BOOK),
        ("custom/_rels/book.xml.rels", RELS),
        ("custom/style.xml", STYLES),
        (
            "custom/strings.xml",
            "<sst><si><r><t>标题</t></r><rPh><t>注音</t></rPh><r><t>文字</t></r></si></sst>",
        ),
        ("custom/summary.xml", DATA),
        ("custom/hidden.xml", SIMPLE),
        ("custom/secret.xml", SIMPLE),
        ("xl/worksheets/sheet1.xml", SIMPLE),
        ("xl/worksheets/sheet2.xml", SIMPLE),
    ]);
    let book = Xlsx::open(bytes, || false).unwrap();
    assert_eq!(book.names(), ["收支汇总", "账簿"]);
    assert_eq!(book.load(1, || false).unwrap().cells[&(1, 1)].text, "样本");
    let sheet = book.load(0, || false).unwrap();
    assert!(!sheet.partial);
    assert_eq!(sheet.size(), (4, 28));
    assert_eq!(sheet.merges, [((1, 1), (1, 2))]);
    assert_eq!(sheet.anchor((1, 2)), (1, 1));
    assert!(sheet.hidden_rows.contains(&2) && sheet.hidden_cols.contains(&9));
    assert!(!sheet.cells.contains_key(&(1, 2)));
    assert_eq!(sheet.cells.len(), 7);
    assert_eq!(sheet.cells[&(1, 1)].text, "标题文字");
    assert_eq!(sheet.cells[&(4, 1)].text, "(￥12,345.67)");
    assert_eq!(sheet.cells[&(4, 2)].text, "000042");
    assert_eq!(sheet.cells[&(4, 3)].text, "1904-01-01 12:00:00");
    assert_eq!(sheet.cells[&(4, 4)].text, "62.5%");
    assert_eq!(sheet.cells[&(4, 27)].style.align, Align::Center);
    assert_eq!(sheet.cells[&(4, 28)].text, xfm_core::tr("[公式无缓存值]"));
    for excluded in [
        "隐",
        "机密",
        "NO_CACHE",
        "HYPERLINK",
        "private",
        "遮盖",
        "注音",
    ] {
        assert!(sheet.matches(excluded, || false).is_empty());
    }
    let copied = sheet.tsv((1, 1), (4, 4)).unwrap();
    assert_eq!(
        copied.text,
        "标题文字\t\t\t\r\n\t\t\t\r\n(￥12,345.67)\t000042\t1904-01-01 12:00:00\t62.5%"
    );
    assert!(book.load(2, || false).is_none());
}

#[test]
fn static_style_theme_borders_width_and_row_height_follow_indexes() {
    let styles = r#"<styleSheet>
        <fonts><font/><font><b/><i/><u/><strike/><sz val="14"/><color rgb="FF2B436A"/></font>
        <font><b val="0"/><color indexed="2"/></font></fonts>
        <fills><fill/><fill><patternFill patternType="solid"><fgColor theme="4" tint="0.5"/></patternFill></fill></fills>
        <borders><border/><border><left style="thin"/><top style="double"/></border>
        <border><right style="medium"/><bottom style="thin"/></border></borders>
        <cellXfs><xf/><xf fontId="1" fillId="1" borderId="1"><alignment horizontal="center" vertical="top" wrapText="1"/></xf>
        <xf borderId="2"/><xf numFmtId="10" fontId="2"/><xf numFmtId="2" applyFill="0" fillId="1">
        <alignment horizontal="left"/></xf></cellXfs></styleSheet>"#;
    let theme = r#"<a:theme xmlns:a="urn:theme"><a:themeElements><a:clrScheme>
        <a:accent1><a:srgbClr val="0000FF"/></a:accent1>
        </a:clrScheme></a:themeElements></a:theme>"#;
    let rels = RELS.replace(
        "</Relationships>",
        r#"<Relationship Id="theme" Type="a/theme" Target="theme.xml"/></Relationships>"#,
    );
    let data = r#"<worksheet><cols><col min="1" max="2" width="20" style="3"/>
        <col min="3" max="3" width="0"/></cols>
        <sheetData>
        <row ht="21"><c s="1" t="str"><v>标题</v></c><c s="2"><v>不显示</v></c></row>
        <row><c><v>0.125</v></c><c s="4"><v>1.005</v></c><c><v>隐列</v></c></row>
        <row ht="0"><c><v>隐行</v></c></row>
        <row s="4"><c><v>42</v></c></row>
        </sheetData><mergeCells><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#;
    let book = Xlsx::open(
        make(&[
            ("_rels/.rels", ROOT),
            ("custom/book.xml", BOOK),
            ("custom/_rels/book.xml.rels", &rels),
            ("custom/style.xml", styles),
            ("custom/theme.xml", theme),
            ("custom/strings.xml", "<sst/>"),
            ("custom/summary.xml", data),
            ("xl/worksheets/sheet1.xml", SIMPLE),
        ]),
        || false,
    )
    .unwrap();
    let sheet = book.load(0, || false).unwrap();
    assert!(!sheet.partial);
    assert_eq!(sheet.widths[&2], 145.0);
    assert_eq!(sheet.heights[&1], 28.0);
    assert_eq!(sheet.cells.len(), 4);
    assert_eq!(
        sheet.cells[&(1, 1)].style,
        Style {
            bold: true,
            fg: Some(0x2b436a),
            bg: Some(0x8080ff),
            border: 15,
            align: Align::Center,
            italic: true,
            underline: true,
            strike: true,
            half_points: 28,
            font: 0,
            wrap: true,
            vertical: -1,
        }
    );
    assert_eq!(
        sheet.cells[&(2, 1)].style,
        Style {
            fg: Some(0xff0000),
            align: Align::Right,
            ..Style::default()
        }
    );
    assert_eq!(sheet.cells[&(2, 1)].text, "12.50%");
    assert_eq!(sheet.cells[&(2, 2)].style, Style::default());
    assert_eq!(sheet.cells[&(2, 2)].text, "1.01");
    assert_eq!(sheet.cells[&(4, 1)].text, "42.00");
}

#[test]
fn empty_broken_missing_and_cancelled_sheets_are_distinct_and_do_not_poison_siblings() {
    let bad = r#"<!DOCTYPE a [<!ENTITY x 'no'>]><worksheet><sheetData><row><c><v>&x;</v></c></row></sheetData></worksheet>"#;
    let bytes = make(&[
        ("xl/worksheets/sheet1.xml", bad),
        (
            "xl/worksheets/sheet2.xml",
            "<worksheet><sheetData/></worksheet>",
        ),
        ("xl/worksheets/sheet3.xml", SIMPLE),
    ]);
    assert!(Xlsx::open(bytes.clone(), || true).is_none());
    let book = Xlsx::open(bytes, || false).unwrap();
    assert!(book.load(0, || false).is_none());
    let empty = book.load(1, || false).unwrap();
    assert!(!empty.partial && empty.cells.is_empty());
    assert!(book.load(2, || true).is_none());
    assert_eq!(book.load(2, || false).unwrap().cells.len(), 1);
    let missing = make(&[
        ("custom/book.xml", BOOK),
        ("custom/_rels/book.xml.rels", RELS),
        ("_rels/.rels", ROOT),
        ("custom/summary.xml", SIMPLE),
    ]);
    let book = Xlsx::open(missing, || false).unwrap();
    assert!(book.load(0, || false).unwrap().partial);
    assert!(book.load(1, || false).is_none());
}

#[test]
fn invalid_xml_duplicates_and_unsupported_external_relations_do_not_expose_unlisted_sheets() {
    let duplicate = make(&[
        ("xl/worksheets/sheet1.xml", SIMPLE),
        ("xl/worksheets/sheet1.xml", SIMPLE),
    ]);
    assert!(Xlsx::open(duplicate, || false).is_none());
    let external = RELS.replace("Target=", r#"TargetMode="External" Target="#);
    let bytes = make(&[
        ("_rels/.rels", ROOT),
        ("custom/book.xml", BOOK),
        ("custom/_rels/book.xml.rels", &external),
        ("xl/worksheets/sheet1.xml", SIMPLE),
    ]);
    assert!(Xlsx::open(bytes, || false).is_none());
    let mut crc = make(&[("xl/worksheets/sheet1.xml", SIMPLE)]);
    let record = crc.windows(4).rposition(|r| r == b"PK\x01\x02").unwrap();
    crc[record + 16] ^= 1;
    assert!(
        Xlsx::open(crc, || false)
            .unwrap()
            .load(0, || false)
            .is_none()
    );
}

#[test]
fn sparse_last_address_and_giant_merges_do_not_expand_into_rectangles() {
    let data = r#"<worksheet><sheetData><row><c><v>a</v></c></row>
      <row r="520"><c r="AA520"><v>hello</v></c></row>
      <row r="1048576"><c r="XFD1048576"><v>last</v></c></row></sheetData>"#;
    let sheet = legacy(&format!("{data}</worksheet>"))
        .load(0, || false)
        .unwrap();
    assert_eq!(sheet.size(), (MAX_ROW, MAX_COL));
    assert_eq!(sheet.cells.len(), 3);
    assert_eq!(sheet.matches("HELLO", || false), [(520, 27)]);
    let merge = r#"<mergeCells><mergeCell ref="A1:XFD1048576"/></mergeCells></worksheet>"#;
    let sheet = legacy(&format!("{data}{merge}")).load(0, || false).unwrap();
    assert_eq!(sheet.size(), (MAX_ROW, MAX_COL));
    assert_eq!(sheet.cells.len(), 1);
    assert_eq!(sheet.anchor((MAX_ROW, MAX_COL)), (1, 1));
    let overlapping = merge.replace("</mergeCells>", r#"<mergeCell ref="A2:C5"/></mergeCells>"#);
    assert!(
        legacy(&format!("{data}{overlapping}"))
            .load(0, || false)
            .is_none()
    );
}

#[test]
fn bounded_shared_string_expansion_marks_partial_without_splitting_utf8() {
    let strings = format!("<sst><si><t>{}</t></si></sst>", "长".repeat(50_000));
    let data = format!(
        "<worksheet><sheetData><row>{}</row></sheetData></worksheet>",
        r#"<c t="s"><v>0</v></c>"#.repeat(120)
    );
    let book = Xlsx::open(
        make(&[
            ("xl/sharedStrings.xml", &strings),
            ("xl/worksheets/sheet1.xml", &data),
        ]),
        || false,
    )
    .unwrap();
    let sheet = book.load(0, || false).unwrap();
    assert!(sheet.partial);
    assert!(sheet.cells.len() < 120);
    let first = &sheet.cells[&(1, 1)].text;
    assert_eq!(first.chars().count(), 128 * 1024 / 3);
    assert!(first.ends_with('长'));
    assert!(sheet.cells.values().map(|c| c.text.len()).sum::<usize>() <= MAX_TEXT);
}

#[test]
fn larger_page_supports_more_than_the_plain_text_node_budget_and_checks_cancel_mid_read() {
    let row = format!("<row>{}</row>", "<c><v>42</v></c>".repeat(201));
    let body = format!(
        "<worksheet><sheetData>{}</sheetData></worksheet>",
        row.repeat(201)
    );
    let book = legacy(&body);
    let checks = std::cell::Cell::new(0);
    assert!(
        book.load(0, || {
            checks.set(checks.get() + 1);
            checks.get() >= 3
        })
        .is_none()
    );
    let sheet = book.load(0, || false).unwrap();
    assert_eq!(sheet.size(), (201, 201));
    assert_eq!(sheet.cells.len(), 40401);
    assert!(!sheet.partial);
}
