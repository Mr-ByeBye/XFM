use crate::document::Document;
use async_zip::base::read::mem::ZipFileReader;
use futures_lite::{future::block_on, io::AsyncReadExt};
use roxmltree::{Document as Xml, Node, ParsingOptions};
use std::collections::HashMap;

mod epub;
mod number;
pub(crate) use epub::cover;
mod prose;
mod sheet;
pub use sheet::Xlsx;

const TEXT_LIMIT: usize = 1024 * 1024;
const PART_LIMIT: usize = 4 * 1024 * 1024;
pub fn listing(ext: &str) -> bool {
    matches!(ext, "zip" | "jar" | "apk" | "epub" | "cbz")
}
pub fn supports(ext: &str) -> bool {
    listing(ext) || xfm_core::office_family(ext).is_some()
}

fn xml(body: &str) -> Option<Xml<'_>> {
    limited_xml(body, 120_000)
}

fn limited_xml(body: &str, nodes_limit: u32) -> Option<Xml<'_>> {
    // roxmltree 在检查节点上限前按 '<' 和 '=' 的字节数预分配. 同时限制预分配,
    // 避免异常 XML 或超长单一文本值让小部件占用数百 MiB
    let capacity = nodes_limit as usize * 2;
    if body
        .bytes()
        .filter(|&b| b == b'<' || b == b'=')
        .nth(capacity)
        .is_some()
    {
        return None;
    }
    Xml::parse_with_options(
        body,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit,
        },
    )
    .ok()
}
fn part(
    zip: &ZipFileReader,
    i: usize,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<String> {
    String::from_utf8(binary(zip, i, limit, cancelled)?).ok()
}
fn binary(
    zip: &ZipFileReader,
    i: usize,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    let entry = zip.file().entries().get(i)?;
    let size = usize::try_from(entry.uncompressed_size()).ok()?;
    if size > limit || cancelled() {
        return None;
    }
    // 不信任条目声明的长度. 只读指定 XML, 限制实际解压字节并校验 CRC
    let mut bytes = vec![0; size];
    block_on(async {
        let mut reader = zip.reader_with_entry(i).await.ok()?;
        for block in bytes.chunks_mut(64 * 1024) {
            if cancelled() {
                return None;
            }
            reader.read_exact(block).await.ok()?;
        }
        (reader.read(&mut [0]).await.ok()? == 0 && reader.compute_hash() == entry.crc32())
            .then_some(())
    })?;
    Some(bytes)
}

#[derive(Default)]
struct Preview {
    book: crate::document::Book,
    pictures: HashMap<String, usize>,
    media: HashMap<usize, Option<usize>>,
    media_bytes: usize,
    styles: HashMap<String, u8>,
    word: Option<prose::WordStyles>,
    body: String,
    partial: bool,
}

impl Preview {
    fn push(&mut self, value: &str) {
        let n = value.floor_char_boundary((TEXT_LIMIT - self.body.len()).min(value.len()));
        self.body.push_str(&value[..n]);
        self.partial |= n < value.len();
    }

    fn full(&mut self) -> bool {
        // 留出一个完整 UTF-8 码点和截断提示的位置
        let full = self.body.len() >= TEXT_LIMIT - 4;
        self.partial |= full;
        full
    }

    fn finish(mut self) -> Option<(String, usize)> {
        self.body.truncate(self.body.trim_end().len());
        let leading = self.body.len() - self.body.trim_start_matches('\n').len();
        self.body.drain(..leading);
        if self.body.is_empty() {
            return None;
        }
        if self.partial {
            let marker = xfm_core::tr("\n[仅预览部分内容]");
            let limit = TEXT_LIMIT.saturating_sub(marker.len());
            self.body
                .truncate(self.body.floor_char_boundary(limit.min(self.body.len())));
            let content_end = self.body.len();
            self.body.push_str(marker);
            return Some((self.body, content_end));
        }
        let end = self.body.len();
        Some((self.body, end))
    }
}

fn child<'a, 'd>(node: Node<'a, 'd>, name: &str) -> Option<Node<'a, 'd>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn enabled(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "on"))
}

