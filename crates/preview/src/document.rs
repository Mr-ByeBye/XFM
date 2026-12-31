//! 文档预览的解码,样式和分页均在交付阅读器之前完成
mod search;
pub mod stream;
use markdown::mdast::Node;
pub use search::BookMatches;
use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Copy, Default)]
pub enum Ink {
    #[default]
    Plain,
    Strong,
    Heading,
    Italic,
    Keyword,
    String,
    Comment,
    Value,
    Code,
}
// 正文只接受受限读取的文件. 用 32 位偏移减少大量代码着色区间的驻留内存
pub struct Run {
    start: u32,
    end: u32,
    pub ink: Ink,
}

impl Run {
    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

#[derive(Default)]
pub struct Text {
    pub body: String,
    pub runs: Vec<Run>,
    pub pages: Vec<Page>,
    pub rows: Vec<MarkdownRow>,
}

pub use markdown::mdast::AlignKind;
pub struct MarkdownRow {
    pub start: usize,
    pub kind: RowKind,
}
pub enum RowKind {
    Task(bool),
    Table {
        header: bool,
        align: Arc<[AlignKind]>,
        cells: Vec<Range<usize>>,
    },
}
impl Text {
    fn retained_bytes(&self) -> usize {
        self.body.capacity()
            + self.runs.capacity() * size_of::<Run>()
            + self.pages.capacity() * size_of::<Page>()
            + self.rows.capacity() * size_of::<MarkdownRow>()
            + self
                .rows
                .iter()
                .map(|row| match &row.kind {
                    RowKind::Table { align, cells, .. } => {
                        align.len() * size_of::<AlignKind>()
                            + cells.capacity() * size_of::<Range<usize>>()
                    }
                    RowKind::Task(_) => 0,
                })
                .sum::<usize>()
    }
    fn new(body: String) -> Self {
        let pages = pages(&body);
        Self {
            body,
            pages,
            runs: Vec::new(),
            rows: Vec::new(),
        }
    }
    fn push_run(runs: &mut Vec<Run>, range: Range<usize>, ink: Ink) {
        if let Ok(end) = u32::try_from(range.end) {
            runs.push(Run {
                start: range.start as u32,
                end,
                ink,
            });
        }
    }

