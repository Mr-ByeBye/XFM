use std::{
    cell::RefCell,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::{DateTime, Local};
use gpui::{
    App, Context, Div, FontWeight, IntoElement, MouseButton, div, img, prelude::*, px, uniform_list,
};
use gpui_component::menu::ContextMenuExt;
use gpui_component::scroll::{Scrollbar, ScrollbarShow};
use gpui_component::{Sizable, input::Input};
use xfm_core::{Entry, Kind, SortKey};
use xfm_filesystem::folder_size::FolderSize;
use xfm_platform::{FileIconKind, PreviewImage};

use crate::{
    display::Display,
    icons::icon,
    operations::InlineRename,
    tab::DirectoryTab,
    theme,
    window::{PaneId, ResizeDrag, Workspace},
};

mod columns;
mod empty_search;
pub(crate) use columns::{label as column_label, normalized as normalized_columns};
pub(crate) mod metadata;
pub(crate) fn group_title(rank: xfm_core::GroupRank, month: bool) -> String {
    use xfm_core::GroupRank;
    let group = match rank {
        GroupRank::Folders => return xfm_core::tr("文件夹").into(),
        GroupRank::Other => return xfm_core::tr("其他").into(),
        GroupRank::Forward(b) | GroupRank::Backward(std::cmp::Reverse(b)) => b,
    };
    use xfm_core::GroupBucket::*;
    match group {
        Folder => xfm_core::tr("文件夹").into(),
        Initial(c) => c.to_string(),
        Type(ext) => ext,
        Size(n) => [
            "0 B",
            "< 1 MiB",
            "1 - 100 MiB",
            "100 MiB - 1 GiB",
            ">= 1 GiB",
        ][usize::from(n)]
        .into(),
        Date(date) if month => date.0.format("%Y-%m").to_string(),
        Date(date) => date.0.to_string(),
        Other => xfm_core::tr("其他").into(),
    }
}

// 仅记录本帧可见名称的实际布局, 包括图标和置顶标记, 不用字符数估算中英文宽度
pub(crate) type NameBounds = Rc<RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>;

fn name_only(mode: Display, full_row: bool) -> bool {
    mode.spaced() || (!full_row && (mode.details() || mode.preset() == Display::List))
}

fn full_row_drag(mode: Display, full_row: bool, columns: bool) -> bool {
    full_row && !columns && (mode.details() || mode.preset() == Display::List)
}

// 行高内都能抓住图标和名称, 水平范围只取实际排版, 不包含右侧空白
fn record_drag_area(
    areas: &NameBounds,
    mut bounds: gpui::Bounds<gpui::Pixels>,
    height: gpui::Pixels,
) {
    bounds.origin.y -= (height - bounds.size.height) / 2.;
    bounds.size.height = height;
    areas.borrow_mut().push(bounds);
}

impl Workspace {
    pub(crate) fn row_drag_gap(&self, id: PaneId, point: gpui::Point<gpui::Pixels>) -> bool {
        let tab = self.pane(id).tab();
        full_row_drag(
            tab.display,
            self.desktop.view.full_row_selection,
            tab.columns_active(),
        ) && !self.name_bounds[id.index()]
            .borrow()
            .iter()
            .any(|area| area.contains(&point))
    }

    pub(crate) fn item_hit(&self, id: PaneId, point: gpui::Point<gpui::Pixels>) -> bool {
        self.pane(id).tab().columns_active()
            || !name_only(
                self.pane(id).tab().display,
                self.desktop.view.full_row_selection,
            )
            || self.name_bounds[id.index()]
                .borrow()
                .iter()
                .any(|area| area.contains(&point))
    }
}

// 右键使用已绘制单元格的坐标. 滚轮事件可能已经改变 offset, 下一帧尚未绘制.
#[derive(Default)]
struct PaintedCells(Vec<(gpui::Bounds<gpui::Pixels>, usize)>);
impl PaintedCells {
    fn hit(&self, point: gpui::Point<gpui::Pixels>, details: bool) -> Option<usize> {
        self.0
            .iter()
            .find(|(b, _)| {
                point.y >= b.top()
                    && point.y < b.bottom()
                    && (details || point.x >= b.left() && point.x < b.right())
            })
            .map(|(_, i)| *i)
    }
}

pub fn render(id: PaneId, workspace: &Workspace, width: f32, cx: &mut Context<Workspace>) -> Div {
    let pane = workspace.pane(id);
    let tab = pane.tab();
    let p = workspace.palette;
    let mode = if tab.display.preset() == Display::Photos && tab.photos.wall.is_none() {
        Display::Results
    } else {
        tab.display
    };
    let grid = mode.grid(width);
    let layout = columns::Layout::new(workspace, id, width);
    let header = mode.details().then(|| {
        if tab.columns_active() {
            div()
                .flex()
                .items_center()
                .h(theme::ROW)
                .flex_none()
                .bg(p.header)
                .px(theme::INSET)
                .border_b_1()
                .border_color(p.accent)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(crate::tab::path_title(tab.path())),
                )
                .into_any_element()
        } else {
            layout.header(workspace, id, cx).into_any_element()
        }
    });
    let overflow = mode.details() && layout.overflow;
    let scroll = if tab.preview.is_some() {
        tab.preview_scroll.clone()
    } else {
        tab.scroll.clone()
    };
    let count = tab.visible().map_or(0, |listing| listing.order.len());
    let base_scroll = scroll.0.borrow().base_handle.clone();
    let bounds = base_scroll.bounds();
    let marquee = workspace
        .marquee
        .as_ref()
        .filter(|_| tab.preview.is_none())
        .and_then(|drag| drag.file_area(id, tab, bounds, base_scroll.offset().y));
    let rectangle = marquee.as_ref().map(|area| area.rectangle);
    let view = cx.weak_entity();
    let name_bounds = workspace.name_bounds[id.index()].clone();
    // 在本帧清空名称区域前按上一帧已显示的坐标判定, 高亮与释放使用同一规则.
    let drop_target = workspace.file_drop_target(id);
    let highlight_drop = drop_target
        .as_deref()
        .is_some_and(|path| !cfg!(windows) || path == tab.path());
    let drop_target = drop_target.filter(|_| cfg!(windows) || tab.tree_active());
    let wall = tab.photos.wall.clone();
    let bands = wall
        .as_ref()
        .map_or_else(|| count.div_ceil(grid.cols), |w| w.bands);
    let cells_frame = Rc::new(RefCell::new(PaintedCells::default()));
    let painted = cells_frame.clone();
    let order = tab
        .visible()
        .map(|list| (list.snapshot.clone(), list.order.clone()));
    let serial = tab.id;
    let items = uniform_list(
        ("file-list", tab.id),
        bands,
        move |range, window, cx: &mut App| {
            view.update(cx, |workspace, cx| {
                if let Some(wall) = &wall {
                    if range.is_empty() {
                        return Vec::new();
                    }
                    if range.len() > 1 || wall.bands == 1 {
                        workspace.request_photos(id, range.clone(), window, cx);
                    }
                    let tab = workspace.pane(id).tab();
                    let top = range.start as f32 * crate::photos::BAND;
                    let end = range.end as f32 * crate::photos::BAND;
                    let mut rows: Vec<_> = range
                        .map(|_| div().relative().w_full().h(px(crate::photos::BAND)))
                        .collect();
                    let first = wall.groups.partition_point(|g| g.top + 28. < top);
                    let labels = wall.groups[first..]
                        .iter()
                        .take_while(|g| g.top < end)
                        .enumerate()
                        .map(|(offset, g)| {
                            let count = wall
                                .groups
                                .get(first + offset + 1)
                                .map_or(wall.tiles.len(), |next| next.start)
                                - g.start;
                            div()
                                .absolute()
                                .left(px(7.))
                                .top(px(g.top - top))
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(workspace.palette.text)
                                .child(format!("{}   ({count})", g.label))
                        });
                    let tiles = wall
                        .range(top, end)
                        .filter(|&i| wall.tiles[i].bottom() > px(top))
                        .filter_map(|i| {
                            let file = tab.visible()?.entry(i)?;
                            let selected = match &marquee {
                                Some(area) => area.selected(i, tab.is_selected(i)),
                                None => workspace
                                    .dragging_single_row(id)
                                    .map_or_else(|| tab.is_selected(i), |path| path == file.path),
                            };
                            crate::photos::tile(
                                workspace,
                                id,
                                i,
                                top,
                                selected || drop_target.as_ref() == Some(&file.path),
                                cx,
                            )
                        });
                    rows[0] = div()
                        .relative()
                        .w_full()
                        .h(px(crate::photos::BAND))
                        .children(labels)
                        .children(tiles);
                    return rows;
                }
                if mode.details() {
                    workspace.request_details(id, range.clone(), &layout, cx);
                }
                let tab = workspace.pane(id).tab();
                let Some(listing) = tab.visible() else {
                    return Vec::new();
                };
                let mut icons = Vec::new();
                // 编辑时由 start_marquee 记录按下目标, 避免松开时再次切换选中项.
                let rename_click = workspace.operations.rename_recognizes_click();
                let rows = range
                    .map(|line| {
                        let begin = line * grid.cols;
                        let cells = (begin..(begin + grid.cols).min(count)).filter_map(|index| {
                            listing.entry(index).map(|file| {
                                let clicked_path = file.path.clone();
                                let edit = workspace
                                    .operations
                                    .inline_rename(id, tab.id)
                                    .filter(|edit| edit.path == file.path);
                                let native = workspace
                                    .display_icon(file, mode, window.scale_factor())
                                    .and_then(|key| {
                                        let image = workspace.shell_icons.get(&key);
                                        icons.push(key);
                                        image
                                    });
                                let selected = match &marquee {
                                    Some(area) => area.selected(index, tab.is_selected(index)),
                                    None => workspace.dragging_single_row(id).map_or_else(
                                        || tab.is_selected(index),
                                        |path| path == file.path,
                                    ),
                                };
                                let dropping = drop_target.as_ref() == Some(&file.path);
                                let label_hit = (workspace.desktop.click_rename
                                    && selected
                                    && edit.is_none()
                                    && !tab.columns_active()
                                    && tab.selection.single_path() == Some(&file.path))
                                .then(RenameLabel::default);
                                row(
                                    (
                                        index,
                                        file,
                                        cx.weak_entity(),
                                        &*window,
                                        tab.tree_active().then(|| {
                                            disclosure(
                                                id,
                                                tab,
                                                file,
                                                index,
                                                layout.name_width,
                                                workspace.palette,
                                                cx,
                                            )
                                        }),
                                    ),
                                    &layout,
                                    selected || dropping,
                                    workspace,
                                    id,
                                    (edit, label_hit.clone()),
                                    native,
                                )
                                .when(edit.is_none(), |row| {
                                    let path = file.path.clone();
                                    row.drag_over::<crate::marks::TagDrag>(move |s, _, _, _| {
                                        s.bg(p.selected)
                                    })
                                    .on_drop(cx.listener(
                                        move |this, tag: &crate::marks::TagDrag, w, cx| {
                                            cx.stop_propagation();
                                            let tab = this.pane(id).tab();
                                            if tab.virtual_location()
                                                || tab.navigation.pending().is_some()
                                            {
                                                return;
                                            }
                                            let selection = tab.visible_selection();
                                            let targets = if selection.contains(&path) {
                                                selection
                                                    .paths()
                                                    .map(std::path::Path::to_owned)
                                                    .collect()
                                            } else {
                                                vec![path.clone()]
                                            };
                                            this.mark_paths(
                                                &targets,
                                                std::slice::from_ref(&tag.0),
                                                true,
                                                w,
                                                cx,
                                            );
                                        },
                                    ))
                                })
                                .when(dropping, |row| {
                                    row.bg(workspace.palette.selected)
                                        .border_1()
                                        .border_color(workspace.palette.accent)
                                })
                                .when(edit.is_none() && !rename_click, |row| {
                                    row.on_click(cx.listener(move |this, event, window, cx| {
                                        if let gpui::ClickEvent::Mouse(mouse) = event
                                            && (!this.item_hit(id, mouse.down.position)
                                                || !this.item_hit(id, mouse.up.position))
                                        {
                                            return;
                                        }
                                        if this.paint_tag(&clicked_path, window, cx) {
                                            return;
                                        }
                                        if let Some(area) =
                                            label_hit.as_ref().and_then(|cell| cell.get())
                                            && rename_click_hit(event, area)
                                        {
                                            this.queue_click_rename(id, &clicked_path, window, cx);
                                        }
                                        this.select_row(id, &clicked_path, event, window, cx)
                                    }))
                                })
                                .into_any_element()
                            })
                        });
                        let painted = painted.clone();
                        div()
                            .flex()
                            .w_full()
                            .h(grid.height)
                            .children(cells)
                            .on_children_prepainted(move |bounds, _, _| {
                                painted.borrow_mut().0.extend(
                                    bounds
                                        .into_iter()
                                        .enumerate()
                                        .map(|(col, b)| (b, begin + col)),
                                );
                            })
                    })
                    .collect();
                if !icons.is_empty() {
                    workspace.load_shell_icons(icons, window, cx);
                }
                rows
            })
            .unwrap_or_default()
        },
    )
    .track_scroll(scroll.clone())
    .size_full();

    // 菜单弹层打开后会遮挡列表的鼠标事件.在构建新菜单时直接按视口命中,
    // 避免紧接着在另一行按右键时,列表收不到用于记录目标的按下事件.
    let menu_target = move |this: &Workspace, point: gpui::Point<gpui::Pixels>| -> Option<Entry> {
        let tab = this.pane(id).tab();
        let bounds = base_scroll.bounds();
        if tab.id != serial || !bounds.contains(&point) || !this.item_hit(id, point) {
            return None;
        }
        let list = tab.visible()?;
        let (snapshot, order) = order.as_ref()?;
        if !std::sync::Arc::ptr_eq(snapshot, &list.snapshot)
            || !std::sync::Arc::ptr_eq(order, &list.order)
        {
            return None;
        }
        let row = if tab.photos.wall.is_some() {
            tab.hit_index(
                point.x - bounds.left(),
                point.y - bounds.top() - base_scroll.offset().y,
            )
        } else {
            cells_frame.borrow().hit(point, mode.details())?
        };
        list.entry(row).cloned()
    };
    let menu_view = cx.weak_entity();
    #[cfg(target_os = "macos")]
    let native_right = workspace.macos_settings.native_menu && id != PaneId::Results;
    #[cfg(windows)]
    let native_right = true;
    let editing = workspace.operations.inline_rename(id, tab.id).is_some();
    let list_bounds = workspace.list_bounds[id.index()].clone();
    #[cfg(target_os = "macos")]
    let target_tab = tab.id;
    let wheel_view = cx.weak_entity();
    let horizontal = pane.column_scroll.clone();

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .when_some(header, |list, header| list.child(header))
        .when(tab.photos.wall.is_some(), |d| {
            d.child(crate::photos::bar(workspace, id, cx))
        })
        .child({
            let dest = tab.id;
            let body = div()
                .id(("file-list-body", id.index()))
                .when(id != PaneId::Results, |d| {
                    d.drag_over::<crate::window::network::ObjectDrag>(move |s, _, _, _| {
                        s.bg(p.selected)
                    })
                    .on_drop(cx.listener(
                        move |ws, drag: &crate::window::network::ObjectDrag, _, cx| {
                            ws.drop_objects(drag, id, dest, cx)
                        },
                    ))
                });
            #[cfg(windows)]
            let body = body.when(id != PaneId::Results, |d| {
                d.drag_over::<crate::window::computer::device::DeviceDrag>(move |s, _, _, _| {
                    s.bg(p.selected)
                })
                .on_drop(cx.listener(
                    move |this, drag: &crate::window::computer::device::DeviceDrag, w, cx| {
                        this.drop_device(drag, id, w, cx)
                    },
                ))
            });
            let body = body
                .when(id != PaneId::Results, |body| {
                    body.drag_over::<crate::window::collection::StationDrag>(
                        move |style, _, _, _| style.bg(p.selected),
                    )
                    .on_drop(cx.listener(
                        move |this, drag: &crate::window::collection::StationDrag, w, cx| {
                            this.drop_station(drag, id, w, cx)
                        },
                    ))
                })
                .key_context(if editing {
                    "XfmEditingList"
                } else {
                    "XfmFileList"
                })
                .track_focus(&pane.list_focus)
                .on_key_down(cx.listener(Workspace::type_to_select))
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    gpui::canvas(
                        move |bounds, _, _| {
                            list_bounds.set(Some(bounds));
                            name_bounds.borrow_mut().clear();
                        },
                        move |bounds, (), window, _| {
                            window.on_mouse_event(
                                move |event: &gpui::ScrollWheelEvent, phase, window, cx| {
                                    use gpui_component::WindowExt;
                                    if !phase.capture()
                                        || !bounds.contains(&event.position)
                                        || window.has_active_dialog(cx)
                                    {
                                        return;
                                    }
                                    #[cfg(target_os = "macos")]
                                    if matches!(event.delta, gpui::ScrollDelta::Pixels(_))
                                        && id != PaneId::Results
                                    {
                                        let _ = wheel_view.update(cx, |this, cx| {
                                            let tab = this.pane(id).tab();
                                            let available = !overflow
                                                && !tab.columns_active()
                                                && tab.preview.is_none()
                                                && tab.navigation.pending().is_none()
                                                && this.marquee.is_none()
                                                && this.file_drag.is_none()
                                                && !this.privacy.active()
                                                && this
                                                    .operations
                                                    .inline_rename(id, tab.id)
                                                    .is_none();
                                            if let Some(forward) = this.panes[id.index()]
                                                .tab_mut()
                                                .history_swipe
                                                .update(event, available)
                                                && this.pane(id).tab().can_step(forward)
                                            {
                                                this.step_in(id, forward, window, cx);
                                                cx.stop_propagation();
                                            }
                                        });
                                    }
                                    let delta = event.delta.pixel_delta(theme::ROW);
                                    if !event.modifiers.control {
                                        let dx = if event.modifiers.shift && delta.x == px(0.) {
                                            delta.y
                                        } else {
                                            delta.x
                                        };
                                        if overflow
                                            && dx != px(0.)
                                            && (event.modifiers.shift || dx.abs() > delta.y.abs())
                                        {
                                            let x = (horizontal.offset().x + dx)
                                                .clamp(-horizontal.max_offset().width, px(0.));
                                            horizontal.set_offset(gpui::point(x, px(0.)));
                                            cx.stop_propagation();
                                            window.refresh();
                                        }
                                        return;
                                    }
                                    if delta.y != px(0.) {
                                        let _ = wheel_view.update(cx, |this, cx| {
                                            this.zoom_display(id, event, window, cx);
                                        });
                                    }
                                },
                            );
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event, window, cx| {
                        this.start_marquee(id, event, window, cx);
                    }),
                )
                .when(count > 0, |body| body.child(items))
                .when_some(
                    tab.photos
                        .wall
                        .clone()
                        .filter(|w| w.rail > 0. && !w.groups.is_empty()),
                    |d, w| d.child(crate::photos::rail(workspace, id, w, cx)),
                )
                .when(count == 0, |body| {
                    let message = if id == PaneId::Results && !tab.search.active() {
                        ""
                    } else if id != PaneId::Results
                        && !tab.search.recursive()
                        && tab.navigation.pending().is_none()
                        && tab.normal_listing().is_none()
                    {
                        xfm_core::tr("目录不可用, 请刷新重试")
                    } else if tab.search.busy() {
                        xfm_core::tr("正在搜索...")
                    } else if tab.search.error.is_some() {
                        xfm_core::tr("搜索已暂停")
                    } else if tab.search.active() && tab.search.empty_volumes {
                        xfm_core::tr("本地索引为空, 请在设置 > 搜索中查看各磁盘状态")
                    } else if tab.search.active()
                        && tab.navigation.pending().is_none()
                        && tab.preview.is_none()
                        && tab.visible().is_some_and(|v| {
                            v.directory.entries.is_empty() || tab.photos.wall.is_none()
                        })
                    {
                        return body.child(empty_search::view(workspace, id, cx));
                    } else if tab.photos.wall.is_some() {
                        xfm_core::tr("没有照片")
                    } else if tab.search.active() {
                        xfm_core::tr("没有匹配项")
                    } else if tab.navigation.pending().is_some() {
                        xfm_core::tr("正在读取目录")
                    } else if tab
                        .visible()
                        .is_some_and(|listing| !listing.directory.entries.is_empty())
                    {
                        xfm_core::tr("没有可见项目")
                    } else {
                        xfm_core::tr("空目录")
                    };
                    body.child(
                        div()
                            .px(theme::INSET)
                            .py(theme::INSET)
                            .text_color(p.muted)
                            .child(message),
                    )
                })
                .when_some(rectangle, |body, rectangle| {
                    body.child(
                        div()
                            .absolute()
                            .left(rectangle.origin.x - bounds.origin.x)
                            .top(rectangle.origin.y - bounds.origin.y)
                            .w(rectangle.size.width)
                            .h(rectangle.size.height)
                            .border_1()
                            .border_color(p.accent)
                            .bg(p.accent.opacity(0.16)),
                    )
                })
                .when(highlight_drop, |body| {
                    body.child(
                        div()
                            .absolute()
                            .size_full()
                            .border_2()
                            .border_color(p.accent)
                            .bg(p.accent.opacity(0.08)),
                    )
                })
                .when(count > 0 && workspace.file_scrollbar, |body| {
                    body.child(
                        div().absolute().inset_0().child(
                            Scrollbar::vertical(&scroll).scrollbar_show(ScrollbarShow::Always),
                        ),
                    )
                });
            #[cfg(target_os = "macos")]
            let body = body.when(id != PaneId::Results, |body| {
                body.drag_over::<gpui::ExternalPaths>(move |style, _, _, _| {
                    style.bg(p.accent.opacity(0.09))
                })
                .on_drop(cx.listener(
                    move |this, files: &gpui::ExternalPaths, window, cx| {
                        this.drop_finder_files(id, target_tab, None, files.paths(), window, cx);
                    },
                ))
            });
            if editing {
                body.into_any_element()
            } else if native_right {
                body.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                        this.activate_pane(id, w, cx);
                        let point = e.position;
                        let entry = menu_target(this, point);
                        if let Some(file) = entry.clone()
                            && this.start_file_drag(id, file, point)
                        {
                            if let Some(d) = this.file_drag.as_mut() {
                                d.right = true;
                            }
                            #[cfg(windows)]
                            if let Some(hit) = entry.as_ref() {
                                this.press_menu(id, point, hit, e.modifiers.shift, w, cx);
                            }
                        } else {
                            this.open_platform_context_menu(id, point, entry.as_ref(), w, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .into_any_element()
            } else {
                body.context_menu(move |menu, window, cx| {
                    let point = window.mouse_position();
                    let (_target, native) = menu_view
                        .update(cx, |this, cx| {
                            this.activate_pane(id, window, cx);
                            let target = menu_target(this, point);
                            let opened = this.open_platform_context_menu(
                                id,
                                point,
                                target.as_ref(),
                                window,
                                cx,
                            );
                            (target, opened)
                        })
                        .unwrap_or_default();
                    if native {
                        return menu;
                    }
                    crate::context_menu::file_menu(menu, id, _target, menu_view.clone(), window, cx)
                })
                .into_any_element()
            }
        })
        .when(overflow && workspace.file_scrollbar, |list| {
            list.child(div().relative().w_full().h(px(12.)).flex_none().child(
                Scrollbar::horizontal(&pane.column_scroll).scrollbar_show(ScrollbarShow::Always),
            ))
        })
}

fn preview_image(mode: Display, kind: Kind, native: bool) -> Option<PreviewImage> {
    match (mode.preset(), native) {
        (Display::Preview | Display::Thumbnails, true) => Some(PreviewImage::ThumbnailOrSystemIcon),
        (Display::Preview | Display::Thumbnails, false) if kind == Kind::File => {
            Some(PreviewImage::ThumbnailOnly)
        }
        (_, true) if mode.icon_size() > 16. => Some(PreviewImage::SystemIcon),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", test))]
fn scaled_pixels(base: u32, points: f32, scale: f32) -> u32 {
    base.max((points * scale).ceil() as u32).min(256)
}
#[test]
fn retina_preview_cache_uses_physical_pixels_with_a_cap() {
    assert_eq!(scaled_pixels(64, 52., 1.), 64);
    assert_eq!(scaled_pixels(64, 52., 2.), 104);
    assert_eq!(scaled_pixels(192, 192., 2.), 256);
}
fn preview_key(
    file: &Entry,
    mode: Display,
    native: bool,
    exceptions: &xfm_core::NativeIconExtensions,
) -> Option<FileIconKind> {
    if file.symlink {
        return None;
    }
    if file
        .details
        .attributes()
        .is_some_and(|attrs| attrs.link || attrs.offline)
    {
        return None;
    }
    #[cfg(windows)]
    let individual = file.kind == Kind::File
        && file.extension().is_some_and(|ext| {
            if ext.eq_ignore_ascii_case(std::ffi::OsStr::new("lnk")) {
                true
            } else if native {
                ext.eq_ignore_ascii_case(std::ffi::OsStr::new("exe"))
            } else {
                exceptions.contains(ext)
            }
        });
    // macOS 应用包按目录列出, 以实际路径后缀判定, 图标由后台获取
    #[cfg(target_os = "macos")]
    let individual = !native
        && file
            .path
            .extension()
            .is_some_and(|ext| exceptions.contains(ext));
    // 快捷方式需要按路径单独提取本地图标, 其他文件沿用用户的关联设置
    // 复用缩略图的本地访问检查,后台加载与文件版本缓存.
    let cover = cfg!(windows)
        && !individual
        && (matches!(
            mode.preset(),
            Display::Thumbnails | Display::Preview | Display::Large
        ) && file.kind == Kind::Directory
            || mode.preset() == Display::Large
                && (xfm_preview::is_image(file)
                    || xfm_preview::album::video(file)
                    || file.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                        xfm_core::office_family(&s.to_ascii_lowercase()).is_some()
                    })));
    let image = cover
        .then_some(PreviewImage::ThumbnailOnly)
        .or_else(|| preview_image(mode, file.kind, native || individual))
        .or_else(|| individual.then_some(PreviewImage::SystemIcon))?;
    Some(FileIconKind::Preview {
        path: file.path.clone(),
        modified: file.modified,
        bytes: if file.kind == Kind::Directory {
            None
        } else {
            file.size
        },
        pixels: crate::icons::ShellIcons::pixels(mode),
        image,
    })
}

impl Workspace {
    pub(crate) fn system_file_icons(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.macos_settings.file_icons
        } else {
            self.windows_file_icons
        }
    }

    fn display_icon(&self, file: &Entry, mode: Display, _scale: f32) -> Option<FileIconKind> {
        if let Some(key) = preview_key(
            file,
            mode,
            self.system_file_icons(),
            &self.desktop.view.native_icon_extensions,
        ) {
            #[cfg(target_os = "macos")]
            let key = {
                let mut key = key;
                if let FileIconKind::Preview { pixels, .. } = &mut key {
                    *pixels = scaled_pixels(*pixels, mode.icon_size(), _scale);
                }
                key
            };
            return Some(key);
        }
        #[cfg(target_os = "macos")]
        return self
            .macos_settings
            .file_icons
            .then(|| FileIconKind::Path(file.path.clone()));
        #[cfg(windows)]
        self.windows_file_icons.then(|| {
            if file.kind == Kind::Directory {
                FileIconKind::Folder
            } else {
                FileIconKind::File(file.extension().map(std::ffi::OsStr::to_ascii_lowercase))
            }
        })
    }

    pub(crate) fn file_icon_key(&self, file: &Entry) -> Option<FileIconKind> {
        self.display_icon(file, Display::Details, 1.)
    }
}

pub(crate) fn entry_icon(
    file: &Entry,
    p: theme::Palette,
    native: Option<std::sync::Arc<gpui::RenderImage>>,
    size: f32,
) -> gpui::AnyElement {
    if let Some(image) = native {
        return img(image).size(px(size)).flex_shrink_0().into_any_element();
    }
    crate::icons::file::entry(file, p)
        .size(px(size))
        .into_any_element()
}

fn tree_indent(file: &Entry, tab: &DirectoryTab, width: f32) -> f32 {
    let depth = file
        .path
        .strip_prefix(tab.path())
        .map_or(0, |p| p.components().count().saturating_sub(1));
    (depth as f32 * 16.).min((width - 73. - tab.display.icon_size()).max(0.))
}

fn disclosure(
    id: PaneId,
    tab: &DirectoryTab,
    file: &Entry,
    index: usize,
    width: f32,
    p: theme::Palette,
    cx: &Context<Workspace>,
) -> gpui::AnyElement {
    let indent = tree_indent(file, tab, width);
    let spacer = div().ml(px(indent)).flex_none().w(px(16.)).h(theme::ROW);
    if !crate::tree::expandable(file) || tab.preview.is_some() {
        return spacer.into_any_element();
    }
    let open = tab.tree.expanded.contains(&file.path);
    let path = file.path.clone();
    spacer
        .id(("expand-folder", index))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if open { p.accent } else { p.muted })
        .hover(|s| s.bg(p.hover).text_color(p.accent))
        .child(crate::icons::icon(if open { "down" } else { "chevron" }).size(px(13.)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.toggle_branch(id, &path, window, cx);
        }))
        .into_any_element()
}