// OPC 目标仅用于 ZIP 内的精确查表. 允许相对部件引用, 不解码 URI 或访问文件系统
fn target(base: &str, path: &str) -> Option<String> {
    if !path.ends_with(".xml") {
        return None;
    }
    internal(base, path)
}
fn internal(base: &str, path: &str) -> Option<String> {
    if path.len() > 1024 || path.contains(['\\', ':', '#', '?', '%']) {
        return None;
    }
    let mut parts: Vec<_> = if path.starts_with('/') || !base.contains('/') {
        Vec::new()
    } else {
        base.rsplit_once('/')?.0.split('/').collect()
    };
    for part in path.strip_prefix('/').unwrap_or(path).split('/') {
        match part {
            "" => return None,
            "." => (),
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    let name = parts.join("/");
    (name.len() <= 1024).then_some(name)
}

#[derive(Default)]
struct Relations(HashMap<String, (String, String)>);

impl Relations {
    fn parse(base: &str, body: &str) -> Option<Self> {
        let doc = xml(body)?;
        let mut map = HashMap::new();
        for item in doc
            .root_element()
            .children()
            .filter(|n| n.tag_name().name() == "Relationship")
        {
            let (Some(id), Some(kind), Some(path)) = (
                item.attribute("Id"),
                item.attribute("Type"),
                item.attribute("Target"),
            ) else {
                continue;
            };
            let kind = kind.rsplit('/').next()?;
            if !matches!(
                kind,
                "officeDocument"
                    | "worksheet"
                    | "sharedStrings"
                    | "styles"
                    | "theme"
                    | "slide"
                    | "slideLayout"
                    | "slideMaster"
                    | "header"
                    | "footer"
                    | "notesSlide"
                    | "image"
            ) || item
                .attribute("TargetMode")
                .is_some_and(|m| m != "Internal")
            {
                continue;
            }
            if let Some(path) = if matches!(kind, "image" | "notesSlide") {
                internal(base, path)
            } else {
                target(base, path)
            } && (map.len() >= 20_000
                || map.insert(id.to_owned(), (kind.to_owned(), path)).is_some())
            {
                return None;
            }
        }
        Some(Self(map))
    }

    fn unique(&self, kind: &str) -> Option<&str> {
        let mut entries = self.0.values().filter(|(ty, _)| ty == kind);
        let (_, path) = entries.next()?;
        entries.next().is_none().then_some(path)
    }

    fn resolve(&self, node: Node<'_, '_>, kind: &str) -> Option<&str> {
        // sldId 同时带有数字 id 和 r:id, 数字 id 不是关系 ID
        let key = node
            .attributes()
            .find(|a| a.namespace().is_some() && a.name() == "id")?
            .value();
        let (ty, path) = self.0.get(key)?;
        (ty == kind).then_some(path)
    }
}

trait Parts {
    fn count(&self) -> usize;
    fn info(&self, i: usize) -> Option<(&str, u64)>;
    fn bytes(&self, i: usize, limit: usize, cancel: &dyn Fn() -> bool) -> Option<Vec<u8>>;
}
impl Parts for ZipFileReader {
    fn count(&self) -> usize {
        self.file().entries().len()
    }
    fn info(&self, i: usize) -> Option<(&str, u64)> {
        let e = self.file().entries().get(i)?;
        Some((e.filename().as_str().ok()?, e.uncompressed_size()))
    }
    fn bytes(&self, i: usize, limit: usize, cancel: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        binary(self, i, limit, cancel)
    }
}
impl Parts for xfm_filesystem::preview::OfficeParts<'_> {
    fn count(&self) -> usize {
        self.count()
    }
    fn info(&self, i: usize) -> Option<(&str, u64)> {
        self.info(i)
    }
    fn bytes(&self, i: usize, limit: usize, cancel: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        if cancel() {
            return None;
        }
        self.read(i, limit)
    }
}

struct Office<'a> {
    zip: &'a dyn Parts,
    index: HashMap<&'a str, usize>,
    budget: usize,
    cancelled: &'a dyn Fn() -> bool,
}