    fn push(&mut self, s: &str, ink: Ink) {
        let start = self.body.len();
        self.body.push_str(s);
        if !s.is_empty() && !matches!(ink, Ink::Plain) {
            Self::push_run(&mut self.runs, start..self.body.len(), ink);
        }
    }
    fn line(&mut self) {
        if !self.body.is_empty() && !self.body.ends_with('\n') {
            self.body.push('\n');
        }
    }
    fn markdown(&mut self, node: &Node, mut ink: Ink, depth: usize) {
        if depth > 48 {
            return;
        }
        match node {
            Node::Heading(_) => ink = Ink::Heading,
            Node::Emphasis(_) => ink = Ink::Italic,
            Node::Strong(_) => ink = Ink::Strong,
            Node::Link(_) | Node::LinkReference(_) => ink = Ink::Keyword,
            Node::Image(n) => self.push(
                &xfm_core::i18n::render("[图片: {}]", std::slice::from_ref(&n.alt)),
                Ink::Comment,
            ),
            Node::ImageReference(n) => self.push(
                &xfm_core::i18n::render("[图片: {}]", std::slice::from_ref(&n.alt)),
                Ink::Comment,
            ),
            Node::InlineCode(n) => self.push(&n.value, Ink::Code),
            Node::Code(n) => {
                self.line();
                self.push(&n.value, Ink::Code);
                self.line();
            }
            Node::Text(n) => self.push(&n.value, ink),
            Node::Break(_) => self.line(),
            Node::ThematicBreak(_) => self.push("------------\n", Ink::Comment),
            Node::Blockquote(_) => self.push("> ", Ink::Comment),
            Node::ListItem(n) => {
                self.line();
                if let Some(done) = n.checked {
                    self.rows.push(MarkdownRow {
                        start: self.body.len(),
                        kind: RowKind::Task(done),
                    });
                }
                self.push(
                    match n.checked {
                        Some(true) => "[x] ",
                        Some(false) => "[ ] ",
                        None => "- ",
                    },
                    Ink::Keyword,
                );
            }
            // 记录解析器确认的单元格边界, 不按可转义的竖线再次拆分. 大表沿用纯文本路径
            Node::Table(table)
                if (1..=16).contains(&table.align.len())
                    && table.children.len().saturating_mul(table.align.len()) <= 2048 =>
            {
                self.line();
                let align: Arc<[AlignKind]> = table.align.clone().into();
                for (index, row) in table.children.iter().enumerate() {
                    let Some(children) = row.children() else {
                        continue;
                    };
                    let start = self.body.len();
                    let mut cells = Vec::with_capacity(children.len());
                    for (col, child) in children.iter().enumerate() {
                        if col > 0 {
                            self.push("  |  ", Ink::Comment);
                        }
                        let begin = self.body.len();
                        self.markdown(child, ink, depth + 2);
                        cells.push(begin..self.body.len());
                    }
                    if cells.len() <= align.len() && !self.body[start..].contains('\n') {
                        self.rows.push(MarkdownRow {
                            start,
                            kind: RowKind::Table {
                                header: index == 0,
                                align: align.clone(),
                                cells,
                            },
                        });
                    }
                    self.body.push('\n');
                }
                return;
            }
            _ => {}
        }
        if let Some(children) = node.children() {
            for (i, child) in children.iter().enumerate() {
                if i > 0 && matches!(node, Node::TableRow(_)) {
                    self.push("  |  ", Ink::Comment);
                }
                self.markdown(child, ink, depth + 1);
            }
        }
        if matches!(
            node,
            Node::Heading(_)
                | Node::Paragraph(_)
                | Node::TableRow(_)
                | Node::List(_)
                | Node::Blockquote(_)
        ) {
            self.line();
            if matches!(node, Node::Heading(_) | Node::Blockquote(_)) {
                self.body.push('\n');
            }
        }
    }
    fn highlight(&mut self, ext: &str) {
        static SYNTAX: OnceLock<Option<regex::Regex>> = OnceLock::new();
        // 按常见词法类别着色, 不加载语言运行时或项目配置
        let Some(re)=SYNTAX.get_or_init(|| regex::Regex::new(
            r#"(?m)//[^\n]*|/\*[^*]*\*+(?:[^/*][^*]*\*+)*/|#[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|\b(?:async|await|let|var|const|fn|def|return|pub|mod|mut|class|enum|struct|type|use|impl|trait|if|else|elif|then|in|match|for|while|import|from|as|try|catch|except|raise|throw|function|export|default|new|public|private|protected|static|void|int|char|float|bool|string|switch|case|break|continue|package|func|namespace|using|true|false|null|None|True|False|self|this|SELECT|FROM|WHERE|INSERT|UPDATE|CREATE)\b|\b\d+(?:\.\d+)?\b|</?[\w:.-]+|^[ \t]*[\w.-]+[ \t]*[:=]"#
        ).ok()) else{return};
        for m in re.find_iter(&self.body).take(60_000) {
            let ink = match m.as_str().as_bytes()[0] {
                b'#' if !matches!(
                    ext,
                    "py" | "rb"
                        | "toml"
                        | "ini"
                        | "sh"
                        | "ps1"
                        | "yaml"
                        | "yml"
                        | "conf"
                        | "cfg"
                        | "env"
                ) =>
                {
                    continue;
                }
                b'/' | b'#' => Ink::Comment,
                b'"' | b'\'' => Ink::String,
                b'0'..=b'9' => Ink::Value,
                _ => Ink::Keyword,
            };
            Self::push_run(&mut self.runs, m.range(), ink);
        }
    }
}

// 不带 BOM 的 UTF-16 可能也能通过 UTF-8 校验, 仍先判断零字节分布
fn utf16(data: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let pairs = data[..data.len().min(512)].as_chunks::<2>().0;
    if pairs.len() < 3 {
        return None;
    }
    let zeros = |i: usize| pairs.iter().filter(|p| p[i] == 0).count() * 3 > pairs.len();
    match (zeros(0), zeros(1)) {
        (false, true) => Some(encoding_rs::UTF_16LE),
        (true, false) => Some(encoding_rs::UTF_16BE),
        _ => None,
    }
}

pub mod compare;
fn decode(data: Vec<u8>) -> Option<(String, &'static str)> {
    use encoding_rs::{Encoding, GB18030, UTF_8, WINDOWS_1252};
    let (value, label) = if let Some((encoding, skip)) =
        Encoding::for_bom(&data).or_else(|| utf16(&data).map(|encoding| (encoding, 0)))
    {
        let body = encoding.decode_without_bom_handling_and_without_replacement(&data[skip..])?;
        (body.into_owned(), encoding.name())
    } else {
        match String::from_utf8(data) {
            Ok(body) => (body, UTF_8.name()),
            Err(error) => {
                let raw = error.as_bytes();
                if let Some(body) = GB18030.decode_without_bom_handling_and_without_replacement(raw)
                {
                    (body.into_owned(), GB18030.name())
                } else {
                    let body =
                        WINDOWS_1252.decode_without_bom_handling_and_without_replacement(raw)?;
                    (body.into_owned(), WINDOWS_1252.name())
                }
            }
        }
    };
    // 有效 UTF-8 中的控制字符只可能是 ASCII 控制码或 C2 80..9F
    let bytes = value.as_bytes();
    if bytes
        .iter()
        .any(|b| matches!(*b, 0..=8 | 11 | 14..=31 | 127))
        || (bytes.contains(&0xc2) && bytes.windows(2).any(|p| p[0] == 0xc2 && p[1] <= 0x9f))
    {
        return None;
    }
    if !bytes.contains(&b'\r') {
        return Some((value, label));
    }
    // CR 和 CRLF 都变成单个 LF, 复用原来的缓冲区
    let mut bytes = value.into_bytes();
    let mut after_cr = false;
    bytes.retain_mut(|byte| {
        let keep = !after_cr || *byte != b'\n';
        after_cr = *byte == b'\r';
        if after_cr {
            *byte = b'\n';
        }
        keep
    });
    Some((String::from_utf8(bytes).ok()?, label))
}

#[derive(Clone)]
pub struct Document(Arc<Content>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WordStyle {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub font: Option<Arc<str>>,
    pub size: Option<f32>,
    pub color: Option<u32>,
    pub background: Option<u32>,
    pub align: Option<crate::table::Align>,
    pub before: Option<f32>,
    pub after: Option<f32>,
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub first: Option<f32>,
    pub line: Option<f32>,
    pub tabs: Option<Arc<[f32]>>,
}

#[derive(Clone, Copy)]
pub struct Paper {
    pub size: [f32; 2],
    pub margins: [f32; 4],
}
pub struct Slide {
    pub image: Option<usize>,
    pub crop: [f32; 4],
    pub size: [f32; 2],
    pub background: u32,
    pub shapes: Vec<Shape>,
}
#[derive(Clone, Copy)]
pub enum Outline {
    Move([f32; 2]),
    Line([f32; 2]),
    Curve([[f32; 2]; 3]),
    Close,
}

#[derive(Clone, Copy)]
pub struct Gradient {
    pub angle: f32,
    pub stops: [(u32, f32, f32); 2],
}
#[derive(Clone)]
pub struct SlideRun {
    pub range: Range<usize>,
    pub font: Option<Arc<str>>,
    pub color: u32,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub tracking: f32,
}
#[derive(Clone, Default)]
pub struct SlideParagraph {
    pub runs: Vec<SlideRun>,
    pub align: crate::table::Align,
    pub distributed: bool,
    pub spacing: f32,
    pub before: f32,
    pub after: f32,
}
#[derive(Clone, Default)]
pub struct Shape {
    pub crop: [f32; 4],
    pub ellipse: bool,
    pub rounded: bool,
    pub diagonal_corners: bool,
    pub dashed: bool,
    pub round_cap: bool,
    pub rect: [f32; 4],
    pub background: Option<u32>,
    pub gradient: Option<Gradient>,
    pub opacity: f32,
    pub outline: Arc<[Outline]>,
    pub flip: [bool; 2],
    pub rotation: f32,
    pub radius: f32,
    pub border: Option<(u32, f32)>,
    pub insets: [f32; 4],
    pub nowrap: bool,
    pub middle: bool,
    pub bottom: bool,
    pub picture: Option<usize>,
    pub text: String,
    pub paragraphs: Vec<SlideParagraph>,
}
impl Shape {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.text.capacity()
            + std::mem::size_of_val(self.outline.as_ref())
            + self.paragraphs.capacity() * size_of::<SlideParagraph>()
            + self
                .paragraphs
                .iter()
                .map(|p| {
                    p.runs.capacity() * size_of::<SlideRun>()
                        + p.runs
                            .iter()
                            .filter_map(|r| r.font.as_ref())
                            .map(|f| f.len())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
}
#[derive(Default)]
pub struct Book {
    pub(crate) picture_budget: std::sync::OnceLock<u32>,
    pub paper: Option<Paper>,
    pub layouts: Vec<(usize, Slide)>,
    pub notes: Vec<Range<usize>>,
    pub paragraphs: Vec<(usize, WordStyle)>,
    pub runs: Vec<(std::ops::Range<usize>, WordStyle)>,
    pub slides: Vec<(usize, usize)>,
    pub headings: Vec<(usize, u8)>,
    pub breaks: Vec<usize>,
    pub cells: Vec<usize>,
    pub cell_styles: Vec<(usize, f32, Option<u32>)>,
    pub figure_sizes: Vec<(usize, [f32; 2])>,
    pub figures: Vec<(usize, usize)>,
    pub pictures: Vec<Vec<u8>>,
}
pub struct Cover<I> {
    pub index: usize,
    pub flip: [bool; 2],
    pub frame: I,
}

impl Book {
    // 小封面和正文一起送达, 避免纯图片背景上的浅色标题先在白底上闪现
    // 大图片及后续页仍按可见范围独立调度, 不延迟正文
    pub(crate) fn cover<I>(
        &self,
        platform: &dyn xfm_platform::Platform,
        render: fn(image::RgbaImage) -> I,
    ) -> Option<Cover<I>> {
        let (0, slide) = self.layouts.first()? else {
            return None;
        };
        let (index, flip) = slide.image.map(|i| (i, [false; 2])).or_else(|| {
            slide.shapes.iter().find_map(|s| {
                let [_, _, w, h] = s.rect;
                (w * h >= 0.4).then_some((s.picture?, s.flip))
            })
        })?;
        let data = self.pictures.get(index)?;
        if data.len() > 512 * 1024 || !data.starts_with(&[0xff, 0xd8]) {
            return None;
        }
        let (w, h) =
            image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Jpeg)
                .into_dimensions()
                .ok()?;
        if w.saturating_mul(h) > 1_200_000 {
            return None;
        }
        let frame = render(self.decode_picture(index, flip, Some(platform))?);
        Some(Cover { index, flip, frame })
    }

    // 只解码预览器已校验的内嵌 PNG/JPEG. 按图片数和翻转版本分摊像素预算
    pub fn decode_picture(
        &self,
        index: usize,
        flip: [bool; 2],
        platform: Option<&dyn xfm_platform::Platform>,
    ) -> Option<image::RgbaImage> {
        let data = self.pictures.get(index)?;
        let format = match image::guess_format(data).ok()? {
            f @ (image::ImageFormat::Jpeg | image::ImageFormat::Png) => f,
            _ => return None,
        };
        let reader = || image::ImageReader::with_format(std::io::Cursor::new(data), format);
        let (w, h) = reader().into_dimensions().ok()?;
        let pixels = w.checked_mul(h)?;
        if pixels == 0 || pixels > 16_000_000 || w.max(h) > 16384 {
            return None;
        }
        let budget = *self.picture_budget.get_or_init(|| {
            let variants = self
                .layouts
                .iter()
                .flat_map(|(_, s)| &s.shapes)
                .filter(|s| s.picture.is_some() && s.flip != [false; 2])
                .map(|s| (s.picture, s.flip))
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            (16_000_000 / (self.pictures.len() + variants).max(1)).min(4_000_000) as u32
        });
        let scale = (budget as f32 / pixels as f32)
            .sqrt()
            .min(3200. / w.max(h) as f32)
            .min(1.);
        let edge = ((w.max(h) as f32 * scale) as u32).max(1);
        // 复用已安装的平台解码器处理内嵌 JPEG, 大图可直接缩小解码
        let native = platform
            .filter(|_| format == image::ImageFormat::Jpeg)
            .and_then(|p| p.decode_preview(data, edge))
            .filter(|b| {
                b.source == (w, h) && b.width.max(b.height) <= edge && b.width.min(b.height) > 0
            })
            .and_then(|b| image::RgbaImage::from_raw(b.width, b.height, b.bgra));
        let mut frame = if let Some(frame) = native {
            frame
        } else {
            let mut image = reader().decode().ok()?;
            if scale < 1. {
                image = image.thumbnail(
                    (w as f32 * scale).max(1.) as u32,
                    (h as f32 * scale).max(1.) as u32,
                );
            }
            let mut frame = image.into_rgba8();
            for p in frame.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            frame
        };
        if flip[0] {
            image::imageops::flip_horizontal_in_place(&mut frame);
        }
        if flip[1] {
            image::imageops::flip_vertical_in_place(&mut frame);
        }
        Some(frame)
    }
}
struct Content {
    book: Option<Book>,
    original: Text,
    formatted: Option<Text>,
    label: String,
    code: bool,
    markdown: bool,
}

pub fn supports(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "log"
            | "ini"
            | "conf"
            | "cfg"
            | "env"
            | "json"
            | "jsonc"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "md"
            | "markdown"
            | "mdown"
            | "csv"
            | "tsv"
            | "rst"
            | "rs"
            | "py"
            | "js"
            | "mjs"
            | "jsx"
            | "ts"
            | "tsx"
            | "css"
            | "scss"
            | "less"
            | "html"
            | "htm"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "cc"
            | "cs"
            | "swift"
            | "go"
            | "java"
            | "kt"
            | "rb"
            | "php"
            | "lua"
            | "sh"
            | "bat"
            | "cmd"
            | "ps1"
            | "sql"
            | "vue"
            | "dart"
            | "r"
            | "tex"
            | "properties"
            | "gitignore"
    )
}

impl Document {
    pub fn book(&self) -> Option<&Book> {
        self.0.book.as_ref()
    }
    pub(crate) fn structured(body: String, label: String, mut book: Book) -> Self {
        let mut text = Text::new(body.clone());
        let len = text.body.len();
        book.headings.retain(|(at, _)| *at < len);
        book.breaks
            .retain(|at| *at < len && body.is_char_boundary(*at));
        book.notes.retain(|r| r.start < len);
        book.breaks.sort_unstable();
        book.breaks.dedup();
        let mut first_line = 1;
        let mut start = 0;
        let mut pages = Vec::new();
        for end in book.breaks.iter().copied().chain(std::iter::once(len)) {
            if end <= start {
                continue;
            }
            for page in self::pages(&body[start..end]) {
                pages.push(Page {
                    range: start + page.range.start..start + page.range.end,
                    first_line: first_line + page.first_line - 1,
                });
            }
            first_line += body[start..end].matches('\n').count();
            start = end;
        }
        text.pages = pages;
        Self(Arc::new(Content {
            original: Text::new(body),
            formatted: Some(text),
            book: Some(book),
            label,
            code: false,
            markdown: false,
        }))
    }
    pub fn plain(body: String, label: String) -> Self {
        Self(Arc::new(Content {
            book: None,
            original: Text::new(body),
            formatted: None,
            label,
            code: false,
            markdown: false,
        }))
    }

    pub fn parse(ext: &str, bytes: &[u8]) -> Option<Self> {
        Self::parse_owned(ext, bytes.to_vec())
    }

    pub fn parse_owned(ext: &str, bytes: Vec<u8>) -> Option<Self> {
        let (body, enc) = decode(bytes)?;
        let mut label = enc.to_owned();
        let markdown = matches!(ext, "md" | "markdown" | "mdown");
        let code = !markdown && !matches!(ext, "txt" | "log" | "csv" | "tsv" | "rst");
        let mut original = Text::new(body);
        let mut formatted = None;
        if markdown {
            if original.body.len() <= 128 * 1024 {
                let root =
                    markdown::to_mdast(&original.body, &markdown::ParseOptions::gfm()).ok()?;
                let mut text = Text::default();
                text.markdown(&root, Ink::Plain, 0);
                if !text.body.trim().is_empty() {
                    text.pages = pages(&text.body);
                    formatted = Some(text);
                }
            } else {
                label.push_str(xfm_core::tr(" | 大文档仅显示源码"));
            }
        } else if code {
            original.highlight(ext);
        }
        Some(Self(Arc::new(Content {
            book: None,
            original,
            formatted,
            label,
            code,
            markdown,
        })))
    }

    /// 行号总是对应原文, 排版视图中的空行和标记可能已被折叠.
    pub fn locate(
        &self,
        source: bool,
        query: &str,
        line: bool,
        from: usize,
        backwards: bool,
    ) -> Result<Range<usize>, &'static str> {
        let body = &self.text(source || line).body;
        if line {
            let n = query
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("请输入有效行号")?;
            if !source
                && let Some(book) = self.book()
                && !book.slides.is_empty()
            {
                let at = book
                    .slides
                    .iter()
                    .find(|(number, _)| *number == n)
                    .map(|(_, at)| *at)
                    .filter(|at| *at < body.len())
                    .ok_or("页码超出范围")?;
                return Ok(at..at + body[at..].find('\n').unwrap_or(body.len() - at));
            }
            let at = std::iter::once(0)
                .chain(body.match_indices('\n').map(|(i, _)| i + 1))
                .nth(n - 1)
                .ok_or("行号超出范围")?;
            return Ok(at..at + body[at..].find('\n').unwrap_or(body.len() - at));
        }
        let re = search::literal(query)?;
        let from = body.floor_char_boundary(from.min(body.len()));
        if backwards {
            re.find_iter(&body[..from])
                .last()
                .or_else(|| re.find_iter(body).last())
        } else {
            re.find_at(body, from).or_else(|| re.find(body))
        }
        .map(|m| m.range())
        .ok_or("未找到匹配内容")
    }
    pub fn label(&self) -> &str {
        &self.0.label
    }
    pub fn has_formatted(&self) -> bool {
        self.0.formatted.is_some()
    }
    pub fn is_source(&self, source: bool) -> bool {
        self.0.code || (self.0.markdown && (source || !self.has_formatted()))
    }
    pub fn text(&self, source: bool) -> &Text {
        if !source && let Some(formatted) = &self.0.formatted {
            formatted
        } else {
            &self.0.original
        }
    }
    // 按完整载荷计费, 即使阅读器同时持有同一个 Arc 也不折扣
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + size_of::<Content>()
            + 2 * size_of::<usize>()
            + self.book().map_or(0, |b| {
                b.pictures.iter().map(Vec::capacity).sum::<usize>()
                    + b.layouts.capacity() * size_of::<(usize, Slide)>()
                    + b.cell_styles.capacity() * size_of::<(usize, f32, Option<u32>)>()
                    + b.figure_sizes.capacity() * size_of::<(usize, [f32; 2])>()
                    + b.layouts
                        .iter()
                        .map(|(_, s)| {
                            s.shapes.capacity() * size_of::<Shape>()
                                + s.shapes.iter().map(Shape::retained_bytes).sum::<usize>()
                        })
                        .sum::<usize>()
                    + b.runs.capacity() * size_of::<(Range<usize>, WordStyle)>()
                    + b.paragraphs.capacity() * size_of::<(usize, WordStyle)>()
                    + 16 * (b.slides.capacity()
                        + b.cells.capacity()
                        + b.headings.capacity()
                        + b.breaks.capacity()
                        + b.figures.capacity())
            })
            + self.0.label.capacity()
            + self.0.original.retained_bytes()
            + self.0.formatted.as_ref().map_or(0, Text::retained_bytes)
    }
}

