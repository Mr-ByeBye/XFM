use super::*;
use gpui::{Pixels, Render, Window};
use gpui_component::{Side, menu::PopupMenuItem, tooltip::Tooltip};
use xfm_core::{DetailColumn, SortKey::*};

pub(crate) fn label(key: SortKey) -> &'static str {
    match key {
        Dimensions => xfm_core::tr("分辨率"),
        Duration => xfm_core::tr("时长"),
        LinkTarget => xfm_core::tr("快捷方式目标"),
        Name => xfm_core::tr("名称"),
        Size => xfm_core::tr("大小"),
        Kind => xfm_core::tr("类型"),
        Modified => xfm_core::tr("修改时间"),
        Created => xfm_core::tr("创建时间"),
        Accessed => xfm_core::tr("访问时间"),
        Extension => xfm_core::tr("扩展名"),
        Attributes => xfm_core::tr("属性"),
        Parent => xfm_core::tr("所在文件夹"),
    }
}

fn minimum(key: SortKey) -> f32 {
    match key {
        Name => 96.,
        Modified | Created | Accessed => 128.,
        Size => 72.,
        Parent | LinkTarget => 144.,
        Dimensions | Duration => 96.,
        Extension | Attributes => 86.,
        Kind => 66.,
    }
}

fn attribute_text(a: xfm_core::Attributes) -> String {
    let mut value = String::new();
    for (present, label) in [
        (a.directory, xfm_core::tr("目录")),
        (a.readonly, xfm_core::tr("只读")),
        (a.hidden, xfm_core::tr("隐藏")),
        (a.system, xfm_core::tr("系统")),
        (a.archive, xfm_core::tr("存档")),
        (a.link, xfm_core::tr("链接")),
        (a.compressed, xfm_core::tr("压缩")),
        (a.encrypted, xfm_core::tr("加密")),
        (a.offline, xfm_core::tr("脱机")),
    ] {
        if present {
            if !value.is_empty() {
                value.push_str(", ");
            }
            value.push_str(label);
        }
    }
    value
}

pub(super) fn text(key: SortKey, file: &Entry, size: impl FnOnce() -> String) -> String {
    match key {
        Dimensions | Duration | LinkTarget => String::new(),
        Name => file.name.to_string_lossy().into_owned(),
        Size => size(),
        Kind => kind_text(file),
        Modified => file.modified.and_then(modified_text).unwrap_or_default(),
        Created => file
            .details
            .created
            .and_then(modified_text)
            .unwrap_or_default(),
        Accessed => file
            .details
            .accessed
            .and_then(modified_text)
            .unwrap_or_default(),
        Extension => file
            .extension
            .as_ref()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Parent => file
            .path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Attributes => file
            .details
            .attributes
            .map(attribute_text)
            .unwrap_or_default(),
    }
}

fn defaults(search: bool) -> Vec<DetailColumn> {
    [Name, Size, Kind, if search { Parent } else { Modified }]
        .map(|key| DetailColumn { key, width: None })
        .to_vec()
}

fn normalized(saved: &[DetailColumn], search: bool) -> Vec<DetailColumn> {
    if saved.is_empty() {
        return defaults(search);
    }
    let mut cols = Vec::with_capacity(xfm_core::HeaderMenu::ALL.len());
    for col in saved {
        if !cols.iter().any(|c: &DetailColumn| c.key == col.key) {
            cols.push(DetailColumn {
                key: col.key,
                width: col.width.map(|w| w.clamp(minimum(col.key) as u16, 2048)),
            });
        }
    }
    if !cols.iter().any(|c| c.key == Name) {
        cols.insert(
            0,
            DetailColumn {
                key: Name,
                width: None,
            },
        );
    }
    cols
}