impl Office<'_> {
    fn read(&mut self, name: &str) -> Option<String> {
        self.read_at(*self.index.get(name)?)
    }

    fn read_at(&mut self, i: usize) -> Option<String> {
        let size = usize::try_from(self.zip.info(i)?.1).ok()?;
        if size > PART_LIMIT {
            return None;
        }
        // 即使内容校验失败也扣减预算, 以免后续部件不断重试解压
        self.budget = self.budget.checked_sub(size)?;
        String::from_utf8(self.zip.bytes(i, PART_LIMIT, self.cancelled)?).ok()
    }

    fn check(&self) -> Option<()> {
        (!(self.cancelled)()).then_some(())
    }

    fn relationships(&mut self, main: &str) -> Option<Relations> {
        let (parent, file) = main
            .rsplit_once('/')
            .map_or(("", main), |(dir, file)| (&main[..dir.len() + 1], file));
        let path = format!("{parent}_rels/{file}.rels");
        Relations::parse(main, &self.read(&path)?)
    }

    // 兼容早期只包含编号内容部件的简化包. 已声明主文档时绝不枚举隐藏或孤立部件
    fn legacy(&self, prefix: &str) -> Vec<(String, String)> {
        let mut entries: Vec<_> = self
            .index
            .keys()
            .filter_map(|&name| {
                let number = name
                    .strip_prefix(prefix)?
                    .strip_suffix(".xml")?
                    .parse::<u32>()
                    .ok()?;
                Some((number, name))
            })
            .collect();
        entries.sort_unstable();
        entries
            .into_iter()
            .map(|(n, name)| (n.to_string(), name.to_owned()))
            .collect()
    }
}

fn open_package<'a>(
    zip: &'a dyn Parts,
    ext: &str,
    cancel: &'a dyn Fn() -> bool,
) -> Option<(Office<'a>, Option<String>)> {
    let mut package = Office {
        zip,
        index: HashMap::new(),
        budget: 12 * 1024 * 1024,
        cancelled: cancel,
    };
    for i in 0..zip.count() {
        package.check()?;
        let name = zip.info(i)?.0;
        if (name.ends_with(".xml") || name.ends_with(".rels") || name.contains("/media/"))
            && package.index.insert(name, i).is_some()
        {
            return None;
        }
    }
    let default = match ext {
        "docx" => "word/document.xml",
        "xlsx" => "xl/workbook.xml",
        "pptx" => "ppt/presentation.xml",
        _ => return None,
    };
    let main = if package.index.contains_key("_rels/.rels") {
        Some(
            package
                .relationships("")?
                .unique("officeDocument")?
                .to_owned(),
        )
    } else if package.index.contains_key(default)
        || package.index.contains_key("[Content_Types].xml")
    {
        Some(default.to_owned())
    } else {
        None
    };
    Some((package, main))
}

fn office(
    zip: &dyn Parts,
    ext: &str,
    cancel: impl Fn() -> bool,
) -> Option<(String, crate::document::Book)> {
    let ext = xfm_core::office_family(ext)?;
    let (mut package, main) = open_package(zip, ext, &cancel)?;
    let mut out = Preview::default();
    match ext {
        "docx" => prose::word(&mut package, main.as_deref()?, &mut out)?,
        "pptx" => prose::slides(&mut package, main.as_deref(), &mut out)?,
        _ => sheet::workbook(&mut package, main.as_deref(), &mut out)?,
    }
    package.check()?;
    let mut book = std::mem::take(&mut out.book);
    let leading = out.body.len() - out.body.trim_start_matches('\n').len();
    for at in book
        .cells
        .iter_mut()
        .chain(&mut book.breaks)
        .chain(book.cell_styles.iter_mut().map(|s| &mut s.0))
        .chain(book.figure_sizes.iter_mut().map(|s| &mut s.0))
        .chain(book.slides.iter_mut().map(|s| &mut s.1))
        .chain(book.layouts.iter_mut().map(|s| &mut s.0))
        .chain(book.paragraphs.iter_mut().map(|p| &mut p.0))
        .chain(book.headings.iter_mut().map(|h| &mut h.0))
        .chain(book.figures.iter_mut().map(|h| &mut h.0))
    {
        *at = at.saturating_sub(leading)
    }
    for range in book
        .runs
        .iter_mut()
        .map(|r| &mut r.0)
        .chain(&mut book.notes)
    {
        range.start = range.start.saturating_sub(leading);
        range.end = range.end.saturating_sub(leading);
    }
    let (body, end) = out.finish()?;
    // 截断提示不属于原始正文. 原文里被替换掉的索引可能落在提示的多字节字符中.
    let valid = |at: usize| at < end && body.is_char_boundary(at);
    book.breaks.retain(|&i| valid(i));
    book.cells.retain(|&i| valid(i));
    book.cell_styles.retain(|s| valid(s.0));
    book.figure_sizes.retain(|s| valid(s.0));
    book.slides.retain(|s| valid(s.1));
    book.layouts.retain(|s| valid(s.0));
    book.paragraphs.retain(|s| valid(s.0));
    book.headings.retain(|s| valid(s.0));
    book.figures.retain(|s| valid(s.0));
    let clip = |r: &mut std::ops::Range<usize>| {
        r.end = body.floor_char_boundary(r.end.min(end));
        valid(r.start) && r.start < r.end
    };
    book.notes.retain_mut(clip);
    book.runs.retain_mut(|r| clip(&mut r.0));
    Some((body, book))
}

