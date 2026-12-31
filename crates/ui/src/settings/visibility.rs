use super::*;
mod places;
use crate::sidebar::{GROUPS, place_label, preference_key, sidebar_key};
use xfm_platform::PlaceKind;

#[derive(Clone, Debug)]
pub(super) enum OptionKey {
    ColorIcons,
    Collection,
    CompactStation,
    AskFormat,
    #[cfg(windows)]
    Multiple,
    RestoreWindows,
    ComputerExclusive,
    CheckUpdates,
    AutoInstall,
    RememberFiles,
    Lines,
    AddressNewTab,
    AddressCompletion,
    SingleGroup,
    GhostCrumbs,
    AddressNavigation,
    ColumnButton,
    TabDisplay,
    TreeButton,
    DoubleClickClose,
    HiddenCount,
    PhotoFolders,
    PhotoOthers,
    FullRowSelection,
    DoubleClickUp,
    FolderSizes,
    Stripes,
    TagCounts,
    TagColors,
    SidebarTips,
    DriveOneLine,
    CapacityInside,
    CapacityPercent,
    DocumentNumbers,
    CodeNumbers,
    HexNumbers,
    NetworkGroup,
    Sidebar(String),
    Common(&'static str),
}
impl OptionKey {
    pub(super) fn apply(
        self,
        workspace: &mut Workspace,
        checked: bool,
        cx: &mut Context<Workspace>,
    ) {
        let opts = &mut workspace.desktop.view;
        match self {
            Self::ColorIcons => opts.color_icons = checked,
            Self::Collection => opts.hide_collection = !checked,
            Self::CompactStation => opts.compact_station = checked,
            Self::AskFormat => opts.ask_collection_format = checked,
            #[cfg(windows)]
            Self::Multiple => opts.allow_multiple = checked,
            Self::RestoreWindows => {
                if checked && !opts.restore_windows {
                    opts.window_generation = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_micros() as u64;
                }
                opts.restore_windows = checked;
            }
            Self::ComputerExclusive => opts.computer_exclusive = checked,
            Self::CheckUpdates => {
                opts.check_updates = checked;
                if checked
                    && workspace.session_writer.is_some()
                    && matches!(
                        workspace.update,
                        update::State::Ready | update::State::Failed(_)
                    )
                {
                    workspace.check_update(true, cx);
                    return;
                }
                if !checked {
                    opts.auto_install = false;
                    #[cfg(target_os = "macos")]
                    update::cancel_mac(workspace, cx);
                    if matches!(workspace.update, update::State::Available(_)) {
                        workspace.update = update::State::Ready;
                    }
                }
            }
            Self::AutoInstall => {
                opts.auto_install = checked && opts.check_updates;
                if opts.auto_install
                    && workspace.session_writer.is_some()
                    && matches!(
                        workspace.update,
                        update::State::Available(_)
                            | update::State::Ready
                            | update::State::Failed(_)
                    )
                {
                    workspace.check_update(true, cx);
                }
                #[cfg(target_os = "macos")]
                if !checked {
                    update::cancel_mac(workspace, cx);
                }
            }
            Self::RememberFiles => opts.remember_files = checked,
            Self::Lines => opts.hide_lines = !checked,
            Self::AddressNewTab => opts.address_new_tab = checked,
            Self::SingleGroup if opts.vertical_tabs => opts.single_tree_group = checked,
            Self::SingleGroup => opts.single_tab_group = checked,
            Self::GhostCrumbs => {
                opts.ghost_crumbs = checked;
                if !checked {
                    for pane in &mut workspace.panes {
                        for tab in &mut pane.tabs {
                            tab.navigation.clear_ghost();
                        }
                    }
                }
            }
            Self::AddressNavigation => opts.address_navigation = checked,
            Self::AddressCompletion => {
                opts.address_completion = checked;
                if !checked {
                    for pane in &mut workspace.panes {
                        pane.completion = None;
                    }
                }
            }
            Self::TreeButton => opts.hide_tree_button = !checked,
            Self::TabDisplay => opts.tab_display = checked,
            Self::ColumnButton => opts.hide_column_button = !checked,
            Self::DoubleClickClose => opts.double_click_close = checked,
            Self::HiddenCount => opts.hidden_count = checked,
            Self::FolderSizes => opts.folder_sizes = checked,
            Self::PhotoFolders => opts.photo_folders = checked,
            Self::PhotoOthers => opts.photo_others = checked,
            Self::FullRowSelection => opts.full_row_selection = checked,
            Self::DoubleClickUp => opts.double_click_up = checked,
            Self::Stripes => opts.hide_stripes = !checked,
            Self::DocumentNumbers => opts.document_line_numbers = checked,
            Self::CodeNumbers => opts.code_line_numbers = checked,
            Self::HexNumbers => opts.hex_line_numbers = checked,
            Self::TagCounts => opts.sidebar_layout.counts = checked,
            Self::TagColors => opts.sidebar_layout.colors = checked,
            Self::SidebarTips => opts.sidebar_layout.tips = checked,
            Self::DriveOneLine => {
                opts.drive_one_line = checked;
                if checked {
                    opts.set_sidebar_mode("volumes", xfm_core::SidebarMode::Single);
                }
            }
            Self::CapacityInside => opts.capacity_inside = checked,
            Self::CapacityPercent => opts.capacity_percent = checked,
            Self::NetworkGroup => opts.network_sidebar_group = checked,
            Self::Sidebar(key) => {
                if checked {
                    opts.hidden_sidebar.remove(&key);
                } else {
                    if key == "tags" {
                        workspace.marks.hover = None;
                        workspace.marks.brush = None;
                    }
                    opts.hidden_sidebar.insert(key);
                }
                workspace.refresh_space(cx);
            }
            Self::Common(key) => {
                workspace.hidden_common_places.retain(|old| old != key);
                if !checked {
                    workspace.hidden_common_places.push(key.into());
                }
            }
        }
    }
}

impl Settings {
    pub(super) fn tree_defaults(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let switches = [PaneId::Left, PaneId::Right].map(|id| {
            div()
                .flex()
                .items_center()
                .gap(theme::GAP)
                .child(id.label(main.stacked))
                .child(
                    Switch::new(("tree-default", id.index()))
                        .small()
                        .checked(main.pane(id).tree_default)
                        .on_click(cx.listener(move |this, enabled, w, cx| {
                            this.apply(Change::TreeDefault(id, *enabled), w, cx)
                        })),
                )
        });
        setting_row(
            xfm_core::tr("默认启用树形列表"),
            xfm_core::tr("切换后应用到本栏所有标签页和新标签页, 单击树形按钮可单独调整"),
            p,
            div()
                .flex()
                .items_center()
                .gap(theme::INSET)
                .children(switches),
        )
    }

