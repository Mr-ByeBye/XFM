use super::*;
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
    RememberFiles,
    FrequentFirst,
    Lines,
    AddressNewTab,
    AddressCompletion,
    AddressNavigation,
    ColumnButton,
    TreeButton,
    DoubleClickClose,
    HiddenCount,
    PhotoFolders,
    PhotoOthers,
    FullRowSelection,
    DoubleClickUp,
    FolderSizes,
    Stripes,
    Compact,
    CapacityInside,
    CapacityPercent,
    DocumentNumbers,
    CodeNumbers,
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
            Self::RememberFiles => {
                opts.remember_files = checked;
                if !checked {
                    opts.frequent_first = false;
                }
            }
            Self::FrequentFirst => opts.frequent_first = checked && opts.remember_files,
            Self::Lines => opts.hide_lines = !checked,
            Self::AddressNewTab => opts.address_new_tab = checked,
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
            Self::Compact => opts.compact_drives = checked,
            Self::CapacityInside => opts.capacity_inside = checked,
            Self::CapacityPercent => opts.capacity_percent = checked,
            Self::Sidebar(key) => {
                if checked {
                    opts.hidden_sidebar.remove(&key);
                } else {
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
                        rows
                    })
                    .child(self.view_switch(
                        xfm_core::tr("紧凑磁盘布局"),
                        xfm_core::tr("宽度足够时每行显示两个磁盘, 悬停查看容量"),
                        OptionKey::Compact,
                        opts.compact_drives,
                        p,
                        cx,
                    ))
            }))
            .child(self.section(Group::Places, p, cx, || {
                let mut rows = div();
                for (key, label) in GROUPS.iter().copied() {
                    let label = xfm_core::tr(label);
                    let mut entry = |name, hint: String, id: String| {
                        rows = std::mem::replace(&mut rows, div()).child(divider(p)).child(
                            self.view_switch(
                                name,
                                hint,
                                OptionKey::Sidebar(id.clone()),
                                !opts.hidden_sidebar.contains(&id),
                                p,
                                cx,
                            ),
                        );
                    };
                    entry(
                        label,
                        xfm_core::tr("隐藏分组会保留下方各项的选择").into(),
                        key.into(),
                    );
                    if key == "favorites" {
                        for favorite in main.favorites.items() {
                            entry(
                                xfm_core::tr("收藏项"),
                                format!("{}  ({})", favorite.name, favorite.path.display()),
                                sidebar_key("favorite", &favorite.path),
                            );
                        }
                    } else if key == "volumes" {
                        for place in main
                            .browser
                            .places
                            .iter()
                            .filter(|p| p.kind == PlaceKind::Volume)
                        {
                            entry(
                                xfm_core::tr("磁盘"),
                                place.path.display().to_string(),
                                sidebar_key("volume", &place.path),
                            );
                        }
                    } else if key == "common" {
                        for (key, _, label) in crate::sidebar::SYSTEM_PLACES {
                            rows = rows.child(divider(p)).child(self.view_switch(
                                xfm_core::tr("常用位置"),
                                xfm_core::tr(label),
                                OptionKey::Common(key),
                                !main.hidden_common_places.iter().any(|s| s == key),
                                p,
                                cx,
                            ));
                        }
                        for place in &main.browser.places {
                            if let Some(key) = preference_key(place.kind) {
                                rows = rows.child(divider(p)).child(self.view_switch(
                                    xfm_core::tr("常用位置"),
                                    place_label(place).1,
                                    OptionKey::Common(key),
                                    !main.hidden_common_places.iter().any(|s| s == key),
                                    p,
                                    cx,
                                ));
                            }
                        }
                    }
                }
                rows
            }))
    }
}
