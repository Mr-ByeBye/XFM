use super::{tests::make, *};
mod rendering;

#[test]
fn template_inherits_master_theme_and_places_grouped_content() {
    let root = r#"<sld><cSld><spTree><grpSp>
      <grpSpPr><xfrm><off x="1219200" y="685800"/><ext cx="6096000" cy="3429000"/>
      <chOff x="0" y="0"/><chExt cx="1000" cy="1000"/></xfrm></grpSpPr>
      <sp><spPr><xfrm><off x="200" y="200"/><ext cx="600" cy="600"/></xfrm>
      <prstGeom prst="roundRect"/><solidFill><schemeClr val="accent1"/></solidFill></spPr>
      <txBody><p><r><rPr b="1" sz="3200"><solidFill><schemeClr val="lt1"/></solidFill></rPr><t>封面</t></r></p></txBody></sp>
      </grpSp></spTree></cSld></sld>"#;
    let master = r#"<sldMaster><cSld><bg><bgPr><solidFill><schemeClr val="dk1"/></solidFill></bgPr></bg>
      <spTree><sp><spPr><xfrm><off x="0" y="0"/><ext cx="609600" cy="342900"/></xfrm>
      <solidFill><schemeClr val="accent1"/></solidFill></spPr></sp>
      <sp><nvSpPr><nvPr><ph type="title"/></nvPr></nvSpPr><spPr/><txBody><p><r><t>不要显示占位文字</t></r></p></txBody></sp>
      </spTree></cSld></sldMaster>"#;
    let bytes = make(&[
        ("ppt/slides/slide1.xml", root),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            r#"<Relationships><Relationship Id="l" Type="r/slideLayout" Target="../slideLayouts/l.xml"/></Relationships>"#,
        ),
        (
            "ppt/slideLayouts/l.xml",
            "<sldLayout><cSld><spTree/></cSld></sldLayout>",
        ),
        (
            "ppt/slideLayouts/_rels/l.xml.rels",
            r#"<Relationships><Relationship Id="m" Type="r/slideMaster" Target="../slideMasters/m.xml"/></Relationships>"#,
        ),
        ("ppt/slideMasters/m.xml", master),
        (
            "ppt/slideMasters/_rels/m.xml.rels",
            r#"<Relationships><Relationship Id="t" Type="r/theme" Target="../theme/t.xml"/></Relationships>"#,
        ),
        (
            "ppt/theme/t.xml",
            r#"<theme><themeElements><clrScheme><dk1><sysClr val="windowText" lastClr="142536"/></dk1><lt1><srgbClr val="FFFFFF"/></lt1><accent1><srgbClr val="23ADFC"/></accent1></clrScheme></themeElements></theme>"#,
        ),
    ]);
    for ext in ["potx", "pptx", "ppsx", "pptm", "potm", "ppsm"] {
        let doc = parse(ext, bytes.clone(), || false).unwrap();
        let slide = &doc.book().unwrap().layouts[0].1;
        assert_eq!(slide.background, 0x142536);
        assert_eq!(slide.shapes.len(), 2);
        let shape = &slide.shapes[1];
        assert_eq!(shape.text, "封面");
        assert_eq!(shape.paragraphs[0].runs[0].color, 0xffffff);
        assert_eq!(shape.background, Some(0x23adfc));
        assert!(shape.rounded && shape.paragraphs[0].runs[0].bold);
        for (value, expected) in shape.rect.iter().zip([0.2, 0.2, 0.3, 0.3]) {
            assert!((value - expected).abs() < 0.00001);
        }
    }
    let mut f = tempfile::tempfile().unwrap();
    std::io::Write::write_all(&mut f, &bytes).unwrap();
    assert!(parse_file("potx", &mut f, || true).is_none());
    let doc = parse_file("potx", &mut f, || false).unwrap();
    assert_eq!(doc.book().unwrap().layouts[0].1.shapes[1].text, "封面");
}

