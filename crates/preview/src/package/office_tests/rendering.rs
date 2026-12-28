use super::*;

#[test]
fn arc_and_freeform_icon_keep_their_outlines() {
    let doc = presentation(
        r#"<sld><cSld><spTree>
    <sp><spPr><xfrm flipV="1"><off x="0" y="0"/><ext cx="1800000" cy="1800000"/></xfrm>
    <prstGeom prst="arc"><avLst><gd name="adj1" fmla="val 0"/><gd name="adj2" fmla="val 5400000"/></avLst></prstGeom>
    <ln w="25400" cap="rnd"><solidFill><srgbClr val="123456"/></solidFill><prstDash val="sysDash"/></ln></spPr></sp>
    <sp><spPr><xfrm><off x="0" y="0"/><ext cx="400000" cy="400000"/></xfrm>
    <custGeom><pathLst><path w="100" h="50"><moveTo><pt x="0" y="0"/></moveTo><lnTo><pt x="100" y="25"/></lnTo>
    <cubicBezTo><pt x="75" y="50"/><pt x="25" y="50"/><pt x="0" y="0"/></cubicBezTo><close/></path></pathLst></custGeom>
    <solidFill><srgbClr val="0000FF"/></solidFill></spPr></sp>
    </spTree></cSld></sld>"#,
    );
    let shapes = &doc.book().unwrap().layouts[0].1.shapes;
    assert_eq!(shapes.len(), 2);
    assert!(shapes[0].dashed && shapes[0].flip[1]);
    assert!(shapes[0].round_cap);
    assert_eq!(shapes[0].border, Some((0x123456, 2.)));
    assert!(shapes[0].outline.len() > 10);
    assert_eq!(shapes[0].background, None);
    use crate::document::Outline;
    assert!(matches!(
        &*shapes[1].outline,
        [
            Outline::Move(_),
            Outline::Line([1., 0.5]),
            Outline::Curve(_),
            Outline::Close
        ]
    ));
}

fn presentation(xml: &str) -> Document {
    parse("pptx", make(&[("ppt/slides/slide1.xml", xml)]), || false).unwrap()
}

#[test]
fn slide_combines_run_paragraph_and_list_styles_without_revealing_hidden_content() {
    let doc = presentation(
        r#"<sld><cSld><spTree>
    <sp><spPr><xfrm flipH="1" rot="2700000"><off x="0" y="0"/><ext cx="3000000" cy="2000000"/></xfrm>
    <prstGeom prst="roundRect"><avLst><gd name="adj" fmla="val 50000"/></avLst></prstGeom>
    <gradFill><gsLst><gs pos="100000"><srgbClr val="13579B"/></gs>
    <gs pos="0"><srgbClr val="FFFFFF"><alpha val="0"/></srgbClr></gs></gsLst><lin ang="10800000"/></gradFill></spPr>
    <txBody><bodyPr wrap="none" anchor="ctr" lIns="25400"/><lstStyle><lvl1pPr algn="ctr">
    <defRPr sz="11500" b="1"><latin typeface="Calibri"/></defRPr></lvl1pPr></lstStyle>
    <p><pPr><lnSpc><spcPct val="150000"/></lnSpc></pPr>
    <r><rPr/><t>A</t></r><r><rPr sz="2200" b="0"><solidFill><srgbClr val="102030"/></solidFill></rPr><t>乙</t></r>
    <r><rPr><vanish/></rPr><t>hidden</t></r></p></txBody></sp></spTree></cSld></sld>"#,
    );
    let shape = &doc.book().unwrap().layouts[0].1.shapes[0];
    assert_eq!(shape.text, "A乙");
    assert_eq!(shape.flip, [true, false]);
    assert_eq!((shape.rotation, shape.radius), (45., 0.5));
    assert_eq!(
        shape.gradient.unwrap().stops,
        [(0xffffff, 0., 0.), (0x13579b, 1., 1.)]
    );
    assert!(shape.nowrap && shape.middle);
    assert_eq!(shape.insets[0], 2.);
    let p = &shape.paragraphs[0];
    assert_eq!(p.spacing, -1.5);
    assert_eq!(p.align, crate::table::Align::Center);
    assert_eq!(p.runs.len(), 2);
    assert!(p.runs[0].bold && !p.runs[1].bold);
    assert_eq!(p.runs[0].font_size, 115.);
    assert_eq!(p.runs[0].font.as_deref(), Some("Calibri"));
    assert_eq!(p.runs[1].color, 0x102030);
    assert_eq!(p.runs[1].font_size, 22.);
    assert_eq!(&shape.text[p.runs[1].range.clone()], "乙");
}

