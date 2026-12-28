mod layout;
mod styles;
use super::{Office, Preview, child, enabled, xml};
use roxmltree::Node;
use std::collections::HashSet;
pub(super) use styles::WordStyles;

fn hidden(node: Node<'_, '_>) -> bool {
    match node.tag_name().name() {
        "del" | "moveFrom" | "instrText" | "delText" | "object" | "oleObj" | "extLst" | "pPr"
        | "rPr" | "tblPr" | "tcPr" | "altChunk" | "sdtPr" => true,
        "r" => child(node, "rPr").is_some_and(|props| {
            props.children().any(|n| {
                matches!(n.tag_name().name(), "vanish" | "webHidden")
                    && n.attributes()
                        .find(|a| a.name() == "val")
                        .is_none_or(|v| enabled(Some(v.value())))
            })
        }),
        "tr" => child(node, "trPr").is_some_and(|props| child(props, "del").is_some()),
        "tc" => child(node, "tcPr").is_some_and(|props| child(props, "cellDel").is_some()),
        "sp" | "grpSp" | "pic" | "graphicFrame" | "cxnSp" => node
            .children()
            .filter(|n| n.tag_name().name().starts_with("nv"))
            .filter_map(|n| child(n, "cNvPr"))
            .any(|n| enabled(n.attribute("hidden"))),
        _ => false,
    }
}

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value())
}
fn heading(name: &str) -> Option<u8> {
    let n = name.to_ascii_lowercase();
    if matches!(n.as_str(), "title" | "标题") {
        return Some(1);
    }
    n.strip_prefix("heading")
        .or_else(|| n.strip_prefix("标题"))?
        .trim()
        .parse()
        .ok()
        .filter(|i| (1..=9).contains(i))
}
fn images(
    pkg: &mut Office<'_>,
    rels: Option<&super::Relations>,
    root: Node<'_, '_>,
    out: &mut Preview,
) {
    out.pictures.clear();
    let Some(rels) = rels else {
        return;
    };
    for node in root.descendants().filter(|n| n.tag_name().name() == "blip") {
        if pkg.check().is_none() {
            out.partial = true;
            break;
        }
        let Some(id) = attr(node, "embed") else {
            continue;
        };
        if out.pictures.contains_key(id) || node.ancestors().any(hidden) {
            continue;
        }
        let Some((kind, name)) = rels.0.get(id) else {
            continue;
        };
        if kind != "image" || !name.contains("/media/") {
            continue;
        }
        let Some(&i) = pkg.index.get(name.as_str()) else {
            continue;
        };
        if let Some(existing) = out.media.get(&i) {
            if let Some(index) = existing {
                out.pictures.insert(id.to_owned(), *index);
            }
            continue;
        }
        if out.media.len() >= 128 || out.book.pictures.len() >= 64 {
            out.partial = true;
            continue;
        }
        out.media.insert(i, None);
        let limit = (16 * 1024 * 1024usize)
            .saturating_sub(out.media_bytes)
            .min(super::PART_LIMIT);
        let Some((_, size)) = pkg.zip.info(i) else {
            continue;
        };
        if size > limit as u64 {
            out.partial = true;
            continue;
        }
        out.media_bytes += size as usize;
        let Some(data) = pkg.zip.bytes(i, limit, pkg.cancelled) else {
            out.partial = true;
            continue;
        };
        let Ok(fmt @ (image::ImageFormat::Png | image::ImageFormat::Jpeg)) =
            image::guess_format(&data)
        else {
            continue;
        };
        let Ok((w, h)) =
            image::ImageReader::with_format(std::io::Cursor::new(&data), fmt).into_dimensions()
        else {
            continue;
        };
        if w.saturating_mul(h) > 16_000_000 || w.max(h) > 16384 {
            out.partial = true;
            continue;
        }
        out.pictures.insert(id.to_owned(), out.book.pictures.len());
        out.media.insert(i, Some(out.book.pictures.len()));
        out.book.pictures.push(data);
    }
}
// 一次遍历正文. 不反复聚合后代节点, 否则嵌套文本框和兼容分支会被重复输出
fn paragraphs(
    node: Node<'_, '_>,
    depth: usize,
    in_para: bool,
    out: &mut Preview,
    run: Option<&crate::document::WordStyle>,
    cancel: &dyn Fn() -> bool,
) {
    if depth > 96 {
        out.partial = true;
        return;
    }
    if out.full() || hidden(node) {
        return;
    }
    let name = node.tag_name().name();
    match name {
        // 路径点, 预设形状和样式定义不含正文, 不在生成查找文本时重复遍历
        "custGeom" | "prstGeom" | "lstStyle" | "style" | "xfrm" | "gradFill" | "solidFill"
        | "effectLst" => return,
        "blip" => {
            if let Some(&index) = attr(node, "embed").and_then(|id| out.pictures.get(id)) {
                if out.word.is_some()
                    && let Some(parent) = node
                        .ancestors()
                        .take(12)
                        .find(|p| matches!(p.tag_name().name(), "anchor" | "inline"))
                    && let Some(ext) = child(parent, "extent")
                    && let (Some(w), Some(h)) = (
                        attr(ext, "cx").and_then(|n| n.parse::<u32>().ok()),
                        attr(ext, "cy").and_then(|n| n.parse::<u32>().ok()),
                    )
                    && w > 0
                    && h > 0
                {
                    out.book
                        .figure_sizes
                        .push((out.body.len(), [w as f32 / 9525., h as f32 / 9525.]));
                }
                out.book.figures.push((out.body.len(), index));
                out.push("\u{fffc}");
            }
            return;
        }
        "tc" => {
            out.book.cells.push(out.body.len());
            if let Some(props) = child(node, "tcPr") {
                let width = child(props, "tcW")
                    .filter(|n| matches!(attr(*n, "type"), None | Some("dxa" | "pct")))
                    .and_then(|n| attr(n, "w")?.parse::<u32>().ok())
                    .unwrap_or_default()
                    .min(100000) as f32;
                let fill = child(props, "shd")
                    .and_then(|n| attr(n, "fill"))
                    .filter(|s| s.len() == 6)
                    .and_then(|s| u32::from_str_radix(s, 16).ok());
                out.book.cell_styles.push((out.body.len(), width, fill));
            }
        }
        "p" if !in_para => {
            if let Some(styles) = &out.word {
                let format = styles.paragraph(child(node, "pPr"));
                out.book.paragraphs.push((out.body.len(), format));
            }
            if let Some(props) = child(node, "pPr") {
                if child(props, "pageBreakBefore")
                    .is_some_and(|v| attr(v, "val").is_none_or(|s| enabled(Some(s))))
                {
                    out.book.breaks.push(out.body.len())
                }
                let style = child(props, "pStyle")
                    .and_then(|p| attr(p, "val"))
                    .unwrap_or_default();
                let level = child(props, "outlineLvl")
                    .and_then(|p| attr(p, "val")?.parse::<u8>().ok())
                    .filter(|&n| n < 9)
                    .map(|n| n + 1)
                    .or_else(|| out.styles.get(style).copied())
                    .or_else(|| heading(style));
                if let Some(n) = level {
                    out.book.headings.push((out.body.len(), n))
                }
                if child(props, "numPr").is_some()
                    || child(props, "buChar").is_some()
                    || style.starts_with("ListBullet")
                {
                    out.push("• ")
                }
            }
        }
        "lastRenderedPageBreak" if out.word.is_some() => {
            // Word 常在硬分页后的下一段首部同时保留上次排版标记
            if out
                .book
                .breaks
                .last()
                .is_none_or(|&i| out.body.get(i..).is_some_and(|s| !s.trim().is_empty()))
            {
                out.book.breaks.push(out.body.len());
            }
        }
        "br" if attr(node, "type") == Some("page") => {
            out.push("\n");
            out.book.breaks.push(out.body.len())
        }
        "AlternateContent" => {
            if let Some(branch) = child(node, "Choice").or_else(|| child(node, "Fallback")) {
                paragraphs(branch, depth + 1, in_para, out, run, cancel);
            }
            return;
        }
        "p" if in_para && !out.body.ends_with('\n') => out.push("\n"),
        "t" if in_para => {
            let begin = out.body.len();
            for text in node.children().filter(|n| n.is_text()) {
                out.push(text.text().unwrap_or_default());
            }
            if out.body.len() > begin
                && let Some(style) = run.or_else(|| out.book.paragraphs.last().map(|p| &p.1))
            {
                if let Some((prev, last)) = out.book.runs.last_mut()
                    && prev.end == begin
                    && last == style
                {
                    prev.end = out.body.len();
                } else {
                    out.book.runs.push((begin..out.body.len(), style.clone()));
                }
            }
            return;
        }
        "br" | "cr" if in_para => out.push("\n"),
        "tab" | "ptab" if in_para => {
            let stops = out
                .book
                .paragraphs
                .last()
                .is_some_and(|(_, s)| s.tabs.is_some());
            out.push(if stops { "\t" } else { "    " })
        }
        "noBreakHyphen" if in_para => out.push("\u{2011}"),
        _ => (),
    }
    // 每个 run 只查找并合并一次字符属性, 避免每个文本节点重扫全部兄弟节点.
    let style = if name == "r"
        && let Some(styles) = &out.word
        && let Some((_, para)) = out.book.paragraphs.last()
    {
        Some(styles.characters(para, child(node, "rPr")))
    } else {
        None
    };
    let mut has_cell = false;
    for (index, n) in node.children().filter(|n| n.is_element()).enumerate() {
        if index % 256 == 0 && cancel() {
            return;
        }
        if out.full() {
            break;
        }
        // Word 和演示文稿表格保留行列边界. 单元格内的段落仍按原文换行
        if name == "tr" && n.tag_name().name() == "tc" && !hidden(n) {
            if has_cell {
                if out.body.ends_with('\n') {
                    out.body.pop();
                }
                out.push("    ");
            }
            has_cell = true;
        }
        paragraphs(
            n,
            depth + 1,
            in_para || name == "p",
            out,
            style.as_ref().or(run),
            cancel,
        );
    }
    if name == "p" || (has_cell && !out.body.ends_with('\n')) {
        out.push("\n");
    }
    if name == "p"
        && out.word.is_some()
        && let Some(section) = child(node, "pPr").and_then(|p| child(p, "sectPr"))
        && !matches!(
            child(section, "type").and_then(|t| attr(t, "val")),
            Some("continuous" | "nextColumn")
        )
    {
        out.book.breaks.push(out.body.len());
    }
}

