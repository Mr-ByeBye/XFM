//! XLSX 工作簿保留已验证的内存包和小型共享表. 切换工作表时按关系表单独解压
use super::{
    Office, Preview, ZipFileReader, child, enabled, limited_xml, number::Styles, open_package,
    part, reader, xml,
};
use crate::table::{Pos, Sheet, TextSpan, address};
use appearance::{Appearance, Palette};
use roxmltree::Node;
use std::{borrow::Cow, collections::HashSet, sync::Arc};

mod appearance;
mod arithmetic;
mod conditional;
mod grid;

const MAX_SHEETS: usize = 512;
const MAX_SHEET_BYTES: usize = 12 * 1024 * 1024;

pub struct Xlsx {
    zip: ZipFileReader,
    book: Book,
}

impl Xlsx {
    pub fn open(bytes: Vec<u8>, cancel: impl Fn() -> bool) -> Option<Self> {
        if bytes.len() > 32 * 1024 * 1024 || cancel() {
            return None;
        }
        let zip = reader(bytes)?;
        let (mut pkg, main) = open_package(&zip, "xlsx", &cancel)?;
        let book = Book::open(&mut pkg, main.as_deref())?;
        Some(Self { zip, book })
    }

    pub fn names(&self) -> &[String] {
        &self.book.names
    }

    pub fn default_font(&self) -> Option<(&str, f32)> {
        let style = Appearance::get(self.book.appearance.first(), "n");
        let name = self
            .book
            .families
            .get(usize::from(style.font.checked_sub(1)?))?;
        (style.half_points > 0).then_some((name, style.half_points as f32 * 2. / 3.))
    }

    // 解析失败与空工作表区分. 损坏或超限的工作表不会阻断同一工作簿中其他表的加载
    pub fn load(&self, index: usize, cancel: impl Fn() -> bool) -> Option<Sheet> {
        self.load_with_digit_width(index, 7., cancel)
    }

    pub fn load_with_digit_width(
        &self,
        index: usize,
        digit_width: f32,
        cancel: impl Fn() -> bool,
    ) -> Option<Sheet> {
        let entry = self.book.entries.get(index).copied().flatten()?;
        let body = part(&self.zip, entry, MAX_SHEET_BYTES, &cancel)?;
        if cancel() {
            return None;
        }
        let doc = limited_xml(&body, 480_000)?;
        grid::parse(doc.root_element(), &self.book, digit_width, &cancel)
    }
}

#[derive(Default)]
struct Book {
    names: Vec<String>,
    entries: Vec<Option<usize>>,
    strings: Vec<RichText>,
    palette: Palette,
    families: Vec<String>,
    styles: Styles,
    appearance: Vec<Appearance>,
    differential: Vec<conditional::Colors>,
    date1904: bool,
    partial: bool,
    legacy: bool,
}

struct RichText {
    text: String,
    spans: Option<Arc<[TextSpan]>>,
}

fn rich_text(item: Node<'_, '_>, colors: &Palette, families: &mut Vec<String>) -> RichText {
    let mut text = String::new();
    let mut spans = Vec::new();
    for node in item.children().filter(Node::is_element) {
        // 排除 rPh 注音等元数据.普通共享字符串无需分配样式数组.
        let (part, props) = match node.tag_name().name() {
            "t" => (node.text(), None),
            "r" => (child(node, "t").and_then(|n| n.text()), child(node, "rPr")),
            _ => continue,
        };
        let Some(part) = part.filter(|t| !t.is_empty()) else {
            continue;
        };
        let start = text.len();
        if part.contains('\r') {
            text.push_str(&part.replace("\r\n", "\n").replace('\r', "\n"));
        } else {
            text.push_str(part);
        }
        if (props.is_some() || !spans.is_empty()) && spans.len() < 256 {
            if spans.is_empty() && start > 0 {
                spans.push(TextSpan {
                    end: start,
                    style: None,
                });
            }
            spans.push(TextSpan {
                end: text.len(),
                style: props.map(|p| appearance::font_style(p, colors, families)),
            });
        }
    }
    if spans.last().is_some_and(|s| s.end < text.len()) {
        spans.push(TextSpan {
            end: text.len(),
            style: None,
        });
    }
    RichText {
        text,
        spans: (!spans.is_empty()).then(|| spans.into()),
    }
}

impl Book {
    fn open(pkg: &mut Office<'_>, main: Option<&str>) -> Option<Self> {
        let mut book = Book::default();
        if let Some(main) = main {
            let body = pkg.read(main)?;
            let doc = xml(&body)?;
            let root = doc.root_element();
            let sheets = child(root, "sheets")?;
            let rels = pkg.relationships(main)?;
            book.date1904 =
                enabled(child(root, "workbookPr").and_then(|n| n.attribute("date1904")));
            let mut seen = HashSet::new();
            for node in sheets.children().filter(|n| n.tag_name().name() == "sheet") {
                pkg.check()?;
                if node
                    .attribute("state")
                    .is_some_and(|state| state != "visible")
                {
                    continue;
                }
                if book.names.len() >= MAX_SHEETS {
                    book.partial = true;
                    break;
                }
                if let Some(path) = rels.resolve(node, "worksheet").filter(|&p| seen.insert(p))
                    && let Some(name) = node
                        .attribute("name")
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                {
                    book.names.push(name.to_owned());
                    book.entries.push(pkg.index.get(path).copied());
                } else {
                    book.partial = true;
                }
            }
            if book.names.is_empty() {
                return None;
            }
            book.load(
                pkg,
                rels.unique("sharedStrings"),
                rels.unique("styles"),
                rels.unique("theme"),
            );
        } else {
            book.legacy = true;
            let parts = pkg.legacy("xl/worksheets/sheet");
            if parts.is_empty() {
                return None;
            }
            book.partial = parts.len() > MAX_SHEETS;
            for (name, path) in parts.into_iter().take(MAX_SHEETS) {
                book.names.push(name);
                book.entries.push(pkg.index.get(path.as_str()).copied());
            }
            let strings = "xl/sharedStrings.xml";
            let styles = "xl/styles.xml";
            book.load(
                pkg,
                pkg.index.contains_key(strings).then_some(strings),
                pkg.index.contains_key(styles).then_some(styles),
                None,
            );
        }
        pkg.check()?;
        Some(book)
    }

