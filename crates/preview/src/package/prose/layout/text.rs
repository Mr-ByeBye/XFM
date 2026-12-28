//! DrawingML 的文本属性按字符, 段落, 列表级别依次回退
use super::{Node, Shape, Theme, attr, child, enabled, hidden, number};
use crate::{
    document::{SlideParagraph, SlideRun},
    table::Align,
};

fn spacing(p: Node<'_, '_>, tag: &str) -> Option<f32> {
    let node = child(p, tag)?;
    if let Some(points) = child(node, "spcPts") {
        Some((number(points, "val")? / 100.).clamp(0., 300.))
    } else {
        Some(-(number(child(node, "spcPct")?, "val")? / 100000.).clamp(0., 5.))
    }
}

pub(super) fn read(
    shape: &mut Shape,
    body: Node<'_, '_>,
    theme: &Theme,
    size: f32,
    color: u32,
    bold: bool,
    fonts: &mut Vec<std::sync::Arc<str>>,
) -> Option<()> {
    let props = child(body, "bodyPr");
    if let Some(prop) = props {
        shape.middle = attr(prop, "anchor") == Some("ctr");
        shape.bottom = attr(prop, "anchor") == Some("b");
        shape.nowrap = attr(prop, "wrap") == Some("none");
        for (i, name) in ["lIns", "tIns", "rIns", "bIns"].into_iter().enumerate() {
            if let Some(value) = number(prop, name) {
                shape.insets[i] = (value / 12700.).clamp(0., 300.);
            }
        }
    }
    let fit = props
        .and_then(|n| child(n, "normAutofit"))
        .and_then(|n| number(n, "fontScale"))
        .map_or(1., |s| (s / 100000.).clamp(0.1, 1.));
    let list = child(body, "lstStyle");
    let default = list.and_then(|n| child(n, "defPPr"));
    let mut runs = 0;
    for p in body.children().filter(|n| n.has_tag_name("p")) {
        if shape.paragraphs.len() >= 256 {
            return None;
        }
        let local = child(p, "pPr");
        let level = local
            .and_then(|n| attr(n, "lvl")?.parse::<usize>().ok())
            .unwrap_or(0)
            .min(8);
        let list_level = list.and_then(|n| child(n, &format!("lvl{}pPr", level + 1)));
        let paragraph = [local, list_level, default];
        let get = |key| paragraph.into_iter().flatten().find_map(|n| attr(n, key));
        let line = |key| {
            paragraph
                .into_iter()
                .flatten()
                .find_map(|n| spacing(n, key))
        };
        let mut para = SlideParagraph {
            align: match get("algn") {
                Some("ctr") => Align::Center,
                Some("r") => Align::Right,
                _ => Align::Left,
            },
            distributed: get("algn") == Some("dist"),
            spacing: line("lnSpc").unwrap_or(-1.),
            before: line("spcBef").unwrap_or_default(),
            after: line("spcAft").unwrap_or_default(),
            ..Default::default()
        };
        if !shape.paragraphs.is_empty() {
            shape.text.push('\n');
        }
        let mut start = shape.text.len();
        if let Some(c) = local
            .and_then(|n| child(n, "buChar"))
            .and_then(|n| attr(n, "char"))
            .and_then(|s| s.chars().next())
        {
            shape.text.push(c);
            shape.text.push(' ');
        }
        let defaults = paragraph.map(|n| n.and_then(|n| child(n, "defRPr")));
        for n in p.children().filter(|n| n.is_element() && !hidden(*n)) {
            let value = if n.has_tag_name("br") {
                "\n"
            } else if let Some(v) = child(n, "t").and_then(|n| n.text()) {
                v
            } else {
                continue;
            };
            if shape.text.len() + value.len() > 16384 || runs >= 512 {
                return None;
            }
            shape.text.push_str(value);
            let styles = [child(n, "rPr"), defaults[0], defaults[1], defaults[2]];
            let flag = |key| {
                styles
                    .into_iter()
                    .flatten()
                    .find_map(|v| attr(v, key))
                    .map(|v| enabled(Some(v)))
            };
            let num = |key| styles.into_iter().flatten().find_map(|v| number(v, key));
            let font_tag = if value.is_ascii() { "latin" } else { "ea" };
            let font = styles
                .into_iter()
                .flatten()
                .find_map(|v| {
                    let f = child(v, font_tag).or_else(|| child(v, "latin"))?;
                    attr(f, "typeface").filter(|s| {
                        !s.starts_with('+')
                            && !s.is_empty()
                            && s.len() <= 96
                            && !s.contains(char::is_control)
                    })
                })
                .and_then(|s| {
                    if let Some(font) = fonts.iter().find(|name| name.as_ref() == s) {
                        return Some(font.clone());
                    }
                    if fonts.len() >= 64 {
                        return None;
                    }
                    fonts.push(s.into());
                    fonts.last().cloned()
                });
            para.runs.push(SlideRun {
                range: start..shape.text.len(),
                font,
                font_size: (num("sz").map_or(size, |v| v / 100.) * fit).clamp(3., 400.),
                color: styles
                    .into_iter()
                    .flatten()
                    .find_map(|v| theme.fill(v))
                    .unwrap_or(color),
                bold: flag("b").unwrap_or(bold),
                italic: flag("i").unwrap_or_default(),
                tracking: (num("spc").unwrap_or_default() / 100.).clamp(-10., 48.),
            });
            start = shape.text.len();
            runs += 1;
        }
        shape.paragraphs.push(para);
    }
    if shape.text.trim().is_empty() {
        shape.text.clear();
        shape.paragraphs.clear();
    }
    Some(())
}