fn word_margin(
    pkg: &mut Office<'_>,
    rels: &super::Relations,
    body: Node<'_, '_>,
    kind: &str,
    out: &mut Preview,
) {
    let mut seen = std::collections::HashSet::new();
    let reference = format!("{kind}Reference");
    for node in body.descendants().filter(|n| {
        n.tag_name().name() == reference
            && n.parent().is_some_and(|p| p.tag_name().name() == "sectPr")
    }) {
        if out.full() {
            break;
        }
        let Some(file) = rels.resolve(node, kind).filter(|s| seen.insert(*s)) else {
            continue;
        };
        let Some(text) = pkg.read(file) else {
            out.partial = true;
            continue;
        };
        let Some(doc) = xml(&text) else {
            out.partial = true;
            continue;
        };
        let root = doc.root_element();
        if root.tag_name().name() != if kind == "header" { "hdr" } else { "ftr" } {
            out.partial = true;
            continue;
        }
        let links = pkg.relationships(file);
        images(pkg, links.as_ref(), root, out);
        paragraphs(root, 0, false, out, None, pkg.cancelled);
    }
}
pub(super) fn word(pkg: &mut Office<'_>, path: &str, out: &mut Preview) -> Option<()> {
    let body = pkg.read(path)?;
    let doc = xml(&body)?;
    out.word = Some(WordStyles::default());
    let rels = pkg.relationships(path);
    if let Some(rels) = &rels
        && let Some(styles) = rels.unique("styles").and_then(|s| pkg.read(s))
        && let Some(def) = xml(&styles)
    {
        out.word = Some(WordStyles::read(def.root_element()));
        for style in def
            .root_element()
            .children()
            .filter(|n| n.tag_name().name() == "style")
        {
            if let Some(id) = attr(style, "styleId")
                && let Some(level) = child(style, "name").and_then(|n| heading(attr(n, "val")?))
            {
                out.styles.insert(id.to_owned(), level);
            }
        }
    }
    let root = doc.root_element();
    let body = match root.tag_name().name() {
        "document" => child(root, "body")?,
        "doc" | "body" | "p" => root,
        _ => return None,
    };
    // 只解析正文实际引用的页眉页脚, 多个节复用同一部件时只展示一次
    if let Some(rel) = &rels {
        word_margin(pkg, rel, body, "header", out);
    }
    images(pkg, rels.as_ref(), body, out);
    out.book.paper = child(body, "sectPr").and_then(layout::paper);
    paragraphs(body, 0, false, out, None, pkg.cancelled);
    if let Some(rel) = &rels {
        word_margin(pkg, rel, body, "footer", out);
    }
    Some(())
}

