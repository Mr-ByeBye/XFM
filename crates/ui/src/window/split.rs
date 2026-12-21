//! 分隔线覆盖两栏的公共边. 命中范围只影响鼠标, 不从列表可用宽度里扣除
use super::*;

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
        area.origin.y = snap(area.center().y);
        area.size.height = stroke;
    } else {
        area.origin.x = snap(area.center().x);
        area.size.width = stroke;
    }
    area
}

pub(super) fn overlay(
    handle: Stateful<Div>,
    stacked: bool,
    border: gpui::Hsla,
    cx: &Context<Workspace>,
) -> Stateful<Div> {
    let accent = gpui_component::Theme::global(cx).primary;
    let handle = if stacked {
        handle.h(theme::DIVIDER).w_full().cursor_row_resize()
    } else {
        handle.w(theme::DIVIDER).h_full().cursor_col_resize()
    };
    handle
        .occlude()
        .on_hover(cx.listener(|_, _, _, cx| cx.notify()))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |area, (), window, _| {
                    let color = if area.contains(&window.mouse_position()) {
                        accent
                    } else {
                        border
                    };
                    let line = rule(area, stacked, window.scale_factor());
                    window.paint_quad(gpui::fill(line, color));
                },
            )
            .size_full(),
        )
}

/// 最后绘制手柄, 不让停靠面板的滚动内容遮住分隔线
pub(super) fn dock(
    handle: Stateful<Div>,
    side: xfm_core::ToolPosition,
    extent: f32,
) -> Stateful<Div> {
    use xfm_core::ToolPosition::*;
    let offset = px(extent) - theme::DIVIDER * 0.5;
    let handle = handle.absolute();
    match side {
        Left => handle.left(offset).top_0(),
        Right => handle.right(offset).top_0(),
        Bottom => handle.bottom(offset).left_0(),
        Auto => handle.invisible(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, point, size};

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
            }
        }
    }
}
