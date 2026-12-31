use super::*;
use crate::display::Display;
use std::ops::Range;
use xfm_platform::{DriveInfo, DriveKind};

pub(crate) mod device;
#[cfg(test)]
mod tests;
mod view;

#[derive(Default)]
pub(crate) struct Drives {
    pub(crate) rows: Vec<(PathBuf, Option<DriveInfo>)>,
    loading: std::collections::HashSet<PathBuf>,
    pub(crate) label_epoch: usize,
}

impl Drives {
    // 设备可能在一次耗时的查询中被拔出, 另一个卷随后复用盘符
    fn accept_info(&mut self, path: &Path, info: DriveInfo, same_devices: bool) -> bool {
        self.loading.remove(path);
        let Some(row) = self.rows.iter_mut().find(|(root, _)| root == path) else {
            return false;
        };
        if !same_devices {
            row.1 = None;
            return true;
        }
        row.1 = Some(info);
        self.rows.sort_by(|(a, x), (b, y)| {
            let key = |i: &Option<DriveInfo>| (i.is_none(), i.as_ref().map(|v| v.kind));
            key(x).cmp(&key(y)).then_with(|| a.cmp(b))
        });
        false
    }
}

fn category(info: Option<&DriveInfo>) -> &'static str {
    match info.map(|v| v.kind) {
        Some(DriveKind::Fixed) => xfm_core::tr("本地磁盘"),
        Some(DriveKind::Network) => xfm_core::tr("网络位置"),
        Some(_) => xfm_core::tr("其他设备"),
        None => xfm_core::tr("正在读取"),
    }
}

pub(super) fn computer_mode(view: &xfm_core::ViewOptions) -> Display {
    view.directory_view(Path::new(xfm_core::COMPUTER))
        .map(Display::restored)
        .unwrap_or_default()
}

impl Workspace {
    pub(crate) fn open_place(&mut self, bin: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let location = if bin {
            xfm_core::RECYCLE_BIN
        } else {
            xfm_core::COMPUTER
        };
        self.open_virtual_place(location, w, cx);
    }
    pub(crate) fn refresh_drives(&mut self, cx: &mut Context<Self>) {
        // 同一窗口的两栏共享一次查询. 每个盘符最多一项未完成任务, 避免离线卷阻塞其他盘符.
        self.check_portable_devices(true, cx);
        let drives = &mut self.browser.drives;
        let roots = self.browser.platform.drive_roots();
        drives.rows.retain(|(p, _)| roots.contains(p));
        for tab in self.panes.iter_mut().flat_map(|pane| &mut pane.tabs) {
            if tab
                .selected_drive
                .as_ref()
                .is_some_and(|path| !roots.contains(path))
            {
                tab.selected_drive = None;
            }
        }
        for path in &roots {
            if !drives.rows.iter().any(|(p, _)| p == path) {
                drives.rows.push((path.clone(), None));
            }
        }
        for path in roots {
            self.read_drive_info(path, cx);
        }
        cx.notify();
    }

    // 仅为正在显示的盘符按需补齐卷名, 不枚举其他磁盘或网络驱动器
    pub(crate) fn ensure_drive_label(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.desktop.view.drive_label == xfm_core::DriveLabel::Letter || self.privacy.active() {
            return;
        }
        let path = self.pane(id).tab().path();
        let Some(std::path::Component::Prefix(prefix)) = path.components().next() else {
            return;
        };
        let std::path::Prefix::Disk(letter) = prefix.kind() else {
            return;
        };
        if !path.is_absolute() {
            return;
        }
        let root = PathBuf::from(format!("{}:\\", letter as char));
        let drives = &mut self.browser.drives;
        if let Some((_, info)) = drives.rows.iter().find(|(p, _)| p == &root) {
            if info.is_some() {
                return;
            }
        } else {
            drives.rows.push((root.clone(), None))
        }
        self.read_drive_info(root, cx);
    }

    pub(crate) fn refresh_drive_labels(&mut self, cx: &mut Context<Self>) {
        let epoch = self.browser.platform.device_epoch();
        if epoch != self.browser.drives.label_epoch {
            self.browser.drives.label_epoch = epoch;
            if self.panes.iter().any(|p| p.tab().computer()) {
                self.refresh_drives(cx);
                return;
            }
            self.browser.drives.rows.clear();
        }
        self.ensure_drive_label(self.active, cx);
        if self.dual {
            self.ensure_drive_label(self.active.other(), cx)
        }
    }

