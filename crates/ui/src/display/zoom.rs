//! 图标尺寸,视图类型和菜单顺序各自独立. 只有显式切换视图才改变布局类型.
use super::{Display, Grid};
use crate::{
    tab::DirectoryTab,
    theme,
    window::{PaneId, Workspace},
};
use gpui::{Context, Pixels, ScrollDelta, ScrollHandle, ScrollWheelEvent, Window, point, px};
use std::time::{Duration, Instant};
use xfm_core::DirectoryView;

// 当前 Windows 后端最多请求 192px 缩略图. 相邻尺寸尽量共用缓存键.
// 旧配置保存像素值, 新档位用高位区分, 避免 15px 等基准反算百分比时丢失精度
const PERCENT_FLAG: u16 = 1 << 15;
const PHOTO_SIZES: &[u16] = &[
    72, 88, 104, 120, 140, 160, 192, 224, 256, 304, 360, 432, 512,
];
const SIZES: &[u16] = &[
    12, 15, 20, 24, 28, 32, 36, 40, 44, 48, 52, 60, 68, 76, 88, 100, 116, 136, 160, 192,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scale {
    // 仅由 at_size 通过 STORED 的实际位置构造, 不直接接受会话里的编号.
    mode: u8,
    pub(super) size: u16,
    percent: u16,
}

// 缩放相对当前视图的默认尺寸计算, 与界面缩放及显示器 DPI 无关
pub(crate) fn zoom_percent(size: u16, base: u16) -> Option<u32> {
    let base = u32::from(base);
    let percent = (u32::from(size) * 100 + base / 2).checked_div(base)?;
    (percent != 100).then_some(percent)
}

impl Display {
    pub(crate) fn zoom_percent(self) -> Option<u32> {
        if let Self::Zoom(s) = self
            && s.percent != 0
        {
            return Some(u32::from(s.percent));
        }
        zoom_percent(self.icon_size() as u16, self.preset().icon_size() as u16)
    }

    // 旧会话已用 0..=6 表示七个视图. 菜单在中间插入新项不能改变这些编号.
    const STORED: [Self; 9] = [
        Self::Details,
        Self::List,
        Self::Small,
        Self::Large,
        Self::Tiles,
        Self::Thumbnails,
        Self::Preview,
        Self::Medium,
        Self::Photos,
    ];

    pub(crate) fn saved(self) -> Option<(u8, u16)> {
        let index = Self::STORED.iter().position(|m| *m == self.preset())?;
        let size = if let Self::Zoom(scale) = self {
            if scale.percent == 0 {
                scale.size
            } else {
                PERCENT_FLAG | scale.percent
            }
        } else {
            0
        };
        Some((index as u8, size))
    }

    pub(crate) fn restored(view: &DirectoryView) -> Self {
        Self::STORED
            .get(usize::from(view.mode))
            .map(|mode| {
                if view.icon_size & PERCENT_FLAG != 0 {
                    mode.at_percent(view.icon_size & !PERCENT_FLAG)
                } else {
                    mode.at_size(view.icon_size)
                }
            })
            .unwrap_or_default()
    }

    pub(crate) fn preset(self) -> Self {
        match self {
            Self::Zoom(scale) => Self::STORED[usize::from(scale.mode)],
            other => other,
        }
    }

    pub(crate) fn at_size(self, size: u16) -> Self {
        let preset = self.preset();
        if !(if preset == Self::Photos {
            PHOTO_SIZES
        } else {
            SIZES
        })
        .contains(&size)
            || preset.icon_size() == f32::from(size)
        {
            return preset;
        }
        // 详情和列表只有一列文件名. 给双栏窄窗口的盘符和容量信息保留空间.
        if (preset.details() || preset == Self::List) && size > 100 {
            return self;
        }
        let Some(mode) = Self::STORED.iter().position(|m| *m == preset) else {
            return preset;
        };
        Self::Zoom(Scale {
            mode: mode as u8,
            size,
            percent: 0,
        })
    }

    pub(crate) fn at_percent(self, percent: u16) -> Self {
        let base = self.preset();
        let Some((mode, _)) = base.saved() else {
            return base;
        };
        if percent == 100 || percent == 0 || !percent.is_multiple_of(10) {
            return base;
        }
        let edge = (base.icon_size() * f32::from(percent) / 100.).round() as u16;
        let (min, max) = if base == Self::Photos {
            (72, 512)
        } else if base.details() || base == Self::List {
            (12, 100)
        } else {
            (12, 192)
        };
        if !(min..=max).contains(&edge) {
            return base;
        }
        Self::Zoom(Scale {
            mode,
            size: edge,
            percent,
        })
    }

    fn percentage_step(self, up: bool) -> Self {
        let n = self.zoom_percent().unwrap_or(100) as u16;
        let next = if up {
            n / 10 * 10 + 10
        } else {
            n.saturating_sub(1) / 10 * 10
        };
        let mode = self.at_percent(next);
        if mode == self.preset() && next != 100 {
            self
        } else {
            mode
        }
    }

    pub(crate) fn step(self, up: bool) -> Self {
        let size = self.icon_size() as u16;
        let sizes = if self.preset() == Self::Photos {
            PHOTO_SIZES
        } else {
            SIZES
        };
        let next = if up {
            sizes.iter().find(|&&n| n > size)
        } else {
            sizes.iter().rev().find(|&&n| n < size)
        };
        next.map_or(self, |&n| self.at_size(n))
    }
}

#[test]
fn photos_keep_distinct_zoom_levels_and_existing_mode_numbers() {
    for &edge in PHOTO_SIZES {
        let mode = Display::Photos.at_size(edge);
        assert_eq!(mode.preset(), Display::Photos);
        assert_eq!(mode.icon_size(), edge as f32);
        let (preset, size) = mode.saved().unwrap();
        assert_eq!(preset, 8);
        assert_eq!(
            Display::restored(&xfm_core::DirectoryView {
                path: "sample".into(),
                mode: preset,
                photo_group: 2,
                icon_size: size,
                key: xfm_core::SortKey::Name,
                descending: false,
                extra: Default::default(),
                columns: vec![]
            }),
            mode
        );
    }
}
#[derive(Default)]
pub(crate) struct ZoomWheel {
    distance: f32,
    emitted: Option<(Instant, bool)>,
    last: Option<Instant>,
    top_item: Option<usize>,
}

impl ZoomWheel {
    fn list_turn(&mut self, delta: ScrollDelta, now: Instant, mac: bool) -> Option<bool> {
        let up = self.turn(delta, now)?;
        if mac
            && self.emitted.is_some_and(|(last, direction)| {
                direction == up && now.saturating_duration_since(last) < Duration::from_millis(85)
            })
        {
            return None;
        }
        self.emitted = Some((now, up));
        Some(up)
    }
    pub(crate) fn reflow(
        &mut self,
        old: Grid,
        new: Grid,
        top: Pixels,
        height: Pixels,
        count: usize,
        focus: Option<usize>,
    ) -> Pixels {
        let at = if let Some(index) = focus {
            self.top_item = None;
            anchor_offset(old, new, top, height, index)
        } else {
            self.top_offset(old, new, top)
        };
        let max = (new.height * count.div_ceil(new.cols) - height).max(px(0.));
        at.clamp(px(0.), max)
    }
    // 目标可能落在新首行的中间. 继续缩放时保留这一项, 避免每次都取第一列而向前漂移.
    fn top_offset(&mut self, old: Grid, new: Grid, top: Pixels) -> Pixels {
        let row = old.row(top);
        let first = row * old.cols;
        let index = self
            .top_item
            .filter(|&n| n / old.cols == row)
            .unwrap_or(first);
        self.top_item = Some(index);
        let fraction = f32::from(top - old.height * row) / f32::from(old.height);
        new.height * (index / new.cols) + new.height * fraction
    }

    // Windows 的系统滚动行数由用户决定. 常规整刻度只进一档, 触控板小位移合并.
    pub(crate) fn turn(&mut self, delta: ScrollDelta, now: Instant) -> Option<bool> {
        let dy = f32::from(delta.pixel_delta(theme::ROW).y);
        if !dy.is_finite() || dy == 0. {
            return None;
        }
        if self
            .last
            .is_none_or(|last| now.duration_since(last) > Duration::from_millis(260))
            || self.distance * dy < 0.
        {
            self.distance = 0.;
        }
        self.last = Some(now);
        self.distance += dy;
        let threshold = if delta.precise() {
            48.
        } else {
            f32::from(theme::ROW)
        };
        if self.distance.abs() < threshold {
            return None;
        }
        self.distance = 0.;
        Some(dy > 0.)
    }
}

impl Workspace {
    pub(crate) fn reset_zoom(&mut self, id: PaneId, win: &mut Window, cx: &mut Context<Self>) {
        let tab = self.panes[id.index()].tab_mut();
        let preset = tab.display.preset();
        tab.zoom_wheel = ZoomWheel::default();
        if preset != tab.display {
            self.apply_display(id, preset, false, win, cx);
            self.store_directory_view(id, None);
            self.remember(win);
        }
    }

    pub(crate) fn zoom_display(
        &mut self,
        id: PaneId,
        event: &ScrollWheelEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.desktop.view_zoom_wheel
            || id == PaneId::Results
            || event.modifiers.alt
            || event.modifiers.shift
            || event.modifiers.platform
            || self.privacy.active()
            || self.file_drag.is_some()
            || self
                .operations
                .inline_rename(self.active, self.pane(self.active).tab().id)
                .is_some()
        {
            return;
        }
        cx.stop_propagation();
        let tab = self.panes[id.index()].tab_mut();
        let Some(up) =
            tab.zoom_wheel
                .list_turn(event.delta, Instant::now(), cfg!(target_os = "macos"))
        else {
            return;
        };
        let mode = tab.display.percentage_step(up);
        if mode != tab.display {
            self.apply_display(id, mode, false, win, cx);
        }
    }
}

// 只检查可见区域内的焦点项, 避免滚轮反复在十万行中按路径查找.
// 选中项已经滚出屏幕时保留首行, 不跳回之前选择过的位置.
pub(super) fn restore_anchor(tab: &mut DirectoryTab, scroll: &ScrollHandle, next: Display) {
    let Some(list) = &tab.listing else { return };
    let size = scroll.bounds().size;
    let old = tab.display.grid(size.width.into());
    let new = next.grid(size.width.into());
    let top = -scroll.offset().y;
    let start = old.row(top) * old.cols;
    let end = ((old.row(top + size.height) + 1) * old.cols).min(list.order.len());
    let focus = tab
        .selection
        .cursor()
        .filter(|p| tab.selection.contains(p))
        .and_then(|path| {
            (start..end).find(|&i| list.entry(i).is_some_and(|entry| entry.path == path))
        });
    let header = |mode: Display| if mode.details() { theme::ROW } else { px(0.) };
    let height = (size.height + header(tab.display) - header(next)).max(px(1.));
    let at = tab
        .zoom_wheel
        .reflow(old, new, top, height, list.order.len(), focus);
    tab.scroll.0.borrow_mut().deferred_scroll_to_item = None;
    scroll.set_offset(point(px(0.), -at));
}

fn anchor_offset(old: Grid, new: Grid, top: Pixels, height: Pixels, index: usize) -> Pixels {
    let old_y = old.height * (index / old.cols) + old.height / 2. - top;
    let new_y = new.height * (index / new.cols);
    let inset = (old_y - new.height / 2.).clamp(px(0.), (height - new.height).max(px(0.)));
    new_y - inset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_zoom_is_relative_to_the_view_and_survives_restore() {
        for mode in Display::MODES {
            assert_eq!(mode.zoom_percent(), None);
        }
        for (mode, size, expected) in [
            (Display::Thumbnails, 116, 116),
            (Display::Thumbnails, 88, 88),
            (Display::Details, 20, 133),
            (Display::Large, 100, 192),
            (Display::Photos, 120, 75),
        ] {
            let zoomed = mode.at_size(size);
            let (index, saved_size) = zoomed.saved().unwrap();
            let restored = Display::restored(&saved(index, saved_size));
            assert_eq!(restored.zoom_percent(), Some(expected));
            assert_eq!(
                restored.at_size(mode.icon_size() as u16).zoom_percent(),
                None
            );
        }
    }

    #[test]
    fn station_footer_hides_the_default_and_rounds_each_size() {
        let base = xfm_core::ViewOptions::default().station_thumb_size;
        assert_eq!(zoom_percent(base, base), None);
        assert_eq!(zoom_percent(68, base), Some(50));
        assert_eq!(zoom_percent(116, base), Some(85));
        assert_eq!(zoom_percent(160, base), Some(118));
        assert_eq!(zoom_percent(192, base), Some(141));
    }

    #[test]
    fn percentage_round_trip_and_burst_limit() {
        let mut wheel = ZoomWheel::default();
        let start = Instant::now();
        let mut mode = Display::Details;
        for i in 0..14 {
            if let Some(up) = wheel.list_turn(
                ScrollDelta::Lines(point(0., 9.)),
                start + Duration::from_millis(4 * i),
                true,
            ) {
                mode = mode.percentage_step(up)
            }
        }
        assert_eq!(mode.zoom_percent(), Some(110));
        for base in Display::MODES.into_iter().chain([Display::Photos]) {
            let zoom = base.percentage_step(true).percentage_step(true);
            assert_eq!(zoom.zoom_percent(), Some(120));
            let (m, s) = zoom.saved().unwrap();
            assert_eq!(Display::restored(&saved(m, s)), zoom);
            assert_eq!(zoom.percentage_step(false).percentage_step(false), base);
        }
        assert_eq!(
            wheel.list_turn(
                ScrollDelta::Lines(point(0., -1.)),
                start + Duration::from_millis(60),
                true
            ),
            Some(false)
        );
    }

    fn saved(mode: u8, icon_size: u16) -> DirectoryView {
        DirectoryView {
            photo_group: 0,
            path: "view-fixture".into(),
            mode,
            icon_size,
            key: xfm_core::SortKey::Name,
            descending: false,
            extra: Default::default(),
            columns: vec![],
        }
    }

    #[test]
    fn inserted_medium_does_not_reinterpret_existing_directories() {
        for (n, mode) in [
            Display::Details,
            Display::List,
            Display::Small,
            Display::Large,
            Display::Tiles,
            Display::Thumbnails,
            Display::Preview,
            Display::Medium,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(mode.saved(), Some((n as u8, 0)));
            assert_eq!(Display::restored(&saved(n as u8, 0)), mode);
            assert_eq!(Display::restored(&saved(n as u8, u16::MAX)), mode);
        }
        assert_eq!(
            Display::restored(&saved(0, 32)),
            Display::Details.at_size(32)
        );
        assert_eq!(Display::restored(&saved(3, 32)), Display::Large.at_size(32));
        assert_eq!(Display::restored(&saved(0, 192)), Display::Details);
        assert_eq!(Display::restored(&saved(255, 88)), Display::Details);
        assert_eq!(Display::Results.saved(), None);
        assert_eq!(Display::Results.step(true), Display::Results);
    }

    #[test]
    fn wheel_keeps_every_layout_even_across_preset_sizes_and_session_restore() {
        for start in Display::MODES {
            let single = start.details() || start == Display::List;
            let mut mode = start.at_size(12);
            assert_eq!(mode.step(false), mode);
            for &pixels in SIZES.iter().filter(|&&n| !single || n <= 100) {
                assert_eq!(mode.icon_size(), f32::from(pixels));
                assert_eq!(mode.preset(), start);
                assert_eq!(mode.item(), start.item());
                assert_eq!(mode.details(), start.details());
                assert_eq!(mode.stacked(), start.stacked());
                let (id, size) = mode.saved().unwrap();
                assert_eq!(id, start.saved().unwrap().0);
                assert_eq!(size == 0, f32::from(pixels) == start.icon_size());
                assert_eq!(Display::restored(&saved(id, size)), mode);
                let grid = mode.grid(theme::MIN_PANE);
                assert!(grid.height > px(mode.icon_size()));
                assert!(grid.cell >= px(mode.icon_size()) + theme::GAP * 2.);
                if single {
                    assert_eq!(mode.grid(1600.).cols, 1);
                }
                if pixels > 12 {
                    assert_eq!(mode.step(false).step(true), mode);
                }
                mode = mode.step(true);
            }
            assert_eq!(mode.step(true), mode);
        }
    }

    #[test]
    fn wheel_uses_one_step_per_tick_and_coalesces_fine_deltas() {
        let mut wheel = ZoomWheel::default();
        let now = Instant::now();
        for count in [1., 3., 9.] {
            assert_eq!(
                wheel.turn(ScrollDelta::Lines(point(0., count)), now),
                Some(true)
            );
        }
        let fine = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        assert_eq!(wheel.turn(fine(40.), now), None);
        assert_eq!(wheel.turn(fine(-24.), now), None);
        assert_eq!(wheel.turn(fine(-24.), now), Some(false));
        assert_eq!(wheel.turn(fine(-44.), now), None);
        assert_eq!(wheel.turn(fine(-8.), now + Duration::from_secs(1)), None);
    }

    #[test]
    fn grid_reflow_does_not_move_the_first_item_earlier_at_each_step() {
        let mut wheel = ZoomWheel::default();
        let mut current = Display::Medium.at_size(12);
        let mut old = current.grid(610.);
        let index = 116 * old.cols;
        let start = old.height * 116usize + px(13.);
        let mut top = start;
        for up in [true, false] {
            for _ in SIZES {
                current = current.step(up);
                let new = current.grid(610.);
                top = wheel.top_offset(old, new, top);
                assert_eq!(new.row(top), index / new.cols);
                old = new;
            }
        }
        assert!((top - start).abs() < px(0.01));
        assert_eq!(wheel.top_offset(old, old, px(0.)), px(0.));
    }

    #[test]
    fn selected_item_is_kept_in_the_viewport_even_when_the_column_count_changes() {
        let old = Display::Details.grid(900.);
        let top = old.height * 50usize;
        let height = px(420.);
        for size in SIZES {
            let new = Display::Large.at_size(*size).grid(900.);
            let first = ZoomWheel::default().top_offset(old, new, top);
            assert_eq!(first, new.height * (50 / new.cols));
            for row in 50..=65 {
                let offset = anchor_offset(old, new, top, height, row);
                let y = new.height * (row / new.cols) - offset;
                assert!(y >= px(0.) && y + new.height <= height);
            }
        }
    }
}