pub(crate) fn rename_editor(workspace: &Workspace, edit: &InlineRename) -> impl IntoElement {
    let p = workspace.palette;
    let executing = edit.executing(&workspace.operations);
    let field = |state| {
        Input::new(state)
            .xsmall()
            .w_full()
            .disabled(executing)
            .when(edit.invalid(), |input| {
                input.focus_bordered(false).border_color(p.error)
            })
    };
    div()
        .id("inline-rename")
        .key_context("XfmRename")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .relative()
        .flex()
        .items_center()
        .gap(px(3.))
        .w_full()
        .min_w_0()
        .child(div().flex_1().min_w_0().child(field(&edit.name)))
        .when_some(edit.extension.as_ref(), |row, extension| {
            row.child(".")
                .child(div().w(px(50.)).flex_shrink_0().child(field(extension)))
        })
        .when_some(edit.hint(&workspace.operations), |row, reason| {
            // 使用独立浮层, 不改变虚拟列表行高, 窄列或大图标模式也能显示原因
            row.child(
                div().absolute().left_0().top_0().child(gpui::deferred(
                    gpui::anchored()
                        .offset(gpui::point(px(0.), theme::ROW))
                        .child(
                            div()
                                .px(theme::GAP)
                                .py(px(3.))
                                .max_w(px(340.))
                                .rounded(theme::RADIUS)
                                .bg(p.canvas)
                                .border_1()
                                .border_color(p.error)
                                .text_color(p.error)
                                .text_size(theme::SMALL_TEXT)
                                .child(reason.to_owned()),
                        ),
                )),
            )
        })
}

