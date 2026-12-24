use crate::{Epub, ebook::errors::ArchiveError, entities};
use std::io::ErrorKind;

/// Machine-readable errors. Indices use the original zero-based spine order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    /// The requested index is outside the spine.
    OutOfRange,
    /// The itemref points to a missing manifest entry.
    MissingReference,
    /// Resource was listed but is absent.
    MissingResource,
    /// Read was interrupted.
    Cancelled,
    /// Access was denied.
    Permission,
    /// Uncompressed size exceeded the configured budget.
    TooLarge,
    /// Archive checksum or length mismatch.
    Corrupt,
    /// Unrecognized resource read error.
    Io,
    /// Unsupported or malformed text encoding.
    Encoding,
    /// Non-text chapter, such as a standalone JPEG.
    NonText,
    /// Markup is malformed or exceeds the XML parser limits.
    Markup,
}
fn classify(error: ArchiveError) -> Issue {
    match error {
        ArchiveError::InvalidUtf8Resource { .. } => Issue::Encoding,
        ArchiveError::CannotRead { source, .. }
        | ArchiveError::InvalidResource { source, .. }
        | ArchiveError::UnreadableArchive { source, .. } => match source.kind() {
            ErrorKind::Interrupted => Issue::Cancelled,
            ErrorKind::PermissionDenied => Issue::Permission,
            ErrorKind::FileTooLarge => Issue::TooLarge,
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => Issue::Corrupt,
            ErrorKind::NotFound => Issue::MissingResource,
            _ => Issue::Io,
        },
    }
}

/// A single failed spine position, suitable for a localized UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChapterError {
    /// Original spine index, including missing items.
    pub index: usize,
    /// Error category, without a private filename.
    pub issue: Issue,
}

/// Resolve named references in markup without interpreting DTDs or scripts.
pub fn normalize(input: String) -> String {
    if !input.contains('&') {
        return input;
    }
    let mut output = String::new();
    let mut start = 0;
    let mut at = 0;
    let bytes = input.as_bytes();
    while at < bytes.len() {
        if bytes[at] == b'<' {
            let tail = &input[at..];
            let close = if tail.starts_with("<!--") {
                Some("-->")
            } else if tail.starts_with("<![CDATA[") {
                Some("]]>")
            } else if tail.starts_with("<?") {
                Some("?>")
            } else {
                None
            };
            if let Some(end) = close {
                if let Some(n) = tail.find(end) {
                    at += n + end.len();
                    continue;
                }
                break;
            }
        }
        if bytes[at] != b'&' {
            at += 1;
            continue;
        }
        let from = at + 1;
        at = from;
        while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
            at += 1;
        }
        if bytes.get(at) != Some(&b';') || at == from {
            continue;
        }
        let name = &input[from..at];
        if matches!(name, "lt" | "gt" | "amp" | "quot" | "apos") {
            continue;
        }
        if let Some(value) = entities::resolve(name) {
            if output.is_empty() {
                output.reserve(input.len());
            }
            output.push_str(&input[start..from - 1]);
            // 不能让替换结果变成标签, 属性分隔符或另一层实体
            for c in value.chars() {
                match c {
                    '<' => output.push_str("&lt;"),
                    '>' => output.push_str("&gt;"),
                    '&' => output.push_str("&amp;"),
                    '"' => output.push_str("&quot;"),
                    '\'' => output.push_str("&apos;"),
                    '\n' => output.push_str("&#10;"),
                    '\t' => output.push_str("&#9;"),
                    _ => output.push(c),
                }
            }
            at += 1;
            start = at;
        }
    }
    if start == 0 {
        return input;
    }
    output.push_str(&input[start..]);
    output
}

/// Parse a chapter without fetching a DTD or expanding custom entities.
pub fn parse_markup(text: &str) -> Result<roxmltree::Document<'_>, Issue> {
    let mut body = text.trim_start_matches('\u{feff}').trim_start();
    if body.starts_with("<?xml ") {
        body = body.split_once("?>").ok_or(Issue::Markup)?.1.trim_start();
    }
    if let Some(rest) = body.strip_prefix("<!DOCTYPE html") {
        let (d, tail) = rest.split_once('>').ok_or(Issue::Markup)?;
        let d = d.trim();
        if !d.is_empty()
            && !(d.starts_with("PUBLIC ") && d.contains("-//W3C//DTD XHTML") && !d.contains('['))
        {
            return Err(Issue::Markup);
        }
        body = tail;
    }
    if body
        .bytes()
        .filter(|b| matches!(b, b'<' | b'='))
        .nth(240_000)
        .is_some()
    {
        return Err(Issue::Markup);
    }
    roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 120_000,
        },
    )
    .map_err(|_| Issue::Markup)
}

impl Epub {
    /// Load a text chapter on demand. Binary resources remain available via the manifest.
    pub fn chapter_markup(&self, index: usize) -> Result<String, ChapterError> {
        let fail = |issue| ChapterError { index, issue };
        let entry = self
            .spine()
            .get(index)
            .ok_or_else(|| fail(Issue::OutOfRange))?
            .manifest_entry()
            .ok_or_else(|| fail(Issue::MissingReference))?;
        if !matches!(
            entry.media_type(),
            "application/xhtml+xml"
                | "image/svg+xml"
                | "text/html"
                | "application/xml"
                | "text/xml"
        ) {
            return Err(fail(Issue::NonText));
        }
        let bytes = entry.read_bytes().map_err(|e| fail(classify(e)))?;
        let text = crate::util::utf::into_utf8_str(bytes).map_err(|_| fail(Issue::Encoding))?;
        Ok(normalize(text))
    }
    /// Visit one parsed document at a time. Report every error before skipping.
    /// Return false from the callback to stop. Cancellation always stops iteration.
    pub fn visit_chapters(
        &self,
        from: usize,
        mut visit: impl FnMut(usize, Result<roxmltree::Document<'_>, ChapterError>) -> bool,
    ) {
        for index in from..self.spine().len() {
            let markup = self.chapter_markup(index);
            let result = match &markup {
                Ok(data) => parse_markup(data).map_err(|issue| ChapterError { index, issue }),
                Err(e) => Err(*e),
            };
            let cancelled = matches!(
                result,
                Err(ChapterError {
                    issue: Issue::Cancelled,
                    ..
                })
            );
            if !visit(index, result) || cancelled {
                break;
            }
        }
    }
}
