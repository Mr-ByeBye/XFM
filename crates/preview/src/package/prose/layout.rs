use super::{Node, attr, child, enabled, hidden};
use crate::{
    document::{Paper, Shape, Slide},
    table::Align,
};
use std::collections::HashMap;

fn number(n: Node<'_, '_>, key: &str) -> Option<f32> {
    attr(n, key)?.parse::<f32>().ok().filter(|v| v.is_finite())
}
pub(super) fn paper(section: Node<'_, '_>) -> Option<Paper> {
    let size = child(section, "pgSz")?;
    let w = (number(size, "w")? / 15.).clamp(180., 2600.);
    let h = (number(size, "h")? / 15.).clamp(180., 2600.);
    let margin = |key, limit: f32| {
        child(section, "pgMar")
            .and_then(|m| number(m, key))
            .map_or(48., |v| v / 15.)
            .clamp(0., limit * 0.3)
    };
    Some(Paper {
        size: [w, h],
        margins: [
            margin("left", w),
            margin("top", h),
            margin("right", w),
            margin("bottom", h),
        ],
    })
}
pub(super) fn size(n: Node<'_, '_>) -> Option<[f32; 2]> {
    let w = number(n, "cx")?;
    let h = number(n, "cy")?;
    ((0.3..=4.).contains(&(w / h)) && w >= 100000. && h >= 100000.).then_some([w, h])
}
fn fill(n: Node<'_, '_>) -> Option<u32> {
    let solid = child(n, "solidFill")?;
    let hex = child(solid, "srgbClr")?.attribute("val")?;
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}
#[derive(Default)]
pub(super) struct Budget {
    shapes: usize,
    text: usize,
}
type Rect = [f32; 4];
fn rectangle(transform: Node<'_, '_>, [w, h]: [f32; 2]) -> Option<Rect> {
    if number(transform, "rot").is_some_and(|v| v != 0.) {
        return None;
    }
    let pos = child(transform, "off")?;
    let ext = child(transform, "ext")?;
    let rect = [
        number(pos, "x")? / w,
        number(pos, "y")? / h,
        number(ext, "cx")? / w,
        number(ext, "cy")? / h,
    ];
    (rect.iter().all(|v| (-1.0..=2.).contains(v)) && rect[2] > 0. && rect[3] > 0.).then_some(rect)
}
fn placeholder<'a, 'd>(shape: Node<'a, 'd>) -> Option<Node<'a, 'd>> {
    let info = child(shape, "nvSpPr").or_else(|| child(shape, "nvPicPr"))?;
    child(child(info, "nvPr")?, "ph")
}

