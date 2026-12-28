//! 仅接受包中的数值坐标. 不把文档中的 XML 或链接交给通用矢量渲染器
use super::{Node, Shape, Theme, attr, child, enabled, number};
use crate::document::{Gradient, Outline};

fn alpha(n: Node<'_, '_>) -> f32 {
    n.children()
        .find_map(|color| number(child(color, "alpha")?, "val"))
        .map_or(1., |v| (v / 100000.).clamp(0., 1.))
}

fn gradient(node: Node<'_, '_>, theme: &Theme) -> Option<Gradient> {
    let fill = child(node, "gradFill")?;
    let angle = number(child(fill, "lin")?, "ang")? / 60000.;
    let mut stops = child(fill, "gsLst")?
        .children()
        .filter(|s| s.has_tag_name("gs"))
        .take(32)
        .filter_map(|s| {
            Some((
                theme.color(s)?,
                alpha(s),
                (number(s, "pos")? / 100000.).clamp(0., 1.),
            ))
        });
    let first = stops.next()?;
    let mut ends = [first; 2];
    for stop in stops {
        if stop.2 < ends[0].2 {
            ends[0] = stop;
        }
        if stop.2 > ends[1].2 {
            ends[1] = stop;
        }
    }
    (ends[0].2 < ends[1].2).then_some(Gradient {
        angle: angle.rem_euclid(360.),
        stops: ends,
    })
}
fn outline(node: Node<'_, '_>) -> Option<Vec<Outline>> {
    let paths = child(node, "pathLst")?;
    let mut ops = Vec::new();
    for path in paths.children().filter(|p| p.has_tag_name("path")).take(32) {
        if attr(path, "fill") == Some("none") {
            continue;
        }
        let (w, h) = (number(path, "w")?, number(path, "h")?);
        if w <= 0. || h <= 0. {
            return None;
        }
        let xy = |p| {
            let x = number(p, "x")? / w;
            let y = number(p, "y")? / h;
            ((-2.0..=3.).contains(&x) && (-2.0..=3.).contains(&y)).then_some([x, y])
        };
        let mut started = false;
        for cmd in path.children().filter(Node::is_element) {
            if ops.len() >= 1536 {
                return None;
            }
            let mut points = cmd.children().filter(|v| v.has_tag_name("pt"));
            ops.push(match cmd.tag_name().name() {
                "moveTo" => {
                    started = true;
                    Outline::Move(xy(points.next()?)?)
                }
                _ if !started => return None,
                "lnTo" => Outline::Line(xy(points.next()?)?),
                "cubicBezTo" => Outline::Curve([
                    xy(points.next()?)?,
                    xy(points.next()?)?,
                    xy(points.next()?)?,
                ]),
                "close" => {
                    started = false;
                    Outline::Close
                }
                _ => return None,
            });
        }
    }
    (!ops.is_empty()).then_some(ops)
}
// 组填充使用组合图形的坐标系. 子图形只提供裁切窗口, 不重复翻转底图
pub(super) fn group_image(
    item: &mut Shape,
    shape: Node<'_, '_>,
    size: [f32; 2],
    pictures: &std::collections::HashMap<String, usize>,
) -> Option<()> {
    let group = shape.parent().filter(|n| n.has_tag_name("grpSp"))?;
    let props = child(group, "grpSpPr")?;
    let fill = child(props, "blipFill")?;
    let index = super::picture(fill, pictures)?;
    let [gx, gy, gw, gh] = super::grouped(group, child(props, "xfrm")?, size)?;
    let [mut x, mut y, mut w, mut h] = item.rect;
    if item.rotation == 90. || item.rotation == 270. {
        let (sw, sh) = (h * size[1] / size[0], w * size[0] / size[1]);
        x += (w - sw) / 2.;
        y += (h - sh) / 2.;
        w = sw;
        h = sh;
    } else if item.rotation != 0. && item.rotation != 180. {
        return None;
    }
    let [l, t, r, b] = super::crop(Some(fill));
    let (dx, dy) = ((1. - l - r) / gw, (1. - t - b) / gh);
    let crop = [
        l + (x - gx) * dx,
        t + (y - gy) * dy,
        r + (gx + gw - x - w) * dx,
        b + (gy + gh - y - h) * dy,
    ];
    if !crop.iter().all(|v| (-1.0..=1.).contains(v))
        || crop[0] + crop[2] > 0.99
        || crop[1] + crop[3] > 0.99
    {
        return None;
    }
    item.rect = [x, y, w, h];
    item.crop = crop;
    item.picture = Some(index);
    item.rotation = 0.;
    item.flip = [false; 2];
    Some(())
}
fn arc(geom: Node<'_, '_>) -> Vec<Outline> {
    let mut angles = [270., 0.];
    if let Some(list) = child(geom, "avLst") {
        for n in list.children().filter(Node::is_element).take(8) {
            let i = match attr(n, "name") {
                Some("adj1") => 0,
                Some("adj2") => 1,
                _ => continue,
            };
            if let Some(v) =
                attr(n, "fmla").and_then(|s| s.strip_prefix("val ")?.parse::<i32>().ok())
            {
                angles[i] = (v as f32 / 60000.).rem_euclid(360.);
            }
        }
    }
    let sweep = (angles[1] - angles[0]).rem_euclid(360.);
    let steps = (sweep / 4.).ceil().max(1.) as usize;
    (0..=steps)
        .map(|i| {
            let (s, c) = (angles[0] + sweep * i as f32 / steps as f32)
                .to_radians()
                .sin_cos();
            let p = [0.5 + c * 0.5, 0.5 + s * 0.5];
            if i == 0 {
                Outline::Move(p)
            } else {
                Outline::Line(p)
            }
        })
        .collect()
}
// 箭头的部分调节值以短边为基准, 先按实际宽高计算, 再转回局部坐标
fn arrow(geom: Node<'_, '_>, w: f32, h: f32) -> Vec<Outline> {
    let mut adj = [None; 4];
    if let Some(list) = child(geom, "avLst") {
        for gd in list.children().filter(|n| n.has_tag_name("gd")).take(16) {
            let Some(index) = attr(gd, "name")
                .and_then(|s| s.strip_prefix("adj")?.parse::<usize>().ok())
                .filter(|n| (1..=4).contains(n))
            else {
                continue;
            };
            if let Some(value) =
                attr(gd, "fmla").and_then(|s| s.strip_prefix("val ")?.parse::<i32>().ok())
            {
                adj[index - 1] = Some(value.max(0) as f32 / 100000.);
            }
        }
    }
    let short = w.min(h);
    let point = |x: f32, y: f32| [x / w, y / h];
    let name = attr(geom, "prst");
    if name == Some("homePlate") {
        let x = 1. - (adj[0].unwrap_or(0.5) * short / w).min(1.);
        return vec![
            Outline::Move([0., 0.]),
            Outline::Line([x, 0.]),
            Outline::Line([1., 0.5]),
            Outline::Line([x, 1.]),
            Outline::Line([0., 1.]),
            Outline::Close,
        ];
    }
    if name != Some("bentArrow") {
        let x = 1. - (adj[1].unwrap_or(0.5) * short / w).min(1.);
        let y = (1. - adj[0].unwrap_or(0.5).min(1.)) / 2.;
        return vec![
            Outline::Move([0., y]),
            Outline::Line([x, y]),
            Outline::Line([x, 0.]),
            Outline::Line([1., 0.5]),
            Outline::Line([x, 1.]),
            Outline::Line([x, 1. - y]),
            Outline::Line([0., 1. - y]),
            Outline::Close,
        ];
    }
    let half = short * adj[1].unwrap_or(0.25).min(0.5);
    let x = w - short * adj[2].unwrap_or(0.25).min(0.5);
    let shaft = (short * adj[0].unwrap_or(0.25)).min(2. * half).min(x);
    let top = half - shaft / 2.;
    let outer = (short * adj[3].unwrap_or(0.4375)).min(x).min(h - top);
    let inner = (outer - shaft).max(0.);
    let mut ops = vec![
        Outline::Move([0., 1.]),
        Outline::Line(point(0., top + outer)),
    ];
    // 直角不添加退化的贝塞尔曲线, 圆角按四分之一圆近似
    let k = 0.447715;
    if outer > 0. {
        ops.push(Outline::Curve([
            point(0., top + k * outer),
            point(k * outer, top),
            point(outer, top),
        ]));
    }
    let bottom = top + shaft;
    ops.extend(
        [
            point(x, top),
            point(x, 0.),
            point(w, half),
            point(x, 2. * half),
            point(x, bottom),
            point(shaft + inner, bottom),
        ]
        .map(Outline::Line),
    );
    if inner > 0. {
        ops.push(Outline::Curve([
            point(shaft + k * inner, bottom),
            point(shaft, bottom + k * inner),
            point(shaft, bottom + inner),
        ]));
    }
    ops.extend([Outline::Line(point(shaft, h)), Outline::Close]);
    ops
}

