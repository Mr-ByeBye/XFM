use super::{Node, attr, child, enabled, hidden};
use crate::document::{Paper, Shape, Slide};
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
mod drawing;
mod table;
mod text;
mod theme;
use theme::Theme;
#[derive(Default)]
pub(super) struct Budget {
    shapes: usize,
    text: usize,
    details: usize,
    fonts: Vec<std::sync::Arc<str>>,
}
impl Budget {
    fn push(&mut self, shapes: &mut Vec<Shape>, item: Shape) -> Option<()> {
        self.shapes += 1;
        self.text += item.text.len();
        self.details += item.retained_bytes();
        if shapes.len() >= 256
            || self.shapes > 8192
            || self.text > 2 * 1024 * 1024
            || self.details > 12 * 1024 * 1024
        {
            return None;
        }
        shapes.push(item);
        Some(())
    }
}
type Rect = [f32; 4];
fn rectangle(transform: Node<'_, '_>, [w, h]: [f32; 2]) -> Option<Rect> {
    let pos = child(transform, "off")?;
    let ext = child(transform, "ext")?;
    let mut rect = [
        number(pos, "x")? / w,
        number(pos, "y")? / h,
        number(ext, "cx")? / w,
        number(ext, "cy")? / h,
    ];
    if transform
        .parent()
        .and_then(|n| child(n, "prstGeom"))
        .and_then(|n| attr(n, "prst"))
        == Some("line")
    {
        if rect[2] == 0. {
            rect[2] = 12700. / w;
        }
        if rect[3] == 0. {
            rect[3] = 12700. / h;
        }
    }
    (rect.iter().all(|v| (-1.0..=2.).contains(v)) && rect[2] > 0. && rect[3] > 0.).then_some(rect)
}
fn placeholder<'a, 'd>(shape: Node<'a, 'd>) -> Option<Node<'a, 'd>> {
    let info = child(shape, "nvSpPr").or_else(|| child(shape, "nvPicPr"))?;
    child(child(info, "nvPr")?, "ph")
}

#[derive(Default)]
pub(super) struct Template {
    theme: Theme,
    backdrop: Backdrop,
    decoration: Vec<Shape>,
    by_index: HashMap<u32, Option<Rect>>,
    by_type: HashMap<String, Option<Rect>>,
}
impl Template {
    fn geometry(&mut self, root: Node<'_, '_>, size: [f32; 2]) {
        let Some(tree) = child(root, "cSld").and_then(|n| child(n, "spTree")) else {
            return;
        };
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
                self.by_index
                    .entry(i)
                    .and_modify(|r| *r = None)
                    .or_insert(Some(rect));
            }
            let kind = attr(ph, "type").unwrap_or("obj");
            if kind.len() <= 64 {
                self.by_type
                    .entry(kind.to_owned())
                    .and_modify(|r| *r = None)
                    .or_insert(Some(rect));
            }
        }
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
fn picture(fill: Node<'_, '_>, pictures: &HashMap<String, usize>) -> Option<usize> {
    pictures.get(attr(child(fill, "blip")?, "embed")?).copied()
}

fn crop(fill: Option<Node<'_, '_>>) -> Rect {
    let Some(src) = fill.and_then(|n| child(n, "srcRect")) else {
        return [0.; 4];
    };
    let c =
        ["l", "t", "r", "b"].map(|name| (number(src, name).unwrap_or(0.) / 100000.).clamp(-1., 1.));
    if c[0] + c[2] <= 0.95 && c[1] + c[3] <= 0.95 {
        c
    } else {
        [0.; 4]
    }
}

#[derive(Default, Clone, Copy)]
struct Backdrop {
    color: Option<u32>,
    image: Option<usize>,
    crop: Rect,
}