#[derive(Default)]
pub(super) struct Template {
    by_index: HashMap<u32, Option<Rect>>,
    by_type: HashMap<String, Option<Rect>>,
}
impl Template {
    pub(super) fn parse(text: &str, size: [f32; 2]) -> Option<Self> {
        let doc = super::xml(text)?;
        let tree = child(child(doc.root_element(), "cSld")?, "spTree")?;
        let mut template = Self::default();
        for shape in tree
            .children()
            .filter(|n| n.is_element() && !hidden(*n))
            .take(128)
        {
            let Some(ph) = placeholder(shape) else {
                continue;
            };
            let Some(rect) = child(shape, "spPr")
                .and_then(|s| child(s, "xfrm"))
                .and_then(|t| rectangle(t, size))
            else {
                continue;
            };
            // 索引优先. 没有明确索引时只使用唯一匹配的类型, 不猜测重复的正文框.
            if let Some(i) = attr(ph, "idx").and_then(|id| id.parse().ok()) {
                template
                    .by_index
                    .entry(i)
                    .and_modify(|r| *r = None)
                    .or_insert(Some(rect));
            }
            let kind = attr(ph, "type").unwrap_or("obj");
            if kind.len() <= 64 {
                template
                    .by_type
                    .entry(kind.to_owned())
                    .and_modify(|r| *r = None)
                    .or_insert(Some(rect));
            }
        }
        Some(template)
    }
    fn resolve(&self, ph: Node<'_, '_>) -> Option<Rect> {
        if let Some(i) = attr(ph, "idx").and_then(|s| s.parse::<u32>().ok())
            && let Some(rect) = self.by_index.get(&i)
        {
            return *rect;
        }
        self.by_type
            .get(attr(ph, "type").unwrap_or("obj"))
            .copied()
            .flatten()
    }
}
pub(super) fn slide(
    root: Node<'_, '_>,
    [w, h]: [f32; 2],
    pictures: &HashMap<String, usize>,
    budget: &mut Budget,
    template: Option<&Template>,
) -> Option<Slide> {
    let page = child(root, "cSld")?;
    let tree = child(page, "spTree")?;
    let background = child(page, "bg")
        .and_then(|b| child(b, "bgPr"))
        .and_then(fill)
        .unwrap_or(0xffffff);
    let mut shapes = vec![];
    let mut unplaced = Vec::new();
    for shape in tree.children().filter(|s| s.is_element() && !hidden(*s)) {
        match shape.tag_name().name() {
            "pic" | "sp" => {}
            "nvGrpSpPr" | "grpSpPr" => continue,
            // 不能还原的组合,图表和嵌入对象保留在结构化阅读模式
            _ => return None,
        }
        if shapes.len() >= 128 || budget.shapes >= 8192 || budget.text >= 2 * 1024 * 1024 {
            return None;
        }
        let props = child(shape, "spPr")?;
        let ph = placeholder(shape);
        let title = ph.is_some_and(|n| matches!(n.attribute("type"), Some("title" | "ctrTitle")));
        let mut fallback = false;
        let rect = if let Some(t) = child(props, "xfrm") {
            rectangle(t, [w, h])?
        } else if let Some(rect) = ph.and_then(|node| template?.resolve(node)) {
            rect
        } else if title {
            [0.05, 0.04, 0.9, 0.16]
        } else if ph.is_some() {
            fallback = true;
            [0.; 4]
        } else {
            return None;
        };
        let picture = if shape.tag_name().name() == "pic" {
            let blip = child(child(shape, "blipFill")?, "blip")?;
            Some(*pictures.get(attr(blip, "embed")?)?)
        } else {
            None
        };
        let mut text = String::new();
        let body = child(shape, "txBody");
        let mut run = None;
        let mut align = Align::Left;
        if let Some(body) = body {
            for p in body.children().filter(|n| n.tag_name().name() == "p") {
                if !text.is_empty() {
                    text.push('\n');
                }
                if text.len() > 16384 {
                    return None;
                }
                if let Some(props) = child(p, "pPr") {
                    align = match props.attribute("algn") {
                        Some("ctr") => Align::Center,
                        Some("r") => Align::Right,
                        _ => Align::Left,
                    };
                    if let Some(c) = child(props, "buChar")
                        .and_then(|n| n.attribute("char"))
                        .and_then(|s| s.chars().next())
                    {
                        text.push(c);
                        text.push(' ');
                    }
                }
                for n in p.children().filter(|n| n.is_element() && !hidden(*n)) {
                    if n.tag_name().name() == "br" {
                        text.push('\n');
                        continue;
                    }
                    if let Some(t) = child(n, "t").and_then(|t| t.text()) {
                        if text.len() + t.len() > 16384 {
                            return None;
                        }
                        text.push_str(t);
                        run = run.or_else(|| child(n, "rPr"));
                    }
                }
            }
        }
        let bg = fill(props);
        if text.is_empty() && picture.is_none() && bg.is_none() {
            continue;
        }
        let font_size = run
            .and_then(|n| number(n, "sz"))
            .map_or(if title { 32. } else { 18. }, |n| {
                (n / 100.).clamp(4., 144.)
            });
        let color = run.and_then(fill).unwrap_or_else(|| {
            let rgb = bg.unwrap_or(background);
            if (rgb >> 16) * 3 + ((rgb >> 8) & 255) * 6 + (rgb & 255) < 1200 {
                0xffffff
            } else {
                0x202535
            }
        });
        if fallback {
            unplaced.push(shapes.len());
        }
        budget.shapes += 1;
        budget.text += text.len();
        shapes.push(Shape {
            rect,
            background: bg,
            color,
            font_size,
            bold: run
                .and_then(|n| n.attribute("b"))
                .map_or(title, |v| enabled(Some(v))),
            align,
            middle: body
                .and_then(|b| child(b, "bodyPr"))
                .and_then(|p| p.attribute("anchor"))
                == Some("ctr"),
            picture,
            text,
        });
    }
    // 版式缺失时给普通正文框分栏. 无法可靠安排的复杂页面切换到结构化文字显示.
    if !unplaced.is_empty() {
        if unplaced.len() > 4 {
            return None;
        }
        let width = 0.9 / unplaced.len() as f32;
        for (column, &index) in unplaced.iter().enumerate() {
            shapes[index].rect = [0.06 + width * column as f32, 0.23, width - 0.02, 0.7];
        }
        for &i in &unplaced {
            let [x, y, w, h] = shapes[i].rect;
            if shapes.iter().enumerate().any(|(j, s)| {
                let [a, b, c, d] = s.rect;
                i != j && !s.text.is_empty() && a < x + w && x < a + c && b < y + h && y < b + d
            }) {
                return None;
            }
        }
    }
    (!shapes.is_empty()).then_some(Slide {
        size: [w, h],
        background,
        shapes,
    })
}