type RenameLabel = Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>;

fn rename_click_hit(event: &gpui::ClickEvent, area: gpui::Bounds<gpui::Pixels>) -> bool {
    let gpui::ClickEvent::Mouse(mouse) = event else {
        return false;
    };
    let (down, up) = (&mouse.down, &mouse.up);
    down.button == MouseButton::Left
        && up.button == MouseButton::Left
        && down.click_count == 1
        && up.click_count == 1
        && down.modifiers == Default::default()
        && up.modifiers == Default::default()
        && (down.position.x - up.position.x).abs() < px(5.)
        && (down.position.y - up.position.y).abs() < px(5.)
        && area.contains(&down.position)
        && area.contains(&up.position)
}

impl Workspace {
    fn queue_click_rename(
        &mut self,
        id: PaneId,
        path: &std::path::Path,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        if !self.desktop.click_rename
            || tab.selection.single_path() != Some(path)
            || self.file_drag.as_ref().is_some_and(|d| d.blocks_preview())
            || self.marquee.as_ref().is_some_and(|m| m.moved)
        {
            return;
        }
        let Some(entry) = tab
            .listing
            .as_ref()
            .and_then(|list| list.entry(list.row_for(path)?))
            .cloned()
        else {
            return;
        };
        let serial = tab.id;
        // 等待系统双击间隔. 后续按键或按下鼠标会取消任务, 刷新和排序后重新核对目标
        let wait = cx
            .background_executor()
            .timer(self.browser.platform.double_click_interval());
        self.pending_rename = Some(cx.spawn_in(window, async move |weak, cx| {
            wait.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                use crate::operations::FileCommand;
                use gpui_component::WindowExt;
                this.pending_rename = None;
                let tab = this.pane(id).tab();
                if this.desktop.click_rename
                    && this.file_target() == id
                    && w.is_window_active()
                    && !w.has_active_dialog(cx)
                    && this.pane(id).list_focus.is_focused(w)
                    && tab.id == serial
                    && tab.navigation.pending().is_none()
                    && tab.selection.single_path() == Some(&entry.path)
                    && tab
                        .listing
                        .as_ref()
                        .and_then(|list| list.entry(list.row_for(&entry.path)?))
                        .is_some_and(|now| crate::preview::same_file(now, &entry))
                    && this.can_file_command(id, FileCommand::Rename, None)
                {
                    this.file_command(id, FileCommand::Rename, None, w, cx);
                }
            });
        }));
    }
}

