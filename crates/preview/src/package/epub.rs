use super::*;

// EPUB 2 的 meta 指向清单 ID, EPUB 3 使用 cover-image. 只解析包内资源,
// 没有封面时保留 ZIP 目录浏览, 不随意拿正文第一幅插图代替.
fn link(base: &str, href: &str) -> Option<String> {
    let path = href.split('#').next()?;
    if path.len() > 3072 || path.starts_with("//") {
        return None;
    }
    let mut buf = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        let b = if b == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            b
        };
        if b.is_ascii_control() {
            return None;
        }
        buf.push(b);
    }
    internal(base, std::str::from_utf8(&buf).ok()?)
}

pub(crate) fn cover(bytes: Vec<u8>, cancel: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let zip = reader(bytes)?;
    let mut entries = HashMap::new();
    for (i, e) in zip.file().entries().iter().enumerate() {
        let name = e.filename().as_str().ok()?;
        if cancel() || entries.insert(name, i).is_some() {
            return None;
        }
    }
    let read = |name: &str| part(&zip, *entries.get(name)?, 1024 * 1024, cancel);
    let container = read("META-INF/container.xml")?;
    let doc = xml(&container)?;
    let root = doc
        .descendants()
        .find(|n| n.has_tag_name("rootfile"))?
        .attribute("full-path")?;
    let package = read(root)?;
    let opf = xml(&package)?;
    let id = opf
        .descendants()
        .find(|n| n.has_tag_name("meta") && n.attribute("name") == Some("cover"))
        .and_then(|n| n.attribute("content"));
    let manifest = opf.descendants().find(|n| n.has_tag_name("manifest"))?;
    let mut best = None;
    for item in manifest.children().filter(|n| n.has_tag_name("item")) {
        let Some(href) = item.attribute("href") else {
            continue;
        };
        let Some(path) = link(root, href) else {
            continue;
        };
        let Some(&i) = entries.get(path.as_str()) else {
            continue;
        };
        let rank = if item
            .attribute("properties")
            .is_some_and(|p| p.split_ascii_whitespace().any(|s| s == "cover-image"))
        {
            3
        } else if id.is_some() && item.attribute("id") == id {
            2
        } else if item
            .attribute("media-type")
            .is_some_and(|v| v.starts_with("image/"))
            && (item.attribute("id") == Some("cover")
                || path
                    .rsplit('/')
                    .next()?
                    .split('.')
                    .next()?
                    .eq_ignore_ascii_case("cover"))
        {
            1
        } else {
            continue;
        };
        if best.as_ref().is_none_or(|&(r, _)| rank > r) {
            best = Some((rank, i))
        }
    }
    let i = if let Some((_, i)) = best {
        i
    } else {
        let href = opf
            .descendants()
            .find(|n| n.has_tag_name("reference") && n.attribute("type") == Some("cover"))?
            .attribute("href")?;
        *entries.get(link(root, href)?.as_str())?
    };
    let file = zip.file().entries().get(i)?.filename().as_str().ok()?;
    let i = if file.ends_with(".xhtml") || file.ends_with(".html") || file.ends_with(".svg") {
        let body = read(file)?;
        let doc = xml(&body)?;
        let href = doc
            .descendants()
            .find_map(|node| match node.tag_name().name() {
                "img" => node.attribute("src"),
                "image" => node
                    .attributes()
                    .find(|v| v.name() == "href")
                    .map(|v| v.value()),
                _ => None,
            })?;
        *entries.get(link(file, href)?.as_str())?
    } else {
        i
    };
    binary(&zip, i, 16 * 1024 * 1024, cancel)
}

#[cfg(test)]
mod tests {
    use super::super::tests::make;
    use super::*;
    fn book(opf: &str) -> Vec<u8> {
        make(&[
            (
                "META-INF/container.xml",
                r#"<container><rootfile full-path="O/book.opf"/></container>"#,
            ),
            ("O/book.opf", opf),
            ("O/插图.jpg", "page"),
            ("O/c 1.jpg", "jacket"),
            ("O/wrapper.xhtml", r#"<html><img src="c%201.jpg"/></html>"#),
        ])
    }
    #[test]
    fn epub_versions_and_cover_wrappers() {
        let v3 = book(
            r#"<package><manifest><item id="cover" media-type="image/jpeg" href="插图.jpg"/><item properties="foo cover-image" href="c%201.jpg"/></manifest></package>"#,
        );
        assert_eq!(cover(v3, &|| false).unwrap(), b"jacket");
        let v2 = book(
            r#"<package><meta name="cover" content="art"/><manifest><item id="art" href="%E6%8F%92%E5%9B%BE.jpg"/></manifest></package>"#,
        );
        assert_eq!(cover(v2, &|| false).unwrap(), b"page");
        let guide = book(
            r#"<package><manifest/><guide><reference type="cover" href="wrapper.xhtml#front"/></guide></package>"#,
        );
        assert_eq!(cover(guide, &|| false).unwrap(), b"jacket");
    }
    #[test]
    fn no_external_or_implicit_illustrations() {
        for href in [
            "https://example.org/test.jpg",
            "//example.org/test",
            "../../O/c%201.jpg",
            "%2e%2e/%2e%2e/O/c%201.jpg",
            "c%001.jpg",
        ] {
            assert!(link("O/book.opf", href).is_none());
        }
        let doc = book(
            r#"<package><manifest><item media-type="image/jpeg" href="插图.jpg"/></manifest></package>"#,
        );
        assert!(cover(doc, &|| false).is_none());
    }
}
