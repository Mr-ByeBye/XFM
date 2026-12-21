use super::*;
use ToolPosition::{Auto, Bottom, Left, Right};

#[derive(Clone, Copy)]
pub(in crate::window) struct Dock {
    pub page: ToolPage,
    pub side: ToolPosition,
    pub extent: f32,
    pub min: f32,
    pub max: f32,
}

pub(in crate::window) struct Docks {
    pub slots: [Option<Dock>; 3],
    pub center: f32,
}

impl ToolPage {
    pub(in crate::window) fn position(self, positions: ToolPositions) -> ToolPosition {
        match self {
            Self::Collection => positions.collection,
            Self::Results => positions.results,
            Self::Terminal(_) => positions.terminal,
        }
    }

    pub(super) fn place(self, opts: &mut ToolbarSettings, side: ToolPosition) {
        let mut positions = opts.positions();
        match self {
            Self::Collection => positions.collection = side,
            Self::Results => positions.results = side,
            Self::Terminal(_) => positions.terminal = side,
        }
        opts.tool_positions = Some(positions);
    }
}

impl ToolPanel {
    pub(in crate::window) fn resolve(
        &mut self,
        positions: ToolPositions,
        stacked_dual: bool,
        sidebar_right: bool,
    ) {
        self.positions = positions;
        self.auto = if !stacked_dual {
            Bottom
        } else if sidebar_right {
            Left
        } else {
            Right
        };
    }

    pub(in crate::window) fn side(&self, page: ToolPage) -> ToolPosition {
        match page.position(self.positions) {
            Auto => self.auto,
            side => side,
        }
    }

    pub(in crate::window) fn page_on(&self, side: ToolPosition) -> Option<ToolPage> {
        if self.maximized {
            return self.current().filter(|&p| self.side(p) == side);
        }
        self.recent
            .iter()
            .rev()
            .copied()
            .find(|&p| self.side(p) == side)
    }

    pub(in crate::window) fn geometry(
        &self,
        opts: &ToolbarSettings,
        dual: bool,
        stacked: bool,
        width: f32,
        height: f32,
    ) -> Docks {
        let mut docks = Docks {
            slots: [None; 3],
            center: width,
        };
        if !self.visible {
            return docks;
        }
        let left = self.page_on(Left);
        let right = self.page_on(Right);
        let count = usize::from(left.is_some()) + usize::from(right.is_some());
        if count > 0 && !self.maximized {
            let available = width.max(0.);
            let reserve: f32 = if dual && !stacked { 620. } else { 350. };
            // 窗口变窄时仅压缩本帧尺寸, 保留用户拖动过的宽度
            let min = 260_f32.min(available * 0.58 / count as f32);
            let budget = (available - reserve).max(min * count as f32);
            let mut widths = [
                left.map_or(0., |_| f32::from(opts.tools_left_width).max(min)),
                right.map_or(0., |_| f32::from(opts.results_width).max(min)),
            ];
            let total = widths[0] + widths[1];
            if total > budget {
                let floor = min * count as f32;
                let scale = (budget - floor) / (total - floor);
                for w in &mut widths {
                    if *w > min {
                        *w = min + (*w - min) * scale;
                    }
                }
            }
            docks.center = (available - widths[0] - widths[1]).max(0.);
            for (i, (side, page)) in [(Left, left), (Right, right)].into_iter().enumerate() {
                docks.slots[i] = page.map(|page| Dock {
                    page,
                    side,
                    min,
                    extent: widths[i],
                    max: (budget - widths[1 - i]).max(min),
                });
            }
        }
        if let Some(page) = self
            .page_on(Bottom)
            .or_else(|| self.current().filter(|_| self.maximized))
        {
            let max = (height - if dual && stacked { 300. } else { 165. }).max(108.);
            docks.slots[2] = Some(Dock {
                page,
                side: self.side(page),
                extent: f32::from(opts.results_height).clamp(108., max),
                min: 108.,
                max,
            });
        }
        docks
    }
}