pub(crate) fn fitting_label(
    window: &gpui::Window,
    label: &str,
    available: gpui::Pixels,
) -> Option<gpui::Pixels> {
    if label.contains(['\n', '\r']) {
        return None;
    }
    let mut style = window.text_style();
    style.font_family = theme::FONT.into();
    let measured = window.text_system().shape_line(
        label.to_owned().into(),
        theme::BODY_TEXT,
        &[style.to_run(label.len())],
        None,
    );
    (measured.width <= available).then(|| measured.width.ceil().min(available))
}

fn row(
    (index, file, owner, window, disclosure): (
        usize,
        &Entry,
        gpui::WeakEntity<Workspace>,
        &gpui::Window,
        Option<gpui::AnyElement>,
    ),
    layout: &columns::Layout,
    selected: bool,
    workspace: &Workspace,
    id: PaneId,
    (edit, label_hit): (Option<&InlineRename>, Option<RenameLabel>),
    native: Option<std::sync::Arc<gpui::RenderImage>>,
) -> gpui::Stateful<Div> {
    let tab = workspace.pane(id).tab();
    let mode = if tab.display.preset() == Display::Photos {
        Display::Results
    } else {
        tab.display
    };
    let size = || size_text(file, index, tab, workspace.size_slot(id));
    let spaced = mode.spaced() && !tab.columns_active();
    let full = full_row_drag(
        mode,
        workspace.desktop.view.full_row_selection,
        tab.columns_active(),
    ) && edit.is_none();
    let compact = !spaced
        && !tab.columns_active()
        && name_only(mode, workspace.desktop.view.full_row_selection)
        && edit.is_none();
    let p = workspace.palette;
    let active = workspace.file_target() == id;

    let (lines, stripes) = (
        !workspace.desktop.view.hide_lines,
        !workspace.desktop.view.hide_stripes,
    );
    let base = if stripes && mode.details() && index % 2 == 1 {
        p.alternate
    } else {
        p.canvas
    };
    let background = if selected {
        if active {
            p.selected
        } else {
            p.inactive_selected
        }
    } else {
        base
    };
    let grid = mode.grid(layout.viewport);
    let inset = mode.cell_inset();
    let width = (grid.cell - inset.x * 2.).max(px(1.));
    let column = if mode.details() {
        px(layout.name_width)
    } else {
        width
    };
    let group = tab.visible().and_then(|list| {
        let opts = list.sort.extra;
        if !(mode.details() || mode.preset() == Display::List)
            || tab.tree_active()
            || tab.columns_active()
        {
            return None;
        }
        let bucket = opts.group_rank(file)?;
        let head = index == 0
            || list
                .entry(index - 1)
                .is_none_or(|f| opts.group_rank(f).as_ref() != Some(&bucket));
        Some((group_title(bucket, opts.group_month), head))
    });
    let mark = workspace.marks.get(&file.path);
    let style = workspace.desktop.quick_tools.display();
    let tag_column = layout.cells.iter().any(|(k, _)| *k == SortKey::Tags);
    let show_tags = !mark.tags.is_empty()
        && (tag_column || style != xfm_core::TagDisplay::Hidden)
        && edit.is_none();
    let badges =
        show_tags && !tag_column && style == xfm_core::TagDisplay::Badges && !mode.stacked();
    let end_markers = show_tags && !badges && !mode.stacked() && !tag_column;
    let marker_width = || crate::marks::tags::marker_width(style, mark.tags.len());
    let highlight = workspace
        .marks
        .highlight(&file.path, file.kind == Kind::Directory, &mark.tags);
    let diff = workspace.diff_label(id, &file.path);
    let name = display_name(file, &workspace.desktop.view);
    let label = match &diff {
        Some(label) => format!("[{label}] {name}"),
        None => name,
    };
    let label = if mode.details()
        && let Some(hit) = tab.visible().and_then(|l| l.hit(&file.path))
    {
        format!("{label}   |   {}", hit.1)
    } else {
        label
    };
    let mut text = div()
        .when(!compact && !spaced && !full, |d| d.w_full())
        .when(full, |d| d.max_w_full());
    #[cfg(target_os = "macos")]
    if compact {
        // 选中区域按实际排版收缩时, 不再用逐字符估算值判断整行能否放下.
        let mut extra = if mode.details() {
            theme::INSET
        } else {
            theme::GAP
        };
        extra += theme::GAP * 2. + px(mode.icon_size());
        if mark.pinned {
            extra += px(13.) + theme::GAP;
        }
        if disclosure.is_some() {
            extra += px(tree_indent(file, tab, layout.name_width) + 16.) + theme::GAP;
        }
        let available = (column - extra).max(px(0.));
        text = if let Some(width) = fitting_label(window, &label, available) {
            text.w(width).whitespace_nowrap()
        } else {
            text.w(available).truncate()
        };
    } else {
        text = text.truncate();
    }
    #[cfg(windows)]
    {
        text = text.truncate();
    }
    let alignment = layout
        .align
        .iter()
        .find(|v| v.0 == SortKey::Name)
        .map_or(0, |v| v.1);
    let text = text
        .when(mode.details() && alignment == 2, |d| d.text_center())
        .when(mode.details() && alignment == 3, |d| d.text_right());
    let name = div()
        .when(full, |cell| {
            let areas = workspace.name_bounds[id.index()].clone();
            let icon = usize::from(group.is_some())
                + usize::from(disclosure.is_some())
                + usize::from(mark.pinned);
            cell.on_children_prepainted(move |bounds, _, _| {
                if let Some(&b) = bounds.get(icon) {
                    record_drag_area(&areas, b, grid.height);
                }
            })
        })
        // 分别记录图标和文本的排版框, 图标两侧及短名称后的空白可直接起框
        .when(spaced, |cell| {
            let areas = workspace.name_bounds[id.index()].clone();
            cell.on_children_prepainted(move |bounds, _, _| {
                areas.borrow_mut().extend(bounds);
            })
        })
        .when(!compact, |cell| cell.w(column))
        .when(compact, |cell| {
            cell.relative()
                .h_full()
                .max_w(if end_markers {
                    (column - theme::INSET - px(marker_width())).max(px(26.))
                } else {
                    column
                })
                .bg(background)
                .when(!selected, |cell| cell.hover(|style| style.bg(p.hover)))
        })
        .flex_none()
        .flex()
        .items_center()
        .px(if mode.details() {
            theme::INSET
        } else {
            theme::GAP
        })
        .when(compact, |cell| cell.pr(theme::GAP))
        .gap(theme::GAP)
        .when(mode.stacked(), |cell| cell.flex_col().justify_center())
        .when_some(group.as_ref(), |cell, (label, head)| {
            cell.child(
                div()
                    .w(px((layout.name_width * 0.32).min(92.)))
                    .flex_none()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(if *head { p.accent } else { p.muted })
                    .px_1()
                    .rounded_sm()
                    .when(*head, |d| {
                        d.font_weight(FontWeight::SEMIBOLD)
                            .bg(p.accent.opacity(0.14))
                    })
                    .child(label.clone()),
            )
        })
        .children(disclosure)
        .when(mark.pinned && !mode.stacked(), |cell| {
            cell.child(icon("pushpin").size(px(13.)).text_color(p.accent))
        })
        .child(entry_icon(file, p, native, mode.icon_size()))
        .child(if let Some(edit) = edit {
            rename_editor(workspace, edit).into_any_element()
        } else {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .when(mode.stacked(), |name| {
                    name.max_w((width - theme::GAP * 2.).max(px(1.)))
                        .text_center()
                })
                .when(!mode.stacked() && !compact && !spaced && !badges, |name| {
                    name.flex_1()
                })
                .when(full, |name| {
                    let areas = workspace.name_bounds[id.index()].clone();
                    let name = match alignment {
                        2 if mode.details() => name.items_center(),
                        3 if mode.details() => name.items_end(),
                        _ => name.items_start(),
                    };
                    name.on_children_prepainted(move |bounds, _, _| {
                        if let Some(&b) = bounds.first() {
                            record_drag_area(&areas, b, grid.height);
                        }
                    })
                })
                .child(
                    text.when_some(label_hit, |text, area| {
                        let name = display_name(file, &workspace.desktop.view);
                        text.on_children_prepainted(move |bounds, win, _| {
                            let Some(mut b) = bounds.first().copied() else {
                                return;
                            };
                            if let Some(width) = fitting_label(win, &name, b.size.width) {
                                if mode.details() && alignment == 3 {
                                    b.origin.x += b.size.width - width;
                                } else if mode.stacked() || mode.details() && alignment == 2 {
                                    b.origin.x += (b.size.width - width) / 2.;
                                }
                                b.size.width = width;
                            }
                            area.set(Some(b));
                        })
                    })
                    .when(mark.color != xfm_core::TabColor::Default, |d| {
                        d.text_color(p.tab_color(mark.color))
                    })
                    .when(diff.is_some(), |d| d.text_color(p.accent))
                    .child(label),
                )
                .when(mode == Display::Results, |name| {
                    name.child(
                        div()
                            .w_full()
                            .truncate()
                            .text_color(p.muted)
                            .text_size(theme::SMALL_TEXT)
                            .child(
                                tab.visible()
                                    .and_then(|l| l.hit(&file.path))
                                    .map(|h| h.1.clone())
                                    .or_else(|| file.path.parent().map(|p| p.display().to_string()))
                                    .unwrap_or_default(),
                            ),
                    )
                })
                .when(mode.preset() == Display::Tiles, |name| {
                    let kind = kind_text(file);
                    let size = size();
                    name.child(
                        div()
                            .truncate()
                            .text_color(p.muted)
                            .text_size(theme::SMALL_TEXT)
                            .child(if size.is_empty() {
                                kind
                            } else {
                                format!("{kind} | {size}")
                            }),
                    )
                })
                .into_any_element()
        })
        .when(
            mode.details()
                && edit.is_none()
                && (cfg!(target_os = "macos") || file.details.attributes().is_some_and(|a| a.link)),
            |cell| {
                cell.when_some(
                    tab.visible()
                        .and_then(|list| workspace.metadata.cloud_label(id, file, &list.snapshot)),
                    |cell, label| {
                        cell.child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .flex_none()
                                .child(label),
                        )
                    },
                )
            },
        )
        .when_some(highlight.filter(|(_, n)| *n > 0), |d, (_, n)| {
            d.child(
                div()
                    .text_size(px(11.))
                    .text_color(p.accent)
                    .child(xfm_core::i18n::render("内含 {}", &[n.to_string()])),
            )
        })
        .when(badges || end_markers && !compact, |d| {
            d.when(end_markers && spaced, |d| d.child(div().flex_1()))
                .child(
                    div()
                        .flex()
                        .max_w(px(if badges {
                            (layout.name_width * 0.44).clamp(36., 176.)
                        } else {
                            marker_width()
                        }))
                        .flex_none()
                        .overflow_hidden()
                        .child(workspace.tag_badges(
                            &file.path,
                            &mark.tags,
                            !badges,
                            owner.clone(),
                        )),
                )
        })
        .when(
            tab.columns_active() && file.kind == Kind::Directory && edit.is_none(),
            |cell| {
                cell.child(
                    icon("chevron")
                        .size(px(12.))
                        .text_color(p.muted)
                        .flex_none(),
                )
            },
        );
    let name = if compact {
        let areas = workspace.name_bounds[id.index()].clone();
        div()
            .w(column)
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .child(
                name.child(
                    gpui::canvas(
                        move |bounds, _, _| areas.borrow_mut().push(bounds),
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .size_full(),
                ),
            )
            .when(end_markers, |d| {
                d.justify_between()
                    .pr(theme::INSET)
                    .child(workspace.tag_badges(&file.path, &mark.tags, true, owner.clone()))
            })
    } else {
        name
    };
    let mut name = Some(name);
    div()
        .id(("file-row", index))
        .relative()
        .when(mode.details(), |cell| {
            cell.w(px(layout.content)).flex_none().left(layout.offset)
        })
        .when(!mode.details(), |cell| {
            cell.w(width)
                .mx(inset.x)
                .my(inset.y)
                .flex_none()
                .overflow_hidden()
        })
        .flex()
        .items_center()
        .h(grid.height - inset.y * 2.)
        .bg(if compact { base } else { background })
        .when(
            lines && (mode.details() || mode.preset() == Display::List),
            |cell| cell.border_b_1().border_color(p.line),
        )
        .when(!selected && !compact, |row| {
            row.hover(|style| style.bg(p.hover))
        })
        .map(|row| {
            if !mode.details() {
                return row.children(name);
            }
            let mut row = row;
            for (key, width) in &layout.cells {
                if *key == SortKey::Name {
                    row = row.children(name.take());
                } else if *key == SortKey::Tags {
                    row = row.child(
                        div()
                            .w(px(*width))
                            .flex_none()
                            .overflow_hidden()
                            .px(theme::INSET)
                            .when(show_tags, |d| {
                                d.child(workspace.tag_badges(
                                    &file.path,
                                    &mark.tags,
                                    false,
                                    owner.clone(),
                                ))
                            }),
                    );
                } else {
                    let key = *key;
                    let list = tab.visible();
                    let value = list
                        .filter(|_| key.metadata() || key.digest() || key.count())
                        .and_then(|l| workspace.metadata.current(key, file, l));
                    let calculate = value.is_none()
                        && ((key.digest() && file.kind == Kind::File)
                            || (key.count() && file.kind == Kind::Directory))
                        && !file.symlink
                        && !file
                            .details
                            .attributes()
                            .is_some_and(|a| a.link || a.offline)
                        && workspace.folder_eligible(id);
                    let git = if key == SortKey::GitStatus {
                        workspace.metadata.git_state(id, file)
                    } else {
                        None
                    };
                    let text = if key == SortKey::GitStatus {
                        git.map(|s| s.label().to_owned()).unwrap_or_default()
                    } else if calculate {
                        xfm_core::tr("计算").to_owned()
                    } else if key == SortKey::RelativePath {
                        file.path
                            .strip_prefix(tab.path())
                            .unwrap_or(&file.path)
                            .display()
                            .to_string()
                    } else {
                        value
                            .map(|s| if s.is_empty() { "-".into() } else { s })
                            .unwrap_or_else(|| columns::text(key, file, size))
                    };
                    let align = layout.align.iter().find(|v| v.0 == key).map_or(0, |v| v.1);
                    let numeric = matches!(
                        key,
                        SortKey::Size
                            | SortKey::Kib
                            | SortKey::Bytes
                            | SortKey::Allocated
                            | SortKey::AllocatedBytes
                            | SortKey::AllocatedKib
                    ) || key.count();
                    if matches!(
                        key,
                        SortKey::Size
                            | SortKey::Kind
                            | SortKey::Modified
                            | SortKey::Created
                            | SortKey::Accessed
                    ) && !text.contains(['\r', '\n'])
                    {
                        row = row.child(columns::value_cell(
                            text,
                            px(*width),
                            numeric,
                            align,
                            p.muted,
                            window,
                        ));
                        continue;
                    }
                    let fraction = match key {
                        SortKey::AllocatedBar | SortKey::SizeBar => {
                            let n = if key == SortKey::AllocatedBar {
                                workspace
                                    .metadata
                                    .text(SortKey::AllocatedBytes, file)
                                    .and_then(|s| s.parse().ok())
                            } else {
                                file.size
                            };
                            n.map(|n| n as f32 / list.map_or(1, |l| l.max_size.max(1)) as f32)
                        }
                        SortKey::ModifiedBar | SortKey::CreatedBar => {
                            let time = if key == SortKey::ModifiedBar {
                                file.modified
                            } else {
                                file.details.created
                            };
                            time.map(|t| {
                                1. / (1. + t.elapsed().unwrap_or_default().as_secs_f32() / 2592000.)
                            })
                        }
                        _ => None,
                    };
                    row = row.child(
                        div()
                            .relative()
                            .w(px(*width))
                            .flex_shrink_0()
                            .px(theme::INSET)
                            .text_color(match git {
                                Some(
                                    xfm_filesystem::git_status::State::Added
                                    | xfm_filesystem::git_status::State::Clean,
                                ) => p.tab_color(xfm_core::TabColor::Green),
                                Some(xfm_filesystem::git_status::State::Outgoing) => {
                                    p.tab_color(xfm_core::TabColor::Orange)
                                }
                                Some(xfm_filesystem::git_status::State::Ignored) => {
                                    p.muted.opacity(0.75)
                                }
                                Some(xfm_filesystem::git_status::State::Modified) => p.accent,
                                Some(
                                    xfm_filesystem::git_status::State::Conflict
                                    | xfm_filesystem::git_status::State::Deleted,
                                ) => p.error,
                                _ => p.muted,
                            })
                            .text_size(theme::SMALL_TEXT)
                            .when(numeric, |cell| cell.font(theme::numeric_font()))
                            .when(align == 3 || align == 0 && numeric, |cell| {
                                cell.text_right()
                            })
                            .when(align == 2, |cell| cell.text_center())
                            .when_some(fraction, |cell, n| {
                                cell.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .bottom_0()
                                        .h(px(3.))
                                        .w(px(*width * n.clamp(0., 1.)))
                                        .bg(p.accent.opacity(0.55)),
                                )
                            })
                            .truncate()
                            .child(text)
                            .map(|cell| {
                                if calculate {
                                    let owner = owner.clone();
                                    let path = file.path.clone();
                                    cell.id(("calculate", key as usize))
                                        .text_color(p.accent)
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            cx.stop_propagation();
                                            let _ = owner.update(cx, |ws, cx| {
                                                ws.compute_columns(
                                                    id,
                                                    false,
                                                    Some(path.clone()),
                                                    cx,
                                                )
                                            });
                                        })
                                        .into_any_element()
                                } else {
                                    cell.into_any_element()
                                }
                            }),
                    );
                }
            }
            row
        })
        .when(group.as_ref().is_some_and(|(_, head)| *head), |row| {
            row.border_t_1().border_color(p.accent.opacity(0.6))
        })
        .when(selected && active, |row| {
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.))
                    .bg(p.accent),
            )
        })
        .when_some(highlight, |d, (direct, inside)| {
            if direct {
                d.bg(p.selected)
            } else if inside == 0 {
                d.opacity(0.42)
            } else {
                d
            }
        })
        .when(show_tags && mode.stacked(), |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .left(px(5.))
                    .child(workspace.tag_badges(&file.path, &mark.tags, true, owner.clone())),
            )
        })
        .when(mark.pinned && mode.stacked(), |cell| {
            cell.child(
                div()
                    .absolute()
                    .top(px(3.))
                    .right(px(4.))
                    .child(icon("pushpin").size(px(14.)).text_color(p.accent)),
            )
        })
}

