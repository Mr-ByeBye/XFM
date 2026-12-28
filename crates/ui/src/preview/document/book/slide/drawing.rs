use gpui::{
    Background, Bounds, PathBuilder, Pixels, Window, linear_color_stop, linear_gradient, point, px,
    rgba,
};
use xfm_preview::document::{Outline, Shape};

pub(super) fn background(item: &Shape) -> Option<Background> {
    let color = |rgb: u32, alpha: f32| rgba((rgb << 8) | (255. * alpha).round() as u32);
    if let Some(gradient) = item.gradient {
        let [start, end] = gradient
            .stops
            .map(|(v, a, p)| linear_color_stop(color(v, a), p));
        let mut angle = gradient.angle;
        if item.flip[0] {
            angle = 180. - angle;
        }
        if item.flip[1] {
            angle = -angle;
        }
        Some(linear_gradient(
            (angle + 90. + item.rotation).rem_euclid(360.),
            start,
            end,
        ))
    } else {
        item.background.map(|v| color(v, item.opacity).into())
    }
}

// GPUI 按线长逐段展开虚线. 用控制多边形长度的上界限制分段数, 过长时保留实线
fn dash_budget(ops: &[Outline], w: f32, h: f32, stroke: f32) -> bool {
    let mut remaining = stroke * 5. * 2048.;
    if ops.is_empty() {
        return 2. * (w + h) <= remaining;
    }
    let mut start = [0.; 2];
    let mut last = start;
    for op in ops {
        let points: &[[f32; 2]] = match op {
            Outline::Move(p) => {
                start = *p;
                last = *p;
                continue;
            }
            Outline::Line(p) => std::slice::from_ref(p),
            Outline::Curve(v) => v,
            Outline::Close => std::slice::from_ref(&start),
        };
        for &p in points {
            remaining -= (p[0] - last[0]).abs() * w + (p[1] - last[1]).abs() * h;
            if remaining < 0. {
                return false;
            }
            last = p;
        }
    }
    true
}

pub(super) fn path(item: &Shape, b: Bounds<Pixels>, scale: f32, window: &mut Window) {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    if w <= 0. || h <= 0. || w.max(h) > 16384. {
        return;
    }
    let mut cap = None;
    let (mut path, fill) = if let Some(fill) = background(item) {
        (PathBuilder::fill(), fill)
    } else if let Some((color, weight)) = item.border {
        let stroke = px((weight * scale).clamp(0.6, 120.));
        let mut builder = PathBuilder::stroke(stroke);
        if item.dashed && dash_budget(&item.outline, w, h, stroke.into()) {
            builder = builder.dash_array(&[stroke * 3., stroke * 2.]);
        } else if item.round_cap
            && let (Some(Outline::Move(a)), Some(Outline::Line(b))) =
                (item.outline.first(), item.outline.last())
        {
            cap = Some(([*a, *b], stroke));
        }
        (builder, gpui::rgb(color).into())
    } else {
        return;
    };
    let (sin, cos) = item.rotation.to_radians().sin_cos();
    let at = |[x, y]: [f32; 2]| {
        let x = (x - 0.5) * w * if item.flip[0] { -1. } else { 1. };
        let y = (y - 0.5) * h * if item.flip[1] { -1. } else { 1. };
        point(
            b.left() + px(w * 0.5 + cos * x - sin * y),
            b.top() + px(h * 0.5 + sin * x + cos * y),
        )
    };
    if item.outline.is_empty() {
        let radius = if item.ellipse { 0.5 } else { item.radius };
        let x = if item.ellipse {
            0.5
        } else {
            radius * w.min(h) / w
        };
        let y = if item.ellipse {
            0.5
        } else {
            radius * w.min(h) / h
        };
        let (dx, dy) = (0.447715 * x, 0.447715 * y);
        path.move_to(at([x, 0.]));
        path.line_to(at([1. - x, 0.]));
        path.cubic_bezier_to(at([1., y]), at([1. - dx, 0.]), at([1., dy]));
        path.line_to(at([1., 1. - y]));
        path.cubic_bezier_to(at([1. - x, 1.]), at([1., 1. - dy]), at([1. - dx, 1.]));
        path.line_to(at([x, 1.]));
        path.cubic_bezier_to(at([0., 1. - y]), at([dx, 1.]), at([0., 1. - dy]));
        path.line_to(at([0., y]));
        path.cubic_bezier_to(at([x, 0.]), at([0., dy]), at([dx, 0.]));
        path.close();
    } else {
        for op in item.outline.iter() {
            match *op {
                Outline::Move(p) => path.move_to(at(p)),
                Outline::Line(p) => path.line_to(at(p)),
                Outline::Curve([a, b, c]) => path.cubic_bezier_to(at(c), at(a), at(b)),
                Outline::Close => path.close(),
            }
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, fill);
        if let Some((ends, stroke)) = cap {
            let radius = stroke / 2.;
            for p in ends {
                let bounds = Bounds::new(at(p) - point(radius, radius), gpui::size(stroke, stroke));
                window.paint_quad(gpui::fill(bounds, fill).corner_radii(radius));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excessive_dash_subdivisions_fall_back_to_a_solid_stroke() {
        let line = [Outline::Move([0., 0.]), Outline::Line([1., 1.])];
        assert!(dash_budget(&line, 1200., 800., 0.6));
        assert!(!dash_budget(&line, 16000., 16000., 0.6));
        let loop_path = [
            Outline::Move([0., 0.]),
            Outline::Curve([[3., 3.], [-2., -2.], [0., 0.]]),
        ];
        assert!(!dash_budget(&loop_path, 1200., 800., 0.6));
    }
}