pub struct Page {
    pub range: Range<usize>,
    pub first_line: usize,
}

fn pages(body: &str) -> Vec<Page> {
    let mut first_line = 1;
    let mut pages = Vec::with_capacity(body.len().div_ceil(12288).max(1));
    let mut begin = 0;
    while begin < body.len() {
        let mut end = body.floor_char_boundary((begin + 12288).min(body.len()));
        if end < body.len()
            && let Some(i) = body[begin..end].rfind('\n')
            && i > 4096
        {
            end = begin + i + 1;
        }
        pages.push(Page {
            range: begin..end,
            first_line,
        });
        if end < body.len() {
            first_line += body.as_bytes()[begin..end]
                .iter()
                .filter(|&&b| b == b'\n')
                .count();
        }
        begin = end;
    }
    if pages.is_empty() {
        pages.push(Page {
            range: 0..0,
            first_line: 1,
        });
    }
    pages
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chinese_and_binary() {
        assert_eq!(decode(vec![0xd6, 0xd0, 0xce, 0xc4]).unwrap().0, "中文");
        assert_eq!(decode(vec![255, 254, 45, 78, 135, 101]).unwrap().0, "中文");
        assert!(decode(b"\0\0\0\0".to_vec()).is_none());
        assert_eq!(decode(b"\xef\xbb\xbfA\r\nB".to_vec()).unwrap().0, "A\nB");
    }
    #[test]
    fn markdown_structured_rows_preserve_selection_offsets_and_source() {
        let md = "- [ ] open\n- [x] done\n\n| key | value |\n| :--- | ---: |\n| a\\|b | **中文** |\n| blank | |";
        let doc = Document::parse("md", md.as_bytes()).unwrap();
        let text = doc.text(false);
        assert_eq!(doc.text(true).body, md);
        assert!(doc.text(true).rows.is_empty());
        assert_eq!(text.rows.len(), 5);
        assert!(matches!(text.rows[0].kind, RowKind::Task(false)));
        assert!(matches!(text.rows[1].kind, RowKind::Task(true)));
        assert!(matches!(
            text.rows[2].kind,
            RowKind::Table { header: true, .. }
        ));
        let RowKind::Table { align, cells, .. } = &text.rows[3].kind else {
            panic!()
        };
        assert_eq!(align[1], AlignKind::Right);
        assert_eq!(&text.body[cells[0].clone()], "a|b");
        assert_eq!(&text.body[cells[1].clone()], "中文");
        assert_eq!(
            doc.locate(false, "中文", false, 0, false).unwrap(),
            cells[1]
        );
        let RowKind::Table { cells, .. } = &text.rows[4].kind else {
            panic!()
        };
        assert!(cells[1].is_empty());
    }
    #[test]
    fn markdown_find_and_jump() {
        let d = Document::parse("md", "# 标题\n\n- abc\n- ABC".as_bytes()).unwrap();
        for source in [false, true] {
            let a = d.locate(source, "abc", false, 0, false).unwrap();
            let b = d.locate(source, "abc", false, a.end, false).unwrap();
            assert!(b.start > a.start);
            assert_eq!(d.locate(source, "abc", false, a.start, true).unwrap(), b);
            let line = d.locate(source, "3", true, 0, false).unwrap();
            assert_eq!(&d.text(true).body[line], "- abc");
            assert!(d.locate(source, "0", true, 0, false).is_err());
        }
    }
    #[test]
    fn markdown_does_not_embed_or_visit_targets() {
        let md =
            "# 示例\n\n**正文** [链接](https://invalid.example/)\n\n![图片](file:///never.png)";
        let doc = Document::parse("md", md.as_bytes()).unwrap();
        assert!(doc.has_formatted());
        let body = &doc.text(false).body;
        assert!(
            body.contains("正文")
                && body.contains("链接")
                && !body.contains("https:")
                && !body.contains("file:")
        );
        assert_eq!(doc.text(true).body, md);
    }
    #[test]
    fn page_numbers_count_only_logical_lines() {
        let text = format!("\n\n{}\n{}", "长".repeat(10000), "a\n".repeat(10000));
        let chunks = pages(&text);
        assert_eq!(chunks[1].first_line, 3);
        for part in chunks {
            assert_eq!(
                part.first_line,
                text[..part.range.start].matches('\n').count() + 1
            );
        }
        assert_eq!(pages("")[0].first_line, 1);
    }

    #[test]
    fn utf8_reuses_source_allocation_and_document_clones_share_pages() {
        let mut bytes = Vec::with_capacity(32 * 1024);
        bytes.extend_from_slice("let n = 123; // 中文\n".repeat(600).as_bytes());
        let ptr = bytes.as_ptr();
        let cap = bytes.capacity();
        let doc = Document::parse_owned("rs", bytes).unwrap();
        let text = doc.text(true);
        assert_eq!(text.body.as_ptr(), ptr);
        assert!(
            doc.retained_bytes()
                >= cap
                    + text.pages.capacity() * size_of::<Page>()
                    + text.runs.capacity() * size_of::<Run>()
                    + doc.0.label.capacity()
        );
        let other = doc.clone();
        assert!(std::ptr::eq(doc.text(true), other.text(true)));
        assert!(matches!(text.runs[0].ink, Ink::Keyword));
        assert_eq!(&text.body[text.runs[0].range()], "let");
        assert!(matches!(text.runs[1].ink, Ink::Value));
        assert!(matches!(text.runs[2].ink, Ink::Comment));
    }

    #[test]
    fn newline_and_control_rules_match_unicode_text() {
        let s = "α\r\r\nx\r\ny\r\n\nz\r\t\x0c";
        assert_eq!(
            decode(s.as_bytes().to_vec()).unwrap().0,
            s.replace("\r\n", "\n").replace('\r', "\n")
        );
        for codepoint in 0u8..=255 {
            let ch = char::from(codepoint);
            let valid = !ch.is_control() || matches!(ch, '\t' | '\n' | '\r' | '\x0c');
            assert_eq!(
                decode(ch.to_string().into_bytes()).is_some(),
                valid,
                "{codepoint}"
            );
        }
        assert!(decode(b"\xef\xbb\xbf\xff".to_vec()).is_none());
        assert_eq!(decode(b"A\0B\0C\0".to_vec()).unwrap().0, "ABC");
        assert_eq!(decode(b"\0A\0B\0C".to_vec()).unwrap().0, "ABC");
        assert_eq!(decode(vec![0xe9]).unwrap().0, "é");
    }

    #[test]
    fn split_does_not_break_unicode() {
        let s = "测试🪴".repeat(5000);
        let parts = pages(&s);
        assert_eq!(
            parts
                .into_iter()
                .map(|page| &s[page.range])
                .collect::<String>(),
            s
        );
        assert!(
            !Document::parse("rs", b"fn main() {}")
                .unwrap()
                .text(true)
                .runs
                .is_empty()
        );
    }
}