#[test]
fn office_templates_keep_table_proportions_and_cached_values() {
    let body = r#"<document><body><tbl><tr>
    <tc><tcPr><tcW type="dxa" w="1500"/><shd fill="7392CC"/></tcPr><p><t>甲</t></p></tc>
    <tc><tcPr><tcW type="dxa" w="4500"/></tcPr><p><t>乙</t></p></tc></tr></tbl></body></document>"#;
    for ext in ["docx", "dotx", "docm", "dotm"] {
        let doc = parse(ext, make(&[("word/document.xml", body)]), || false).unwrap();
        let book = doc.book().unwrap();
        assert_eq!(
            book.cell_styles,
            [(0, 1500., Some(0x7392cc)), (7, 4500., None)]
        );
    }
    for ext in ["xlsx", "xltx", "xlsm", "xltm"] {
        let bytes = make(&[("xl/worksheets/sheet1.xml", SIMPLE)]);
        assert!(
            parse(ext, bytes, || false)
                .unwrap()
                .text(false)
                .body
                .contains("样本")
        );
    }
}
mod grid;

#[test]
fn word_honors_saved_pagination_and_sections() {
    let bytes = make(&[(
        "word/document.xml",
        r#"<document><body>
      <p><t>第一页</t></p><p><pPr><pageBreakBefore val="0"/></pPr><t>第一段</t><lastRenderedPageBreak/><t>下一页</t></p>
      <p><pPr><sectPr><type val="continuous"/></sectPr></pPr><t>继续</t></p>
      <p><pPr><sectPr/></pPr><t>第二页</t></p><p><t>新节</t></p>
      <sectPr><pgSz w="12000" h="15000"/><pgMar left="1500" top="750"/></sectPr></body></document>"#,
    )]);
    let doc = parse("docx", bytes, || false).unwrap();
    let text = doc.text(false);
    let pages = text
        .pages
        .iter()
        .map(|p| text.body[p.range.clone()].trim())
        .collect::<Vec<_>>();
    assert_eq!(pages, ["第一页\n第一段", "下一页\n继续\n第二页", "新节"]);
    let paper = doc.book().unwrap().paper.unwrap();
    assert_eq!(paper.size, [800., 1000.]);
    assert_eq!(paper.margins, [100., 50., 48., 48.]);
}

#[test]
fn slide_inherits_layout_by_index_without_overlaying_missing_placeholders() {
    let shape = |i, x| {
        format!(
            r#"<sp><nvSpPr><nvPr><ph idx="{i}"/></nvPr></nvSpPr><spPr>{x}</spPr><txBody><p><r><t>{i}</t></r></p></txBody></sp>"#
        )
    };
    let slide = format!(
        "<sld><cSld><spTree>{}{}</spTree></cSld></sld>",
        shape(1, ""),
        shape(2, "")
    );
    let layout = format!(
        "<sldLayout><cSld><spTree>{}{}</spTree></cSld></sldLayout>",
        shape(
            2,
            r#"<xfrm><off x="6705600" y="0"/><ext cx="4876800" cy="3429000"/></xfrm>"#
        ),
        shape(
            1,
            r#"<xfrm><off x="609600" y="0"/><ext cx="4876800" cy="3429000"/></xfrm>"#
        )
    );
    let rel = r#"<Relationships><Relationship Id="l" Type="test/slideLayout" Target="../slideLayouts/layout.xml"/></Relationships>"#;
    for (file, inherited) in [(&layout[..], true), ("<sldLayout/>", false)] {
        let doc = parse(
            "pptx",
            make(&[
                ("ppt/slides/slide1.xml", &slide),
                ("ppt/slides/_rels/slide1.xml.rels", rel),
                ("ppt/slideLayouts/layout.xml", file),
            ]),
            || false,
        )
        .unwrap();
        let shapes = &doc.book().unwrap().layouts[0].1.shapes;
        assert_eq!(shapes.len(), 2);
        assert!(shapes[0].rect[0] + shapes[0].rect[2] <= shapes[1].rect[0]);
        if inherited {
            assert_eq!(shapes[1].rect, [0.55, 0., 0.4, 0.5]);
        }
    }
}