fn widths(cols: &[DetailColumn], width: f32, legacy: [f32; 4], icon: f32) -> Vec<(SortKey, f32)> {
    let weights = |col: &DetailColumn| {
        if col.width.is_some() {
            0.
        } else {
            match col.key {
                Name => legacy[0],
                Size => legacy[1],
                Kind => legacy[2],
                Modified | Parent => legacy[3],
                Created | Accessed => 0.16,
                Attributes | Extension | Duration | Dimensions => 0.10,
                LinkTarget => 0.25,
            }
        }
    };
    let base = |col: &DetailColumn| col.width.map(f32::from).unwrap_or_else(|| minimum(col.key));
    let remaining = (width - cols.iter().map(base).sum::<f32>()).max(0.);
    let total = cols.iter().map(weights).sum::<f32>();
    cols.iter()
        .map(|col| {
            let width = base(col)
                + if total > 0. {
                    remaining * weights(col) / total
                } else {
                    0.
                };
            // 仅在图标会挤掉文件名时临时扩宽, 其余列保持不动, 缩回后继续使用手调列宽.
            (
                col.key,
                if col.key == Name {
                    width.max(icon + 80.)
                } else {
                    width
                },
            )
        })
        .collect()
}

#[derive(Clone, Copy)]
struct ColumnDrag {
    pane: PaneId,
    key: SortKey,
    owner: gpui::EntityId,
}

struct ColumnGhost(SortKey, theme::Palette);
impl Render for ColumnGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.header)
            .text_color(self.1.text)
            .text_size(theme::SMALL_TEXT)
            .px(theme::INSET)
            .py(theme::GAP)
            .border_1()
            .border_color(self.1.accent)
            .child(label(self.0))
    }
}

pub(super) struct Layout {
    pub viewport: f32,
    pub content: f32,
    pub cells: Vec<(SortKey, f32)>,
    pub name_width: f32,
    pub offset: Pixels,
    pub overflow: bool,
}

impl Layout {
    pub fn new(workspace: &Workspace, id: PaneId, viewport: f32) -> Self {
        let pane = workspace.pane(id);
        if pane.tab().columns_active() {
            return Self {
                viewport,
                content: viewport,
                cells: vec![(Name, viewport)],
                name_width: viewport,
                offset: px(0.),
                overflow: false,
            };
        }
        if !pane.tab().display.details() {
            return Self {
                viewport,
                content: viewport,
                cells: Vec::new(),
                name_width: viewport,
                offset: px(0.),
                overflow: false,
            };
        }
        let search = workspace.column_slot(id) == 2;
        let cols = workspace.columns(id);
        let legacy = if search {
            xfm_core::DEFAULT_COLUMNS
        } else {
            pane.column_weights
        };
        let cells = widths(&cols, viewport, legacy, pane.tab().display.icon_size());
        let name_width = cells.iter().find(|c| c.0 == Name).map_or(viewport, |c| c.1);
        let content = cells.iter().map(|(_, w)| w).sum::<f32>().max(viewport);
        let overflow = content > viewport + 0.5;
        let offset = pane
            .column_scroll
            .offset()
            .x
            .clamp(px(viewport - content), px(0.));
        Self {
            viewport,
            content,
            cells,
            name_width,
            offset,
            overflow,
        }
    }

