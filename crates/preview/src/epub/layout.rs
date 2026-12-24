use super::*;
use crate::{
    document::{Book, FigureSize, WordStyle},
    table::Align,
};
use image::{ImageDecoder, codecs::png::PngEncoder};
use roxmltree::Node;
use xfmbook::chapter::{Issue, normalize, parse_markup};

fn image(data: Vec<u8>, svg: bool) -> Option<(Vec<u8>, (u32, u32))> {
    let bitmap = if svg {
        if data.len() > 1024 * 1024 {
            return None;
        }
        let (mut pixels, _) = crate::provider::svg(&data, 1536)?;
        for p in pixels.as_mut().as_chunks_mut::<4>().0 {
            p.swap(0, 2)
        }
        image::DynamicImage::ImageRgba8(pixels)
    } else {
        let format = image::guess_format(&data).ok()?;
        let mut decoder = crate::provider::still_decoder(&data, format).ok()?;
        let (w, h) = decoder.dimensions();
        let pixels = u64::from(w) * u64::from(h);
        if w.max(h) > 16384 || pixels > 16_777_216 || pixels == 0 {
            return None;
        }
        if matches!(format, image::ImageFormat::Jpeg | image::ImageFormat::Png)
            && pixels <= 4_194_304
        {
            drop(decoder);
            return Some((data, (w, h)));
        }
        // 与快速预览共享静态解码器. 先为输出预留空间, 将剩余预算交给解码器
        let mut limits = crate::provider::limits();
        limits.reserve(decoder.total_bytes()).ok()?;
        decoder.set_limits(limits).ok()?;
        let decoded = image::DynamicImage::from_decoder(decoder).ok()?;
        // thumbnail 也会放大小图, 只有超出上限的插图才需要缩放
        if w.max(h) > 1600 {
            decoded.thumbnail(1600, 1600)
        } else {
            decoded
        }
    };
    let mut out = Vec::new();
    bitmap.write_with_encoder(PngEncoder::new(&mut out)).ok()?;
    Some((out, (bitmap.width(), bitmap.height())))
}
#[derive(Default, Clone, Copy)]
struct ImageStyle {
    width: Option<f32>,
    height: Option<f32>,
    fraction: Option<f32>,
    superscript: bool,
    block: bool,
    glyph: bool,
    em: f32,
}
impl ImageStyle {
    fn property(&mut self, name: &str, value: &str) {
        let v = value.trim().trim_end_matches("!important").trim();
        let number = |n: &str| n.parse::<f32>().ok().filter(|x| x.is_finite() && *x > 0.);
        let length = if let Some(n) = v.strip_suffix("em") {
            number(n).map(|x| x * self.em)
        } else {
            number(v.trim_end_matches("px"))
        }
        .map(|x| x.clamp(1., 32768.));
        match name.trim() {
            "width" => {
                self.width = length;
                self.fraction = v
                    .strip_suffix('%')
                    .and_then(number)
                    .map(|v| (v / 100.).min(1.))
            }
            "height" => self.height = length,
            "vertical-align" => self.superscript = v == "super",
            "display" => self.block = v == "block",
            _ => {}
        }
    }
    fn rules(&mut self, css: &str) {
        for rule in css.split(';') {
            if let Some((k, v)) = rule.split_once(':') {
                self.property(k, v)
            }
        }
    }
    fn resolve(self, (w, h): (u32, u32)) -> FigureSize {
        let ratio = w as f32 / h as f32;
        let width = self
            .width
            .or_else(|| self.height.map(|v| v * ratio))
            .unwrap_or(if self.superscript { self.em } else { w as f32 });
        let height = self.height.unwrap_or(width / ratio);
        let inline = !self.block
            && self.fraction.is_none()
            && (width.max(height) <= 48.
                || (self.glyph && height <= self.em * 1.5 && width <= self.em * 8.));
        FigureSize {
            width,
            height,
            inline,
            superscript: self.superscript,
            fraction: self.fraction,
        }
    }
}
// 仅处理明确标注为行内的小幅白底灰度字图, 保留普通插图和有色注标
fn glyph_masks(bytes: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let decoder = crate::provider::still_decoder(bytes, image::guess_format(bytes).ok()?).ok()?;
    let (w, h) = decoder.dimensions();
    if w > 256 || h > 128 {
        return None;
    }
    let mut pixels = image::DynamicImage::from_decoder(decoder)
        .ok()?
        .into_rgba8();
    let mut ink = 0;
    let mut paper = 0;
    let mut chroma = 0usize;
    for p in pixels.pixels_mut() {
        let [r, g, b, a] = p.0;
        chroma += usize::from(r.max(g).max(b) - r.min(g).min(b));
        if a != 255 {
            return None;
        }
        ink += usize::from(g < 96);
        paper += usize::from(g > 240);
        p.0 = [28, 28, 28, 255 - g];
    }
    // JPEG 色差和笔画密度会变化, 平均通道差不超过 4 且至少四分之一为白底
    if chroma > pixels.len() || ink == 0 || paper < pixels.len() / 16 {
        return None;
    }
    let encode = |img: &image::RgbaImage| {
        let mut out = Vec::new();
        img.write_with_encoder(PngEncoder::new(&mut out)).ok()?;
        Some(out)
    };
    let light = encode(&pixels)?;
    for p in pixels.pixels_mut() {
        p.0[..3].fill(232);
    }
    Some((light, encode(&pixels)?))
}

