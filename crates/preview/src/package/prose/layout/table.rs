//! 将表格框内的网格投影到同一张幻灯片, 不把跨行和跨列的后续格再画一遍
use super::{Budget, Node, Shape, Theme, attr, child, enabled, grouped, number, text};

fn edges<'a>(nodes: impl Iterator<Item = Node<'a, 'a>>, key: &str) -> Option<Vec<f32>> {
    let mut edges = vec![0.];
    let mut total = 0.;
    for n in nodes {
        let width = number(n, key)?;
        if width <= 0. || width > 1e10 || edges.len() > 256 {
            return None;
        }
        total += width;
        edges.push(total);
    }
    if total <= 0. {
        return None;
    }
    for v in &mut edges {
        *v /= total;
    }
    Some(edges)
}

pub(super) fn add(
    frame: Node<'_, '_>,
    table: Node<'_, '_>,
    size: [f32; 2],
    theme: &Theme,
    budget: &mut Budget,
    shapes: &mut Vec<Shape>,
) -> Option<()> {
    let [x, y, w, h] = grouped(frame, child(frame, "xfrm")?, size)?;
    let rows = || table.children().filter(|r| r.has_tag_name("tr"));
    let cols = child(table, "tblGrid")?
        .children()
        .filter(|n| n.has_tag_name("gridCol"));
    let xs = edges(cols, "w")?;
    let ys = edges(rows(), "h")?;
    let props = child(table, "tblPr");
    let header = enabled(props.and_then(|v| attr(v, "firstRow")));
    let banded = enabled(props.and_then(|v| attr(v, "bandRow")));
    let style = props
        .and_then(|n| child(n, "tableStyleId"))
        .and_then(|n| n.text());
    let accent = theme.accent();
    let tint = |percent: u32| {
        [16, 8, 0].into_iter().fold(0u32, |c, shift| {
            (c << 8) | ((((accent >> shift) & 255) * percent + 255 * (100 - percent) + 50) / 100)
        })
    };
    for (row, tr) in rows().enumerate() {
        for (col, tc) in tr.children().filter(|v| v.has_tag_name("tc")).enumerate() {
            if enabled(attr(tc, "hMerge")) || enabled(attr(tc, "vMerge")) {
                continue;
            }
            let span = |key| {
                attr(tc, key)
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 256)
            };
            let width = xs.get(col + span("gridSpan"))? - xs[col];
            let height = ys.get(row + span("rowSpan"))? - ys[row];
            let first = header && row == 0;
            let cell = child(tc, "tcPr");
            let fill = cell.and_then(|n| theme.fill(n)).or_else(|| {
                if style.is_none() || cell.is_some_and(|n| child(n, "noFill").is_some()) {
                    return None;
                }
                Some(if first {
                    accent
                } else if banded && row % 2 == usize::from(header) {
                    tint(24)
                } else {
                    tint(12)
                })
            });
            let mut item = Shape {
                rect: [x + w * xs[col], y + h * ys[row], w * width, h * height],
                background: fill,
                opacity: 1.,
                border: Some(if style.is_some() {
                    (0xffffff, 1.)
                } else {
                    (0xbfc5ce, 0.75)
                }),
                insets: [7.2, 3.6, 7.2, 3.6],
                ..Default::default()
            };
            if let Some(body) = child(tc, "txBody") {
                text::read(
                    &mut item,
                    body,
                    theme,
                    18.,
                    if first && fill.is_some() { 0xffffff } else { 0 },
                    first,
                    &mut budget.fonts,
                )?;
            }
            if let Some(tc) = cell {
                for (i, name) in ["marL", "marT", "marR", "marB"].into_iter().enumerate() {
                    if let Some(v) = number(tc, name) {
                        item.insets[i] = (v / 12700.).clamp(0., 100.);
                    }
                }
                item.middle |= attr(tc, "anchor") == Some("ctr");
                item.bottom |= attr(tc, "anchor") == Some("b");
            }
            budget.push(shapes, item)?;
        }
    }
    Some(())
}