fn background(
    root: Node<'_, '_>,
    theme: &Theme,
    pictures: &HashMap<String, usize>,
) -> Option<Backdrop> {
    let bg = child(child(root, "cSld")?, "bg")?;
    let props = child(bg, "bgPr");
    let fill = props.and_then(|p| child(p, "blipFill"));
    let color = props
        .and_then(|p| theme.fill(p))
        .or_else(|| theme.color(child(bg, "bgRef")?));
    let image = fill.and_then(|f| picture(f, pictures));
    (color.is_some() || image.is_some()).then_some(Backdrop {
        color,
        image,
        crop: crop(fill),
    })
}

fn master_visible(root: Node<'_, '_>) -> bool {
    !matches!(attr(root, "showMasterSp"), Some("false" | "0" | "off"))
}

impl Template {
    pub(super) fn load(
        pkg: &mut super::Office<'_>,
        key: &str,
        size: [f32; 2],
        out: &mut super::Preview,
        budget: &mut Budget,
    ) -> Option<Self> {
        let text = pkg.read(key)?;
        let doc = super::xml(&text)?;
        let layout = doc.root_element();
        let mut template = Self::default();
        let links = pkg.relationships(key);
        if let Some(master) = links
            .as_ref()
            .and_then(|r| r.unique("slideMaster").map(str::to_owned))
            && let Some(body) = pkg.read(&master)
            && let Some(doc) = super::xml(&body)
        {
            let master_links = pkg.relationships(&master);
            if let Some(colors) = master_links
                .as_ref()
                .and_then(|r| pkg.read(r.unique("theme")?))
            {
                template.theme.load(&colors);
            }
            let root = doc.root_element();
            template.theme.map(root);
            super::images(pkg, master_links.as_ref(), root, out);
            template.backdrop =
                background(root, &template.theme, &out.pictures).unwrap_or_default();
            if master_visible(layout)
                && let Some(page) = slide(root, size, &out.pictures, budget, Some(&template))
            {
                template.decoration = page.shapes;
            }
            template.geometry(root, size);
        }
        template.theme.map(layout);
        super::images(pkg, links.as_ref(), layout, out);
        if let Some(bg) = background(layout, &template.theme, &out.pictures) {
            template.backdrop = bg;
        }
        if let Some(page) = slide(layout, size, &out.pictures, budget, Some(&template)) {
            template.decoration.extend(page.shapes);
        }
        let mut overlay = Template::default();
        overlay.geometry(layout, size);
        template.by_index.extend(overlay.by_index);
        template.by_type.extend(overlay.by_type);
        Some(template)
    }
}

