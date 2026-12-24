use std::{
    collections::HashMap,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfmbook::epub::{BookSource, Epub};
#[derive(Default)]
struct Memory {
    data: HashMap<String, Vec<u8>>,
    stop: Arc<AtomicBool>,
    denied: Option<&'static str>,
}
impl BookSource for Memory {
    fn contains(&self, name: &str) -> bool {
        self.data.contains_key(name)
    }
    fn load(&self, name: &str) -> io::Result<Vec<u8>> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if Some(name) == self.denied {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.data
            .get(name)
            .cloned()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}
fn sample(v: usize) -> Memory {
    let mut m = Memory::default();
    for path in [
        "META-INF/container.xml",
        "OPS/book.opf",
        "OPS/first.xhtml",
        "OPS/second.xhtml",
        if v == 2 {
            "OPS/toc.ncx"
        } else {
            "OPS/nav.xhtml"
        },
    ] {
        let name = path.split_once('/').unwrap().1;
        m.data.insert(
            path.to_owned(),
            std::fs::read(format!("{}/tests/{v}-{name}", env!("CARGO_MANIFEST_DIR"))).unwrap(),
        );
    }
    m
}
#[test]
fn navigation_and_order() {
    for v in [2, 3] {
        let book = Epub::from_source(sample(v)).unwrap();
        assert_eq!(book.metadata().title().unwrap().value(), "Demo");
        let nav = book.toc().contents().unwrap();
        for (i, name) in ["second", "first"].iter().enumerate() {
            let link = nav.get(i).unwrap();
            let expected = format!("/OPS/{name}.xhtml");
            assert_eq!(link.href().unwrap().as_str(), expected);
            let item = book.spine().get(i).unwrap().manifest_entry().unwrap();
            assert_eq!(item.href().as_str(), expected);
            assert!(item.read_str().unwrap().contains(&format!("<p>{name}</p>")));
        }
    }
}
#[test]
fn anchor_and_nested_items() {
    let mut m = sample(3);
    let nav = m.data.get_mut("OPS/nav.xhtml").unwrap();
    *nav = String::from_utf8(nav.clone())
        .unwrap()
        .replace("second.xhtml", "second.xhtml#start")
        .replace("</li><li>", "<ol><li>")
        .replace("</li></ol></nav>", "</li></ol></li></ol></nav>")
        .into_bytes();
    let book = Epub::from_source(m).unwrap();
    let first = book.toc().contents().unwrap().get(0).unwrap();
    assert_eq!(first.href().unwrap().fragment(), Some("start"));
    assert_eq!(
        first.get(0).unwrap().href().unwrap().path().as_str(),
        "/OPS/first.xhtml"
    );
}
#[test]
fn missing_nav_only() {
    let mut m = sample(3);
    m.data.remove("OPS/nav.xhtml");
    let book = Epub::from_source(m).unwrap();
    assert_eq!(book.spine().len(), 2);
    assert!(book.toc().contents().is_none());
    let mut m = sample(3);
    m.denied = Some("OPS/nav.xhtml");
    assert!(Epub::from_source(m).is_err());
}
#[test]
fn interrupted_after_open() {
    let m = sample(3);
    let stop = m.stop.clone();
    let book = Epub::from_source(m).unwrap();
    stop.store(true, Ordering::Relaxed);
    assert!(
        book.spine()
            .get(0)
            .unwrap()
            .manifest_entry()
            .unwrap()
            .read_bytes()
            .is_err()
    );
}
#[test]
fn xml_limits() {
    for insert in [
        "<div>".repeat(140) + &"</div>".repeat(140),
        "<i/>".repeat(241000),
    ] {
        let mut m = sample(3);
        let nav = m.data.get_mut("OPS/nav.xhtml").unwrap();
        *nav = String::from_utf8(nav.clone())
            .unwrap()
            .replace("<nav ", &(insert + "<nav "))
            .into_bytes();
        let err = Epub::from_source(m).unwrap_err();
        assert!(format!("{err:?}").contains("Limit"));
    }
}
#[test]
fn structure_budget() {
    let mut m = sample(3);
    for f in ["META-INF/container.xml", "OPS/book.opf", "OPS/nav.xhtml"] {
        let data = m.data.get_mut(f).unwrap();
        data.splice(0..0, format!("<!--{}-->", "x".repeat(6 << 20)).bytes());
    }
    assert!(format!("{:?}", Epub::from_source(m).unwrap_err()).contains("FileTooLarge"));
}

use xfmbook::chapter::{Issue, parse_markup};
fn replace_part(m: &mut Memory, key: &str, find: &str, replacement: &str) {
    let part = m.data.get_mut(key).unwrap();
    let before = std::str::from_utf8(part).unwrap();
    assert!(before.contains(find));
    *part = before.replace(find, replacement).into_bytes();
}
#[test]
fn named_references_preserve_literal_contexts() {
    let mut m = sample(3);
    replace_part(
        &mut m,
        "OPS/second.xhtml",
        "<p>second</p>",
        r#"<p title="&QUOT;">&Amacr;&nbsp;&NotEqualTilde;&LT;&amp;nbsp;&#160;</p><!-- &nbsp; --><i><![CDATA[&nbsp;]]></i>"#,
    );
    replace_part(&mut m, "OPS/book.opf", "Demo", "Demo&nbsp;&Amacr;");
    replace_part(
        &mut m,
        "OPS/nav.xhtml",
        ">second<",
        ">second&NotEqualTilde;<",
    );
    let book = Epub::from_source(m).unwrap();
    assert_eq!(
        book.metadata().title().unwrap().value(),
        "Demo\u{a0}\u{100}"
    );
    assert_eq!(
        book.toc().contents().unwrap().get(0).unwrap().label(),
        "second\u{2242}\u{338}"
    );
    let text = book.chapter_markup(0).unwrap();
    assert!(text.contains("<!-- &nbsp; -->"));
    let doc = parse_markup(&text).unwrap();
    let node = doc.descendants().find(|n| n.has_tag_name("p")).unwrap();
    assert_eq!(node.attribute("title"), Some("\""));
    assert_eq!(
        node.text(),
        Some("\u{100}\u{a0}\u{2242}\u{338}<&nbsp;\u{a0}")
    );
    assert_eq!(
        doc.descendants()
            .find(|n| n.has_tag_name("i"))
            .unwrap()
            .text(),
        Some("&nbsp;")
    );
}
#[test]
fn damaged_chapter_does_not_hide_later_text() {
    for (input, issue) in [
        (b"<p>&unknown;</p>".as_slice(), Issue::Markup),
        (b"<p>", Issue::Markup),
        (b"\xff", Issue::Encoding),
        (
            b"<!DOCTYPE html [<!ENTITY e 'bad'>]><p>&e;</p>",
            Issue::Markup,
        ),
    ] {
        let mut m = sample(3);
        m.data
            .insert("OPS/second.xhtml".to_string(), input.to_vec());
        let book = Epub::from_source(m).unwrap();
        let mut seen = Vec::new();
        book.visit_chapters(0, |i, r| {
            if let Err(e) = &r {
                assert_eq!(e.index, i);
            }
            seen.push((i, r.err().map(|e| e.issue)));
            true
        });
        assert_eq!(seen, vec![(0, Some(issue)), (1, None)]);
    }
}
#[test]
fn missing_and_forbidden_are_distinct() {
    for issue in [
        Issue::MissingReference,
        Issue::MissingResource,
        Issue::Permission,
    ] {
        let mut m = sample(3);
        match issue {
            Issue::Permission => m.denied = Some("OPS/second.xhtml"),
            Issue::MissingReference => {
                replace_part(&mut m, "OPS/book.opf", "idref=\"second\"", "idref=\"gone\"")
            }
            _ => {
                m.data.remove("OPS/second.xhtml");
            }
        }
        let book = Epub::from_source(m).unwrap();
        assert_eq!(book.chapter_markup(0).unwrap_err().issue, issue);
        assert!(book.chapter_markup(1).unwrap().contains("<p>first</p>"));
        assert_eq!(book.chapter_markup(2).unwrap_err().issue, Issue::OutOfRange);
    }
}
#[test]
fn cancellation_stops_even_when_callback_continues() {
    let m = sample(3);
    let stop = m.stop.clone();
    let book = Epub::from_source(m).unwrap();
    stop.store(true, Ordering::Relaxed);
    let mut count = 0;
    book.visit_chapters(0, |_, result| {
        count += 1;
        assert_eq!(result.unwrap_err().issue, Issue::Cancelled);
        true
    });
    assert_eq!(count, 1);
}
#[test]
fn raw_paths_and_optional_metadata_survive() {
    let mut m = sample(3);
    replace_part(
        &mut m,
        "OPS/book.opf",
        "href=\"second.xhtml\"",
        "href=\"x/../second.xhtml\" properties=\"scripted\" fallback=\"first\"",
    );
    replace_part(
        &mut m,
        "OPS/book.opf",
        "idref=\"second\"",
        "idref=\"second\" id=\"chapter\" linear=\"no\" properties=\"page-spread-left\"",
    );
    replace_part(
        &mut m,
        "OPS/nav.xhtml",
        "second.xhtml",
        "./second.xhtml#top",
    );
    let book = Epub::from_source(m).unwrap();
    let entry = book.spine().by_id("chapter").unwrap();
    assert!(!entry.is_linear());
    assert_eq!(entry.idref(), "second");
    assert!(entry.properties().has_property("page-spread-left"));
    let item = entry.manifest_entry().unwrap();
    assert_eq!(item.fallback().unwrap().id(), "first");
    assert!(item.properties().has_property("scripted"));
    assert_eq!(item.href_raw().as_str(), "x/../second.xhtml");
    assert_eq!(item.href().as_str(), "/OPS/second.xhtml");
    assert_eq!(book.spine().by_idref("second").count(), 1);
    let link = book.toc().contents().unwrap().get(0).unwrap();
    assert_eq!(link.href_raw().unwrap().as_str(), "./second.xhtml#top");
    assert_eq!(link.href().unwrap().as_str(), "/OPS/second.xhtml#top");
}
#[test]
fn svg_is_markup_and_jpeg_is_not() {
    let mut m = sample(3);
    replace_part(
        &mut m,
        "OPS/book.opf",
        "second.xhtml\" media-type=\"application/xhtml+xml",
        "second.xhtml\" media-type=\"image/svg+xml",
    );
    replace_part(
        &mut m,
        "OPS/book.opf",
        "first.xhtml\" media-type=\"application/xhtml+xml",
        "first.xhtml\" media-type=\"image/jpeg",
    );
    m.data.insert(
        "OPS/second.xhtml".into(),
        b"<svg><text>hello</text></svg>".to_vec(),
    );
    let book = Epub::from_source(m).unwrap();
    let svg = book.chapter_markup(0).unwrap();
    assert_eq!(
        parse_markup(&svg).unwrap().root_element().tag_name().name(),
        "svg"
    );
    assert_eq!(book.chapter_markup(1).unwrap_err().issue, Issue::NonText);
}