#[test]
fn presentation_restores_visible_shapes_and_falls_back_for_charts() {
    let slide = r#"<sld><cSld><bg><bgPr><solidFill><srgbClr val="102030"/></solidFill></bgPr></bg>
    <spTree><sp><spPr><xfrm><off x="609600" y="0"/><ext cx="6096000" cy="3429000"/></xfrm></spPr>
    <txBody><p><r><rPr sz="2400" b="1"/><t>演示</t></r></p></txBody></sp>
    <sp><nvSpPr><cNvPr hidden="1"/></nvSpPr><txBody><p><r><t>hidden</t></r></p></txBody></sp></spTree></cSld></sld>"#;
    let more = slide.replace("</spTree>", "<graphicFrame/></spTree>");
    let bytes = make(&[
        ("ppt/slides/slide1.xml", slide),
        ("ppt/slides/slide2.xml", &more),
    ]);
    let doc = parse("pptx", bytes, || false).unwrap();
    let book = doc.book().unwrap();
    assert_eq!(book.slides.len(), 2);
    assert_eq!(book.layouts.len(), 1);
    let page = &book.layouts[0].1;
    assert_eq!(page.background, 0x102030);
    assert_eq!(page.shapes.len(), 1);
    let item = &page.shapes[0];
    assert_eq!(item.text, "演示");
    assert!(item.paragraphs[0].runs[0].bold);
    assert_eq!(item.paragraphs[0].runs[0].font_size, 24.);
    assert_eq!(item.rect, [0.05, 0., 0.5, 0.5]);
}

const ROOT: &str = r#"<Relationships><Relationship Id="main"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"
    Target="/custom/book.xml"/></Relationships>"#;
const BOOK: &str = r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
    <workbookPr date1904="true"/><sheets>
    <sheet name="收支汇总" sheetId="5" r:id="sum"/>
    <sheet name="机密" state="hidden" r:id="hidden"/>
    <sheet name="绝密" state="veryHidden" r:id="veryHidden"/>
    <sheet name="账簿" r:id="invoice"/></sheets></workbook>"#;
const RELS: &str = r#"<Relationships>
    <Relationship Id="invoice" Type="test/worksheet" Target="../xl/worksheets/sheet1.xml"/>
    <Relationship Id="sum" Type="test/worksheet" Target="summary.xml"/>
    <Relationship Id="hidden" Type="test/worksheet" Target="hidden.xml"/>
    <Relationship Id="veryHidden" Type="test/worksheet" Target="secret.xml"/>
    <Relationship Id="styles" Type="test/styles" Target="style.xml"/>
    <Relationship Id="strings" Type="test/sharedStrings" Target="/custom/strings.xml"/>
    </Relationships>"#;
const STYLES: &str = r##"<styleSheet>
    <numFmts><numFmt numFmtId="164" formatCode="[$￥-804]#,##0.00;[Red]([$￥-804]#,##0.00)"/>
    <numFmt numFmtId="165" formatCode="000000"/>
    <numFmt numFmtId="166" formatCode="yyyy年m月d日 h:mm:ss"/>
    <numFmt numFmtId="167" formatCode="0.0%"/>
    </numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="164"/><xf numFmtId="165"/>
    <xf numFmtId="166"/><xf numFmtId="167"/><xf numFmtId="14"/><xf numFmtId="10"/>
    <xf numFmtId="46"/><xf numFmtId="4"/></cellXfs></styleSheet>"##;
const DATA: &str = r#"<worksheet><cols><col min="5" max="9" hidden="1"/></cols>
    <sheetData><row r="1"><c t="s"><v>0</v></c><c><v>遮盖</v></c></row>
    <row r="2" hidden="true"><c><v>隐行</v></c></row>
    <row r="4"><c s="1"><f>HYPERLINK("private")</f><v>-12345.67</v></c>
    <c s="2"><v>42</v></c><c s="3"><v>0.5</v></c><c s="4"><v>0.625</v></c>
    <c><v>隐列</v></c><c r="AA4" t="b"><v>1</v></c><c><f>NO_CACHE()</f></c></row></sheetData>
    <mergeCells><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#;
const SIMPLE: &str = r#"<worksheet><sheetData><row><c t="inlineStr"><is><r><t>样本</t></r></is></c></row></sheetData></worksheet>"#;

#[test]
fn workbook_uses_relations_real_names_sparse_coordinates_and_cached_values() {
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
    let result = content("xlsx", bytes, || false).unwrap().0;
    assert!(result.find("收支汇总").unwrap() < result.find("账簿").unwrap());
    assert!(
        result.contains("A1:B1: 标题文字\n\n\nA4: (￥12,345.67)"),
        "{result}"
    );
    assert!(
        result.contains("B4: 000042    C4: 1904-01-01 12:00:00    D4: 62.5%"),
        "{result}"
    );
    assert!(result.contains("AA4: TRUE    AB4: "));
    assert!(result.contains(xfm_core::tr("[公式无缓存值]")));
    assert_eq!(result.matches("样本").count(), 1);
    for excluded in [
        "隐行",
        "隐列",
        "注音",
        "遮盖",
        "机密",
        "绝密",
        "HYPERLINK",
        "NO_CACHE",
        xfm_core::tr("\n[仅预览部分内容]"),
    ] {
        assert!(!result.contains(excluded), "{result}");
    }
}