    pub(super) fn view_switch(
        &self,
        label: &'static str,
        hint: impl Into<SharedString>,
        key: OptionKey,
        checked: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let id = SharedString::from(format!("win-{key:?}"));
        setting_row(
            label,
            hint,
            p,
            Switch::new(id)
                .small()
                .checked(checked)
                .on_click(cx.listener(move |this, val, window, cx| {
                    this.apply(Change::View(key.clone(), *val), window, cx)
                })),
        )
    }
    fn sidebar_layout(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        use crate::sidebar::layout::{SECTIONS, modes};
        use xfm_core::tr;
        let opts = &main.desktop.view;
        let style = opts.sidebar_layout;
        let tags = !main.desktop.quick_tools.disable_tags;
        let mut rows = div();
        for (key, title) in SECTIONS {
            if key == "tags" && !tags {
                continue;
            }
            let choices = modes(key);
            let current = opts.sidebar_mode(key);
            let hint = if key == "volumes" {
                tr("宽度不足时自动减少列数")
            } else {
                ""
            };
            rows = rows
                .child(setting_row(
                    tr(title),
                    hint,
                    p,
                    RadioGroup::horizontal(SharedString::from(format!("sidebar-mode-{key}")))
                        .children(
                            choices
                                .iter()
                                .map(|&(_, label)| Radio::new(label).small().label(tr(label))),
                        )
                        .selected_index(choices.iter().position(|&(mode, _)| mode == current))
                        .on_click(cx.listener(move |this, i: &usize, w, cx| {
                            this.apply(Change::SidebarMode(key, choices[*i].0), w, cx)
                        })),
                ))
                .child(divider(p));
        }
        const WIDTHS: [u16; 4] = [80, 100, 120, 140];
        rows.child(setting_row(
            tr("最小列宽 (px)"),
            tr("自适应布局最多显示三列"),
            p,
            RadioGroup::horizontal("sidebar-min-width")
                .children(WIDTHS.map(|v| {
                    Radio::new(("column-width", v as usize))
                        .small()
                        .label(v.to_string())
                }))
                .selected_index(WIDTHS.iter().position(|&v| v == style.min_width))
                .on_click(cx.listener(|this, i, w, cx| {
                    this.apply(Change::SidebarWidth(WIDTHS[*i]), w, cx)
                })),
        ))
        .child(divider(p))
        .when(tags, |d| {
            d.child(self.view_switch(
                tr("显示标签数量"),
                "",
                OptionKey::TagCounts,
                style.counts,
                p,
                cx,
            ))
            .child(divider(p))
            .child(self.view_switch(
                tr("彩色标签背景"),
                "",
                OptionKey::TagColors,
                style.colors,
                p,
                cx,
            ))
            .child(divider(p))
        })
        .child(self.view_switch(
            tr("悬停显示完整名称和路径"),
            "",
            OptionKey::SidebarTips,
            style.tips,
            p,
            cx,
        ))
    }