    fn load(
        &mut self,
        pkg: &mut Office<'_>,
        strings: Option<&str>,
        styles: Option<&str>,
        theme: Option<&str>,
    ) {
        if let Some(path) = styles {
            if let Some(body) = pkg.read(path)
                && let Some(doc) = xml(&body)
                && doc.root_element().tag_name().name() == "styleSheet"
            {
                let palette = theme.and_then(|path| Palette::parse(&pkg.read(path)?));
                self.partial |= theme.is_some() && palette.is_none();
                self.palette = palette.unwrap_or_default();
                self.styles = Styles::from_root(doc.root_element());
                self.appearance =
                    Appearance::parse(doc.root_element(), &mut self.palette, &mut self.families);
                self.differential = conditional::styles(doc.root_element(), &self.palette);
            } else {
                self.partial = true;
            }
        }
        if let Some(path) = strings {
            if let Some(body) = pkg.read(path)
                && let Some(doc) = limited_xml(&body, 240_000)
                && doc.root_element().tag_name().name() == "sst"
            {
                self.strings = doc
                    .root_element()
                    .children()
                    .filter(|n| n.tag_name().name() == "si")
                    .map(|item| rich_text(item, &self.palette, &mut self.families))
                    .collect();
            } else {
                self.partial = true;
            }
        }
    }

    fn cell<'a>(
        &'a self,
        cell: Node<'a, '_>,
        style: usize,
        sheet: &mut Sheet,
        pos: Pos,
    ) -> Option<Cow<'a, str>> {
        let kind = cell.attribute("t").unwrap_or("n");
        if kind == "inlineStr" {
            let rich = rich_text(child(cell, "is")?, &self.palette, &mut sheet.families);
            if let Some(spans) = rich.spans {
                sheet.spans.insert(pos, spans);
            }
            return Some(rich.text.into());
        }
        let cached = child(cell, "v");
        let value = cached.and_then(|n| n.text()).unwrap_or("");
        if value.is_empty() {
            // 显式的空字符串也是合法的缓存结果. 数值公式带空 <v/> 则通常尚未计算
            if kind == "str" && cached.is_some() {
                return Some("".into());
            }
            return child(cell, "f").map(|_| xfm_core::tr("[公式无缓存值]").into());
        }
        // 有缓存时以工作簿保存的结果为准
        match kind {
            "s" => {
                let s = value
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.strings.get(i));
                sheet.partial |= s.is_none();
                let s = s?;
                if let Some(spans) = &s.spans {
                    sheet.spans.insert(pos, spans.clone());
                }
                Some(s.text.as_str().into())
            }
            "b" => match value.trim() {
                "1" | "true" => Some("TRUE".into()),
                "0" | "false" => Some("FALSE".into()),
                _ => Some(value.into()),
            },
            "n" => Some(
                self.styles
                    .format(style, value, self.date1904)
                    .map_or_else(|| value.into(), Into::into),
            ),
            _ => Some(value.into()),
        }
    }
}

// 兼容只读文本入口. 文本与表格只保留一套坐标,隐藏项和公式处理规则
pub(super) fn workbook(pkg: &mut Office<'_>, main: Option<&str>, out: &mut Preview) -> Option<()> {
    let book = Book::open(pkg, main)?;
    for (name, &entry) in book.names.iter().zip(&book.entries) {
        pkg.check()?;
        if out.full() {
            break;
        }
        let Some(body) = entry.and_then(|i| pkg.read_at(i)) else {
            out.partial = true;
            continue;
        };
        let Some(sheet) =
            xml(&body).and_then(|doc| grid::parse(doc.root_element(), &book, 7., pkg.cancelled))
        else {
            out.partial = true;
            continue;
        };
        out.partial |= sheet.partial;
        out.push(&xfm_core::i18n::render(
            "[工作表 {n}]\n",
            std::slice::from_ref(name),
        ));
        let mut last = 0;
        for (&pos, cell) in &sheet.cells {
            if out.full() {
                break;
            }
            if cell.text.is_empty() {
                continue;
            }
            let (row, _) = pos;
            if row == last {
                out.push("    ");
            } else {
                if last > 0 {
                    out.push("\n");
                }
                if row > last + 1 {
                    out.push(&"\n".repeat((row - last - 1).min(3)));
                }
            }
            out.push(&address(pos));
            if let Ok(i) = sheet.merges.binary_search_by_key(&pos, |&(a, _)| a) {
                out.push(":");
                out.push(&address(sheet.merges[i].1));
            }
            out.push(": ");
            out.push(&cell.text);
            last = row;
        }
        if last > 0 {
            out.push("\n");
        }
        out.push("\n");
    }
    Some(())
}
