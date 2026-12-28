use super::{Node, attr, child, enabled};
use crate::{document::WordStyle, table::Align};
use std::collections::HashMap;

#[derive(Default)]
pub(in crate::package) struct WordStyles {
    base: WordStyle,
    named: HashMap<String, WordStyle>,
}
fn value<'a>(p: Node<'a, '_>, key: &str) -> Option<&'a str> {
    attr(child(p, key)?, "val")
}
fn length(p: Node<'_, '_>, key: &str) -> Option<f32> {
    Some((attr(p, key)?.parse::<i32>().ok()? as f32 / 15.).clamp(-120., 120.))
}
fn rgb(s: &str) -> Option<u32> {
    (s.len() == 6)
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
}
fn mark(s: &str) -> Option<u32> {
    Some(match s {
        "yellow" => 0xffff00,
        "green" => 0x00ff00,
        "cyan" => 0xffff,
        "magenta" => 0xff00ff,
        "red" => 0xff0000,
        "blue" => 0xff,
        "darkBlue" => 0x80,
        "darkCyan" => 0x8080,
        "darkGreen" => 0x8000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xc0c0c0,
        "black" => 0,
        "white" => 0xffffff,
        _ => return None,
    })
}
fn text(s: &mut WordStyle, p: Node<'_, '_>) {
    let on = |key| child(p, key).map(|n| attr(n, "val").is_none_or(|v| enabled(Some(v))));
    s.bold = on("b").or(s.bold);
    s.italic = on("i").or(s.italic);
    s.strike = on("strike").or(on("dstrike")).or(s.strike);
    if let Some(u) = child(p, "u") {
        s.underline = Some(!matches!(attr(u, "val"), Some("none" | "false" | "0")))
    }
    if let Some(size) = value(p, "sz").and_then(|v| v.parse::<u16>().ok()) {
        s.size = Some((size as f32 * 2. / 3.).clamp(8., 96.))
    }
    if let Some(f) = child(p, "rFonts")
        && let Some(name) = attr(f, "eastAsia")
            .or_else(|| attr(f, "ascii"))
            .or_else(|| attr(f, "hAnsi"))
        && !name.is_empty()
        && name.len() <= 128
        && !name.contains(char::is_control)
    {
        s.font = Some(name.into())
    }
    if let Some(v) = value(p, "color") {
        s.color = rgb(v)
    }
    if let Some(v) = child(p, "shd").and_then(|n| attr(n, "fill")) {
        s.background = rgb(v)
    }
    if let Some(v) = value(p, "highlight") {
        s.background = mark(v)
    }
}
fn paragraph(s: &mut WordStyle, p: Node<'_, '_>) {
    if let Some(tabs) = child(p, "tabs") {
        let mut stops = tabs
            .children()
            .filter(|n| n.has_tag_name("tab") && matches!(attr(*n, "val"), Some("left" | "start")))
            .filter_map(|n| attr(n, "pos")?.parse::<u32>().ok())
            .filter(|v| (1..=39000).contains(v))
            .take(32)
            .map(|v| v as f32 / 15.)
            .collect::<Vec<_>>();
        stops.sort_by(f32::total_cmp);
        stops.dedup();
        s.tabs = (!stops.is_empty()).then(|| stops.into());
    }
    if let Some(v) = value(p, "jc") {
        s.align = Some(match v {
            "center" => Align::Center,
            "right" | "end" => Align::Right,
            _ => Align::Left,
        });
    }
    if let Some(i) = child(p, "ind") {
        s.left = length(i, "start").or(length(i, "left")).or(s.left);
        s.right = length(i, "end").or(length(i, "right")).or(s.right);
        s.first = length(i, "firstLine")
            .or_else(|| length(i, "hanging").map(|v| -v))
            .or(s.first);
    }
    if let Some(n) = child(p, "spacing") {
        s.before = length(n, "before").or(s.before);
        s.after = length(n, "after").or(s.after);
        if let Some(l) = attr(n, "line").and_then(|v| v.parse::<u32>().ok()) {
            s.line = Some(
                if matches!(attr(n, "lineRule"), Some("exact" | "atLeast")) {
                    (l as f32 / 15.).clamp(10., 160.)
                } else {
                    -(l as f32 / 240.).clamp(0.8, 4.)
                },
            );
        }
    }
}
fn apply(s: &mut WordStyle, n: Node<'_, '_>) {
    if let Some(p) = child(n, "pPr") {
        paragraph(s, p)
    }
    if let Some(r) = child(n, "rPr") {
        text(s, r)
    }
}
impl WordStyles {
    pub(super) fn read(root: Node<'_, '_>) -> Self {
        let mut styles = Self::default();
        if let Some(d) = child(root, "docDefaults") {
            for key in ["rPrDefault", "pPrDefault"] {
                if let Some(n) = child(d, key) {
                    apply(&mut styles.base, n)
                }
            }
        }
        let mut raw = HashMap::new();
        let mut default = None;
        for n in root
            .children()
            .filter(|n| n.tag_name().name() == "style")
            .take(4096)
        {
            if let Some(id) = attr(n, "styleId") {
                if attr(n, "type") == Some("paragraph") && enabled(attr(n, "default")) {
                    default = Some(id)
                }
                raw.insert(id, n);
            }
        }
        // 限制继承深度, 畸形文档中的循环引用也能退出
        for (&id, &node) in &raw {
            let character = attr(node, "type") == Some("character");
            let mut s = if character {
                WordStyle::default()
            } else {
                styles.base.clone()
            };
            let mut chain = vec![node];
            let mut current = node;
            while chain.len() < 24
                && let Some(&parent) = value(current, "basedOn").and_then(|k| raw.get(k))
            {
                if chain.contains(&parent) {
                    break;
                }
                chain.push(parent);
                current = parent;
            }
            for n in chain.into_iter().rev() {
                apply(&mut s, n)
            }
            styles.named.insert(id.to_owned(), s);
        }
        if let Some(s) = default.and_then(|id| styles.named.get(id)) {
            styles.base = s.clone()
        }
        styles
    }
    pub(super) fn paragraph(&self, props: Option<Node<'_, '_>>) -> WordStyle {
        let mut s = props
            .and_then(|p| value(p, "pStyle"))
            .and_then(|id| self.named.get(id))
            .unwrap_or(&self.base)
            .clone();
        if let Some(p) = props {
            paragraph(&mut s, p)
        }
        s
    }
    pub(super) fn characters(&self, base: &WordStyle, props: Option<Node<'_, '_>>) -> WordStyle {
        let mut s = base.clone();
        if let Some(p) = props {
            if let Some(c) = value(p, "rStyle").and_then(|id| self.named.get(id)) {
                s.bold = c.bold.or(s.bold);
                s.italic = c.italic.or(s.italic);
                s.strike = c.strike.or(s.strike);
                s.underline = c.underline.or(s.underline);
                s.color = c.color.or(s.color);
                s.size = c.size.or(s.size);
                s.background = c.background.or(s.background);
                if c.font.is_some() {
                    s.font.clone_from(&c.font)
                }
            }
            text(&mut s, p);
        }
        s
    }
}

#[test]
fn paragraph_and_run_overrides() {
    let xml=roxmltree::Document::parse(r#"<styles><style styleId="Base"><rPr><b/><sz val="36"/></rPr></style>
    <style styleId="Title"><basedOn val="Base"/><pPr><jc val="center"/></pPr></style>
    <pPr><pStyle val="Title"/></pPr><rPr><b val="0"/><color val="FF2211"/><highlight val="yellow"/></rPr></styles>"#).unwrap();
    let root = xml.root_element();
    let styles = WordStyles::read(root);
    let p = styles.paragraph(child(root, "pPr"));
    assert_eq!(
        (p.bold, p.size, p.align),
        (Some(true), Some(24.), Some(Align::Center))
    );
    let run = styles.characters(&p, child(root, "rPr"));
    assert_eq!(
        (run.bold, run.color, run.background),
        (Some(false), Some(0xff2211), Some(0xffff00))
    );
}