// 组合内部采用独立坐标系, 按最内层到最外层依次换算
fn grouped(shape: Node<'_, '_>, transform: Node<'_, '_>, size: [f32; 2]) -> Option<Rect> {
    let mut rect = rectangle(transform, size)?;
    for (level, group) in shape
        .ancestors()
        .skip(1)
        .take_while(|n| n.tag_name().name() == "grpSp")
        .enumerate()
    {
        if level >= 12 || hidden(group) {
            return None;
        }
        let geom = child(child(group, "grpSpPr")?, "xfrm")?;
        let frame = rectangle(geom, size)?;
        let off = child(geom, "chOff")?;
        let ext = child(geom, "chExt")?;
        for axis in 0..2 {
            let scale = frame[axis + 2] / number(ext, ["cx", "cy"][axis])?;
            rect[axis] =
                frame[axis] + (rect[axis] * size[axis] - number(off, ["x", "y"][axis])?) * scale;
            rect[axis + 2] *= size[axis] * scale;
        }
    }
    (rect.iter().all(|v| (-2.0..=3.).contains(v)) && rect[2] > 0. && rect[3] > 0.).then_some(rect)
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
    let fallback_theme = Theme::default();
    let theme = template.map_or(&fallback_theme, |t| &t.theme);
    let bg = background(root, theme, pictures)
        .unwrap_or_else(|| template.map_or(Backdrop::default(), |t| t.backdrop));
    let background = bg.color.unwrap_or(0xffffff);
    let base = matches!(root.tag_name().name(), "sldMaster" | "sldLayout");
    let mut shapes = vec![];
    if !base
        && master_visible(root)
        && let Some(t) = template
    {
        for item in &t.decoration {
            budget.push(&mut shapes, item.clone())?;
        }
    }
    let mut unplaced = Vec::new();
    for shape in tree
        .descendants()
        .skip(1)
        .filter(|s| matches!(s.tag_name().name(), "pic" | "sp" | "graphicFrame" | "cxnSp"))
    {
        if !shape
            .ancestors()
            .skip(1)
            .take_while(|n| *n != tree)
            .enumerate()
            .all(|(i, n)| i < 12 && n.tag_name().name() == "grpSp" && !hidden(n))
            || hidden(shape)
        {
            continue;
        }
        if shape.tag_name().name() == "graphicFrame" {
            if let Some(grid) = child(shape, "graphic")
                .and_then(|n| child(n, "graphicData"))
                .and_then(|n| child(n, "tbl"))
            {
                table::add(shape, grid, [w, h], theme, budget, &mut shapes)?;
                continue;
            }
            if !base && child(shape, "graphic").is_none() {
                return None;
            }
            continue;
        }
        if shapes.len() >= 256 || budget.shapes >= 8192 || budget.text >= 2 * 1024 * 1024 {
            return None;
        }
        let Some(props) = child(shape, "spPr") else {
            continue;
        };
        let ph = placeholder(shape);
        if base && ph.is_some() {
            continue;
        }
        let title = ph.is_some_and(|n| matches!(n.attribute("type"), Some("title" | "ctrTitle")));
        let mut fallback = false;
        let rect = if let Some(t) = child(props, "xfrm") {
            let Some(rect) = grouped(shape, t, [w, h]) else {
                continue;
            };
            rect
        } else if let Some(rect) = ph.and_then(|node| template?.resolve(node)) {
            rect
        } else if title {
            [0.05, 0.04, 0.9, 0.16]
        } else if ph.is_some() {
            fallback = true;
            [0.; 4]
        } else {
            continue;
        };
        let image_fill = child(shape, "blipFill").or_else(|| child(props, "blipFill"));
        let picture = image_fill.and_then(|fill| picture(fill, pictures));
        let style = child(shape, "style");
        let bg = theme.fill(props).or_else(|| {
            if child(props, "noFill").is_some() {
                return None;
            }
            if child(props, "grpFill").is_some() {
                return shape
                    .ancestors()
                    .skip(1)
                    .take(12)
                    .find_map(|n| theme.fill(child(n, "grpSpPr")?));
            }
            let reference = child(style?, "fillRef")?;
            if attr(reference, "idx") == Some("0") {
                return None;
            }
            theme.color(reference)
        });
        let mut item = Shape {
            crop: crop(image_fill),
            rect,
            background: bg,
            picture,
            insets: [7.2, 3.6, 7.2, 3.6],
            ..Default::default()
        };
        drawing::apply(&mut item, props, theme, [w, h]);
        if child(props, "grpFill").is_some() && item.picture.is_none() {
            drawing::group_image(&mut item, shape, [w, h], pictures);
        }
        if let Some(body) = child(shape, "txBody") {
            let color = style
                .and_then(|n| theme.color(child(n, "fontRef")?))
                .unwrap_or_else(|| {
                    let rgb = bg.unwrap_or(background);
                    if (rgb >> 16) * 3 + ((rgb >> 8) & 255) * 6 + (rgb & 255) < 1200 {
                        0xffffff
                    } else {
                        0x202535
                    }
                });
            text::read(
                &mut item,
                body,
                theme,
                if title { 32. } else { 18. },
                color,
                title,
                &mut budget.fonts,
            )?;
        }
        if item.text.is_empty()
            && item.picture.is_none()
            && item.background.is_none()
            && item.border.is_none()
        {
            continue;
        }
        if fallback {
            unplaced.push(shapes.len());
        }
        budget.push(&mut shapes, item)?;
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
    (!shapes.is_empty() || bg.image.is_some()).then_some(Slide {
        image: bg.image,
        crop: bg.crop,
        size: [w, h],
        background,
        shapes,
    })
}