pub(super) fn apply(item: &mut Shape, props: Node<'_, '_>, theme: &Theme, size: [f32; 2]) {
    if let Some(t) = child(props, "xfrm") {
        item.flip = ["flipH", "flipV"].map(|s| enabled(attr(t, s)));
        item.rotation = (number(t, "rot").unwrap_or(0.) / 60000.).rem_euclid(360.);
    }
    item.gradient = gradient(props, theme);
    item.opacity = child(props, "solidFill").map_or(1., alpha);
    if let Some(line) = child(props, "ln")
        && let Some(color) = theme.fill(line)
    {
        item.round_cap = attr(line, "cap") == Some("rnd");
        item.dashed = child(line, "prstDash")
            .and_then(|n| attr(n, "val"))
            .is_some_and(|s| s != "solid");
        item.border = Some((
            color,
            (number(line, "w").unwrap_or(12700.) / 12700.).clamp(0., 20.),
        ));
    }
    if let Some(geom) = child(props, "prstGeom") {
        let name = attr(geom, "prst");
        item.ellipse = name == Some("ellipse");
        if name == Some("arc") || name == Some("line") {
            item.background = None;
            item.gradient = None;
            item.outline = if name == Some("arc") {
                arc(geom).into()
            } else {
                [Outline::Move([0., 0.]), Outline::Line([1., 1.])].into()
            };
        }
        item.rounded = matches!(name, Some("roundRect" | "round2DiagRect"));
        item.diagonal_corners = name == Some("round2DiagRect");
        if item.rounded {
            item.radius = child(geom, "avLst")
                .and_then(|n| child(n, "gd"))
                .and_then(|n| attr(n, "fmla")?.strip_prefix("val ")?.parse::<i32>().ok())
                .map_or(1. / 6., |v| (v as f32 / 100000.).clamp(0., 0.5));
        }
        if matches!(
            name,
            Some("rightArrow" | "leftArrow" | "homePlate" | "bentArrow")
        ) {
            item.flip[0] ^= name == Some("leftArrow");
            let (w, h) = (item.rect[2] * size[0], item.rect[3] * size[1]);
            if w.is_finite() && h.is_finite() && w > 0. && h > 0. {
                item.outline = arrow(geom, w, h).into();
            }
        } else if matches!(name, Some("triangle" | "diamond")) {
            let points: &[[f32; 2]] = if name == Some("triangle") {
                &[[0.5, 0.], [1., 1.], [0., 1.]]
            } else {
                &[[0.5, 0.], [1., 0.5], [0.5, 1.], [0., 0.5]]
            };
            item.outline = std::iter::once(Outline::Move(points[0]))
                .chain(points[1..].iter().copied().map(Outline::Line))
                .chain(std::iter::once(Outline::Close))
                .collect();
        }
    }
    if let Some(path) = child(props, "custGeom") {
        if let Some(ops) = outline(path) {
            item.outline = ops.into();
        } else if item.picture.is_none() {
            // 不支持的自由路径不能用实心矩形盖住下层文字
            item.background = None;
            item.gradient = None;
            item.border = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bent_arrow_uses_short_side_and_keeps_square_or_curved_elbow() {
        let xml = r#"<prstGeom prst="bentArrow"><avLst>
            <gd name="adj1" fmla="val 12500"/><gd name="adj2" fmla="val 25000"/>
            <gd name="adj3" fmla="val 25000"/><gd name="adj4" fmla="val 0"/>
        </avLst></prstGeom>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let ops = arrow(doc.root_element(), 200., 100.);
        assert!(matches!(ops[2], Outline::Line([0.875, 0.1875])));
        assert!(matches!(ops[4], Outline::Line([1., 0.25])));
        assert!(matches!(ops[8], Outline::Line([0.0625, 1.])));
        assert!(matches!(ops.last(), Some(Outline::Close)));
        let doc = roxmltree::Document::parse(r#"<prstGeom prst="bentArrow"/>"#).unwrap();
        let ops = arrow(doc.root_element(), 100., 200.);
        assert_eq!(
            ops.iter()
                .filter(|o| matches!(o, Outline::Curve(_)))
                .count(),
            2
        );
    }

    #[test]
    fn rotated_group_window_samples_one_shared_picture() {
        let xml = r#"<grpSp><grpSpPr><xfrm><off x="0" y="0"/><ext cx="1000" cy="1000"/></xfrm>
            <blipFill><blip embed="photo"/></blipFill></grpSpPr><sp/></grpSp>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let mut item = Shape {
            rect: [0., 0., 1., 0.5],
            rotation: 90.,
            flip: [false, true],
            ..Default::default()
        };
        let node = child(doc.root_element(), "sp").unwrap();
        let pics = std::collections::HashMap::from([("photo".into(), 2)]);
        group_image(&mut item, node, [1000.; 2], &pics).unwrap();
        assert_eq!(item.picture, Some(2));
        assert_eq!(item.flip, [false; 2]);
        assert_eq!(item.rect, [0.25, -0.25, 0.5, 1.]);
        assert_eq!(item.crop, [0.25, -0.25, 0.25, 0.25]);
    }
}