fn reader(bytes: Vec<u8>) -> Option<ZipFileReader> {
    // async_zip 会根据 ZIP64 中的条目数量预分配, 在进入解析前拒绝 ZIP64 及超大目录
    let tail = &bytes[bytes.len().saturating_sub(65535 + 42)..];
    if tail.windows(4).any(|s| s == b"PK\x06\x07") {
        return None;
    }
    let pos = tail.windows(4).rposition(|s| s == b"PK\x05\x06")?;
    let end = tail.get(pos..)?;
    if end.len() < 22
        || end.len() != 22 + u16::from_le_bytes([end[20], end[21]]) as usize
        || u16::from_le_bytes([end[10], end[11]]) > 20000
    {
        return None;
    }
    block_on(ZipFileReader::new(bytes)).ok()
}

pub fn directory(
    ext: &str,
    bytes: Vec<u8>,
    cancel: impl Fn() -> bool,
) -> Option<crate::archive::Archive> {
    let index = xfm_filesystem::preview::zip_members(&bytes, &cancel).ok()?;
    crate::archive::Archive::from_index(ext, index, cancel)
}

#[cfg(test)]
fn content(ext: &str, bytes: Vec<u8>, cancel: impl Fn() -> bool) -> Option<(String, String)> {
    let (text, _) = office(&reader(bytes)?, ext, cancel)?;
    Some((
        text,
        xfm_core::i18n::render("{} | 只读文本", &[ext.to_ascii_uppercase().to_string()]),
    ))
}
pub fn parse(ext: &str, bytes: Vec<u8>, cancel: impl Fn() -> bool) -> Option<Document> {
    parse_parts(ext, &reader(bytes)?, cancel)
}
/// 只使用根关系声明的包内缩略图, 不从素材里猜测封面
pub(crate) fn thumbnail(file: &mut std::fs::File, cancel: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let parts = xfm_filesystem::preview::OfficeParts::open(file, cancel).ok()?;
    let find = |name: &str| {
        let mut matches =
            (0..parts.count()).filter(|i| parts.info(*i).is_some_and(|(key, _)| key == name));
        let i = matches.next()?;
        matches.next().is_none().then_some(i)
    };
    let data = parts.read(find("_rels/.rels")?, 128 * 1024)?;
    let doc = limited_xml(std::str::from_utf8(&data).ok()?, 2048)?;
    let mut refs=doc.root_element().children().filter(|n|n.tag_name().name()=="Relationship" && matches!(n.attribute("Type"),Some("http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"|"http://purl.oclc.org/ooxml/package/relationships/metadata/thumbnail")));
    let rel = refs.next()?;
    if refs.next().is_some()
        || rel.attribute("TargetMode").is_some_and(|v| v != "Internal")
        || cancel()
    {
        return None;
    }
    let path = internal("", rel.attribute("Target")?)?;
    if !path.starts_with("docProps/") {
        return None;
    }
    let data = parts.read(find(&path)?, 2 << 20)?;
    matches!(
        image::guess_format(&data),
        Ok(image::ImageFormat::Jpeg | image::ImageFormat::Png)
    )
    .then_some(data)
}

