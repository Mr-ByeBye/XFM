use super::{session::Screen, view::HEIGHT};
use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use gpui_component::scroll::ScrollbarHandle;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, Mutex},
};

// GPUI 从顶部计算负像素偏移, vt100 从底部计算向上回看的行数
#[derive(Clone)]
pub(super) struct Scrollback {
    pub screen: Arc<Mutex<Screen>>,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

fn lines_from_bottom(len: usize, y: Pixels) -> usize {
    len.saturating_sub((-f32::from(y) / HEIGHT).round() as usize)
}

impl ScrollbarHandle for Scrollback {
    fn offset(&self) -> Point<Pixels> {
        let Ok(state) = self.screen.lock() else {
            return Point::default();
        };
        let grid = state.parser.screen();
        let top = grid.scrollback_len().saturating_sub(grid.scrollback());
        point(px(0.), px(-(top as f32) * HEIGHT))
    }
    fn set_offset(&self, pos: Point<Pixels>) {
        if let Ok(mut state) = self.screen.lock() {
            let grid = state.parser.screen_mut();
            let rows = lines_from_bottom(grid.scrollback_len(), pos.y);
            if grid.scrollback() != rows {
                grid.set_scrollback(rows);
                state.revision = state.revision.wrapping_add(1);
            }
        }
    }
    fn content_size(&self) -> Size<Pixels> {
        let Some(b) = self.bounds.get() else {
            return Size::default();
        };
        let len = self
            .screen
            .lock()
            .map_or(0, |s| s.parser.screen().scrollback_len());
        size(px(0.), b.size.height + px(len as f32 * HEIGHT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_from_top_to_latest_and_clamp() {
        assert_eq!(lines_from_bottom(2000, px(0.)), 2000);
        assert_eq!(lines_from_bottom(2000, px(-HEIGHT * 1000.)), 1000);
        assert_eq!(lines_from_bottom(2000, px(-HEIGHT * 2000.)), 0);
        assert_eq!(lines_from_bottom(20, px(-HEIGHT * 100.)), 0);
        assert_eq!(lines_from_bottom(0, px(0.)), 0);
    }
}
