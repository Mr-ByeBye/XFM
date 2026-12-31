use std::time::Duration;

use gpui::{
    Bounds, Context, Modifiers, MouseDownEvent, Pixels, Point, ScrollStrategy, Task, Window, point,
    px,
};
use xfm_core::{Kind, SelectionMode};

use crate::{
    commands::RowMotion,
    display::Grid,
    window::{PaneId, Workspace},
};

mod typeahead;
pub(crate) use typeahead::NamePrefix;

pub fn selection_mode(modifiers: Modifiers) -> SelectionMode {
    match (modifiers.shift, additive(modifiers)) {
        (true, true) => SelectionMode::AddRange,
        (true, false) => SelectionMode::Extend,
        (false, true) => SelectionMode::Toggle,
        (false, false) => SelectionMode::Replace,
    }
}

pub(crate) fn additive(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.platform
    } else {
        modifiers.control
    }
}

fn in_list_content(bounds: Bounds<Pixels>, position: Point<Pixels>) -> bool {
    bounds.contains(&position) && position.x < bounds.right() - px(12.)
}

fn begin_box_selection(box_origin: bool, dragging_item: bool) -> bool {
    // Windows 不能把加载中或排队失败导致的文件起拖失败解释成框选
    if cfg!(windows) {
        box_origin
    } else {
        !dragging_item
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Files(PaneId, usize),
    Bucket(PaneId, usize),
    Station { grid: Grid, extend: bool },
}

pub struct Marquee {
    target: Target,
    origin: Point<Pixels>,
    content_y: Pixels,
    end: Point<Pixels>,
    additive: bool,
    blank: bool,
    blank_click: usize,
    pub moved: bool,
    scroll_task: Option<Task<()>>,
}

// 拖动中只判断可见项, 鼠标松开后再按同一范围写入路径集合
pub(crate) struct MarqueeArea {
    pub rectangle: Bounds<Pixels>,
    indices: std::ops::Range<usize>,
    photos: Option<(std::sync::Arc<crate::photos::Wall>, Bounds<Pixels>)>,
    columns: std::ops::RangeInclusive<usize>,
    cols: usize,
    additive: bool,
}

impl MarqueeArea {
    #[cfg(test)]
    pub(crate) fn test_range(
        indices: std::ops::Range<usize>,
        cols: usize,
        columns: std::ops::RangeInclusive<usize>,
        additive: bool,
    ) -> Self {
        Self {
            rectangle: Default::default(),
            indices,
            cols,
            columns,
            additive,
            photos: None,
        }
    }

    // 框选碰到格间留白时不选中相邻文件, 预览和松手使用同一范围
    fn trim_gaps(
        &mut self,
        grid: Grid,
        bounds: Bounds<Pixels>,
        offset: Pixels,
        inset: Point<Pixels>,
    ) {
        let x = self.rectangle.left() - bounds.left();
        let y = self.rectangle.top() - bounds.top() - offset;
        let left = grid.col(x + inset.x);
        let right = grid.col(x + self.rectangle.size.width - inset.x);
        let first = grid.row(y + inset.y);
        let last = grid.row(y + self.rectangle.size.height - inset.y);
        self.columns = left..=right;
        self.indices.start = self.indices.start.max(first * grid.cols);
        self.indices.end = self.indices.end.min((last + 1) * grid.cols);
        if x + self.rectangle.size.width <= inset.x
            || x >= grid.cell * grid.cols as f32 - inset.x
            || y + self.rectangle.size.height <= inset.y
        {
            self.indices = 0..0;
        }
    }

    pub(crate) fn candidates(&self, len: usize) -> std::ops::Range<usize> {
        self.indices.start..self.indices.end.min(len)
    }

    pub(crate) fn full_rows(&self) -> bool {
        self.photos.is_none() && self.columns == (0..=self.cols - 1)
    }

    pub(crate) fn additive(&self) -> bool {
        self.additive
    }

    pub(crate) fn contains(&self, index: usize) -> bool {
        if let Some((wall, bounds)) = &self.photos {
            return wall
                .tiles
                .get(index)
                .is_some_and(|tile| tile.intersects(bounds));
        }
        self.indices.contains(&index) && self.columns.contains(&(index % self.cols))
    }

    pub fn selected(&self, index: usize, previous: bool) -> bool {
        self.contains(index) || (self.additive && previous)
    }
}

impl Marquee {
    pub(crate) fn bucket(
        pane: PaneId,
        serial: usize,
        event: &MouseDownEvent,
        scroll: &gpui::ScrollHandle,
    ) -> Self {
        Self::new(event, scroll, Target::Bucket(pane, serial))
    }
    pub(crate) fn bucket_area(
        &self,
        pane: PaneId,
        serial: usize,
        grid: Grid,
        scroll: &gpui::ScrollHandle,
    ) -> Option<MarqueeArea> {
        if self.target != Target::Bucket(pane, serial) {
            return None;
        }
        self.region(grid, scroll.bounds(), scroll.offset().y)
    }
    pub(crate) fn station(event: &MouseDownEvent, scroll: &gpui::ScrollHandle, grid: Grid) -> Self {
        Self::new(
            event,
            scroll,
            Target::Station {
                grid,
                extend: event.modifiers.shift,
            },
        )
    }
    fn new(event: &MouseDownEvent, scroll: &gpui::ScrollHandle, target: Target) -> Self {
        Self {
            target,
            origin: event.position,
            content_y: event.position.y - scroll.bounds().top() - scroll.offset().y,
            end: event.position,
            additive: additive(event.modifiers),
            blank: true,
            blank_click: 0,
            moved: false,
            scroll_task: None,
        }
    }

    pub(crate) fn station_area(&self, scroll: &gpui::ScrollHandle) -> Option<MarqueeArea> {
        let Target::Station { grid, .. } = self.target else {
            return None;
        };
        let bounds = scroll.bounds();
        self.region(grid, bounds, scroll.offset().y)
    }

    pub(crate) fn file_area(
        &self,
        pane: PaneId,
        tab: &crate::tab::DirectoryTab,
        bounds: Bounds<Pixels>,
        offset: Pixels,
    ) -> Option<MarqueeArea> {
        let grid = tab.grid();
        let mut area = self.area(pane, tab.id, grid, bounds, offset)?;
        if tab.display.spaced() {
            area.trim_gaps(grid, bounds, offset, tab.display.cell_inset());
        }
        if let Some(wall) = &tab.photos.wall {
            let mut rect = area.rectangle;
            rect.origin.x -= bounds.left();
            rect.origin.y -= bounds.top() + offset;
            area.indices = wall.range(rect.top().into(), rect.bottom().into());
            area.photos = Some((wall.clone(), rect));
        }
        Some(area)
    }

    pub(crate) fn area(
        &self,
        pane: PaneId,
        tab: usize,
        grid: Grid,
        bounds: Bounds<Pixels>,
        offset: Pixels,
    ) -> Option<MarqueeArea> {
        if self.target != Target::Files(pane, tab) {
            return None;
        }
        self.region(grid, bounds, offset)
    }

    fn region(&self, grid: Grid, bounds: Bounds<Pixels>, offset: Pixels) -> Option<MarqueeArea> {
        if !self.moved {
            return None;
        }
        let start = point(self.origin.x, bounds.top() + self.content_y + offset);
        let rectangle = Bounds::from_corners(
            point(start.x.min(self.end.x), start.y.min(self.end.y)),
            point(start.x.max(self.end.x), start.y.max(self.end.y)),
        );
        let end_y = self.end.y.clamp(bounds.top(), bounds.bottom()) - bounds.top() - offset;
        let first = grid.row(self.content_y.min(end_y));
        let last = grid.row(self.content_y.max(end_y));
        let left = grid.col(rectangle.left() - bounds.left());
        let right = grid.col(rectangle.right() - bounds.left());
        Some(MarqueeArea {
            photos: None,
            rectangle,
            indices: first * grid.cols..(last + 1) * grid.cols,
            columns: left..=right,
            cols: grid.cols,
            additive: self.additive,
        })
    }
}

impl Workspace {
    pub fn start_marquee(
        &mut self,
        pane: PaneId,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_press = None;
        #[cfg(windows)]
        {
            // 系统捕获被打断时可能没有收到上一次松手. 避免拖影与旧框选同时存在.
            self.marquee = None;
            self.file_drag = None;
        }
        self.name_prefix = None;
        let previous = self.last_blank.take();
        let tab = self.pane(pane).tab();
        let scroll = if tab.preview.is_some() {
            &tab.preview_scroll
        } else {
            &tab.scroll
        };
        let scroll = scroll.0.borrow().base_handle.clone();
        // 空目录没有虚拟列表, 使用实际内容视口, 不沿用上个目录的滚动范围
        let bounds = self.list_bounds[pane.index()]
            .get()
            .unwrap_or_else(|| scroll.bounds());
        let relative = event.position.y - bounds.top() - scroll.offset().y;
        let index = tab.hit_index(event.position.x - bounds.left(), relative);
        let entry = tab.visible().and_then(|list| list.entry(index));
        let blank = entry.is_none() || !self.item_hit(pane, event.position);
        // 整行可点击时, 从名称外起拖仍然框选. 松手前未移动则按正常行点击处理
        let row_gap = !blank && self.row_drag_gap(pane, event.position);
        let active = self.file_target();
        if let Some(edit) = self
            .operations
            .inline_rename(active, self.pane(active).tab().id)
            && tab.preview.is_none()
        {
            // 空目录不渲染虚拟列表, 另一栏也要按列表视口命中, 并排除滚动条
            if !in_list_content(bounds, event.position) {
                return;
            }
            // 输入框自身拦截鼠标按下. 点击任一栏空白只提交, 不切换活动栏或开始框选
            if blank {
                window.prevent_default();
                cx.stop_propagation();
                self.commit_inline_rename(window, cx);
                return;
            }
            if pane == active && entry.is_some_and(|entry| entry.path == edit.path) {
                return;
            }
            if self.operations.rename_recognizes_click()
                && let Some(entry) = entry
            {
                let next = crate::operations::RenameTarget {
                    pane,
                    tab: tab.id,
                    path: entry.path.clone(),
                    mode: selection_mode(event.modifiers),
                };
                let drag = (!row_gap && !event.modifiers.shift && !additive(event.modifiers))
                    .then(|| entry.clone());
                window.prevent_default();
                cx.stop_propagation();
                self.commit_rename_to(Some(next), window, cx);
                // 没有改名时编辑器已同步关闭, 普通单击可继续拖动新选中的项目.
                // 正在校验或写入时保留编辑器, 不用可能即将变化的路径发起拖动.
                if !self.operations.rename_recognizes_click()
                    && let Some(entry) = drag
                {
                    self.start_file_drag(pane, entry, event.position);
                }
                return;
            }
        }
        self.cancel_inline_rename(cx);
        self.preview_list_press(pane, blank);
        self.activate_pane(pane, window, cx);
        self.pane(pane).list_focus.focus(window);
        let tab = self.pane(pane).tab();
        // 正在读首屏或刷新时不会创建拖动候选, 只为实际命中的左键按下保留预览目标
        let reading_press = if !blank
            && (row_gap || tab.preview.is_some() || tab.navigation.pending().is_some())
            && let Some(entry) = tab.preview_listing().and_then(|list| list.entry(index))
        {
            Some(crate::file_drag::PreviewPress::new(
                pane,
                tab,
                &entry.path,
                event.position,
            ))
        } else {
            None
        };
        if tab.preview.is_some() {
            if blank && in_list_content(bounds, event.position) {
                self.clear_selection(cx);
            }
        } else if tab.listing.is_some() && in_list_content(bounds, event.position) {
            let blank_click = if blank
                && self.desktop.view.double_click_up
                && pane != PaneId::Results
                && !tab.search.active()
                && event.modifiers == Modifiers::default()
                && (event.click_count == 1
                    || (event.click_count == 2
                        && previous.is_some_and(|(p, id, path)| {
                            p == pane && id == tab.id && path == tab.path()
                        }))) {
                event.click_count
            } else {
                0
            };
            let can_start = cfg!(windows)
                || (!event.modifiers.shift
                    && !additive(event.modifiers)
                    && (!tab.display.details()
                        || self.on_name_column(
                            pane,
                            event.position.x - bounds.left(),
                            bounds.size.width,
                        )));
            let entry = tab.visible().and_then(|list| list.entry(index));
            // Windows 支持先按 Ctrl / Shift 再起拖. 未超过阈值仍交给单击多选.
            let box_origin = blank || row_gap;
            let begin_file_drag = !box_origin
                && can_start
                && entry
                    .cloned()
                    .is_some_and(|entry| self.start_file_drag(pane, entry, event.position));
            if begin_box_selection(box_origin, begin_file_drag) {
                self.marquee = Some(Marquee {
                    target: Target::Files(pane, self.pane(pane).tab().id),
                    origin: event.position,
                    content_y: relative,
                    end: event.position,
                    additive: additive(event.modifiers),
                    blank,
                    blank_click,
                    moved: false,
                    scroll_task: None,
                });
            }
        } else if tab
            .listing
            .as_ref()
            .is_none_or(|listing| listing.order.is_empty())
        {
            self.clear_selection(cx);
        }
        self.preview_press = reading_press;
        cx.notify();
    }

    pub fn move_marquee(&mut self, cursor: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.marquee else {
            return;
        };
        if let Target::Files(pane, tab) | Target::Bucket(pane, tab) = drag.target
            && self.panes[pane.index()].tab().id != tab
        {
            self.marquee = None;
            return;
        }
        drag.end = cursor;
        drag.moved |= (cursor.x - drag.origin.x).abs() >= px(4.)
            || (cursor.y - drag.origin.y).abs() >= px(4.);
        if drag.moved {
            if drag.scroll_task.is_none() {
                let timer = cx.background_executor().clone();
                drag.scroll_task = Some(cx.spawn_in(window, async move |view, cx| {
                    loop {
                        timer.timer(Duration::from_millis(30)).await;
                        if !matches!(
                            view.update_in(cx, |this, w, cx| this.scroll_marquee(w, cx)),
                            Ok(true)
                        ) {
                            break;
                        }
                    }
                }));
            }
            cx.notify();
        }
    }

    fn scroll_marquee(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(drag) = &self.marquee else {
            return false;
        };
        let scroll = match drag.target {
            Target::Files(pane, id) if self.pane(pane).tab().id == id => {
                self.pane(pane).tab().scroll.0.borrow().base_handle.clone()
            }
            Target::Bucket(pane, id) if self.pane(pane).tab().id == id => {
                let Some(scroll) = self.bucket_scroll(pane) else {
                    return false;
                };
                scroll
            }
            Target::Station { .. } if self.station_focused(window) && !self.privacy.active() => {
                self.collection.scroll_handle()
            }
            _ => {
                self.marquee = None;
                cx.notify();
                return false;
            }
        };
        let bounds = scroll.bounds();
        let edge = px(18.).min(bounds.size.height * 0.25);
        let over = drag.end.y
            - drag
                .end
                .y
                .clamp(bounds.top() + edge, bounds.bottom() - edge);
        let current = scroll.offset();
        let next = (current.y - over.clamp(px(-104.), px(104.)))
            .clamp(-scroll.max_offset().height, px(0.));
        if next != current.y {
            scroll.set_offset(point(current.x, next));
            cx.notify();
        }
        true
    }

    pub fn finish_marquee(
        &mut self,
        event: &gpui::MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = event.position;
        let Some(mut drag) = self.marquee.take() else {
            return;
        };
        drag.end = position;
        let (pane, id) = match drag.target {
            Target::Files(pane, id) => (pane, id),
            Target::Bucket(pane, id) => {
                self.finish_bucket_marquee(pane, id, &drag, cx);
                return;
            }
            Target::Station { grid, extend } => {
                if !self.collection_busy() && !self.privacy.active() {
                    if let Some(area) = drag.station_area(&self.collection.scroll_handle()) {
                        self.collection.select_marquee(
                            area.indices.clone().filter(|&i| area.contains(i)),
                            drag.additive,
                        );
                    } else {
                        let x = drag.origin.x - self.collection.scroll_handle().bounds().left();
                        let idx = grid.index(x, drag.content_y);
                        self.collection.select(idx, drag.additive, extend);
                    }
                }
                cx.notify();
                return;
            }
        };
        let tab = self.panes[pane.index()].tab_mut();
        if tab.id != id || tab.preview.is_some() {
            return;
        }
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        // 只在松手时确认空白单击, 第二次按下后仍允许拖出框选
        if drag.blank_click != 0
            && !drag.moved
            && self.active == pane
            && event.modifiers == Modifiers::default()
            && (position.x - drag.origin.x).abs() < px(4.)
            && (position.y - drag.origin.y).abs() < px(4.)
            && self.list_bounds[pane.index()]
                .get()
                .is_some_and(|b| in_list_content(b, position))
        {
            if drag.blank_click == 2 {
                self.up(window, cx);
                return;
            }
            self.last_blank = Some((pane, id, tab.path().to_owned()));
        }
        if let Some(list) = &tab.listing {
            if let Some(area) = drag.file_area(pane, tab, scroll.bounds(), scroll.offset().y) {
                if !area.additive {
                    tab.selection.clear();
                }
                tab.selection.add(
                    area.candidates(list.order.len())
                        .filter(|&i| area.contains(i))
                        .filter_map(|i| list.entry(i).map(|entry| entry.path.as_path())),
                );
            } else if drag.blank && !drag.additive {
                tab.selection.clear();
            }
        }
        #[cfg(target_os = "macos")]
        self.announce_selection(pane);
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn announce_selection(&self, id: PaneId) {
        if self.privacy.active() || self.file_target() != id {
            return;
        }
        let tab = self.pane(id).tab();
        let selection = tab.visible_selection();
        let count = selection.len();
        let mut message = xfm_core::i18n::render("已选 {} 项", &[count.to_string()]);
        if let Some(path) = selection.cursor().filter(|p| selection.contains(p))
            && let Some(entry) = tab
                .visible()
                .and_then(|list| list.entry(list.row_for(path)?))
        {
            let name = entry.name().to_string_lossy();
            message = format!("{name}, {message}");
        }
        self.browser.platform.mac_announce(&message, false);
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.bucket_selection(true, cx) {
            return;
        }
        #[cfg(windows)]
        if let Some(page) = self.panes[self.file_target().index()]
            .tab_mut()
            .device_mut()
        {
            page.select_all();
            cx.notify();
            return;
        }
        let tab = self.panes[self.file_target().index()].tab_mut();
        if tab.preview.is_none()
            && let Some(list) = &tab.listing
        {
            tab.selection.add(list.paths());
            #[cfg(target_os = "macos")]
            self.announce_selection(self.file_target());
            cx.notify();
        }
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.bucket_selection(false, cx) {
            return;
        }
        if self.file_drag.is_some() {
            self.cancel_file_drag(cx);
            return;
        }
        let tab = self.panes[self.file_target().index()].tab_mut();
        #[cfg(windows)]
        if tab.computer() {
            tab.selected_drive = None;
            tab.selected_portable = None;
            if let Some(page) = tab.device_mut() {
                page.clear_selection();
            }
        }
        #[cfg(target_os = "macos")]
        let changed = !tab.visible_selection().is_empty();
        if let Some(first) = &mut tab.preview {
            first.selection.clear();
        } else {
            tab.selection.clear();
        }
        #[cfg(target_os = "macos")]
        if changed {
            self.announce_selection(self.file_target());
        }
        cx.notify();
    }

    pub fn move_selection(&mut self, motion: RowMotion, extend: bool, cx: &mut Context<Self>) {
        if self.move_bucket(motion, extend, cx) {
            return;
        }
        self.name_prefix = None;
        #[cfg(windows)]
        if self.pane(self.file_target()).tab().computer() {
            self.move_drive(self.file_target(), motion, cx);
            return;
        }
        let tab = self.panes[self.file_target().index()].tab_mut();
        let Some(list) = &tab.listing else { return };
        let count = list.order.len();
        if count == 0 || tab.preview.is_some() {
            return;
        }
        let current = tab.selection.cursor().and_then(|path| list.row_for(path));
        let viewport = tab.scroll.0.borrow().base_handle.bounds().size.height;
        let grid = tab.grid();
        let page = grid.row(viewport).saturating_sub(1).max(1) * grid.cols;
        let next = if let (Some(wall), Some(row)) = (&tab.photos.wall, current) {
            wall.next(row, motion, viewport.into())
        } else {
            match motion {
                RowMotion::Up => current.map_or(count - 1, |row| row.saturating_sub(grid.cols)),
                RowMotion::Down => current.map_or(0, |row| (row + grid.cols).min(count - 1)),
                RowMotion::First => 0,
                RowMotion::Last => count - 1,
                RowMotion::PageUp => current.map_or(0, |row| row.saturating_sub(page)),
                RowMotion::PageDown => current.map_or(page - 1, |row| row + page).min(count - 1),
            }
        };
        let mode = if extend {
            SelectionMode::Extend
        } else {
            SelectionMode::Replace
        };
        tab.selection.select(list.paths(), next, mode);
        tab.scroll
            .scroll_to_item(tab.line_for(next), ScrollStrategy::Center);
        #[cfg(target_os = "macos")]
        self.announce_selection(self.file_target());
        cx.notify();
    }

    pub fn open_selection(
        &mut self,
        directories_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.file_target();

        if self.enter_bucket(id, directories_only, window, cx) {
            return;
        }
        let tab = self.pane(id).tab();
        #[cfg(windows)]
        if tab.computer() {
            if tab.device().is_some() {
                self.open_device_selection(id, directories_only, window, cx);
            } else if let Some(root) = tab.selected_drive.clone()
                && self.browser.drives.rows.iter().any(|(p, _)| *p == root)
            {
                self.navigate(id, root, window, cx);
            } else if let Some(device) = tab.selected_portable.clone() {
                self.open_portable_device(device, window, cx);
            }
            return;
        }
        let Some(list) = &tab.listing else { return };
        if tab.preview.is_some() || tab.selection.is_empty() {
            return;
        }
        let path = tab
            .selection
            .cursor()
            .filter(|path| tab.selection.contains(path))
            .or_else(|| list.paths().find(|path| tab.selection.contains(path)));
        if let Some(entry) = path
            .and_then(|path| list.row_for(path))
            .and_then(|row| list.entry(row))
            && (!directories_only || entry.kind == Kind::Directory)
        {
            self.open_item(id, entry.clone(), window, cx);
        }
    }

    pub fn open_item(
        &mut self,
        pane: PaneId,
        entry: xfm_core::Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if entry.kind == Kind::Directory {
            self.navigate(pane, entry.path, window, cx);
        } else if matches!(entry.kind, Kind::File | Kind::Application) || entry.symlink {
            self.open_entry(pane, entry.path, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[cfg(windows)]
    #[test]
    fn blocked_file_drag_never_turns_into_a_marquee() {
        assert!(!begin_box_selection(false, false));
        assert!(!begin_box_selection(false, true));
        assert!(begin_box_selection(true, false));
    }

    fn drag() -> Marquee {
        Marquee {
            target: Target::Files(PaneId::Left, 7),
            origin: point(px(180.), px(110.)),
            content_y: px(10.),
            end: point(px(30.), px(150.)),
            additive: false,
            blank: true,
            blank_click: 0,
            moved: true,
            scroll_task: None,
        }
    }

    fn area(drag: &Marquee, cols: usize, offset: f32) -> MarqueeArea {
        let grid = Grid {
            cols,
            height: px(20.),
            cell: px(60.),
        };
        let bounds = Bounds::new(point(px(20.), px(100.)), size(px(240.), px(100.)));
        drag.area(PaneId::Left, 7, grid, bounds, px(offset))
            .unwrap()
    }

    #[test]
    fn rename_click_targets_the_list_body_but_not_scrollbars_or_headers() {
        for x in [20., 540.] {
            // 另一栏可能是空目录, 只有视口边界, 没有虚拟列表或项目
            let body = Bounds::new(point(px(x), px(120.)), size(px(420.), px(360.)));
            let hit = |dx, y| in_list_content(body, point(px(x + dx), px(y)));
            assert!(hit(1., 121.));
            assert!(hit(407., 479.));
            assert!(!hit(408., 200.));
            assert!(!hit(419., 200.));
            assert!(!hit(-1., 200.));
            assert!(!hit(200., 119.));
            assert!(!hit(200., 481.));
        }
    }

    #[test]
    fn preview_replaces_old_highlight_and_shrinks_before_release() {
        let mut drag = drag();
        let expanded = area(&drag, 1, 0.);
        assert!(expanded.selected(2, false));
        assert!(!expanded.selected(3, true));
        drag.end.y = px(130.);
        let shrunk = area(&drag, 1, 0.);
        assert!(shrunk.selected(1, false));
        assert!(!shrunk.selected(2, false));
        drag.additive = true;
        let added = area(&drag, 1, 0.);
        assert!(added.selected(1, false));
        assert!(!added.selected(2, false));
        assert!(added.selected(3, true));
    }

    #[test]
    fn marquee_skips_gutters_in_both_directions() {
        let bounds = Bounds::new(point(px(20.), px(100.)), size(px(472.), px(200.)));
        for mode in [
            crate::display::Display::Large,
            crate::display::Display::Tiles,
        ] {
            let grid = mode.grid(472.);
            let x = bounds.left() + grid.cell;
            let y = bounds.top() + grid.height;
            let gap = point(x - px(1.), y - px(1.));
            let inside = point(x + px(35.), y + px(30.));
            for (from, to, expected) in [
                (gap, inside, true),
                (inside, gap, true),
                (gap, point(x + px(1.), y + px(30.)), false),
            ] {
                let mut d = drag();
                d.origin = from;
                d.content_y = from.y - bounds.top();
                d.end = to;
                let mut a = d.region(grid, bounds, px(0.)).unwrap();
                a.trim_gaps(grid, bounds, px(0.), mode.cell_inset());
                for i in 0..grid.cols * 2 {
                    assert_eq!(a.selected(i, false), expected && i == grid.cols + 1);
                }
            }
        }
    }

    #[test]
    fn preview_tracks_scroll_and_reverse_grid_drag() {
        let mut drag = drag();
        let scrolled = area(&drag, 1, -40.);
        assert_eq!(scrolled.indices, 0..5);
        assert_eq!(scrolled.rectangle.top(), px(70.));
        drag.content_y = px(90.);
        drag.end = point(px(91.), px(110.));
        let reverse = area(&drag, 4, -40.);
        let hits = (0..24)
            .filter(|&i| reverse.selected(i, false))
            .collect::<Vec<_>>();
        assert_eq!(hits, [9, 10, 13, 14, 17, 18]);
    }

    #[test]
    fn preview_stays_in_source_tab_and_waits_for_drag_threshold() {
        let mut drag = drag();
        let grid = crate::display::Display::Details.grid(200.);
        let bounds = Bounds::new(point(px(20.), px(100.)), size(px(200.), px(100.)));
        assert!(drag.area(PaneId::Right, 7, grid, bounds, px(0.)).is_none());
        assert!(drag.area(PaneId::Left, 8, grid, bounds, px(0.)).is_none());
        drag.moved = false;
        assert!(drag.area(PaneId::Left, 7, grid, bounds, px(0.)).is_none());
    }
}