    fn read_drive_info(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.browser.drives.loading.insert(path.clone()) {
            return;
        }
        let platform = self.browser.platform.clone();
        let epoch = platform.device_epoch();
        let task = cx.background_spawn(async move {
            let info = platform.drive_info(&path);
            (path, info)
        });
        cx.spawn(async move |weak, cx| {
            let (path, info) = task.await;
            let _ = weak.update(cx, |this, cx| {
                let same = this.browser.platform.device_epoch() == epoch;
                if this.browser.drives.accept_info(&path, info, same) {
                    this.read_drive_info(path, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn move_drive(&mut self, id: PaneId, motion: RowMotion, cx: &mut Context<Self>) {
        if let Some(page) = self.panes[id.index()].tab_mut().device_mut() {
            page.move_cursor(motion);
            cx.notify();
            return;
        }
        self.select_drive(id, DriveMotion::Vertical(motion), cx);
    }

    fn select_drive(&mut self, id: PaneId, motion: DriveMotion, cx: &mut Context<Self>) {
        let tab = self.panes[id.index()].tab_mut();
        let drives = &self.browser.drives;
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        let grid = drive_grid(tab.display, scroll.bounds().size.width.into());
        let layout = drives.with_devices(grid.cols, self.browser.portable.len());
        let page = grid
            .row(scroll.bounds().size.height)
            .saturating_sub(1)
            .max(1);
        let devices = &self.browser.portable;
        let current = drives.selection(tab).or_else(|| {
            let id = tab.selected_portable.as_ref()?;
            devices
                .iter()
                .position(|d| &d.id == id)
                .map(|i| drives.rows.len() + i)
        });
        if let Some(next) = target(&layout, current, motion, page) {
            tab.selected_drive = drives.rows.get(next).map(|(path, _)| path.clone());
            tab.selected_portable = next
                .checked_sub(drives.rows.len())
                .and_then(|i| devices.get(i))
                .map(|d| d.id.clone());
            reveal(&scroll, &layout, next);
            cx.notify();
        }
    }
}

// 缩略图模式下的驱动器还有容量条和说明文字. 缩小时也要给它们留足空间.
pub(super) fn drive_grid(mode: Display, width: f32) -> crate::display::Grid {
    let mut grid = mode.grid(width);
    if mode.preset() == Display::Thumbnails {
        grid.height = px(drive_icon_size(mode) + 62.);
        // 文件名能截断, 容量数字及单位不能在缩小时被左右裁掉.
        let available = (width - 12.).max(1.);
        grid.cols = grid.cols.min((available / 164.).floor().max(1.) as usize);
        grid.cell = px(available / grid.cols as f32);
    }
    grid
}

fn drive_icon_size(mode: Display) -> f32 {
    let side = mode.icon_size();
    if mode.preset() == Display::Thumbnails {
        side.min((side + 52.) / 2.).max(side - 24.)
    } else {
        side
    }
}

// 分组标题和最后一行不足整行的图标都要计入滚动定位. 绘制和键盘导航共用同一份布局规则.
pub(super) struct DriveRow {
    disks: Range<usize>,
    child: usize,
    heading_count: Option<usize>,
}

impl Drives {
    pub(super) fn selection(&self, tab: &DirectoryTab) -> Option<usize> {
        let selected = tab.selected_drive.as_ref()?;
        self.rows.iter().position(|(p, _)| p == selected)
    }

    // 无盘符设备单独成组, 只参加此电脑视图的键盘导航, 不进入文件操作的路径列表
    fn with_devices(&self, cols: usize, count: usize) -> Vec<DriveRow> {
        let mut rows = self.layout(cols);
        let first_child = rows.last().map_or(1, |r| r.child + 2);
        for i in 0..count {
            let n = self.rows.len() + i;
            rows.push(DriveRow {
                disks: n..n + 1,
                child: first_child + i,
                heading_count: (i == 0).then_some(count),
            });
        }
        rows
    }

    pub(super) fn layout(&self, cols: usize) -> Vec<DriveRow> {
        let mut rows = Vec::new();
        let mut offset = 0;
        let groups = self
            .rows
            .chunk_by(|a, b| category(a.1.as_ref()) == category(b.1.as_ref()));
        for (g, group) in groups.enumerate() {
            let end = offset + group.len();
            for start in (offset..end).step_by(cols) {
                rows.push(DriveRow {
                    disks: start..(start + cols).min(end),
                    child: rows.len() + g + 1,
                    heading_count: (start == offset).then_some(group.len()),
                });
            }
            offset = end;
        }
        rows
    }

    pub(crate) fn restore_anchor(
        &self,
        tab: &DirectoryTab,
        scroll: &ScrollHandle,
        mode: Display,
        width: f32,
    ) {
        let old = self.layout(drive_grid(tab.display, width).cols);
        let top = scroll.top_item();
        let selected = self.selection(tab).filter(|&index| {
            old.iter().any(|row| {
                row.disks.contains(&index) && (top..=scroll.bottom_item()).contains(&row.child)
            })
        });
        let target =
            selected.or_else(|| old.iter().find(|r| r.child >= top).map(|r| r.disks.start));
        if let Some(index) = target {
            let layout = self.layout(drive_grid(mode, width).cols);
            if top == 0 && selected.is_none() {
                scroll.scroll_to_top_of_item(0);
            } else {
                reveal(scroll, &layout, index);
            }
        }
    }
}

pub(super) fn reveal(scroll: &ScrollHandle, layout: &[DriveRow], index: usize) {
    if let Some(row) = layout.iter().find(|r| r.disks.contains(&index)) {
        scroll.scroll_to_item(row.child);
    }
}

enum DriveMotion {
    Vertical(RowMotion),
    Previous,
    Next,
}

fn target(
    layout: &[DriveRow],
    current: Option<usize>,
    motion: DriveMotion,
    page: usize,
) -> Option<usize> {
    let last = layout.last()?.disks.end - 1;
    let movement = match motion {
        DriveMotion::Previous => return Some(current.map_or(last, |i| i.saturating_sub(1))),
        DriveMotion::Next => return Some(current.map_or(0, |i| (i + 1).min(last))),
        DriveMotion::Vertical(m) => m,
    };
    let forward = match movement {
        RowMotion::First => return Some(0),
        RowMotion::Last => return Some(last),
        RowMotion::Down | RowMotion::PageDown => true,
        RowMotion::Up | RowMotion::PageUp => false,
    };
    let Some(index) = current else {
        return Some(if forward { 0 } else { last });
    };
    let line = layout.iter().position(|r| r.disks.contains(&index))?;
    let delta = if matches!(movement, RowMotion::PageDown | RowMotion::PageUp) {
        page
    } else {
        1
    };
    let next = if forward {
        (line + delta).min(layout.len() - 1)
    } else {
        line.saturating_sub(delta)
    };
    let col = index - layout[line].disks.start;
    let dst = &layout[next].disks;
    Some((dst.start + col).min(dst.end - 1))
}
