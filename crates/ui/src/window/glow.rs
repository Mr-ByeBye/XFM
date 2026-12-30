use super::*;
use gpui::{
    Background, Bounds, Hsla, canvas, fill, linear_color_stop, linear_gradient, point, rgb, size,
};
use xfm_core::{PaneGlow, PaneHighlight};

// 仅给实际显示的双栏中的操作侧着色. 独占页和搜索结果不额外绘制
fn highlight(prefs: PaneGlow, active: PaneId, id: PaneId, dual: bool) -> Option<PaneHighlight> {
    (prefs.enabled && dual && active == id && id != PaneId::Results).then_some(prefs.style)
}

#[derive(Clone, Copy)]
pub(crate) struct United {
    tint: Hsla,
    base: Hsla,
    pub joint: Hsla,
    pub stroke: Hsla,
    pub accent: Hsla,
    shine: Hsla,
}

fn gradient(angle: f32, from: Hsla, to: Hsla) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    )
}

impl United {
    fn new(dark: bool) -> Self {
        let color = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        let tint = color(0xe3efff, 0x21354e);
        let base = color(0xf4f9ff, 0x1c2837);
        Self {
            tint,
            base,
            joint: base.blend(tint.opacity(0.72)),
            stroke: color(0x89afd9, 0x466d96),
            accent: color(0x1266cd, 0x73b4ff),
            shine: color(0x0d94db, 0x92d8ff),
        }
    }

    // 标签底边, 面板顶部的 2px 间隔与地址栏顶边共用同一颜色, 不改变布局和命中范围
    pub fn tab(self) -> Background {
        gradient(180., self.tint, self.joint)
    }
    pub fn address(self) -> Background {
        gradient(180., self.joint, self.base)
    }
    pub fn indicator(self, vertical: bool) -> Background {
        gradient(if vertical { 180. } else { 90. }, self.accent, self.shine)
    }
    pub fn footer(self, p: theme::Palette) -> Background {
        gradient(0., p.chrome.blend(self.tint.opacity(0.75)), p.header)
    }
}

impl Workspace {
    pub(crate) fn united_pane(&self, id: PaneId) -> Option<United> {
        let prefs = self.desktop.view.pane_glow;
        (prefs.style == PaneHighlight::United
            && highlight(prefs, self.active, id, self.dual_visible()).is_some())
        .then(|| United::new(self.palette.canvas.l < 0.5))
    }

    pub(super) fn with_pane_glow(&self, panel: Stateful<Div>, id: PaneId) -> Stateful<Div> {
        let prefs = self.desktop.view.pane_glow;
        let dark = self.palette.canvas.l < 0.5;
        let level = if dark { prefs.dark } else { prefs.light };
        if level == 0
            || prefs.style != PaneHighlight::Glow
            || highlight(prefs, self.active, id, self.dual_visible()).is_none()
        {
            return panel;
        }
        // 只在原有绘制帧上叠加四条窄边, 不分配离屏纹理, 不参与命中测试
        // 分隔线绘制在面板之上, 右栏或下栏的第一列或行需要给它留出位置
        let below = self.stacked && id == PaneId::Right;
        let beside = !self.stacked && id == PaneId::Right;
        let sidebar_edge = self.sidebar_visible && !self.sidebar_right() && !beside;
        let layer = canvas(
            |_, _, _| (),
            move |area, _, window, _| paint_glow(area, dark, level.min(100) as f32 / 100., window),
        )
        .absolute()
        .top(if below { px(1.) } else { px(0.) })
        .left(if beside || sidebar_edge {
            px(1.)
        } else {
            px(0.)
        })
        .bottom_0()
        .right_0();
        panel.relative().child(layer)
    }
}

fn paint_glow(area: Bounds<Pixels>, dark: bool, level: f32, window: &mut Window) {
    let (rgb_value, edge, near, soft, depth) = if dark {
        (0x5ba9ff, 0.90, 0.36, 0.14, 8.)
    } else {
        (0x056aeb, 0.92, 0.29, 0.13, 6.)
    };
    let color = Hsla::from(rgb(rgb_value));
    let width = area.size.width;
    let height = area.size.height;
    if width < px(2. * depth) || height < px(2. * depth) {
        return;
    }
    let start = area.origin;
    // 最外层 1px 保留清晰轮廓, 内侧分两段衰减, 边角自然叠加
    for (offset, thickness, from, to) in [
        (0., 1., edge, edge),
        (1., 2., near, soft),
        (3., depth - 3., soft, 0.),
    ] {
        let d = px(offset);
        let t = px(thickness);
        let vertical = size(t, height - px(2.));
        let horizontal = size(width, t);
        for (origin, extent, angle) in [
            (point(start.x, start.y + d), horizontal, 180.),
            (point(start.x, start.y + height - d - t), horizontal, 0.),
            (point(start.x + d, start.y + px(1.)), vertical, 90.),
            (
                point(start.x + width - d - t, start.y + px(1.)),
                vertical,
                270.,
            ),
        ] {
            let gradient = linear_gradient(
                angle,
                linear_color_stop(color.opacity(from * level), 0.),
                linear_color_stop(color.opacity(to * level), 1.),
            );
            window.paint_quad(fill(Bounds::new(origin, extent), gradient));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_follows_the_active_side_and_respects_existing_switch() {
        for style in [PaneHighlight::United, PaneHighlight::Glow] {
            let mut prefs = PaneGlow {
                style,
                ..Default::default()
            };
            for side in [PaneId::Left, PaneId::Right] {
                assert_eq!(highlight(prefs, side, side, true), Some(style));
                assert_eq!(highlight(prefs, side, side.other(), true), None);
                assert_eq!(highlight(prefs, side, side, false), None);
            }
            assert_eq!(
                highlight(prefs, PaneId::Results, PaneId::Results, true),
                None
            );
            prefs.enabled = false;
            assert_eq!(highlight(prefs, PaneId::Right, PaneId::Right, true), None);
        }
    }

    #[test]
    fn joined_colors_are_opaque_and_follow_the_theme() {
        for dark in [false, true] {
            let c = United::new(dark);
            assert!(c.joint.is_opaque());
            assert!(c.joint.l > c.tint.l.min(c.base.l));
            assert!(c.joint.l < c.tint.l.max(c.base.l));
            assert_eq!(c.accent.l > c.joint.l, dark);
        }
    }
}
