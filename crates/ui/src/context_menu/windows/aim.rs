use gpui::{Bounds, Pixels, Point, px};

pub(super) fn entering(origin: Point<Pixels>, pos: Point<Pixels>) -> bool {
    let dy = pos.y - origin.y;
    dy >= px(16.) && dy <= px(32.) && pos.x - origin.x >= px(8.)
}

// 只看同一层内的跨行位移. 首次落点, 停留, 远离和越过目标均不预取
pub(super) fn nearing(old: Option<(usize, usize)>, row: usize, target: usize) -> bool {
    let Some((0, from)) = old else { return false };
    (1..=8).contains(&row.abs_diff(target))
        && ((from < row && row < target) || (from > row && row > target))
}

/// 用一小段实际位移判断方向, 避免高回报率鼠标在行边缘只有 1px 的采样差.
#[derive(Default)]
pub(super) struct Aim {
    sample: Option<(usize, Point<Pixels>)>,
    previous: Option<Point<Pixels>>,
}

impl Aim {
    pub(super) fn leaving_down(&self, to: Point<Pixels>, bottom: Pixels) -> bool {
        let remaining = bottom - to.y;
        remaining >= px(0.)
            && remaining <= px(5.)
            && self.previous.is_some_and(|from| {
                let dy = to.y - from.y;
                dy >= px(4.) && (to.x - from.x).abs() <= dy * 2.
            })
    }

    pub(super) fn approaching(
        &mut self,
        level: usize,
        to: Point<Pixels>,
        child: Option<Bounds<Pixels>>,
    ) -> bool {
        let Some((n, last)) = self.sample.filter(|(n, _)| *n == level) else {
            self.sample = Some((level, to));
            self.previous = None;
            return false;
        };
        let far = |from: Point<Pixels>| (to.x - from.x).abs().max((to.y - from.y).abs()) >= px(5.);
        let from = if far(last) {
            // 大跨度跳入行内后不能沿用上一次方向, 否则原地转向也会被延迟.
            self.previous =
                ((to.x - last.x).abs().max((to.y - last.y).abs()) <= px(12.)).then_some(last);
            self.sample = Some((n, to));
            last
        } else {
            self.previous.unwrap_or(last)
        };
        child.is_some_and(|bounds| aiming_at(from, to, bounds))
    }
}

// 将移动方向投影到子菜单靠近指针的边. 处理贴底向上展开,靠右向左展开的情况.
// 纵向扫过,轻微横向抖动或反向移出时直接换行, 不创建定时器.
fn aiming_at(from: Point<Pixels>, to: Point<Pixels>, child: Bounds<Pixels>) -> bool {
    let edge = if from.x < child.left() {
        child.left()
    } else if from.x > child.right() {
        child.right()
    } else {
        return false;
    };
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    if dx.abs() < px(2.) || dx.abs() * 3. < dy.abs() {
        return false;
    }
    let scale = f32::from(edge - from.x) / f32::from(dx);
    let y = from.y + dy * scale;
    scale >= 1. && child.top() - px(6.) <= y && y <= child.bottom() + px(6.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn approaching_bottom_does_not_fire_on_a_horizontal_move_or_jitter() {
        let aim = Aim {
            previous: Some(point(px(48.), px(50.))),
            ..Default::default()
        };
        assert!(aim.leaving_down(point(px(50.), px(57.)), px(60.)));
        for (x, y) in [(51., 51.), (50., 54.), (68., 57.), (50., 61.)] {
            assert!(!aim.leaving_down(point(px(x), px(y)), px(60.)));
        }
    }

    #[test]
    fn entry_requires_deliberate_motion_from_the_menu_origin() {
        let at = point(px(100.), px(100.));
        assert!(entering(at, point(px(145.), px(118.))));
        for (x, y) in [
            (100., 100.),
            (102., 117.),
            (150., 109.),
            (150., 91.),
            (150., 140.),
        ] {
            assert!(!entering(at, point(px(x), px(y))));
        }
    }

    #[test]
    fn prefetch_only_when_approaching_nearby_root_entry() {
        assert!(nearing(Some((0, 4)), 5, 10));
        assert!(nearing(Some((0, 15)), 12, 10));
        for old in [
            None,
            Some((1, 4)),
            Some((0, 6)),
            Some((0, 5)),
            Some((0, 12)),
        ] {
            assert!(!nearing(old, 5, 10));
        }
        assert!(nearing(Some((0, 1)), 4, 10));
        assert!(nearing(Some((0, 1)), 2, 10));
        assert!(!nearing(Some((0, 0)), 1, 10));
        assert!(nearing(Some((0, 19)), 18, 10));
        assert!(!nearing(Some((0, 20)), 19, 10));
        assert!(!nearing(Some((0, 9)), 10, 10));
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }
    fn menu(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(at(x, y), size(px(240.), px(400.)))
    }

    #[test]
    fn vertical_sweep_never_waits_for_open_submenu() {
        let child = menu(502., 370.);
        for y in [580., 642.] {
            for dx in [-5., 0., 1., 4.] {
                assert!(!aiming_at(at(345., 615.), at(345. + dx, y), child));
                assert!(!aiming_at(at(493., 615.), at(493. + dx, y), child));
            }
        }
    }

    #[test]
    fn protect_diagonal_crossing_only_towards_visible_edge() {
        let right = menu(502., 370.);
        assert!(aiming_at(at(345., 615.), at(410., 580.), right));
        assert!(aiming_at(at(345., 615.), at(410., 642.), right));
        assert!(!aiming_at(at(410., 580.), at(408., 579.), right));
        assert!(!aiming_at(at(345., 615.), at(375., 580.), menu(502., 597.)));
        let left = menu(20., 370.);
        assert!(aiming_at(at(410., 615.), at(345., 580.), left));
        assert!(!aiming_at(at(410., 615.), at(450., 580.), left));
    }
    #[test]
    fn jump_to_branch_then_move_straight_out() {
        let mut aim = Aim::default();
        aim.approaching(0, at(300., 560.), None);
        aim.approaching(0, at(450., 604.), None);
        assert!(!aim.approaching(0, at(450., 600.), Some(menu(502., 370.))));
    }

    #[test]
    fn high_rate_diagonal_then_vertical_and_return_from_child() {
        let mut aim = Aim::default();
        let child = Some(menu(502., 370.));
        for i in 0..15 {
            aim.approaching(0, at(345. + i as f32, 615. - i as f32), child);
        }
        assert!(aim.approaching(0, at(360., 600.), child));
        assert!(aim.approaching(0, at(361., 599.), child));
        assert!(!aim.approaching(0, at(361., 590.), child));
        assert!(!aim.approaching(1, at(520., 588.), None));
        assert!(!aim.approaching(0, at(440., 570.), child));
    }
}