#[test]
fn calendars_and_formats_are_safe_for_unusual_values() {
    let styles = number::Styles::parse(STYLES).unwrap();
    for (s, v, want) in [
        (5, "1", "1900-01-01"),
        (5, "59", "1900-02-28"),
        (5, "60", "1900-02-29"),
        (5, "61", "1900-03-01"),
        (5, "25569", "1970-01-01"),
        (5, "36585", "2000-02-29"),
        (5, "2958465", "9999-12-31"),
        (6, "0.0125", "1.25%"),
        (7, "2.25", "54:00:00"),
        (8, "-1000.2", "-1,000.20"),
        (8, "-1.005", "-1.01"),
        (8, "999.995", "1,000.00"),
        (8, "1e-12", "0.00"),
        (8, "0.00123e5", "123.00"),
        (6, "5e-5", "0.01%"),
        (6, "0.0", "0.00%"),
    ] {
        assert_eq!(styles.format(s, v, false).as_deref(), Some(want));
    }
    for v in ["NaN", "inf", "-1", "2958466", "1e99999"] {
        assert_eq!(styles.format(5, v, false), None);
    }
}

#[test]
fn slide_order_uses_qualified_id_and_discards_hidden_or_unreferenced_slides() {
    let bytes = make(&[
        (
            "ppt/presentation.xml",
            r#"<presentation xmlns:r="urn:r"><sldIdLst><sldId id="1" r:id="2"/><sldId id="2" r:id="1"/><sldId r:id="3"/></sldIdLst></presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            r#"<Relationships>
        <Relationship Id="1" Type="test/slide" Target="slides/slide1.xml"/>
        <Relationship Id="2" Type="test/slide" Target="./slides/slide9.xml"/>
        <Relationship Id="3" Type="test/slide" Target="slides/slide2.xml"/></Relationships>"#,
        ),
        (
            "ppt/slides/slide1.xml",
            "<sld><cSld><p><t>末页</t></p></cSld></sld>",
        ),
        (
            "ppt/slides/slide9.xml",
            r#"<sld><cSld><p><t>首页</t></p><sp><nvSpPr><cNvPr hidden="1"/></nvSpPr><p><t>隐藏</t></p></sp></cSld></sld>"#,
        ),
        (
            "ppt/slides/slide2.xml",
            r#"<sld show="0"><p><t>隐藏</t></p></sld>"#,
        ),
        ("ppt/slides/slide3.xml", "<sld><p><t>孤立</t></p></sld>"),
    ]);
    let s = content("pptx", bytes, || false).unwrap().0;
    assert!(s.find("首页").unwrap() < s.find("末页").unwrap());
    assert!(!s.contains("隐藏") && !s.contains("孤立"));
}

#[test]
fn word_renders_final_paragraphs_once_and_skips_field_codes_and_hidden_runs() {
    let body = r#"<w:document xmlns:w="urn:w" xmlns:mc="urn:mc"><w:body>
    <w:p><w:r><w:t>甲</w:t></w:r><w:del><w:r><w:t>删除</w:t></w:r></w:del>
    <w:ins><w:r><w:instrText>执行</w:instrText><w:tab/><w:t>乙</w:t></w:r></w:ins>
    <w:r><w:rPr><w:vanish/></w:rPr><w:t>隐身</w:t></w:r>
    <w:r><w:rPr><w:vanish w:val="false"/></w:rPr><w:br/><w:t>丙</w:t></w:r></w:p>
    <mc:AlternateContent><mc:Choice><w:p><w:t>丁</w:t></w:p></mc:Choice>
    <mc:Fallback><w:p><w:t>丁</w:t></w:p></mc:Fallback></mc:AlternateContent>
    <w:t>段外</w:t></w:body></w:document>"#;
    let bytes = make(&[
        ("_rels/.rels", ROOT),
        ("custom/book.xml", body),
        ("word/document.xml", "<p><t>错误</t></p>"),
    ]);
    assert_eq!(
        content("docx", bytes, || false).unwrap().0,
        "甲    乙\n丙\n丁"
    );
}