fn stylesheet(data: &[u8]) -> String {
    let text = std::str::from_utf8(data)
        .map(std::borrow::Cow::Borrowed)
        .unwrap_or_else(|_| encoding_rs::GB18030.decode(data).0);
    let mut rest = text.trim_start_matches('\u{feff}');
    let mut result = String::with_capacity(rest.len());
    while let Some((before, comment)) = rest.split_once("/*") {
        result.push_str(before);
        let Some((_, after)) = comment.split_once("*/") else {
            return result;
        };
        rest = after;
    }
    result.push_str(rest);
    result
}

fn css(style: &mut WordStyle, rules: &str) -> bool {
    for rule in rules.split(';') {
        let Some((key, v)) = rule.split_once(':') else {
            continue;
        };
        let v = v.trim().trim_end_matches("!important").trim();
        let em = style.size.unwrap_or(14.);
        let num = || {
            let (number, unit) = if let Some(n) = v.strip_suffix("rem") {
                (n, 14.)
            } else if let Some(n) = v.strip_suffix("em") {
                (n, em)
            } else {
                (v.trim_end_matches("px"), 1.)
            };
            number
                .parse::<f32>()
                .ok()
                .filter(|x| x.is_finite())
                .map(|x| x * unit)
        };
        match key.trim() {
            "display" if v == "none" => return false,
            "font-family" => {
                if let Some(font) = v.split(',').find_map(|s| {
                    match s
                        .trim()
                        .trim_matches(['\'', '"'])
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "simsun" | "宋体" | "serif" => Some("SimSun"),
                        "kaiti" | "楷体" | "楷体_gb2312" => Some("KaiTi"),
                        "fangsong" | "仿宋" | "仿宋_gb2312" => Some("FangSong"),
                        "simhei" | "黑体" => Some("SimHei"),
                        "microsoft yahei" | "微软雅黑" | "sans-serif" => {
                            Some("Microsoft YaHei")
                        }
                        "monospace" | "consolas" => Some("Consolas"),
                        _ => None,
                    }
                }) {
                    style.font = Some(font.into());
                }
            }
            "margin-top" => style.before = num().map(|v| v.clamp(0., 40.)),
            "font-weight" => style.bold = Some(matches!(v, "bold" | "700" | "800" | "900")),
            "font-style" => style.italic = Some(v == "italic"),
            "text-decoration" => style.underline = Some(v.contains("underline")),
            "text-align" => {
                style.align = Some(match v {
                    "right" => Align::Right,
                    "center" => Align::Center,
                    _ => Align::Left,
                })
            }
            "font-size" => style.size = num().map(|v| v.clamp(9., 36.)),
            "text-indent" => style.first = num().map(|v| v.clamp(-40., 80.)),
            "margin-left" => style.left = num().map(|v| v.clamp(0., 80.)),
            "margin-bottom" => style.after = num().map(|v| v.clamp(0., 40.)),
            "line-height" => {
                style.line = num().map(|v| {
                    if v < 4. {
                        -v.clamp(1., 3.) / 1.25
                    } else {
                        v.min(60.)
                    }
                })
            }
            "color" if v.len() == 7 && v.starts_with('#') => {
                style.color = u32::from_str_radix(&v[1..], 16).ok()
            }
            _ => {}
        }
    }
    true
}
#[derive(Default)]
struct Page {
    body: String,
    book: Book,
    anchors: HashMap<String, usize>,
    links: Vec<(std::ops::Range<usize>, Target)>,
    images: HashMap<usize, (usize, (u32, u32))>,
    attempts: usize,
    bytes: usize,
    pixels: u64,
    warning: bool,
    lists: Vec<Option<usize>>,
    rules: HashMap<String, String>,
}
struct Context<'a> {
    source: &'a EpubSource,
    base: String,
    images: bool,
    markup: &'a str,
}
impl Page {
    fn newline(&mut self) {
        if !self.body.is_empty() && !self.body.ends_with('\n') {
            self.body.push('\n')
        }
    }
    fn text(&mut self, value: &str, style: &WordStyle, pre: bool) {
        let start = self.body.len();
        if pre {
            self.body.push_str(value)
        } else {
            // 行内字图和中文标点间的源码换行不应显示为空格
            let cjk = |c: char| {
                matches!(c,
                    '\u{3000}'..='\u{303f}' | '\u{3400}'..='\u{9fff}' | '\u{ff01}'..='\u{ff65}'
                )
            };
            let value = if self.body.ends_with('\u{fffc}')
                && value.starts_with(['\r', '\n'])
                && value.trim_start().starts_with(cjk)
            {
                value.trim_start()
            } else {
                value
            };
            for c in value.chars() {
                if matches!(c, ' ' | '\t' | '\n' | '\r') {
                    if !self.body.is_empty() && !self.body.ends_with([' ', '\n', '\t']) {
                        self.body.push(' ')
                    }
                } else {
                    self.body.push(c)
                }
            }
        }
        if self.body.len() > start {
            self.book.runs.push((start..self.body.len(), style.clone()))
        }
    }
    fn picture(
        &mut self,
        ctx: &Context<'_>,
        id: Option<usize>,
        inline: Option<&str>,
        style: ImageStyle,
    ) {
        let at = self.body.len();
        self.body.push('\u{fffc}');
        if !ctx.images {
            return;
        }
        self.book
            .runs
            .push((at..self.body.len(), WordStyle::default()));
        if let Some(&(i, dims)) = id.and_then(|i| self.images.get(&i)) {
            self.book.figures.push((at, i));
            self.book.figure_sizes.push((at, style.resolve(dims)));
            return;
        }
        self.attempts += 1;
        if self.attempts > 48 || self.bytes >= 16 << 20 || self.pixels >= 16_777_216 {
            self.warning = true;
            return;
        }
        let pic = if let Some(svg) = inline {
            image(svg.as_bytes().to_vec(), true)
        } else {
            id.and_then(|n| ctx.source.epub.manifest().get(n))
                .and_then(|e| image(e.read_bytes().ok()?, e.media_type() == "image/svg+xml"))
        };
        if let Some((mut bytes, dims)) = pic {
            let pixels = u64::from(dims.0) * u64::from(dims.1);
            if self.bytes + bytes.len() > 16 << 20 || self.pixels + pixels > 16_777_216 {
                self.warning = true;
                return;
            }
            let i = self.book.pictures.len();
            if style.glyph
                && style.resolve(dims).inline
                && dims.0 <= 256
                && dims.1 <= 128
                && let Some((light, dark)) = glyph_masks(&bytes)
                && self.bytes + light.len() + dark.len() <= 16 << 20
                && self.pixels + pixels * 2 <= 16_777_216
            {
                self.bytes += dark.len();
                self.pixels += pixels;
                self.book.dark_glyphs.push((i + 1, i));
                self.book.pictures.push(dark);
                bytes = light;
            }
            let i = self.book.pictures.len();
            self.bytes += bytes.len();
            self.pixels += pixels;
            self.book.figures.push((at, i));
            self.book.pictures.push(bytes);
            self.book.figure_sizes.push((at, style.resolve(dims)));
            if let Some(id) = id {
                self.images.insert(id, (i, dims));
            }
        } else {
            self.warning = true
        }
    }
    fn styles(&mut self, ctx: &Context<'_>, root: Node<'_, '_>) {
        let mut budget = 256 * 1024;
        for n in root
            .descendants()
            .filter(|n| matches!(n.tag_name().name(), "style" | "link"))
            .take(8)
        {
            let data = if n.has_tag_name("style") {
                n.text().unwrap_or_default().as_bytes().to_vec()
            } else if n.attribute("rel") == Some("stylesheet")
                && let Some((p, _)) = n.attribute("href").and_then(|s| resolve(&ctx.base, s))
                && let Some(e) = ctx
                    .source
                    .resources
                    .get(&p)
                    .and_then(|&i| ctx.source.epub.manifest().get(i))
                && e.media_type() == "text/css"
                && let Ok(data) = e.read_bytes()
            {
                data
            } else {
                continue;
            };
            if data.len() > budget {
                break;
            }
            budget -= data.len();
            for block in stylesheet(&data).split('}') {
                if let Some((selectors, rules)) = block.split_once('{')
                    && rules.len() < 1024
                {
                    for selector in selectors.split(',').take(8) {
                        if self.rules.len() >= 512 {
                            return;
                        }
                        let key = selector.trim();
                        if key.len() < 80 {
                            let combined = self.rules.entry(key.to_owned()).or_default();
                            if combined.len() + rules.len() < 4096 {
                                combined.push(';');
                                combined.push_str(rules);
                            }
                        }
                    }
                }
            }
        }
    }
    fn walk(
        &mut self,
        ctx: &Context<'_>,
        n: Node<'_, '_>,
        mut style: WordStyle,
        depth: usize,
        pre: bool,
    ) -> Option<()> {
        if depth > 96 || self.body.len() > 8 << 20 || ctx.source.stopped() {
            return None;
        }
        if n.is_text() {
            self.text(n.text()?, &style, pre);
            return Some(());
        }
        if !n.is_element() {
            return Some(());
        }
        let tag = n.tag_name().name();
        if matches!(
            tag,
            "head" | "script" | "style" | "iframe" | "object" | "audio" | "video" | "noscript"
        ) || n.has_attribute("hidden")
        {
            return Some(());
        }
        let block = matches!(
            tag,
            "p" | "li"
                | "div"
                | "section"
                | "article"
                | "blockquote"
                | "pre"
                | "tr"
                | "dt"
                | "dd"
                | "figure"
                | "figcaption"
                | "aside"
                | "hr"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        );
        if block {
            style.after = Some(6.);
            style.first = None;
        }
        match tag {
            "strong" | "b" | "th" => style.bold = Some(true),
            "i" | "em" | "cite" => style.italic = Some(true),
            "u" | "ins" => style.underline = Some(true),
            "s" | "del" => style.strike = Some(true),
            "pre" | "code" => style.font = Some("Consolas".into()),
            "blockquote" | "dd" => {
                style.left = Some(20.);
                style.italic = Some(true)
            }
            "center" => style.align = Some(Align::Center),
            "a" if n.has_attribute("href") => {
                style.underline = Some(true);
                style.color = Some(0x3985cd)
            }
            _ => {}
        }
        let mut sizing = ImageStyle::default();
        let picture = matches!(tag, "img" | "image" | "svg");
        if picture {
            sizing.em = style.size.unwrap_or(14.);
            sizing.superscript = n.ancestors().any(|p| {
                p.has_tag_name("sup")
                    || p.attributes().any(|a| {
                        a.name() == "type" && a.value().split_whitespace().any(|s| s == "noteref")
                    })
            });
            for key in ["width", "height"] {
                if let Some(v) = n.attribute(key) {
                    sizing.property(key, v)
                }
            }
            if let Some(css) = self.rules.get(tag) {
                sizing.rules(css)
            }
        }
        if let Some(r) = self.rules.get(tag)
            && !css(&mut style, r)
        {
            return Some(());
        }
        for c in n
            .attribute("class")
            .unwrap_or_default()
            .split_whitespace()
            .take(8)
        {
            if picture && c == "inline" && !sizing.superscript {
                sizing.glyph = true;
            }
            for key in [format!(".{c}"), format!("{tag}.{c}")] {
                if let Some(r) = self.rules.get(&key) {
                    if picture {
                        sizing.rules(r)
                    }
                    if !css(&mut style, r) {
                        return Some(());
                    }
                }
            }
        }
        if picture {
            sizing.rules(n.attribute("style").unwrap_or_default());
            if sizing.glyph
                && sizing.width.is_none()
                && sizing.height.is_none()
                && sizing.fraction.is_none()
                && !sizing.block
            {
                sizing.height = Some(sizing.em);
            }
        }
        if !css(&mut style, n.attribute("style").unwrap_or_default()) {
            return Some(());
        }
        if block {
            self.newline()
        }
        let at = self.body.len();
        if let Some(id) = n.attribute("id").or_else(|| n.attribute("name")) {
            self.anchors.entry(id.to_owned()).or_insert(at);
        }
        if block || tag == "body" {
            self.book.paragraphs.push((at, style.clone()))
        }
        if matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
            self.book.headings.push((at, tag.as_bytes()[1] - b'0'))
        }
        let href = n
            .attributes()
            .find(|a| matches!(a.name(), "src" | "href"))
            .and_then(|a| resolve(&ctx.base, a.value()));
        match tag {
            "br" => self.body.push('\n'),
            "hr" => self.body.push_str("--------"),
            "img" | "image" => self.picture(
                ctx,
                href.as_ref()
                    .and_then(|(p, _)| ctx.source.resources.get(p).copied()),
                None,
                sizing,
            ),
            "svg" if !n.descendants().any(|c| c.has_tag_name("image")) => {
                self.picture(ctx, None, ctx.markup.get(n.range()), sizing);
                return Some(());
            }
            "td" | "th" => {
                self.book.cells.push(at);
            }
            "ol" | "ul" => self.lists.push((tag == "ol").then_some(1)),
            "li" => {
                if let Some(Some(i)) = self.lists.last_mut() {
                    self.body.push_str(&format!("{i}. "));
                    *i += 1
                } else {
                    self.body.push_str("- ")
                }
            }
            _ => {}
        }
        for child in n.children() {
            self.walk(ctx, child, style.clone(), depth + 1, pre || tag == "pre")?
        }
        if matches!(tag, "ol" | "ul") {
            self.lists.pop();
        }
        if matches!(tag, "td" | "th") {
            self.body.push('\t')
        }
        if tag == "a"
            && let Some((path, fragment)) = href
            && let Some(&index) = ctx.source.spine.get(&path)
        {
            self.links
                .push((at..self.body.len(), Target { index, fragment }))
        }
        if block {
            self.newline()
        }
        Some(())
    }
}
impl EpubSource {
    pub(super) fn layout(&self, index: usize, images: bool) -> Option<Chapter> {
        let mut page = Page::default();
        let cover = index == self.epub.spine().len();
        let entry = if cover {
            self.epub.manifest().get(self.cover?)?
        } else {
            self.epub.spine().get(index)?.manifest_entry()?
        };
        let base = decoded(entry.href().as_str().trim_start_matches('/'))?;
        if entry.media_type().starts_with("image/") && entry.media_type() != "image/svg+xml"
            || cover
        {
            page.picture(
                &Context {
                    source: self,
                    base,
                    images,
                    markup: "",
                },
                Some(entry.index()),
                None,
                ImageStyle::default(),
            );
        } else {
            let markup = match self.epub.chapter_markup(index) {
                Ok(s) => s,
                Err(e) if e.issue == Issue::Encoding => {
                    let bytes = entry.read_bytes().ok()?;
                    let header = String::from_utf8_lossy(&bytes[..bytes.len().min(512)])
                        .to_ascii_lowercase();
                    let enc = [
                        "gb18030",
                        "gb2312",
                        "gbk",
                        "big5",
                        "shift_jis",
                        "windows-1252",
                        "iso-8859-1",
                    ]
                    .into_iter()
                    .find(|s| header.contains(s))
                    .unwrap_or("gb18030");
                    let (s, _, bad) =
                        encoding_rs::Encoding::for_label(enc.as_bytes())?.decode(&bytes);
                    if bad {
                        return None;
                    }
                    normalize(s.into_owned())
                }
                _ => return None,
            };
            let doc = match parse_markup(&markup) {
                Ok(doc) => doc,
                // 目录页有无效的 XML 前缀时, 仅展示索引已验证的标题和本书跳转目标
                Err(_) if entry.properties().has_property("nav") => {
                    for item in self
                        .epub
                        .toc()
                        .contents()?
                        .flatten()
                        .filter(|item| !item.is_root())
                        .take(20_000)
                    {
                        let start = page.body.len();
                        page.body.extend(item.label().chars().take(256));
                        if let Some((p, fragment)) =
                            item.href().and_then(|h| resolve("", h.as_str()))
                            && let Some(&index) = self.spine.get(&p)
                        {
                            page.links
                                .push((start..page.body.len(), Target { index, fragment }));
                            page.book.runs.push((
                                start..page.body.len(),
                                WordStyle {
                                    underline: Some(true),
                                    ..Default::default()
                                },
                            ));
                        }
                        page.newline();
                    }
                    return page.finish();
                }
                Err(_) => return None,
            };
            let ctx = Context {
                source: self,
                base,
                images,
                markup: doc.input_text(),
            };
            page.styles(&ctx, doc.root_element());
            let body = doc
                .descendants()
                .find(|n| n.has_tag_name("body"))
                .unwrap_or(doc.root_element());
            page.walk(&ctx, body, WordStyle::default(), 0, false)?;
        }
        page.finish()
    }
}
impl Page {
    fn finish(self) -> Option<Chapter> {
        let page = self;
        if page.body.trim().is_empty() {
            return None;
        }
        Some(Chapter {
            doc: Document::structured(page.body, "EPUB".into(), page.book),
            anchors: page.anchors,
            links: page.links,
            warning: page.warning.then(|| tr("部分插图无法显示或超出限制")),
        })
    }
}