impl Workspace {
    fn size_slot(&self, id: PaneId) -> Option<&crate::folder_sizes::Slot> {
        let tab = self.pane(id).tab();
        if self.desktop.view.folder_sizes && !tab.search.active() && tab.preview.is_none() {
            self.folder_sizes.get(id.index())
        } else {
            None
        }
    }
}

pub(crate) fn display_name(file: &Entry, options: &xfm_core::ViewOptions) -> String {
    let mut name = file.name().to_string_lossy().into_owned();
    if cfg!(windows) && options.hide_lnk_extension && file.kind == Kind::File {
        trim_shortcut_suffix(&mut name);
    }
    name
}

fn trim_shortcut_suffix(name: &mut String) {
    if name.len() > 4 && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".lnk") {
        name.truncate(name.len() - 4);
    }
}

#[test]
fn shortcut_suffix_is_display_only() {
    for (name, expected) in [
        ("简体.LnK", "简体"),
        ("app.exe.lnk", "app.exe"),
        (".lnk", ".lnk"),
        ("x.lnk.txt", "x.lnk.txt"),
        ("启动器", "启动器"),
    ] {
        let mut label = name.to_owned();
        trim_shortcut_suffix(&mut label);
        assert_eq!(label, expected);
    }
}

pub fn selection_summary(workspace: &Workspace, id: PaneId) -> Option<String> {
    let tab = workspace.pane(id).tab();
    let slot = workspace.size_slot(id);
    let selection = tab.visible_selection();
    let count = selection.len();
    if count == 0 {
        return None;
    }
    if count > 1 {
        return slot.map(|slot| xfm_core::i18n::render("合计 {}", &[folder_text(slot.total(tab))]));
    }
    let listing = tab.visible()?;
    let row = listing.row_for(selection.single_path()?)?;
    let entry = listing.entry(row)?;
    Some(selection_details(entry, size_text(entry, row, tab, slot)))
}

