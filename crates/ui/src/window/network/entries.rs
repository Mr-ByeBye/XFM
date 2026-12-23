//! 离线清单和只读服务器共用虚拟行. 只用已有元数据绘制, 切换视图不下载文件.
use super::*;
use crate::display::{Display, Grid};

#[derive(Clone, Copy)]
pub(super) struct DirectoryGrid {
    pub(super) grid: Grid,
    pub(super) mode: Display,
    palette: Palette,
}

impl DirectoryGrid {
    pub(super) fn new(ws: &Workspace, id: PaneId, width: f32) -> Self {
        let mode = ws.pane(id).tab().display;

        let mut grid = mode.grid(width);
        if grid.cols == 1 {
            grid.cell = px(width);
        }
        Self {
            grid,
            mode,
            palette: ws.palette,
        }
    }

    pub(super) fn row(self) -> Div {
        div().flex().w_full().h(self.grid.height)
    }

    pub(super) fn cell(self, name: String, folder: bool, bytes: Option<u64>) -> Div {
        let p = self.palette;
        let icon = icon(if folder { "folder" } else { "file" })
            .size(px(self.mode.icon_size()))
            .text_color(if folder { p.folder } else { p.accent });
        let label = div().min_w_0().truncate().child(name);
        let cell = div()
            .relative()
            .flex_none()
            .min_w_0()
            .h_full()
            .w(self.grid.cell)
            .flex()
            .items_center()
            .px(theme::INSET)
            .gap(theme::GAP)
            .child(icon);
        if self.mode.stacked() {
            return cell.flex_col().justify_center().child(label.max_w_full());
        }
        let size = || {
            div()
                .text_color(p.muted)
                .child(bytes.map(xfm_core::format_size).unwrap_or_default())
        };
        if self.mode.preset() == Display::Tiles {
            return cell.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(label)
                    .child(size().text_size(theme::SMALL_TEXT)),
            );
        }
        cell.child(label.flex_1())
            .when(self.mode.details() && self.grid.cell > px(300.), |d| {
                d.child(size().w(px(95.)).text_right().flex_none())
            })
    }

    pub(super) fn snapshot(self, rows: &[network::Row], line: usize) -> Div {
        let start = line * self.grid.cols;
        self.row().children(
            rows.get(start..)
                .unwrap_or_default()
                .iter()
                .take(self.grid.cols)
                .map(|(name, folder, size, modified)| {
                    self.cell(name.clone(), *folder, *size).when(
                        self.mode.details() && self.grid.cell > px(480.),
                        |d| {
                            d.child(
                                div()
                                    .w(px(146.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(self.palette.muted)
                                    .child(
                                        modified
                                            .and_then(file_list::modified_text)
                                            .unwrap_or_default(),
                                    ),
                            )
                        },
                    )
                }),
        )
    }
}