    pub(super) fn sidebar_settings(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let opts = &main.desktop.view;
        div()
            .child(self.section(Group::Sidebar, p, cx, || {
                div()
                    .child(setting_row(
                        xfm_core::tr("显示侧边栏"),
                        xfm_core::tr("显示收藏夹, 常用目录及磁盘"),
                        p,
                        Switch::new("sidebar-visible")
                            .small()
                            .checked(main.sidebar_visible)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::Sidebar(*checked), window, cx);
                            })),
                    ))
                    .child(divider(p))
                    .child(self.view_switch(
                        xfm_core::tr("启用文件驿站"),
                        xfm_core::tr("关闭后隐藏侧边栏和底栏入口, 保留本窗口中的内容"),
                        OptionKey::Collection,
                        !opts.hide_collection,
                        p,
                        cx,
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        xfm_core::tr("侧边栏位置"),
                        xfm_core::tr("工具栏图标随位置切换"),
                        p,
                        RadioGroup::horizontal("sidebar-position")
                            .children([xfm_core::tr("左侧"), xfm_core::tr("右侧")])
                            .selected_index(Some(usize::from(main.desktop.sidebar_right)))
                            .on_click(cx.listener(|this, index, window, cx| {
                                this.apply(Change::SidebarRight(*index == 1), window, cx);
                            })),
                    ))
                    .child(divider(p))
                    .when(!opts.hide_collection, |rows| {
                        rows.child(self.view_switch(
                            xfm_core::tr("保存驿站文本时询问格式"),
                            xfm_core::tr("关闭时自动保存为 UTF-8 TXT 文件"),
                            OptionKey::AskFormat,
                            opts.ask_collection_format,
                            p,
                            cx,
                        ))
                        .child(divider(p))
                        .child(setting_row(
                            xfm_core::tr("文件驿站位置"),
                            xfm_core::tr("隐藏侧边栏时, 可从底栏打开工具面板"),
                            p,
                            RadioGroup::horizontal("collection-position")
                                .children([xfm_core::tr("侧边栏"), xfm_core::tr("工具面板")])
                                .selected_index(Some(usize::from(opts.collection_in_tools)))
                                .on_click(cx.listener(|this, index, window, cx| {
                                    this.apply(Change::CollectionInTools(*index == 1), window, cx);
                                })),
                        ))
                        .child(divider(p))
                        .when(!opts.collection_in_tools, |rows| {
                            rows.child(self.view_switch(
                                xfm_core::tr("紧凑显示文件驿站"),
                                xfm_core::tr("侧边栏中每项只占一行, 悬停查看大小和来源"),
                                OptionKey::CompactStation,
                                opts.compact_station,
                                p,
                                cx,
                            ))
                            .child(divider(p))
                        })
                    })
            }))
            .child(self.section(Group::SidebarLayout, p, cx, || {
                self.sidebar_layout(main, p, cx)
            }))
            .child(self.section(Group::FileTags, p, cx, || {
                use crate::marks::tags::DISPLAY_CHOICES;
                use xfm_core::{TagDisplay, tr};
                let q = &main.desktop.quick_tools;
                div()
                    .child(setting_row(
                        tr("启用文件标签"),
                        tr("关闭后隐藏所有标签入口, 保留已有标记和颜色"),
                        p,
                        Switch::new("file-tags-enabled")
                            .small()
                            .checked(!q.disable_tags)
                            .on_click(cx.listener(|this, v, w, cx| {
                                this.apply(Change::TagsEnabled(*v), w, cx)
                            })),
                    ))
                    .when(!q.disable_tags, |d| {
                        d.child(divider(p)).child(setting_row(
                            tr("文件标签显示方式"),
                            match q.tag_display {
                                TagDisplay::Column => {
                                    tr("有标签的文件夹会自动显示文件标签列, 手动设置优先")
                                }
                                TagDisplay::Dots | TagDisplay::Icons => {
                                    tr("标记显示在名称列末尾, 手动设置的文件标签列优先")
                                }
                                _ => tr("只影响文件列表, 侧栏可在分组与可见项目中调整"),
                            },
                            p,
                            RadioGroup::horizontal("file-tag-display")
                                .children(DISPLAY_CHOICES.map(|(label, _)| tr(label)))
                                .selected_index(
                                    DISPLAY_CHOICES
                                        .iter()
                                        .position(|(_, s)| *s == q.tag_display),
                                )
                                .on_click(cx.listener(move |this, index, w, cx| {
                                    if let Some(&(_, style)) = DISPLAY_CHOICES.get(*index) {
                                        this.apply(Change::TagDisplay(style), w, cx)
                                    }
                                })),
                        ))
                    })
            }))
            .child(self.section(Group::Capacity, p, cx, || {
                div()
                    .child(setting_row(
                        xfm_core::tr("显示磁盘容量"),
                        xfm_core::tr("在磁盘分组标题切换剩余或已用, 容量条始终表示已用比例"),
                        p,
                        Switch::new("sidebar-capacity")
                            .small()
                            .checked(main.desktop.show_capacity)
                            .on_click(cx.listener(|this, value, window, cx| {
                                this.apply(Change::Capacity(*value), window, cx);
                            })),
                    ))
                    .child(divider(p))
                    .when(main.desktop.show_capacity, |mut rows| {
                        for (id, label, hint, key, choices, selected) in [
                            (
                                "capacity-unit",
                                xfm_core::tr("容量显示方式"),
                                xfm_core::tr("悬停磁盘可查看完整容量信息"),
                                OptionKey::CapacityPercent,
                                [xfm_core::tr("实际容量"), xfm_core::tr("百分比")],
                                opts.capacity_percent,
                            ),
                            (
                                "capacity-position",
                                xfm_core::tr("容量数字位置"),
                                xfm_core::tr("条外显示在容量条下方, 条内居中显示"),
                                OptionKey::CapacityInside,
                                [xfm_core::tr("条外"), xfm_core::tr("条内")],
                                opts.capacity_inside,
                            ),
                        ] {
                            if id == "capacity-position" && opts.drive_one_line {
                                continue;
                            }
                            rows = rows
                                .child(setting_row(
                                    label,
                                    hint,
                                    p,
                                    RadioGroup::horizontal(id)
                                        .children(
                                            choices
                                                .map(|name| Radio::new(name).small().label(name)),
                                        )
                                        .selected_index(Some(usize::from(selected)))
                                        .on_click(cx.listener(move |this, i, w, cx| {
                                            this.apply(Change::View(key.clone(), *i == 1), w, cx)
                                        })),
                                ))
                                .child(divider(p));
                        }
                        rows.when(!opts.capacity_percent, |rows| {
                            rows.child(setting_row(
                                xfm_core::tr("总容量"),
                                xfm_core::tr("自动模式在单列且宽度足够时显示总容量"),
                                p,
                                RadioGroup::horizontal("capacity-total")
                                    .children(["自动", "显示", "隐藏"].map(|name| {
                                        Radio::new(name).small().label(xfm_core::tr(name))
                                    }))
                                    .selected_index(Some(match opts.capacity_total {
                                        None => 0,
                                        Some(true) => 1,
                                        Some(false) => 2,
                                    }))
                                    .on_click(cx.listener(|this, i, w, cx| {
                                        this.apply(
                                            Change::CapacityTotal(
                                                [None, Some(true), Some(false)][*i],
                                            ),
                                            w,
                                            cx,
                                        )
                                    })),
                            ))
                            .child(divider(p))
                        })
                        .child(self.view_switch(
                            xfm_core::tr("盘符和容量同一行"),
                            xfm_core::tr("每行一个磁盘, 容量显示在盘符右侧的容量条内"),
                            OptionKey::DriveOneLine,
                            opts.drive_one_line,
                            p,
                            cx,
                        ))
                        .child(divider(p))
                    })
            }))
            .child(self.section(Group::Places, p, cx, || self.sidebar_tree(main, p, cx)))
    }
}
