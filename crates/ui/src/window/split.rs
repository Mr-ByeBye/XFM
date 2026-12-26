//! 分隔线覆盖两栏的公共边. 命中范围只影响鼠标, 不从列表可用宽度里扣除
use super::*;

pub(super) fn tab_widths(width: f32, preferred: u16, vertical: bool) -> (f32, f32, f32) {
    let max = (width - 210.).clamp(100., 320.);
    let extent = f32::from(preferred).clamp(100., max);
    let inner = if vertical {
        (width - extent).max(1.)
    } else {
        width
    };
    (extent, max, inner)
}

pub(super) fn widths(room: f32, side_by_side: bool, split: f32) -> [f32; 2] {
    if !side_by_side {
        return [room, room];
    }
    let min = theme::MIN_PANE.min(room / 2.);
    let left = (room * split).clamp(min, room - min);
    [left, room - left]
}

pub(super) fn ratio(extent: f32, total: f32, minimum: f32) -> f32 {
    if total <= minimum * 2. {
        return 0.5;
    }
    extent.clamp(minimum, total - minimum) / total
}

fn rule(mut area: gpui::Bounds<Pixels>, stacked: bool, scale: f32) -> gpui::Bounds<Pixels> {
    let snap = |at: Pixels| (at * scale).round() / scale;
    let stroke = px(1. / scale);
    if stacked {
        area.origin.y = snap(area.top());
        area.size.height = stroke;
    } else {
        area.origin.x = snap(area.left());
        area.size.width = stroke;
    }
    area
}

pub(super) fn overlay(
    handle: Stateful<Div>,
    stacked: bool,
    border: gpui::Hsla,
    interactive: bool,
    cx: &Context<Workspace>,
) -> Stateful<Div> {
    let accent = gpui_component::Theme::global(cx).primary;
    // 先让布局引擎对齐公共边, 再画线. 从已取整的奇数像素手柄反推中心会偏移 1px
    let half = theme::DIVIDER * 0.5;
    let inset = gpui::Edges {
        left: if stacked { px(0.) } else { half },
        top: if stacked { half } else { px(0.) },
        ..Default::default()
    };
    handle
        .when(interactive, |d| {
            d.occlude().on_hover(cx.listener(|_, _, _, cx| cx.notify()))
        })
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |area, (), window, _| {
                    let color =
                        if interactive && area.extend(inset).contains(&window.mouse_position()) {
                            accent
                        } else {
                            border
                        };
                    let line = rule(area, stacked, window.scale_factor());
                    window.paint_quad(gpui::fill(line, color));
                },
            )
            .absolute()
            .left(inset.left)
            .top(inset.top)
            .right_0()
            .bottom_0(),
        )
}

/// 外层只定位公共边, 内层向两侧扩展命中区. 避免布局分别取整两个正偏移
pub(crate) fn anchor(handle: Stateful<Div>, stacked: bool) -> Div {
    let offset = -theme::DIVIDER * 0.5;
    let edge = div().absolute();
    if stacked {
        edge.left_0()
            .w_full()
            .h(px(0.))
            .child(handle.absolute().top(offset).left_0())
    } else {
        edge.top_0()
            .h_full()
            .w(px(0.))
            .child(handle.absolute().left(offset).top_0())
    }
}

/// 最后绘制手柄, 不让停靠面板的滚动内容遮住分隔线
pub(super) fn dock(handle: Stateful<Div>, side: xfm_core::ToolPosition, extent: f32) -> Div {
    use xfm_core::ToolPosition::*;
    let handle = anchor(handle, side == Bottom);
    match side {
        Left => handle.left(px(extent)),
        Right => handle.right(px(extent)),
        Bottom => handle.bottom(px(extent)),
        Auto => handle.invisible(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, point, size};

    #[test]
    fn tab_rail_and_content_fill_the_pane_after_resize_and_layout_changes() {
        for width in [310., 350., 398.5, 530., 831.25] {
            for preferred in [0, 100, 160, 319, 500] {
                let (rail, max, body) = tab_widths(width, preferred, true);
                assert_eq!(rail + body, width);
                assert!(body >= 210. && (100. ..=320.).contains(&max));
                assert_eq!(rail, f32::from(preferred).clamp(100., max));
                assert_eq!(tab_widths(width, preferred, false).2, width);
            }
        }
    }

    #[test]
    fn split_and_drag_use_all_of_the_available_space() {
        for room in [0., 580., 700., 723.5, 993., 1600.] {
            for split in [0.1, 0.4, 0.5, 0.67, 0.9] {
                let [l, r] = widths(room, true, split);
                assert_eq!(l + r, room);
                assert!(l.min(r) >= theme::MIN_PANE.min(room / 2.));
                let ratio = ratio(l, room, theme::MIN_PANE);
                assert!((widths(room, true, ratio)[0] - l).abs() < 0.001);
                assert_eq!(widths(room, false, split), [room; 2]);
            }
        }
    }

    #[test]
    fn line_is_a_single_aligned_device_pixel_in_either_orientation() {
        for dpi in [1., 1.25, 1.5, 1.75, 2.] {
            let area = Bounds::new(
                point(px(40.44), px(79.2)),
                size(theme::DIVIDER, theme::DIVIDER),
            );
            for stacked in [true, false] {
                let line = rule(area, stacked, dpi);
                let (at, width) = if stacked {
                    (line.top(), line.size.height)
                } else {
                    (line.left(), line.size.width)
                };
                assert!((width * dpi - px(1.)).abs() < px(0.001));
                assert!((at * dpi - (at * dpi).round()).abs() < px(0.001));
                let edge = if stacked { area.top() } else { area.left() };
                assert!((at * dpi - (edge * dpi).round()).abs() < px(0.001));
            }
        }
    }
}
