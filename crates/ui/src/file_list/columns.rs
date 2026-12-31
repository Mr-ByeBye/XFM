use super::*;
use gpui::{Pixels, Render, Window};
use gpui_component::{menu::PopupMenuItem, tooltip::Tooltip};
use std::path::Path;
use xfm_core::{DetailColumn, SortKey::*};

pub(crate) fn label(key: SortKey) -> &'static str {
    xfm_core::tr(key.label_key())
}

fn minimum(key: SortKey) -> f32 {
    match key {
        Name => 96.,
        Modified | Created | Accessed => 128.,
        Size => 72.,
        Parent | LinkTarget => 144.,
        GitStatus | Tags | Dimensions | Duration => 96.,
        Extension | Attributes => 86.,
        Kind => 66.,
        FullPath | RelativePath | Sha256 | Sha512 | Md5 | Blake3 | Sha1 => 200.,
        _ => 108.,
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
        Bytes => file.size.map(|s| s.to_string()).unwrap_or_default(),
        Kib => file
            .size
            .map(|s| s.div_ceil(1024).to_string())
            .unwrap_or_default(),
        SizeBar => size(),
        PathLength => file.path.to_string_lossy().chars().count().to_string(),
        FullPath | RelativePath => file.path.display().to_string(),
        Stem => file
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        ExtAll => file
            .path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        ParentName => file
            .path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        Grandparent => file
            .path
            .parent()
            .and_then(Path::parent)
            .map(|v| v.display().to_string())
            .unwrap_or_default(),
        ModifiedDay | ModifiedClock | CreatedDay | CreatedClock | AccessDay | AccessClock
        | ModifiedAge | ModifiedBar | CreatedBar => {
            let time = match key {
                CreatedDay | CreatedClock | CreatedBar => file.details.created,
                AccessDay | AccessClock => file.details.accessed,
                _ => file.modified,
            };
            let Some(t) = time else { return String::new() };
            if key == ModifiedAge {
                let secs = t.elapsed().unwrap_or_default().as_secs();
                return if secs >= 86400 {
                    format!("{} d", secs / 86400)
                } else {
                    format!("{} h {} min", secs / 3600, secs / 60 % 60)
                };
            }
            DateTime::<Local>::from(t)
                .format(
                    if matches!(key, ModifiedClock | CreatedClock | AccessClock) {
                        "%H:%M:%S"
                    } else {
                        "%Y-%m-%d"
                    },
                )
                .to_string()
        }
        Name => file.name().to_string_lossy().into_owned(),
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
            .extension()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Parent => file
            .path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Attributes => file
            .details
            .attributes()
            .map(attribute_text)
            .unwrap_or_default(),
        _ => String::new(),
    }
}

// 这些只读列的宽度由表头确定, 不需要为每个值再用内容反推布局
// 保留 GPUI 的字体, 截断规则和内容裁剪, 不保存跨目录的字形或文件数据
pub(super) fn value_cell(
    text: String,
    width: Pixels,
    numeric: bool,
    align: u8,
    color: gpui::Hsla,
    window: &Window,
) -> impl IntoElement + use<> {
    use gpui::{ContentMask, TextAlign};
    let size = theme::SMALL_TEXT;
    let height = window
        .text_style()
        .line_height
        .to_pixels(size.into(), window.rem_size());
    let alignment = match align {
        2 => TextAlign::Center,
        3 => TextAlign::Right,
        0 if numeric => TextAlign::Right,
        _ => TextAlign::Left,
    };
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            if text.is_empty() || !bounds.intersects(&window.content_mask().bounds) {
                return;
            }
            let mut run = window.text_style().to_run(text.len());
            run.color = color;
            if numeric {
                run.font = theme::numeric_font();
            }
            let available = (bounds.size.width - theme::INSET * 2.).max(px(0.));
            let mut runs = vec![run];
            let text = cx
                .text_system()
                .line_wrapper(runs[0].font.clone(), size)
                .truncate_line(text.into(), available, "\u{2026}", &mut runs);
            let line = window.text_system().shape_line(text, size, &runs, None);
            let mut origin = bounds.origin;
            origin.x += theme::INSET;
            origin.x = match alignment {
                TextAlign::Left => origin.x,
                TextAlign::Right => origin.x + available - line.width,
                TextAlign::Center => (origin.x * 2. + available - line.width) / 2.,
            };
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if let Err(err) = line.paint(origin, height, window, cx) {
                    eprintln!("文件列表文字绘制失败 {err}");
                }
            });
        },
    )
    .flex_none()
    .w(width)
    .h(height)
}

