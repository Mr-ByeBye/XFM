use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TouchPhase};

/// 只从明确的触摸起点累计, 松手后的惯性事件不能再次翻页
#[derive(Default)]
pub(crate) struct HistorySwipe {
    travel: Option<(f32, f32)>,
}

impl HistorySwipe {
    pub(crate) fn update(&mut self, event: &ScrollWheelEvent, available: bool) -> Option<bool> {
        match event.touch_phase {
            TouchPhase::Started => self.travel = Some((0., 0.)),
            TouchPhase::Ended => {
                self.travel = None;
                return None;
            }
            TouchPhase::Moved => {}
        }
        let (x, y) = self.travel.take()?;
        if !available || event.modifiers != Modifiers::default() {
            return None;
        }
        let ScrollDelta::Pixels(delta) = event.delta else {
            return None;
        };
        let x = x + f32::from(delta.x);
        let y = y + f32::from(delta.y).abs();
        if y >= 10. && y * 2. >= x.abs() {
            return None;
        }
        if x.abs() >= 80. {
            return Some(x < 0.);
        }
        self.travel = Some((x, y));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    fn motion(x: f32, y: f32) -> ScrollWheelEvent {
        ScrollWheelEvent {
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        }
    }
    fn start() -> ScrollWheelEvent {
        ScrollWheelEvent {
            touch_phase: TouchPhase::Started,
            ..motion(0., 0.)
        }
    }
    #[test]
    fn one_step_per_gesture_and_no_momentum() {
        let mut swipe = HistorySwipe::default();
        for dir in [1., -1.] {
            assert_eq!(swipe.update(&start(), true), None);
            assert_eq!(swipe.update(&motion(45. * dir, 1.), true), None);
            assert_eq!(swipe.update(&motion(42. * dir, 2.), true), Some(dir < 0.));
            assert_eq!(swipe.update(&motion(120. * dir, 0.), true), None);
        }
    }
    #[test]
    fn scroll_zoom_and_interrupted_gestures_do_not_navigate() {
        for (event, available) in [
            (motion(90., 0.), false),
            (motion(3., 18.), true),
            (
                ScrollWheelEvent {
                    modifiers: Modifiers {
                        control: true,
                        ..Default::default()
                    },
                    ..motion(100., 0.)
                },
                true,
            ),
            (
                ScrollWheelEvent {
                    delta: ScrollDelta::Lines(point(100., 0.)),
                    ..motion(0., 0.)
                },
                true,
            ),
            (
                ScrollWheelEvent {
                    touch_phase: TouchPhase::Ended,
                    ..motion(0., 0.)
                },
                true,
            ),
        ] {
            let mut swipe = HistorySwipe::default();
            swipe.update(&start(), true);
            assert_eq!(swipe.update(&event, available), None);
            assert_eq!(swipe.update(&motion(100., 0.), true), None);
        }
    }
}