pub(super) fn slides(pkg: &mut Office<'_>, main: Option<&str>, out: &mut Preview) -> Option<()> {
    let mut size = [12192000., 6858000.];
    let mut budget = layout::Budget::default();
    let mut layouts = std::collections::HashMap::new();
    let parts = if let Some(main) = main {
        let body = pkg.read(main)?;
        let doc = xml(&body)?;
        let ids = child(doc.root_element(), "sldIdLst")?;
        if let Some(s) = child(doc.root_element(), "sldSz").and_then(layout::size) {
            size = s;
        }
        let rels = pkg.relationships(main)?;
        let mut seen = HashSet::new();
        let mut parts = Vec::new();
        for (i, node) in ids
            .children()
            .filter(|n| n.tag_name().name() == "sldId")
            .enumerate()
        {
            if let Some(path) = rels.resolve(node, "slide").filter(|&p| seen.insert(p)) {
                parts.push(((i + 1).to_string(), path.to_owned()));
            } else {
                out.partial = true;
            }
        }
        parts
    } else {
        pkg.legacy("ppt/slides/slide")
    };
    for (n, path) in parts {
        pkg.check()?;
        if out.full() {
            break;
        }
        let Some(body) = pkg.read(&path) else {
            out.partial = true;
            continue;
        };
        let Some(doc) = xml(&body) else {
            out.partial = true;
            continue;
        };
        let root = doc.root_element();
        if matches!(root.attribute("show"), Some("false" | "0" | "off")) {
            continue;
        }
        if main.is_some() && root.tag_name().name() != "sld" {
            out.partial = true;
            continue;
        }
        let rels = pkg.relationships(&path);
        let template = rels
            .as_ref()
            .and_then(|r| r.unique("slideLayout"))
            .and_then(|key| {
                if layouts.len() < 128 && !layouts.contains_key(key) {
                    let geometry = layout::Template::load(pkg, key, size, out, &mut budget)
                        .unwrap_or_default();
                    layouts.insert(key.to_owned(), geometry);
                }
                layouts.get(key)
            });
        images(pkg, rels.as_ref(), root, out);
        if let Some(page) = layout::slide(root, size, &out.pictures, &mut budget, template) {
            out.book.layouts.push((out.body.len(), page));
        }
        out.book.breaks.push(out.body.len());
        out.book.headings.push((out.body.len(), 1));
        if let Ok(number) = n.parse() {
            out.book.slides.push((number, out.body.len()));
        }
        out.push(&xfm_core::i18n::render("[幻灯片 {n}]\n", &[n]));
        paragraphs(
            child(root, "cSld").unwrap_or(root),
            0,
            false,
            out,
            None,
            pkg.cancelled,
        );
        out.push("\n");
        // 备注页仅取正文占位符, 跳过幻灯片副本, 日期和自动页码
        if let Some(rels) = rels
            && let Some(notes) = rels.unique("notesSlide")
            && let Some(text) = pkg.read(notes)
            && let Some(doc) = xml(&text)
        {
            let mut first = true;
            for sp in doc
                .descendants()
                .filter(|n| n.tag_name().name() == "sp" && !hidden(*n))
            {
                if child(sp, "nvSpPr")
                    .and_then(|n| child(n, "nvPr"))
                    .and_then(|n| child(n, "ph"))
                    .and_then(|n| attr(n, "type"))
                    != Some("body")
                {
                    continue;
                }
                if let Some(body) = child(sp, "txBody")
                    && body.descendants().any(|n| {
                        n.has_tag_name("t")
                            && n.text().is_some_and(|s| !s.trim().is_empty())
                            && !n.ancestors().any(hidden)
                    })
                {
                    if first {
                        out.book.notes.push(out.body.len()..out.body.len());
                        out.push(xfm_core::tr("[演讲者备注]"));
                        out.push("\n");
                        first = false
                    }
                    paragraphs(body, 0, false, out, None, pkg.cancelled);
                    if let Some(r) = out.book.notes.last_mut() {
                        r.end = out.body.len();
                    }
                }
            }
        }
    }
    Some(())
}