fn selection_details(entry: &Entry, size: String) -> String {
    if size == "-" {
        xfm_core::i18n::render(
            "{}  |  修改于 {}",
            &[kind_text(entry), modification_text(entry)],
        )
    } else {
        xfm_core::i18n::render(
            "{}  |  大小 {}  |  修改于 {}",
            &[kind_text(entry), size, modification_text(entry)],
        )
    }
}

fn kind_text(file: &Entry) -> String {
    match (file.kind, file.symlink) {
        (Kind::Directory, false) => xfm_core::tr("文件夹").into(),
        (Kind::Directory, true) => xfm_core::tr("文件夹链接").into(),
        (Kind::Application, false) => xfm_core::tr("应用程序").into(),
        (Kind::Application, true) => xfm_core::tr("应用链接").into(),
        (Kind::File, true) => xfm_core::tr("文件链接").into(),
        (Kind::Unknown, true) => xfm_core::tr("目标不可用").into(),
        (_, true) => xfm_core::tr("符号链接").into(),
        (Kind::Unknown, false) => xfm_core::tr("未知").into(),
        (Kind::Other, false) => xfm_core::tr("特殊文件").into(),
        (Kind::File, false) => file.extension().map_or_else(
            || xfm_core::tr("文件").into(),
            |ext| {
                xfm_core::i18n::render(
                    "{} 文件",
                    &[ext.to_string_lossy().to_uppercase().to_string()],
                )
            },
        ),
    }
}