#[test]
fn figure_sizing_respects_css_and_preserves_ratio() {
    let mut style = ImageStyle {
        em: 14.,
        superscript: true,
        ..Default::default()
    };
    style.rules("width:11px;height:auto");
    let icon = style.resolve((72, 72));
    assert!(icon.inline);
    assert_eq!(icon.fit(530., 1.), [11., 11.]);
    style.rules("width:1em");
    assert_eq!(style.resolve((72, 36)).fit(530., 1.5), [21., 10.5]);
    style.rules("width:50%");
    let block = style.resolve((240, 120));
    assert!(!block.inline);
    assert_eq!(block.fit(300., 1.), [150., 75.]);
    assert_eq!(
        ImageStyle::default().resolve((600, 400)).fit(300., 1.),
        [300., 200.]
    );
}

#[test]
fn legacy_css_and_text_metrics() {
    let data = encoding_rs::GB18030
        .encode("/* 注释 */p{text-indent:2em;font-family:'楷体'}")
        .0;
    let rules = stylesheet(&data);
    let mut text = WordStyle {
        size: Some(15.),
        ..Default::default()
    };
    assert!(css(
        &mut text,
        rules.strip_prefix("p{").unwrap().trim_end_matches('}')
    ));
    assert_eq!(text.first, Some(30.));
    assert_eq!(text.font.as_deref(), Some("KaiTi"));
    assert!(css(&mut text, "text-indent:0em"));
    assert_eq!(text.first, Some(0.));
    let img = ImageStyle {
        glyph: true,
        em: 14.,
        height: Some(14.),
        ..Default::default()
    };
    assert!(img.resolve((157, 40)).inline);
}

#[test]
fn shared_codec_preserves_color_alpha_and_limits() {
    use std::io::Cursor;
    let pixels = image::RgbaImage::from_pixel(7, 3, image::Rgba([220, 16, 55, 91]));
    let mut png = Vec::new();
    pixels
        .write_with_encoder(PngEncoder::new(&mut png))
        .unwrap();
    assert!(glyph_masks(&png).is_none());
    assert_eq!(image(png.clone(), false), Some((png, (7, 3))));
    let mut bmp = Cursor::new(Vec::new());
    pixels.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
    let (converted, dims) = image(bmp.into_inner(), false).unwrap();
    assert_eq!(dims, (7, 3));
    assert_eq!(
        image::load_from_memory(&converted).unwrap().into_rgba8(),
        pixels
    );
    let wide = image::RgbaImage::new(16385, 1);
    let mut large = Vec::new();
    wide.write_with_encoder(PngEncoder::new(&mut large))
        .unwrap();
    assert!(image(large, false).is_none());
    assert!(image(vec![0xff, 0xd8, 0xff], false).is_none());
}