    pub fn header(
        &self,
        workspace: &Workspace,
        id: PaneId,
        cx: &Context<Workspace>,
    ) -> impl IntoElement + use<> {
        let pane = workspace.pane(id);
        let sort = pane.tab().sort;
        let p = workspace.palette;
        let owner = cx.entity_id();
        let view = cx.weak_entity();
        let show_tips = workspace.header_menu_dismiss.is_none();
        let mut header = div()
            .id(("details-header", id.index()))
            .w_full()
            .h(theme::ROW)
            .flex()
            .flex_none()
            .items_center()
            .bg(p.header)
            .text_color(p.muted)
            .text_size(theme::SMALL_TEXT)
            .font_weight(FontWeight::SEMIBOLD)
            .border_b_1()
            .border_color(p.border)
            .overflow_x_scroll()
            .track_scroll(&pane.column_scroll);
        let flush = !self.overflow
            && (self.cells.iter().map(|(_, w)| *w).sum::<f32>() - self.viewport).abs() < 1.;
        for (index, &(key, width)) in self.cells.iter().enumerate() {
            // 末列贴边时由面板统一画线, 列宽手柄内移, 不与双栏拖动区抢事件
            let at_edge = flush && index + 1 == self.cells.len();
            let inset = if at_edge && workspace.dual && !workspace.stacked && id == PaneId::Left {
                theme::DIVIDER * 0.5
            } else {
                px(0.)
            };
            let metadata = matches!(key, Dimensions | Duration | LinkTarget);
            let sort_cell = div()
                .id(("column-sort", key as usize))
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .px(theme::INSET)
                .gap(theme::GAP)
                .when(key == Size, |d| d.justify_end())
                .when(sort.rank(key).is_some(), |d| d.text_color(p.text))
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child(label(key))
                .when_some(sort.rank(key), |cell, (rank, desc)| {
                    cell.when(sort.extra.then[0].is_some(), |c| c.child(rank.to_string()))
                        .child(
                            icon(if desc { "down" } else { "up" })
                                .size(px(10.))
                                .text_color(p.accent),
                        )
                })
                .when(show_tips, |d| {
                    d.tooltip(|w, cx| {
                        Tooltip::new(xfm_core::tr(
                            "Shift+单击组合排序(最多3列), 右键分组或选择列, 拖动调整顺序",
                        ))
                        .build(w, cx)
                    })
                })
                .when(!metadata, |d| {
                    d.on_click(cx.listener(move |this, _, w, cx| this.sort_by(id, key, w, cx)))
                })
                .on_drag(
                    ColumnDrag {
                        pane: id,
                        key,
                        owner,
                    },
                    move |_, _, _, cx| cx.new(|_| ColumnGhost(key, p)),
                )
                .drag_over::<ColumnDrag>(move |style, drag, _, _| {
                    if drag.owner == owner && drag.pane == id && drag.key != key {
                        style.bg(p.selected).text_color(p.accent)
                    } else {
                        style
                    }
                })
                .on_drop(cx.listener(move |this, drag: &ColumnDrag, w, cx| {
                    if drag.owner == owner && drag.pane == id && drag.key != key {
                        this.move_column(id, drag.key, key, w, cx);
                    }
                }));
            header = header.child(
                div()
                    .relative()
                    .w(px(width))
                    .h_full()
                    .flex_none()
                    .flex()
                    .child(sort_cell)
                    .child(
                        Workspace::resize_handle(
                            ResizeDrag::Column {
                                pane: id,
                                key,
                                width,
                            },
                            ("column-divider", key as usize),
                            if at_edge {
                                p.border.opacity(0.)
                            } else {
                                p.border
                            },
                            cx,
                        )
                        .absolute()
                        .top_0()
                        .right(inset)
                        .when(show_tips, |d| {
                            d.tooltip(|w, cx| {
                                Tooltip::new(xfm_core::tr("拖动调整列宽, 双击适应可见内容"))
                                    .build(w, cx)
                            })
                        }),
                    ),
            );
        }
        let shown = self.cells.iter().map(|c| c.0).collect::<Vec<_>>();
        let list_focus = pane.list_focus.clone();
        header.context_menu(move |menu, w, cx| {
            // Esc 关闭菜单后恢复原焦点, 避免下一次快捷键发给已经消失的菜单
            let menu = menu.action_context(w.focused(cx).unwrap_or_else(|| list_focus.clone()));
            let group_view = view.clone();
            let mut menu = menu.min_w(px(162.)).check_side(Side::Right).submenu(
                xfm_core::tr("分组依据"),
                w,
                cx,
                move |mut menu, _, _| {
                    for key in [
                        None,
                        Some(Kind),
                        Some(Modified),
                        Some(Created),
                        Some(Size),
                        Some(Name),
                    ] {
                        let view = group_view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(key.map(label).unwrap_or(xfm_core::tr("不分组")))
                                .checked(sort.extra.group == key)
                                .on_click(move |_, w, cx| {
                                    let _ = view.update(cx, |v, cx| {
                                        v.activate_pane(id, w, cx);
                                        v.panes[id.index()].tab_mut().sort.extra.group = key;
                                        v.store_directory_view(id, None);
                                        v.remember(w);
                                        v.sort_changed(id, w, cx);
                                    });
                                }),
                        );
                    }
                    menu
                },
            );
            // 右键后指针仍在表头上, 取消延迟提示以免挡住菜单首项
            let popup = cx.entity();
            let Ok(choices) = view.update(cx, |ws, cx| {
                ws.header_menu_dismiss =
                    Some(cx.subscribe(&popup, |ws, _, _: &gpui::DismissEvent, cx| {
                        ws.header_menu_dismiss = None;
                        cx.notify();
                    }));
                cx.notify();
                ws.desktop.header_menu.clone()
            }) else {
                return menu;
            };
            if !choices.shown().is_empty() {
                menu = menu.separator();
            }
            for &key in choices.shown() {
                let view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(label(key))
                        .checked(shown.contains(&key))
                        .disabled(key == Name)
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| this.toggle_column(id, key, w, cx));
                        }),
                );
            }
            let view = view.clone();
            menu.separator()
                .item(
                    PopupMenuItem::new(xfm_core::tr("恢复默认列")).on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let slot = this.column_slot(id);
                            this.write_columns(id, slot, Vec::new());
                            if slot != 2 {
                                this.panes[id.index()].column_weights = xfm_core::DEFAULT_COLUMNS;
                            }
                            this.panes[id.index()]
                                .column_scroll
                                .set_offset(Default::default());
                            this.finish_columns(id, w, cx);
                        });
                    }),
                )
        })
    }
}