#[test]
fn word_table_distinguishes_paragraphs_and_cells_and_skips_deleted_rows() {
    let body = "<document><body><tbl><tr><tc><p><t>甲</t></p><p><t>乙</t></p></tc>
        <tc><p><t>丙</t></p></tc></tr><tr><trPr><del/></trPr>
        <tc><p><t>已删除</t></p></tc></tr><tr><tc><p><t>丁</t></p></tc></tr>
        </tbl></body></document>";
    let bytes = make(&[("word/document.xml", body)]);
    assert_eq!(
        content("docx", bytes, || false).unwrap().0,
        "甲\n乙    丙\n丁"
    );
}

#[test]
fn invalid_relationships_do_not_fall_back_to_private_parts() {
    for path in [
        "../../external.xml",
        "file:///a.xml",
        "//host/a.xml",
        "https://t/a.xml",
        "%2e%2e/secret.xml",
        "bin.exe",
    ] {
        assert_eq!(target("xl/test.xml", path), None);
    }
    let external = ROOT.replace("Target=", r#"TargetMode="External" Target="#);
    let bytes = make(&[
        ("_rels/.rels", &external),
        ("word/document.xml", "<p><t>错误</t></p>"),
    ]);
    assert!(content("docx", bytes, || false).is_none());
    let bytes = make(&[
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="urn:r"><sheets><sheet state="hidden" name="内部" r:id="invoice"/></sheets></workbook>"#,
        ),
        ("xl/_rels/workbook.xml.rels", RELS),
        ("xl/worksheets/sheet1.xml", SIMPLE),
    ]);
    assert!(content("xlsx", bytes, || false).is_none());
}

#[test]
fn large_multibyte_output_is_capped_once_and_cancellable() {
    let large = format!("<p><t>{}</t></p>", "团".repeat(TEXT_LIMIT / 3 + 1));
    let bytes = make(&[("word/document.xml", &large)]);
    assert!(content("docx", bytes.clone(), || true).is_none());
    let s = content("docx", bytes, || false).unwrap().0;
    assert!(s.len() <= TEXT_LIMIT);
    assert_eq!(s.matches(xfm_core::tr("\n[仅预览部分内容]")).count(), 1);
}

#[test]
fn part_limit_never_skips_the_warning_or_discards_other_safe_parts() {
    let large = "x".repeat(PART_LIMIT + 1);
    let bytes = make(&[
        ("ppt/slides/slide1.xml", &large),
        ("ppt/slides/slide2.xml", "<p><t>后续内容</t></p>"),
    ]);
    let result = content("pptx", bytes, || false).unwrap().0;
    assert!(result.contains("后续内容"));
    assert!(result.ends_with(xfm_core::tr("\n[仅预览部分内容]")));
    let duplicate = make(&[
        ("word/document.xml", "<p><t>一</t></p>"),
        ("word/document.xml", "<p><t>二</t></p>"),
    ]);
    assert!(content("docx", duplicate, || false).is_none());
}

#[test]
fn linked_word_header_and_presentation_speaker_notes() {
    let doc = make(&[
        (
            "word/document.xml",
            r#"<document xmlns:r="urn:r"><body><p><t>Body</t></p><sectPr><headerReference r:id="h"/></sectPr></body></document>"#,
        ),
        (
            "word/_rels/document.xml.rels",
            r#"<Relationships><Relationship Id="h" Type="x/header" Target="header1.xml"/></Relationships>"#,
        ),
        ("word/header1.xml", "<hdr><p><t>Header</t></p></hdr>"),
    ]);
    assert_eq!(content("docx", doc, || false).unwrap().0, "Header\nBody");
    let ppt = make(&[
        ("ppt/slides/slide1.xml", "<sld><p><t>Slide</t></p></sld>"),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            r#"<Relationships><Relationship Id="n" Type="x/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#,
        ),
        (
            "ppt/notesSlides/notesSlide1.xml",
            r#"<notes><sp><nvSpPr><nvPr><ph type="body"/></nvPr></nvSpPr><txBody><p><t>Note text</t></p></txBody></sp></notes>"#,
        ),
    ]);
    let (text, book) = office(&reader(ppt.clone()).unwrap(), "pptx", || false).unwrap();
    assert_eq!(book.notes.len(), 1);
    let notes = &text[book.notes[0].clone()];
    assert!(notes.contains("Note text") && !notes.contains("Slide"));
    assert!(
        content("pptx", ppt, || false)
            .unwrap()
            .0
            .contains("Note text")
    );
}