pub(crate) fn parse_file(
    ext: &str,
    file: &mut std::fs::File,
    cancel: impl Fn() -> bool,
) -> Option<Document> {
    let parts = xfm_filesystem::preview::OfficeParts::open(file, &cancel).ok()?;
    parse_parts(ext, &parts, cancel)
}
fn parse_parts(ext: &str, zip: &dyn Parts, cancel: impl Fn() -> bool) -> Option<Document> {
    let (text, book) = office(zip, ext, cancel)?;
    let label = ext.to_ascii_uppercase();
    Some(if xfm_core::office_family(ext) == Some("xlsx") {
        Document::plain(text, label)
    } else {
        Document::structured(text, label, book)
    })
}

#[cfg(test)]
mod office_tests;

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn make(entries: &[(&str, &str)]) -> Vec<u8> {
        block_on(async {
            let mut zip = async_zip::base::write::ZipFileWriter::new(Vec::new());
            for &(name, data) in entries {
                let entry =
                    async_zip::ZipEntryBuilder::new(name.into(), async_zip::Compression::Deflate);
                zip.write_entry_whole(entry, data.as_bytes()).await.unwrap();
            }
            zip.close().await.unwrap()
        })
    }
    #[test]
    fn truncating_word_at_a_page_break_discards_offsets_in_the_notice() {
        let n = TEXT_LIMIT - xfm_core::tr("\n[仅预览部分内容]").len() + 3;
        let xml = format!(
            "<document><body><p><r><t>{}</t><lastRenderedPageBreak/><t>{}</t></r></p></body></document>",
            "x".repeat(n),
            "y".repeat(64)
        );
        let bytes = make(&[("word/document.xml", &xml)]);
        let doc = parse("docx", bytes, || false).unwrap();
        let book = doc.book().unwrap();
        assert!(book.breaks.is_empty());
        assert!(book.runs.iter().all(|(range, _)| range.end <= n - 3));
    }
    #[test]
    fn only_zip_containers_use_the_directory_view() {
        let index = make(&[("目录/示例.txt", "hello")]);
        for ext in ["zip", "jar", "apk", "epub", "cbz"] {
            assert!(listing(ext));
            assert!(
                directory(ext, index.clone(), || false)
                    .unwrap()
                    .listing
                    .contains("目录/示例.txt")
            );
        }
        for ext in ["docx", "pptx", "xlsx", "7z", "tar", "gz", "rar"] {
            assert!(!listing(ext));
        }
        let deep = "a/".repeat(65);
        assert!(directory("zip", make(&[(&deep, "")]), || false).is_none());
    }
    #[test]
    fn zip_only_shows_names_and_sizes() {
        let data = make(&[("../中文.txt", "private payload")]);
        let s = directory("zip", data.clone(), || false).unwrap().listing;
        assert!(s.contains("中文.txt") && !s.contains("private"));
        assert!(directory("zip", data, || true).is_none());
        assert!(directory("zip", b"broken".to_vec(), || false).is_none());
    }
    #[test]
    fn office_reads_only_expected_parts() {
        let data = make(&[
            ("word/document.xml", "<doc><p><t>正文</t></p></doc>"),
            ("word/external.xml", "<t>外链</t>"),
        ]);
        assert_eq!(content("docx", data, || false).unwrap().0, "正文");
        let data = make(&[
            ("ppt/slides/slide10.xml", "<p><t>last</t></p>"),
            ("ppt/slides/slide2.xml", "<p><t>first</t></p>"),
        ]);
        let s = content("pptx", data, || false).unwrap().0;
        assert!(s.find("first") < s.find("last"));
        let data = make(&[
            ("xl/sharedStrings.xml", "<sst><si><t>内容</t></si></sst>"),
            (
                "xl/worksheets/sheet1.xml",
                r#"<sheet><row><c r="A1" t="s"><v>0</v></c><c r="B1"><f>1+2</f><v>3</v></c></row></sheet>"#,
            ),
        ]);
        let s = content("xlsx", data, || false).unwrap().0;
        assert!(s.contains("A1: 内容") && s.contains("B1: 3") && !s.contains("1+2"));
        assert!(xml("<!DOCTYPE a [<!ENTITY x 'no'>]><a>&x;</a>").is_none());
    }
}