impl Workspace {
    fn column_slot(&self, id: PaneId) -> usize {
        if self.pane(id).tab().search.recursive() {
            PaneId::Results.index()
        } else {
            id.index()
        }
    }

    fn columns(&self, id: PaneId) -> Vec<DetailColumn> {
        let slot = self.column_slot(id);
        if slot != PaneId::Results.index()
            && !self.pane(id).tab().search.active()
            && let Some(v) = self.desktop.view.directory_view(self.pane(id).tab().path())
        {
            return normalized(&v.columns, false);
        }
        normalized(
            &self.desktop.view.detail_columns[slot],
            slot == PaneId::Results.index(),
        )
    }

    fn write_columns(&mut self, id: PaneId, slot: usize, cols: Vec<DetailColumn>) {
        if slot == PaneId::Results.index() || self.pane(id).tab().search.active() {
            self.desktop.view.detail_columns[slot] = cols;
        } else {
            self.store_directory_view(id, Some(cols));
        }
    }

    fn finish_columns(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        let key = self.pane(id).tab().sort.key;
        if !self.columns(id).iter().any(|c| c.key == key) {
            self.sort_by(id, Name, w, cx);
        } else {
            self.remember(w);
        }
        cx.notify();
    }

    fn move_column(
        &mut self,
        id: PaneId,
        from: SortKey,
        to: SortKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut cols = self.columns(id);
        let slot = self.column_slot(id);
        let (Some(i), Some(j)) = (
            cols.iter().position(|c| c.key == from),
            cols.iter().position(|c| c.key == to),
        ) else {
            return;
        };
        let col = cols.remove(i);
        cols.insert(j, col);
        self.write_columns(id, slot, cols);
        self.remember(w);
        cx.notify();
    }

    fn toggle_column(&mut self, id: PaneId, key: SortKey, w: &mut Window, cx: &mut Context<Self>) {
        if key == Name {
            return;
        }
        let slot = self.column_slot(id);
        let mut cols = self.columns(id);
        if let Some(i) = cols.iter().position(|c| c.key == key) {
            cols.remove(i);
        } else {
            cols.push(DetailColumn { key, width: None });
        }
        self.write_columns(id, slot, cols);
        self.finish_columns(id, w, cx);
    }

    pub(crate) fn set_column_width(&mut self, id: PaneId, key: SortKey, width: f32) {
        let slot = self.column_slot(id);
        let mut cols = self.columns(id);
        // 固定分隔线左侧已经排好的列, 避免剩余宽度重新分配时拖动位置漂移
        if let Some(index) = cols.iter().position(|c| c.key == key) {
            if cols[..index].iter().any(|c| c.width.is_none()) {
                let viewport = self.pane(id).column_scroll.bounds().size.width;
                let layout = Layout::new(self, id, viewport.into());
                for (c, (_, w)) in cols[..index].iter_mut().zip(layout.cells) {
                    c.width = Some(w.round() as u16);
                }
            }
            let col = &mut cols[index];
            col.width = Some(width.round().clamp(minimum(key), 2048.) as u16);
            self.write_columns(id, slot, cols);
        }
    }

