use super::*;
#[test]
fn navigation_search_and_progress() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.epub");
    std::fs::write(&path,crate::package::tests::make(&[
        ("mimetype","application/epub+zip"),
        ("META-INF/container.xml",r#"<container><rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#),
        ("OPS/book.opf",r#"<package version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">X</dc:identifier><dc:title>Sample</dc:title><dc:language>en</dc:language></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="b"/><itemref idref="a"/></spine></package>"#),
        ("OPS/a.xhtml",r#"<html><body><h2 id="note">Note</h2><script>ignore()</script><p><b>Word</b></p></body></html>"#),
        ("OPS/b.xhtml",r#"<html><body><p><img src="https://example.org/x"/><a href="a.xhtml#note">Word</a></p></body></html>"#)
    ])).unwrap();
    let load = || {
        open(File::open(&path).unwrap(), &path, Some(dir.path()), &|| {
            false
        })
        .unwrap()
    };
    let mut s = load();
    assert_eq!(s.book.index.title, "Sample");
    assert_eq!(s.book.index.toc.len(), 2);
    assert_eq!(s.chapter.links[0].1.index, 1);
    assert_eq!(s.chapter.links[0].1.fragment, "note");
    assert!(s.chapter.doc.book().unwrap().pictures.is_empty());
    let second = s.book.read(1);
    assert_eq!(second.anchors["note"], 0);
    assert!(!second.doc.text(false).body.contains("ignore"));
    let (hits, skipped) = s.book.search("word", &AtomicBool::new(false));
    assert_eq!((hits.len(), skipped), (2, 0));
    assert_eq!(hits[0].0.offset, s.chapter.links[0].0.start);
    s.progress.at = hits[1].0;
    s.progress.marks.push(hits[0].0);
    s.book.save(&s.progress).unwrap();
    assert_eq!(load().progress, s.progress);
    s.book.cancel();
    assert!(s.book.read(1).warning.is_some());
}
#[test]
fn package_links_only() {
    for path in [
        "../../outside",
        "//host/x",
        "http://host",
        "file:///test",
        "%2e%2e/%2e%2e/test",
        "a%5Cb",
    ] {
        assert!(resolve("OPS/a", path).is_none())
    }
    assert_eq!(
        resolve("OPS/a", "../c%20d#top"),
        Some(("c d".into(), "top".into()))
    );
}
#[test]
#[ignore = "local compatibility corpus"]
fn corpus() {
    let dir = std::env::var_os("XFM_EPUB_SAMPLES").unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|s| s == "epub") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        let Ok(s) = open(File::open(&path).unwrap(), &path, None, &|| false) else {
            println!("{name} rejected");
            continue;
        };
        let mut good = 0;
        let mut images = 0;
        for i in 0..s.book.index.count {
            if let Some(c) = s.book.source.chapter(i, true) {
                good += 1;
                images += c.doc.book().unwrap().pictures.len();
            }
        }
        println!(
            "{name} {good}/{} pictures={images} toc={}",
            s.book.index.count,
            s.book.index.toc.len()
        );
        if matches!(
            &*name,
            "2.epub"
                | "3.epub"
                | "case-nested.epub"
                | "case-fragment.epub"
                | "case-encoded.epub"
                | "example.epub"
                | "many.epub"
        ) {
            assert_eq!(good, s.book.index.count)
        }
    }
}

#[test]
#[ignore = "local EPUB with superscript references"]
fn note_sizes() {
    let path = std::path::PathBuf::from(std::env::var_os("XFM_NOTE_SAMPLE").unwrap());
    let opened = open(File::open(&path).unwrap(), &path, None, &|| false).unwrap();
    let mut notes = Vec::new();
    let mut blocks = Vec::new();
    for index in 0..opened.book.index.count {
        let chapter = opened.book.read(index);
        let book = chapter.doc.book().unwrap();
        for &(at, fig) in &book.figure_sizes {
            if fig.inline {
                assert!(fig.superscript);
                assert!(chapter.links.iter().any(|(r, _)| r.contains(&at)));
                assert_eq!(fig.height, fig.width);
                assert_eq!(fig.fit(530., 2.)[0], fig.width * 2.);
                notes.push(fig.width as usize);
            } else {
                blocks.push(fig.width as usize)
            }
        }
    }
    println!("inline={notes:?}, blocks={blocks:?}");
    assert_eq!(notes.iter().filter(|&&n| n == 11).count(), 9);
    assert_eq!(notes.iter().filter(|&&n| n == 10).count(), 1);
    assert!(blocks.contains(&342) && blocks.contains(&338));
}

#[test]
#[ignore = "local classic novels with inline character images"]
fn classics() {
    let path = std::path::PathBuf::from(std::env::var_os("XFM_CLASSICS_SAMPLE").unwrap());
    let opened = open(File::open(&path).unwrap(), &path, None, &|| false).unwrap();
    let publication = opened.book;
    let target = publication
        .index
        .toc
        .iter()
        .filter_map(|e| e.target.as_ref())
        .find(|t| t.fragment == "a013")
        .unwrap();
    let mut glyphs = 0;
    let mut masks = 0;
    let mut indented = 0;
    let mut linked = false;
    // 不同 XHTML 文件可以复用相同的 id, 以目录里首次出现的章节为准
    let sample = publication
        .index
        .toc
        .iter()
        .filter_map(|e| e.target.as_ref())
        .find(|t| t.fragment == "a005")
        .unwrap();
    let mut first_glyph = false;
    for i in 0..publication.index.count {
        let ch = publication.read(i);
        if i == target.index {
            assert_eq!(ch.anchors.get("a013"), Some(&0));
            assert_eq!(ch.doc.book().unwrap().headings.first(), Some(&(0, 1)));
        }
        linked |= ch
            .links
            .iter()
            .any(|(_, t)| t.fragment == "a013" && t.index == target.index);
        let b = ch.doc.book().unwrap();
        indented += b
            .paragraphs
            .iter()
            .filter(|(_, s)| s.first == Some(28.))
            .count();
        if i == sample.index {
            assert!(ch.anchors.contains_key("a005"));
            let pic = b.figures[0].1;
            assert_eq!(b.figure_sizes[0].1.height, 14.);
            let &(_, dark) = b.dark_glyphs.iter().find(|(id, _)| *id == pic).unwrap();
            let image = image::load_from_memory(&b.pictures[dark])
                .unwrap()
                .into_rgba8();
            assert!(image.pixels().any(|p| p.0[3] == 0));
            assert!(image.pixels().any(|p| p.0[0] > 200 && p.0[3] > 200));
            first_glyph = true;
        }
        masks += b.dark_glyphs.len();
        for (_, fig) in &b.figure_sizes {
            if fig.inline {
                assert!(fig.height <= 36.);
                glyphs += 1;
            }
        }
    }
    println!("glyphs={glyphs} masks={masks} indented={indented}");
    assert!(first_glyph && linked && indented > 1000 && masks > 0);
    assert_eq!(glyphs, 774);
}
