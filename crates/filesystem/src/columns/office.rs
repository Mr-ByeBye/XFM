//! 只读取 OOXML 内部的属性表, 不展开正文或跟随关系链接
use super::{File, Path, SortKey, SortKey::*, checked};
use crate::zip_format::{Directory, Record, word};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
};

const LIMIT: u64 = 128 * 1024;
const CORE: &[(SortKey, &str)] = &[
    (Title, "title"),
    (Subject, "subject"),
    (Author, "creator"),
    (Category, "category"),
    (LastAuthor, "lastModifiedBy"),
    (Saved, "modified"),
    (DocCreated, "created"),
    (Comment, "description"),
    (Keywords, "keywords"),
];
const APP: &[(SortKey, &str)] = &[
    (Creator, "Application"),
    (Company, "Company"),
    (Pages, "Pages"),
    (EditTime, "TotalTime"),
];

pub fn office_properties(path: &Path, keys: &[SortKey], out: &mut HashMap<SortKey, String>) {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return;
    };
    if !["docx", "xlsx", "pptx"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
        || !CORE.iter().chain(APP).any(|(k, _)| keys.contains(k))
        || !checked(path).is_ok_and(|m| m.is_file())
    {
        return;
    }
    if let Ok(mut file) = File::open(path) {
        read(&mut file, ext, keys, out);
    }
}

fn read(
    file: &mut (impl Read + Seek),
    ext: &str,
    keys: &[SortKey],
    out: &mut HashMap<SortKey, String>,
) {
    let Ok(dir) = Directory::read(file, &|| false) else {
        return;
    };
    if dir.count > 8192 || dir.data.len() > 2 * 1024 * 1024 {
        return;
    }
    let Ok(records) = dir.records(&|| false) else {
        return;
    };
    for (name, root, fields) in [
        ("docProps/core.xml", "coreProperties", CORE),
        ("docProps/app.xml", "Properties", APP),
    ] {
        if !fields.iter().any(|(k, _)| keys.contains(k)) {
            continue;
        }
        let mut matching = records.iter().filter(|r| r.name == name.as_bytes());
        let (Some(r), None) = (matching.next(), matching.next()) else {
            continue;
        };
        let Some(xml) = member(file, r, dir.offset) else {
            continue;
        };
        let Ok(doc) = roxmltree::Document::parse_with_options(
            &xml,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 2048,
            },
        ) else {
            continue;
        };
        let props = doc.root_element();
        if props.tag_name().name() != root {
            continue;
        }
        for &(key, tag) in fields {
            if !keys.contains(&key) {
                continue;
            }
            let tag = if key == Pages && ext.eq_ignore_ascii_case("pptx") {
                "Slides"
            } else {
                tag
            };
            let Some(value) = props
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == tag)
                .and_then(|n| n.text())
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 4096)
            else {
                continue;
            };
            let text = match key {
                Pages => {
                    let Ok(n) = value.parse::<u32>() else {
                        continue;
                    };
                    n.to_string()
                }
                EditTime => {
                    let Ok(minutes) = value.parse::<u32>() else {
                        continue;
                    };
                    format!("{}:{:02}:00", minutes / 60, minutes % 60)
                }
                _ => value.replace(['\n', '\r', '\t'], " "),
            };
            out.insert(key, text);
        }
    }
}

fn member(file: &mut (impl Read + Seek), r: &Record, end: u64) -> Option<String> {
    if r.flags() & 1 != 0 || r.size > LIMIT || r.packed > LIMIT || r.offset >= end {
        return None;
    }
    file.seek(SeekFrom::Start(r.offset)).ok()?;
    let mut h = [0; 30];
    file.read_exact(&mut h).ok()?;
    if &h[..4] != b"PK\x03\x04"
        || word(&h, 6).ok()? != r.flags()
        || word(&h, 8).ok()? != r.method()
        || usize::from(word(&h, 26).ok()?) != r.name.len()
    {
        return None;
    }
    let mut name = vec![0; r.name.len()];
    file.read_exact(&mut name).ok()?;
    let offset = file
        .seek(SeekFrom::Current(i64::from(word(&h, 28).ok()?)))
        .ok()?;
    if name != r.name || offset.checked_add(r.packed)? > end {
        return None;
    }
    let mut src = file.take(r.packed);
    let mut data = Vec::with_capacity(r.size as usize);
    match r.method() {
        0 if r.size == r.packed => src.read_to_end(&mut data).ok()?,
        8 => flate2::read::DeflateDecoder::new(src)
            .take(r.size + 1)
            .read_to_end(&mut data)
            .ok()?,
        _ => return None,
    };
    if data.len() as u64 != r.size || crc32fast::hash(&data) != r.crc() {
        return None;
    }
    String::from_utf8(data).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_zip::{Compression, ZipEntryBuilder, base::write::ZipFileWriter};
    use futures_lite::future::block_on;
    const CORE_XML: &str = r#"<cp:coreProperties xmlns:cp="urn:core" xmlns:dc="urn:dc"><dc:title>Rock &amp; Roll</dc:title><dc:creator>Writer</dc:creator><cp:keywords>blue</cp:keywords></cp:coreProperties>"#;
    const APP_XML: &str = "<Properties><Application>Editor</Application><Pages>3</Pages><Slides>9</Slides><TotalTime>65</TotalTime></Properties>";
    fn fixture(parts: &[(&str, &str)]) -> Vec<u8> {
        block_on(async {
            let mut zip = ZipFileWriter::new(Vec::new());
            for &(name, data) in parts {
                let entry = ZipEntryBuilder::new(name.to_owned().into(), Compression::Deflate);
                zip.write_entry_whole(entry, data.as_bytes()).await.unwrap();
            }
            zip.close().await.unwrap()
        })
    }
    #[test]
    fn office_properties_read_only_requested_fields() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = fixture(&[
            ("docProps/core.xml", CORE_XML),
            ("docProps/app.xml", APP_XML),
        ]);
        for ext in ["docx", "PPTX", "xlsx", "zip"] {
            let path = dir.path().join(format!("sample.{ext}"));
            std::fs::write(&path, &bytes).unwrap();
            let mut out = HashMap::new();
            office_properties(&path, &[Title, Author, Pages, Creator, EditTime], &mut out);
            if ext == "zip" {
                assert!(out.is_empty());
                continue;
            }
            assert_eq!(out[&Title], "Rock & Roll");
            assert_eq!(out[&Author], "Writer");
            assert_eq!(out[&Pages], if ext == "PPTX" { "9" } else { "3" });
            assert_eq!(out[&Creator], "Editor");
            assert_eq!(out[&EditTime], "1:05:00");
            assert!(!out.contains_key(&Keywords));
        }
    }

    #[test]
    fn office_properties_skip_ambiguous_invalid_or_oversized_data() {
        let core = "docProps/core.xml";
        let mut corrupt = fixture(&[(core, CORE_XML)]);
        let i = corrupt.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        corrupt[i + 16] ^= 1;
        for bytes in [
            vec![0; 8],
            corrupt,
            fixture(&[(core, CORE_XML), (core, CORE_XML)]),
            fixture(&[(core, &format!("{CORE_XML}{}", " ".repeat(LIMIT as usize)))]),
            fixture(&[(
                core,
                "<!DOCTYPE coreProperties [<!ENTITY test 'value'>]><coreProperties><title>&test;</title></coreProperties>",
            )]),
        ] {
            let mut out = HashMap::new();
            read(&mut std::io::Cursor::new(bytes), "docx", &[Title], &mut out);
            assert!(out.is_empty());
        }
    }
}