    pub(crate) fn on_name_column(&self, id: PaneId, x: Pixels, width: Pixels) -> bool {
        let layout = Layout::new(self, id, width.into());
        let mut left = layout.offset;
        for (key, width) in layout.cells {
            if key == Name {
                return x >= left && x < left + px(width);
            }
            left += px(width);
        }
        false
    }

    pub(crate) fn fit_column(&mut self, id: PaneId, key: SortKey, w: &Window) {
        let tab = self.pane(id).tab();
        let mut width = minimum(key);
        if let Some(list) = tab.visible() {
            let scroll = tab.scroll.0.borrow().base_handle.clone();
            let grid = tab.grid();
            let first = grid.row(-scroll.offset().y);
            let end = grid.row(scroll.bounds().size.height - scroll.offset().y) + 1;
            let mut style = w.text_style();
            style.font_family = theme::FONT.into();
            let font = if key == Name {
                theme::BODY_TEXT
            } else {
                theme::SMALL_TEXT
            };
            for i in first..end.min(list.order.len()) {
                let Some(file) = list.entry(i) else {
                    continue;
                };
                let value = self.metadata.text(key, file).unwrap_or_else(|| {
                    text(key, file, || size_text(file, i, tab, self.size_slot(id)))
                });
                let run = style.to_run(value.len());
                let measured = w.text_system().shape_line(value.into(), font, &[run], None);
                let extra = if key == Name {
                    tab.display.icon_size()
                        + if self.marks.get(&file.path).pinned {
                            26.
                        } else {
                            8.
                        }
                } else {
                    0.
                };
                width = width.max(f32::from(measured.width) + 30. + extra);
            }
        }
        self.set_column_width(id, key, width.ceil());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_search_defaults_preserve_name_and_context() {
        let old = normalized(&[], false);
        assert_eq!(
            old.iter().map(|c| c.key).collect::<Vec<_>>(),
            [Name, Size, Kind, Modified]
        );
        assert_eq!(normalized(&[], true)[3].key, Parent);
        let invalid = DetailColumn {
            key: Created,
            width: Some(1),
        };
        let clean = normalized(&[invalid, invalid], false);
        assert_eq!(clean.len(), 2);
        assert_eq!(clean[0].key, Name);
        assert_eq!(clean[1].width, Some(128));
    }

    #[test]
    fn fixed_widths_follow_keys_and_narrow_layouts_overflow() {
        let mut cols = defaults(false);
        cols[1].width = Some(110);
        cols.swap(0, 1);
        let cells = widths(&cols, 900., xfm_core::DEFAULT_COLUMNS, 15.);
        assert_eq!(cells[0], (Size, 110.));
        assert!((cells.iter().map(|c| c.1).sum::<f32>() - 900.).abs() < 0.1);
        assert!(
            widths(&cols, 200., xfm_core::DEFAULT_COLUMNS, 15.)
                .iter()
                .map(|c| c.1)
                .sum::<f32>()
                > 200.
        );
    }

    #[test]
    fn zoom_gives_name_room_without_rewriting_columns() {
        let mut cols = defaults(false);
        assert_eq!(
            widths(&cols, 900., xfm_core::DEFAULT_COLUMNS, 15.),
            widths(&cols, 900., xfm_core::DEFAULT_COLUMNS, 100.)
        );
        cols[0].width = Some(96);
        cols[1].width = Some(80);
        let cells = widths(&cols, 350., xfm_core::DEFAULT_COLUMNS, 100.);
        assert_eq!(cells[0], (Name, 180.));
        assert_eq!(cells[1], (Size, 80.));
        let restored = widths(&cols, 350., xfm_core::DEFAULT_COLUMNS, 15.);
        assert_eq!(restored[0], (Name, 96.));
    }
}