#[test]
fn merged_table_has_one_label_and_preserves_physical_widths() {
    let xml = r#"<sld><cSld><spTree><graphicFrame><xfrm><off x="0" y="0"/><ext cx="12192000" cy="6858000"/></xfrm>
    <graphic><graphicData><tbl><tblPr firstRow="1" bandRow="1"><tableStyleId>style</tableStyleId></tblPr>
    <tblGrid><gridCol w="100"/><gridCol w="300"/></tblGrid>
    <tr h="100"><tc gridSpan="2"><txBody><p><r><t>Budget</t></r></p></txBody><tcPr anchor="ctr"/></tc><tc hMerge="1"/></tr>
    <tr h="300"><tc><txBody><p><r><t>A</t></r></p></txBody></tc><tc><txBody><p><r><t>B</t></r></p></txBody>
    <tcPr><solidFill><srgbClr val="012345"/></solidFill></tcPr></tc></tr>
    </tbl></graphicData></graphic></graphicFrame></spTree></cSld></sld>"#;
    let doc = presentation(xml);
    let shapes = &doc.book().unwrap().layouts[0].1.shapes;
    assert_eq!(shapes.len(), 3);
    assert_eq!(shapes[0].text, "Budget");
    assert!(shapes[0].middle);
    assert_eq!(shapes[0].rect, [0., 0., 1., 0.25]);
    assert_eq!(shapes[2].rect, [0.25, 0.25, 0.75, 0.75]);
    assert_eq!(shapes[2].background, Some(0x012345));
    assert_eq!(doc.text(false).body.matches("Budget").count(), 1);
    let broken = presentation(&xml.replace("gridSpan=\"2\"", "gridSpan=\"9999\""));
    assert!(broken.book().unwrap().layouts.is_empty());
    assert!(broken.text(false).body.contains("Budget"));
}

#[test]
fn word_explicit_break_and_saved_layout_marker_are_one_page_transition() {
    let xml = r#"<document><body><p><pPr><tabs><tab val="left" pos="1440"/><tab val="left" pos="4320"/></tabs></pPr>
    <r><t>Start</t><tab/><t>Work</t><tab/><t>End</t><br type="page"/></r></p>
    <p><r><lastRenderedPageBreak/><t>Next</t></r></p></body></document>"#;
    let doc = parse("docx", make(&[("word/document.xml", xml)]), || false).unwrap();
    assert_eq!(
        doc.book().unwrap().paragraphs[0].1.tabs.as_deref(),
        Some(&[96., 288.][..])
    );
    let text = doc.text(false);
    assert_eq!(text.pages.len(), 2);
    assert!(text.body.contains("Start\tWork\tEnd"));
    assert_eq!(text.body[text.pages[1].range.clone()].trim(), "Next");
}

#[test]
fn picture_mirroring_keeps_the_unflipped_asset_and_bgra_order() {
    let mut book = crate::document::Book::default();
    let rgba = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba([x as u8, 2, 3, 255]));
    let mut data = std::io::Cursor::new(Vec::new());
    rgba.write_to(&mut data, image::ImageFormat::Png).unwrap();
    book.pictures.push(data.into_inner());
    assert_eq!(
        book.decode_picture(0, [true, false], None)
            .unwrap()
            .get_pixel(0, 0)
            .0,
        [3, 2, 1, 255]
    );
    assert_eq!(
        book.decode_picture(0, [false, false], None)
            .unwrap()
            .get_pixel(0, 0)
            .0,
        [3, 2, 0, 255]
    );
    assert!(book.decode_picture(1, [false; 2], None).is_none());
}
