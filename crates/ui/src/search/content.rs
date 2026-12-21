use std::{
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
};
use xfm_core::Entry;

pub(super) fn read(
    platform: &dyn xfm_platform::Platform,
    entry: &Entry,
    cancel: &AtomicBool,
) -> Option<String> {
    let ext = entry.extension.as_ref()?.to_str()?.to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "docx" | "pptx" | "xlsx" | "pdf" | "log" | "csv" | "tsv"
    ) && !xfm_preview::document::supports(&ext)
    {
        return Some(String::new());
    }
    let ops = platform.file_ops()?;
    let stamp = ops.inspect(&entry.path).ok()?.stamp;
    if stamp.kind != xfm_platform::ObjectKind::File || stamp.bytes > 32 * 1024 * 1024 {
        return None;
    }
    if ext == "pdf" {
        return platform.pdf_text(&entry.path, cancel);
    }
    let mut f = ops.open_source(&entry.path).ok()?;
    if ops.inspect_open_file(&f).ok()?.stamp != stamp {
        return None;
    }
    let mut data = vec![0; stamp.bytes as usize];
    for part in data.chunks_mut(65536) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        f.read_exact(part).ok()?;
    }
    let doc = if matches!(ext.as_str(), "docx" | "pptx" | "xlsx") {
        xfm_preview::read_office(&ext, data, || cancel.load(Ordering::Relaxed))?
    } else {
        xfm_preview::document::Document::parse_owned("txt", data)?
    };
    Some(doc.text(true).body.clone())
}

pub(super) fn snippet(body: &str, query: &str, sensitive: bool) -> Option<(String, String)> {
    let (start, end) = if sensitive {
        let i = body.find(query)?;
        (i, i + query.len())
    } else {
        let lower = body.to_lowercase();
        let i = lower.find(query)?;
        // 小写映射可能改变 UTF-8 长度, 将命中范围映射回原文
        let mut bytes = 0;
        let mut start = None;
        let mut end = body.len();
        for (p, c) in body.char_indices() {
            bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            if bytes > i && start.is_none() {
                start = Some(p)
            }
            if bytes >= i + query.len() {
                end = p + c.len_utf8();
                break;
            }
        }
        (start.unwrap_or(0), end)
    };
    let from = body[..start]
        .char_indices()
        .rev()
        .nth(15)
        .map_or(0, |(i, _)| i);
    let text: String = body[from..]
        .chars()
        .take(120)
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    Some((body[start..end].chars().take(512).collect(), text))
}
#[test]
fn snippet_unicode() {
    assert_eq!(
        snippet("İ文\nHello 中文", "hello", false),
        Some(("Hello".into(), "İ文 Hello 中文".into()))
    );
    assert!(snippet("Hello", "hello", true).is_none());
}
