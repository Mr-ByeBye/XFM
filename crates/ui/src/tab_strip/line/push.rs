use super::*;

// 一旦明确横拖, 下拖或拖远就交回原排序和分离逻辑, 不因回程意外收起
#[derive(Debug, PartialEq, Eq)]
pub(in crate::tab_strip) enum Push {
    Waiting,
    Drag,
    Cancel,
    Ready,
}
impl Push {
    pub(in crate::tab_strip) fn start(grouped: bool) -> Self {
        if grouped { Self::Waiting } else { Self::Drag }
    }

    pub(in crate::tab_strip) fn ready(&self) -> bool {
        *self == Self::Ready
    }
    pub(in crate::tab_strip) fn captured(&self) -> bool {
        matches!(self, Self::Cancel | Self::Ready)
    }

    pub(in crate::tab_strip) fn track(
        &mut self,
        origin: Point<Pixels>,
        cursor: Point<Pixels>,
    ) -> bool {
        if *self == Self::Drag {
            return false;
        }
        let dx = (origin.x - cursor.x).abs();
        let up = origin.y - cursor.y;
        *self =
            if up > px(42.) || dx > px(16.) || up < -px(5.) || (*self == Self::Waiting && up <= dx)
            {
                Self::Drag
            } else if up >= px(12.) && up > dx {
                Self::Ready
            } else {
                Self::Cancel
            };
        self.captured()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_push_can_be_cancelled_but_reordering_never_becomes_a_push() {
        let pos = |x, y| gpui::point(px(x), px(y));
        let mut p = Push::start(true);
        let start = pos(40., 60.);
        assert!(p.track(start, pos(43., 48.)) && p.ready());
        assert!(p.track(start, start) && !p.ready());
        for destination in [pos(49., 57.), pos(39., 70.), pos(40., 12.)] {
            let mut d = Push::start(true);
            assert!(!d.track(start, destination));
            assert!(!d.track(start, pos(42., 44.)));
        }
        assert!(!Push::start(false).track(start, pos(41., 40.)));
    }
}
