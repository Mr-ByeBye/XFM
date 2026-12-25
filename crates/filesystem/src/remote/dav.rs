use super::*;

fn request(
    loc: &Location,
    query: bool,
    max: u64,
    progress: &Progress,
    out: &mut (impl Write + Send),
) -> io::Result<()> {
    let mut cmd = curl::command("=https")?;
    if query {
        cmd.args([
            "--request",
            "PROPFIND",
            "--header",
            "Depth: 1",
            "--header",
            "Content-Type: application/xml; charset=utf-8",
            "--data-binary",
            r#"<propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/></prop></propfind>"#,
        ]);
    }
    cmd.arg("--url").arg(loc.url.as_str());
    progress.run(&mut cmd, Completion::Curl, move |mut input, mut output| {
        input.write_all(curl::config(&loc.auth).as_bytes())?;
        drop(input);
        pump(
            &mut output,
            out,
            if query { b"207" } else { b"200" },
            max,
            progress,
        )
    })
}
fn pump(
    input: &mut impl Read,
    out: &mut impl Write,
    status: &[u8; 3],
    max: u64,
    p: &Progress,
) -> io::Result<()> {
    if &curl::stream(input, out, true, max, p)? != status {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn list(loc: &Location, p: &Progress) -> io::Result<Vec<Entry>> {
    let mut bytes = Vec::new();
    request(loc, true, LIMIT, p, &mut bytes)?;
    parse(
        &loc.url,
        std::str::from_utf8(&bytes).map_err(|_| invalid())?,
    )
}
pub(super) fn get(
    loc: &Location,
    out: &mut File,
    bytes: Option<u64>,
    p: &Progress,
) -> io::Result<()> {
    request(loc, false, bytes.unwrap_or(u64::MAX), p, out)
}
pub(super) fn parse(root: &Url, body: &str) -> io::Result<Vec<Entry>> {
    entries(root, document(body)?.root_element())
}

pub(super) fn document(body: &str) -> io::Result<roxmltree::Document<'_>> {
    let doc = roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 300000,
        },
    )
    .map_err(|_| invalid())?;
    if !doc.root_element().has_tag_name(("DAV:", "multistatus")) {
        return Err(invalid());
    }
    Ok(doc)
}

pub(super) fn entries(root: &Url, multi: roxmltree::Node<'_, '_>) -> io::Result<Vec<Entry>> {
    let dav = |n: roxmltree::Node<'_, '_>, tag: &str| n.has_tag_name(("DAV:", tag));
    let base = text(root.path())?;
    let mut entries = vec![];
    for r in multi.children().filter(|n| dav(*n, "response")) {
        let Some(href) = r
            .children()
            .find(|n| dav(*n, "href"))
            .and_then(|n| n.text())
        else {
            continue;
        };
        if href.len() > 16384 || href.contains('\\') {
            continue;
        }
        let Ok(url) = root.join(href) else {
            continue;
        };
        if url.origin() != root.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            continue;
        }
        let path = text(url.path())?;
        let Some(name) = path
            .trim_end_matches('/')
            .strip_prefix(&base)
            .filter(|s| component(s))
        else {
            continue;
        };
        if url
            .path()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .is_none_or(|s| text(s).ok().as_deref() != Some(name))
        {
            continue;
        }
        let mut version = None;
        let mut folder = None;
        let mut bytes = None;
        for ps in r.children().filter(|n| dav(*n, "propstat")) {
            if ps
                .children()
                .find(|n| dav(*n, "status"))
                .and_then(|n| n.text()?.split_whitespace().nth(1))
                != Some("200")
            {
                continue;
            }
            let Some(prop) = ps.children().find(|n| dav(*n, "prop")) else {
                continue;
            };
            for n in prop.children() {
                if dav(n, "resourcetype") {
                    folder = Some(n.children().any(|c| dav(c, "collection")));
                }
                if dav(n, "getetag") {
                    version = n.text().map(|v| v.trim().to_owned());
                }
                if dav(n, "getcontentlength") {
                    bytes = n.text().and_then(|s| s.trim().parse().ok());
                }
            }
        }
        if let Some(folder) = folder {
            if entries.len() >= MAX_ITEMS {
                return Err(invalid());
            }
            entries.push(Entry {
                rights: Default::default(),
                name: name.into(),
                version,
                folder,
                bytes: if folder { None } else { bytes },
            });
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_immediate_same_site_children() {
        let base = Url::parse("https://example.org/a/").unwrap();
        let mut doc = String::from("<multistatus xmlns='DAV:'>");
        for link in [
            "/a/",
            "/a/%E6%96%87.xlsx",
            "dir/",
            "/a/deep/f",
            "/a/a%2Fb",
            "//elsewhere/a/secret",
            "/a/%2E%2E/file",
            "/b/",
            "/a/skip",
        ] {
            let kind = if link.ends_with('/') {
                "<collection/>"
            } else {
                ""
            };
            let code = if link.ends_with("skip") { 403 } else { 200 };
            doc += &format!(
                "<response><href>{link}</href><propstat><prop><resourcetype>{kind}</resourcetype><getcontentlength>25</getcontentlength></prop><status>HTTP/1.1 {code} OK</status></propstat></response>"
            );
        }
        doc += "</multistatus>";
        let rows = parse(&base, &doc).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "文.xlsx");
        assert_eq!(rows[0].bytes, Some(25));
        assert!(rows[1].folder);
        assert!(parse(&base, "<html/>").is_err());
    }
    #[test]
    fn check_final_status_and_size() {
        let mut stream = vec![0x41; BLOCK - 1];
        stream.extend(b"200");
        let mut out = vec![];
        pump(
            &mut stream.as_slice(),
            &mut out,
            b"200",
            BLOCK as u64,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(out.len(), BLOCK - 1);
        for s in [b"a302".as_slice(), b"2000", b"206", b"aa200", b"20"] {
            assert!(pump(&mut &s[..], &mut vec![], b"200", 1, &Default::default()).is_err());
        }
    }
}