fn defaults(search: bool) -> Vec<DetailColumn> {
    [Name, Size, Kind, if search { Parent } else { Modified }]
        .map(|key| DetailColumn { key, width: None })
        .to_vec()
}

pub(crate) fn normalized(saved: &[DetailColumn], search: bool) -> Vec<DetailColumn> {
    if saved.is_empty() {
        return defaults(search);
    }
    let mut cols = Vec::with_capacity(saved.len());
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

fn apply_tag_column(cols: &mut Vec<DetailColumn>, visible: bool) {
    if !visible {
        cols.retain(|c| c.key != Tags);
    } else if !cols.iter().any(|c| c.key == Tags) {
        let index = cols.iter().position(|c| c.key == Name).map_or(0, |i| i + 1);
        cols.insert(
            index,
            DetailColumn {
                key: Tags,
                width: None,
            },
        );
    }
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
                Tags => 0.16,
                LinkTarget => 0.25,
                _ => 0.14,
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

fn menu_columns(
    prefs: &xfm_core::FolderViews,
    shown: &[SortKey],
    tags: bool,
    search: bool,
) -> Vec<SortKey> {
    let Some(custom) = prefs.header_columns() else {
        return header_columns(shown, tags, search);
    };
    let mut keys = Vec::new();
    for column in custom {
        let key = column.key;
        if (tags || key != Tags)
            && (!cfg!(target_os = "macos") || crate::folder_views::portable_column(key))
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    if !keys.contains(&Name) {
        keys.insert(0, Name);
    }
    keys
}
fn header_columns(shown: &[SortKey], tags: bool, search: bool) -> Vec<SortKey> {
    // 先按列表顺序显示已选列, 再按设置页的常规分类补齐可选项
    let mut keys = shown
        .iter()
        .copied()
        .filter(|&k| tags || k != Tags)
        .collect::<Vec<_>>();
    keys.extend(
        crate::folder_views::column_choices(xfm_core::COLUMN_GROUPS[0], "", tags)
            .filter(|key| !shown.contains(key)),
    );
    // 搜索结果没有分类列子菜单, 保留原有路径和媒体列开关
    if search {
        for k in [Parent, Dimensions, Duration] {
            if !keys.contains(&k) {
                keys.push(k)
            }
        }
    }
    keys
}

// GPUI 的滚动菜单会裁剪子菜单, 高度不足时只把末尾的列放入可滚动的子菜单
fn inline_columns(height: f32, count: usize) -> usize {
    // 预留窗口边距, 菜单内边距和分隔线, 其余空间按整行计算
    let slots = ((height - 60.) / (f32::from(theme::POPUP_ITEM_HEIGHT) + 2.)) as usize;
    let available = slots.saturating_sub(8);
    if count <= available {
        count
    } else {
        available.saturating_sub(1)
    }
}

pub(super) struct Layout {
    pub viewport: f32,
    pub content: f32,
    pub cells: Vec<(SortKey, f32)>,
    pub align: Vec<(SortKey, u8)>,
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
                align: vec![],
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
                align: vec![],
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
            align: if search {
                vec![]
            } else {
                workspace
                    .desktop
                    .view
                    .folders
                    .rule(pane.tab().path())
                    .map(|r| r.options.align.clone())
                    .unwrap_or_default()
            },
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
            .border_b_1()
            .border_color(p.border)
            .overflow_x_scroll()
            .track_scroll(&pane.column_scroll);
        let flush = !self.overflow
            && (self.cells.iter().map(|(_, w)| *w).sum::<f32>() - self.viewport).abs() < 1.;
        for (index, &(key, width)) in self.cells.iter().enumerate() {
            // 末列贴边时由面板统一画线, 列宽手柄内移, 避开双栏和右侧标签的拖动区
            let at_edge = flush && index + 1 == self.cells.len();
            let inset = if at_edge
                && (workspace.tabs_on_right(id)
                    || (workspace.dual && !workspace.stacked && id == PaneId::Left))
            {
                theme::DIVIDER * 0.5
            } else {
                px(0.)
            };
            let metadata = key.derived() && (id == PaneId::Results || pane.tab().search.active());
            let sort_cell = div()
                .id(("column-sort", key as usize))
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .px(theme::INSET)
                .gap(theme::GAP)
                // 菜单挂在表头容器下, 只让单元格使用表头字重和字号
                .text_color(p.muted)
                .text_size(theme::SMALL_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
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
                        workspace
                            .resize_handle(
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
                            .right(inset),
                    ),
            );
        }
        let list_focus = pane.list_focus.clone();
        header.context_menu(move |menu, w, cx| {
            // Esc 关闭菜单后恢复原焦点, 避免下一次快捷键发给已经消失的菜单
            let menu = menu
                .item_height(theme::POPUP_ITEM_HEIGHT)
                .min_w(px(172.))
                .action_context(w.focused(cx).unwrap_or_else(|| list_focus.clone()));
            let menu = crate::folder_views::header(menu, view.clone(), id, w, cx);
            let group_view = view.clone();
            let mut menu = menu.submenu(
                xfm_core::tr("分组依据"),
                w,
                cx,
                move |mut menu, _, _| {
                    for key in [
                        None,
                        Some(Kind),
                        Some(Modified),
                        Some(Created),
                        Some(Accessed),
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
                                        let extra = &mut v.panes[id.index()].tab_mut().sort.extra;
                                        extra.group = key;
                                        if key.is_some() {
                                            extra.manual = false
                                        }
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
            let Ok((choices, shown, tab_id, path)) = view.update(cx, |ws, cx| {
                ws.header_menu_dismiss =
                    Some(cx.subscribe(&popup, |ws, _, _: &gpui::DismissEvent, cx| {
                        ws.header_menu_dismiss = None;
                        cx.notify();
                    }));
                cx.notify();
                let tab = ws.pane(id).tab();
                let shown = ws
                    .columns(id)
                    .into_iter()
                    .map(|c| c.key)
                    .collect::<Vec<_>>();
                let mut menu = menu_columns(
                    &ws.desktop.view.folders,
                    &shown,
                    !ws.desktop.quick_tools.disable_tags,
                    tab.search.active() || id == PaneId::Results,
                );
                if !ws.desktop.git_enabled() {
                    menu.retain(|&key| key != GitStatus);
                }
                (menu, shown, tab.id, tab.path().to_owned())
            }) else {
                return menu;
            };
            let owner = view.clone();
            let item = move |key| {
                let view = owner.clone();
                let path = path.clone();
                PopupMenuItem::new(label(key))
                    .checked(shown.contains(&key))
                    .disabled(key == Name)
                    .on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let tab = this.pane(id).tab();
                            if tab.id == tab_id && tab.path() == path {
                                this.toggle_column(id, key, w, cx);
                            }
                        });
                    })
            };
            let height = f32::from(w.viewport_size().height);
            let split = inline_columns(height, choices.len());
            menu = menu.separator();
            for &key in &choices[..split] {
                menu = menu.item(item(key));
            }
            if split < choices.len() {
                menu = menu.submenu(xfm_core::tr("更多列"), w, cx, move |mut sub, _, _| {
                    sub = sub.scrollable(true).max_h(px((height - 48.).max(100.)));
                    for &key in &choices[split..] {
                        sub = sub.item(item(key))
                    }
                    sub
                });
            }
            let view = view.clone();
            crate::folder_views::column_schemes(menu.separator(), view.clone(), id, w, cx).item(
                PopupMenuItem::new(xfm_core::tr("恢复默认列")).on_click(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let slot = this.column_slot(id);
                        if slot != 2 && !this.pane(id).tab().search.active() {
                            let mut r = this.capture_folder(id);
                            r.view.columns = defaults(false);
                            r.options.tag_column = None;
                            r.options.align.clear();
                            this.install_folder(id, r, w, cx);
                        }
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

    pub(crate) fn columns(&self, id: PaneId) -> Vec<DetailColumn> {
        let mut columns = self.configured_columns(id);
        if !self.desktop.git_enabled() {
            columns.retain(|c| c.key != GitStatus);
        }
        columns
    }

    // 编辑列方案时保留暂时隐藏的列和列宽
    pub(crate) fn configured_columns(&self, id: PaneId) -> Vec<DetailColumn> {
        let mut columns = self.saved_columns(id);
        let tab = self.pane(id).tab();
        let choice = self
            .desktop
            .view
            .folders
            .rule(tab.path())
            .and_then(|r| r.options.tag_column);
        if id == PaneId::Results || tab.search.recursive() {
            // 搜索结果可能跨目录, 保持原有的独立显示规则
            let tools = &self.desktop.quick_tools;
            let visible = !tools.disable_tags
                && choice.unwrap_or(tools.display() == xfm_core::TagDisplay::Column);
            apply_tag_column(&mut columns, visible);
        } else {
            self.sync_tag_column(tab.path(), choice, &mut columns);
        }
        columns
    }

    pub(crate) fn sync_tag_column(
        &self,
        path: &Path,
        choice: Option<bool>,
        columns: &mut Vec<DetailColumn>,
    ) {
        let tools = &self.desktop.quick_tools;
        let visible = !tools.disable_tags
            && choice.unwrap_or_else(|| {
                tools.display() == xfm_core::TagDisplay::Column && self.marks.has_tags_in(path)
            });
        apply_tag_column(columns, visible);
    }

    fn saved_columns(&self, id: PaneId) -> Vec<DetailColumn> {
        normalized(
            self.saved_column_keys(id),
            self.column_slot(id) == PaneId::Results.index(),
        )
    }

    pub(super) fn saved_column_keys(&self, id: PaneId) -> &[DetailColumn] {
        let slot = self.column_slot(id);
        if slot != PaneId::Results.index()
            && !self.pane(id).tab().search.active()
            && let Some(v) = self.desktop.view.directory_view(self.pane(id).tab().path())
        {
            return &v.columns;
        }
        &self.desktop.view.detail_columns[slot]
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
        if !self.configured_columns(id).iter().any(|c| c.key == key) {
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
        let mut cols = self.configured_columns(id);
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

    pub(crate) fn toggle_column(
        &mut self,
        id: PaneId,
        key: SortKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key == Name || (key == GitStatus && !self.desktop.git_enabled()) {
            return;
        }
        if key == Tags && !self.pane(id).tab().search.active() && id != PaneId::Results {
            let mut rule = self.capture_folder(id);
            let enabled = !rule.view.columns.iter().any(|c| c.key == Tags);
            rule.options.tag_column = Some(enabled);
            if enabled {
                rule.view.columns.push(DetailColumn {
                    key: Tags,
                    width: None,
                })
            } else {
                rule.view.columns.retain(|c| c.key != Tags)
            }
            self.install_folder(id, rule, w, cx);
            return;
        }
        let slot = self.column_slot(id);
        let mut cols = self.configured_columns(id);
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
        let mut cols = self.configured_columns(id);
        // 固定分隔线左侧已经排好的列, 避免剩余宽度重新分配时拖动位置漂移
        if let Some(index) = cols.iter().position(|c| c.key == key) {
            if cols[..index].iter().any(|c| c.width.is_none()) {
                let viewport = self.pane(id).column_scroll.bounds().size.width;
                let layout = Layout::new(self, id, viewport.into());
                let git_enabled = self.desktop.git_enabled();
                for (c, (_, w)) in cols[..index]
                    .iter_mut()
                    .filter(|c| git_enabled || c.key != GitStatus)
                    .zip(layout.cells)
                {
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
    fn header_set_is_independent_of_shown_columns() {
        let mut prefs = xfm_core::FolderViews::default();
        let shown = [Name, Modified, Kind];
        let keys = vec![Name, Size, Tags, Size]
            .into_iter()
            .map(|key| xfm_core::DetailColumn { key, width: None })
            .collect();
        prefs.header_sets.push(("photos".into(), keys));
        assert!(menu_columns(&prefs, &shown, false, false).contains(&Kind));
        prefs.header_set = Some("photos".into());
        assert_eq!(
            menu_columns(&prefs, &shown, true, false),
            vec![Name, Size, Tags]
        );
        assert_eq!(menu_columns(&prefs, &shown, false, true), vec![Name, Size]);
        prefs.header_sets.clear();
        assert_eq!(
            menu_columns(&prefs, &shown, false, false),
            header_columns(&shown, false, false)
        );
    }

    #[test]
    fn automatic_tags_follow_name_and_preserve_manual_width_and_position() {
        let mut cols = defaults(false);
        apply_tag_column(&mut cols, true);
        assert_eq!(cols[1].key, Tags);
        cols[1].width = Some(172);
        cols.swap(1, 3);
        apply_tag_column(&mut cols, true);
        assert_eq!(cols[3].key, Tags);
        assert_eq!(cols[3].width, Some(172));
        assert_eq!(cols.len(), 5);
        apply_tag_column(&mut cols, false);
        assert!(!cols.iter().any(|c| c.key == Tags));
    }

    #[test]
    fn quick_columns_follow_general_fields_and_preserve_visible_order() {
        let shown = [Name, Size, Kind, Modified];
        let keys = header_columns(&shown, true, false);
        let general = xfm_core::FIELDS
            .iter()
            .filter_map(|&(key, g, _, _)| {
                (g == "常规" && (cfg!(windows) || key != Owner)).then_some(key)
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, general);
        assert_eq!(keys.contains(&Owner), cfg!(windows));
        assert!(keys.contains(&Links));
        assert!(keys.iter().all(|k| !matches!(
            k,
            FontName | Rating | Comment | Keywords | Availability | Status
        )));
        assert_eq!(
            crate::folder_views::column_choices("扩展属性", "", true).collect::<Vec<_>>(),
            if cfg!(windows) {
                vec![Rating, Comment, Keywords]
            } else {
                vec![Comment, Keywords]
            }
        );
        assert_eq!(
            crate::folder_views::column_choices("常规", "system.ratingtext", true)
                .any(|k| k == Rating),
            cfg!(windows)
        );
        assert!(header_columns(&[Name, FontName], true, false).contains(&FontName));
        assert!(
            !keys.contains(&Parent) && !keys.contains(&Duration) && !keys.contains(&Dimensions)
        );
        let custom = [Name, Duration, Size, Rating];
        let keys = header_columns(&custom, false, false);
        assert!(keys.starts_with(&custom));
        assert!(!keys.contains(&Tags));
        assert_eq!(keys.iter().filter(|&&k| k == Rating).count(), 1);
        assert!(header_columns(&shown, false, true).contains(&Parent));
        assert_eq!(inline_columns(580., 12), 12);
        assert_eq!(inline_columns(580., 13), 11);
        assert_eq!(inline_columns(200., 12), 0);
        assert_eq!(inline_columns(900., keys.len()), keys.len());
        // 保留原来的高度边界测试, 加入 Git 后两个平台均须折叠
        assert_eq!(keys.iter().filter(|&&k| k == GitStatus).count(), 1);
        assert_eq!(keys.len(), if cfg!(windows) { 14 } else { 13 });
        assert_eq!(inline_columns(600., keys.len()), 11);
        assert_eq!(
            inline_columns(600., keys.len() - 1),
            if cfg!(windows) { 11 } else { 12 }
        );
        let overflow = header_columns(&[Name, Duration, Size, Rating, FullPath], false, false);
        assert_eq!(inline_columns(600., overflow.len()), 11);
        assert!(inline_columns(600., overflow.len()) < overflow.len());
    }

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