fn folder_text(value: Option<FolderSize>) -> String {
    match value {
        Some(FolderSize::Complete(bytes)) => format_size(bytes),
        Some(FolderSize::Incomplete) => xfm_core::tr("不完整").into(),
        Some(FolderSize::Skipped) => xfm_core::tr("已跳过").into(),
        Some(FolderSize::Unavailable) => xfm_core::tr("不可用").into(),
        None => xfm_core::tr("统计中...").into(),
    }
}

fn size_text(
    file: &Entry,
    row: usize,
    tab: &DirectoryTab,
    slot: Option<&crate::folder_sizes::Slot>,
) -> String {
    if let Some(slot) = slot
        && matches!(file.kind, Kind::Directory | Kind::Application)
        && !file.symlink
    {
        return folder_text(tab.listing.as_ref().and_then(|list| slot.get(list, row)));
    }
    match (file.size, file.kind) {
        (Some(bytes), _) => format_size(bytes),
        (None, Kind::Directory | Kind::Application) => "-".into(),
        (None, _) => xfm_core::tr("未知").into(),
    }
}

fn modification_text(file: &Entry) -> String {
    file.modified
        .and_then(modified_text)
        .unwrap_or_else(|| xfm_core::tr("未知").into())
}

pub(crate) fn modified_text(time: SystemTime) -> Option<String> {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(offset) => offset.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    let secs = i64::try_from(nanos.div_euclid(1_000_000_000)).ok()?;
    let subsec = nanos.rem_euclid(1_000_000_000) as u32;
    DateTime::from_timestamp(secs, subsec).map(|stamp| {
        stamp
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
}

pub(crate) use xfm_core::format_size;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_details_do_not_repeat_the_filename_or_path() {
        let mut entry = Entry {
            path: "parent123/sample456.epub".into(),
            label: Default::default(),
            kind: Kind::File,
            symlink: false,
            hidden: false,
            size: Some(512),
            modified: Some(UNIX_EPOCH),
            details: Default::default(),
        };
        let text = selection_details(&entry, "512 B".into());
        assert!(text.contains("512 B") && text.contains(&kind_text(&entry)));
        assert!(text.contains(&modification_text(&entry)));
        assert!(!text.contains("sample456") && !text.contains("parent123"));
        entry.kind = Kind::Directory;
        let text = selection_details(&entry, "-".into());
        assert!(text.contains(&kind_text(&entry)) && text.contains(&modification_text(&entry)));
        assert!(!text.contains("sample456") && !text.contains("parent123"));
    }

    #[test]
    fn rename_requires_a_plain_single_click_within_the_name() {
        use gpui::{Bounds, ClickEvent, MouseClickEvent, point, size};
        let area = Bounds::new(point(px(40.), px(10.)), size(px(60.), px(20.)));
        let mut click = MouseClickEvent::default();
        click.down.click_count = 1;
        click.up.click_count = 1;
        click.down.button = MouseButton::Left;
        click.up.button = MouseButton::Left;
        click.down.position = point(px(50.), px(15.));
        click.up.position = click.down.position;
        let hit = |m: &MouseClickEvent| rename_click_hit(&ClickEvent::Mouse(m.clone()), area);
        assert!(hit(&click));
        let mut double = click.clone();
        double.down.click_count = 2;
        double.up.click_count = 2;
        assert!(!hit(&double));
        let mut modified = click.clone();
        modified.down.modifiers.control = true;
        assert!(!hit(&modified));
        let mut drag = click.clone();
        drag.up.position.x += px(5.);
        assert!(!hit(&drag));
        for x in [23., 110.] {
            click.down.position.x = px(x);
            click.up.position.x = px(x);
            assert!(!hit(&click));
        }
    }

    #[test]
    fn context_hit_uses_painted_rows_even_when_scroll_has_advanced() {
        use gpui::{Bounds, point, size};
        let grid = Display::Details.grid(480.);
        let h = f32::from(grid.height);
        let first = 99_980;
        let top = 77.25;
        let mut frame = PaintedCells::default();
        for i in 0..20 {
            frame.0.push((
                Bounds::new(
                    point(px(0.), px(top + i as f32 * h)),
                    size(px(480.), grid.height),
                ),
                first + i,
            ));
        }
        let mouse = point(px(90.), px(top + 17.75 * h));
        let pending_offset = -(first as f32 + 0.5) * h;
        assert_eq!(grid.row(mouse.y - px(top) - px(pending_offset)), first + 18);
        assert_eq!(frame.hit(mouse, true), Some(first + 17));
        assert_eq!(
            frame.hit(point(px(20.), px(top + 18. * h)), true),
            Some(first + 18)
        );
        assert_eq!(frame.hit(point(px(20.), px(top + 20. * h)), true), None);
        assert_eq!(frame.hit(point(px(490.), mouse.y), false), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_app_packages_get_individual_icons_until_excluded_from_native_list() {
        let mut entry = Entry {
            path: "/Applications/Example.APP".into(),
            label: xfm_core::EntryLabel::custom("Example.APP".into(), None),
            kind: Kind::Directory,
            symlink: false,
            hidden: false,
            size: None,
            modified: Some(UNIX_EPOCH),
            details: Default::default(),
        };
        let default = xfm_core::NativeIconExtensions::default();
        let empty = xfm_core::NativeIconExtensions::parse("").unwrap();
        for mode in Display::MODES {
            assert!(matches!(
                preview_key(&entry, mode, false, &default),
                Some(FileIconKind::Preview { path, image: PreviewImage::SystemIcon | PreviewImage::ThumbnailOrSystemIcon, .. }) if path == entry.path
            ));
            assert!(preview_key(&entry, mode, false, &empty).is_none());
        }
        let key = |entry: &Entry| preview_key(entry, Display::Details, false, &default);
        let first = key(&entry);
        entry.path = "/Applications/Other.app".into();
        assert_ne!(first, key(&entry));
        entry.symlink = true;
        assert!(key(&entry).is_none());
        entry.symlink = false;
        entry.path = "/Applications/Ordinary".into();
        assert!(key(&entry).is_none());
        entry.kind = Kind::File;
        entry.path = "/Users/Shared/Example.PDF".into();
        let pdf = xfm_core::NativeIconExtensions::parse("*.pdf").unwrap();
        assert!(key(&entry).is_none());
        assert!(preview_key(&entry, Display::Details, false, &pdf).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn native_icon_exceptions_use_each_files_own_icon_in_all_views() {
        let mut file = Entry {
            path: r"C:\icons\a.EXE".into(),
            label: Default::default(),
            kind: Kind::File,
            symlink: false,
            hidden: false,
            size: Some(42),
            modified: Some(UNIX_EPOCH),
            details: Default::default(),
        };
        let default = xfm_core::NativeIconExtensions::default();
        let custom = xfm_core::NativeIconExtensions::parse(".ico").unwrap();
        let icon = |file: &Entry| preview_key(file, Display::Details, false, &default);
        for mode in Display::MODES {
            let key = preview_key(&file, mode, false, &default);
            let image = if matches!(mode, Display::Thumbnails | Display::Preview) {
                PreviewImage::ThumbnailOrSystemIcon
            } else {
                PreviewImage::SystemIcon
            };
            assert!(matches!(key, Some(FileIconKind::Preview {image: k, ..}) if k == image));
        }
        for mode in [Display::Details, Display::List, Display::Small.at_size(12)] {
            let native = |file: &Entry| preview_key(file, mode, true, &custom);
            assert!(matches!(
                native(&file),
                Some(FileIconKind::Preview {
                    pixels: 32,
                    image: PreviewImage::SystemIcon,
                    ..
                })
            ));
            let mut other = file.clone();
            other.path = r"C:\icons\b.exe".into();
            assert_ne!(native(&file), native(&other));
            other.path = r"C:\icons\b.LNK".into();
            assert!(native(&other).is_some() && icon(&other).is_some());
            other.label = xfm_core::EntryLabel::custom("a.EXE".into(), Some("txt".into()));
            assert!(native(&other).is_none());
            other.label = xfm_core::EntryLabel::custom("a.EXE".into(), Some("exe".into()));
            other.symlink = true;
            assert!(native(&other).is_none());
            other.symlink = false;
            other.details.set_attributes(Some(xfm_core::Attributes {
                offline: true,
                ..Default::default()
            }));
            assert!(native(&other).is_none());
        }
        assert!(preview_key(&file, Display::Details, false, &custom).is_none());
        let first = icon(&file);
        file.path = r"C:\icons\b.EXE".into();
        assert_ne!(first, icon(&file));
        let second = icon(&file);
        file.modified = None;
        assert_ne!(second, icon(&file));
        file.symlink = true;
        assert!(icon(&file).is_none());
        file.symlink = false;
        file.kind = Kind::Directory;
        assert!(icon(&file).is_none());
    }

    #[test]
    fn xfm_icons_keep_thumbnails_without_system_placeholders() {
        for mode in [
            Display::Thumbnails,
            Display::Preview,
            Display::Thumbnails.at_size(12),
            Display::Preview.at_size(20),
            Display::Thumbnails.at_size(88),
            Display::Thumbnails.at_size(192),
        ] {
            assert_eq!(preview_image(mode, Kind::Directory, false), None);
            assert_eq!(preview_image(mode, Kind::Application, false), None);
            assert_eq!(
                preview_image(mode, Kind::File, false),
                Some(PreviewImage::ThumbnailOnly)
            );
            assert_eq!(
                preview_image(mode, Kind::File, true),
                Some(PreviewImage::ThumbnailOrSystemIcon)
            );
        }
        for mode in [
            Display::Details,
            Display::Tiles,
            Display::Medium,
            Display::Large,
            Display::Large.at_size(60),
            Display::Large.at_size(192),
            Display::Details.at_size(100),
        ] {
            assert_eq!(preview_image(mode, Kind::File, false), None);
            assert_eq!(preview_image(mode, Kind::Directory, false), None);
        }
    }

    #[test]
    fn full_row_clicks_still_leave_room_for_box_selection() {
        for mode in [Display::Details, Display::Preview, Display::List] {
            assert!(full_row_drag(mode, true, false));
            assert!(full_row_drag(mode.at_size(76), true, false));
            assert!(!full_row_drag(mode, false, false));
            assert!(!full_row_drag(mode, true, true));
            assert!(!name_only(mode, true));
        }
        for mode in [
            Display::Small,
            Display::Tiles,
            Display::Results,
            Display::Photos,
        ] {
            assert!(!full_row_drag(mode, true, false));
        }
        let areas = NameBounds::default();
        for (left, width) in [(12., 16.), (34., 68.)] {
            let bounds = gpui::Bounds::new(
                gpui::point(px(left), px(5.)),
                gpui::size(px(width), px(16.)),
            );
            record_drag_area(&areas, bounds, px(26.));
        }
        let hit = |x, y| {
            areas
                .borrow()
                .iter()
                .any(|b| b.contains(&gpui::point(px(x), px(y))))
        };
        assert!(hit(20., 1.) && hit(92., 24.));
        assert!(!hit(30., 13.) && !hit(108., 13.) && !hit(92., 27.));
    }

    #[test]
    fn grid_gaps_allow_marquee_even_with_full_row_selection() {
        assert!(!name_only(Display::Results, false));
        for mode in [Display::Details, Display::Preview, Display::List] {
            assert!(name_only(mode, false));
            assert!(!name_only(mode, true));
            assert!(name_only(mode.at_size(76), false));
            assert!(!name_only(mode.at_size(76), true));
        }
        for mode in [
            Display::Small,
            Display::Medium,
            Display::Large,
            Display::Tiles,
            Display::Thumbnails,
        ] {
            for full in [true, false] {
                assert!(
                    name_only(mode, full),
                    "{mode:?} must leave blank space for marquee"
                );
                assert!(name_only(mode.at_size(76), full));
            }
        }
    }
}
