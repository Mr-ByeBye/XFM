use super::*;
use xfm_core::{OpenLocation, TabLayout, ViewOptions, tr};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    Plus,
    Double,
    #[cfg(windows)]
    Computer,
    #[cfg(windows)]
    WinE,
}

impl Entry {
    pub(super) fn set(self, opts: &mut ViewOptions, value: OpenLocation) {
        match self {
            Self::Plus => opts.tab_opening.plus = value,
            Self::Double => opts.tab_opening.double_click = value,
            #[cfg(windows)]
            Self::Computer => {
                opts.external.computer_tab = value == OpenLocation::Computer;
                opts.external.computer_target = value;
            }
            #[cfg(windows)]
            Self::WinE => opts.external.win_e_target = value,
        }
    }

    fn kind(self) -> (&'static str, &'static str) {
        match self {
            Self::Plus => (tr("新标签页默认目录"), tr("沿用原设置")),
            Self::Double => (tr("双击标签栏空白处"), tr("跟随加号")),
            #[cfg(windows)]
            Self::Computer => (tr("双击此电脑时"), tr("显示 XFM 主界面")),
            #[cfg(windows)]
            Self::WinE => (tr("按 Win+E 时"), tr("跟随此电脑")),
        }
    }
    fn caption(self, target: &OpenLocation) -> &'static str {
        match target {
            OpenLocation::Inherit => self.kind().1,
            OpenLocation::Current => tr("当前目录"),
            OpenLocation::Home => tr("主目录"),
            OpenLocation::Dashboard => tr("首页"),
            OpenLocation::Directory(_) => tr("指定目录..."),
            #[cfg(windows)]
            OpenLocation::Computer => tr("此电脑"),
            #[cfg(windows)]
            OpenLocation::Activate => tr("显示 XFM 主界面"),
        }
    }

    pub(super) fn row(
        self,
        opts: &ViewOptions,
        p: Palette,
        settings: &Settings,
        cx: &Context<Settings>,
    ) -> Div {
        let chosen = match self {
            Self::Plus => &opts.tab_opening.plus,
            Self::Double => &opts.tab_opening.double_click,
            #[cfg(windows)]
            Self::Computer => opts.external.entry(false),
            #[cfg(windows)]
            Self::WinE => &opts.external.win_e_target,
        };
        let hint = if settings.location_error == Some(self) {
            tr("无法读取所选目录, 请重新选择").to_string()
        } else if let OpenLocation::Directory(path) = chosen {
            path.to_string_lossy().into_owned()
        } else {
            match self {
                Self::Plus if *chosen == OpenLocation::Inherit => {
                    tr("加号和快捷键优先使用自定义主目录, 未设置时使用当前目录")
                }
                Self::Plus => tr("适用于加号和新建标签页快捷键"),
                Self::Double => tr("指定路径打开的标签页不受影响"),
                #[cfg(windows)]
                Self::Computer | Self::WinE if *chosen == OpenLocation::Activate => {
                    tr("只唤起主窗口, 保留当前标签和选区")
                }
                #[cfg(windows)]
                _ => tr("优先复用已打开的目录, 否则新建标签页"),
            }
            .to_string()
        };
        let owner = cx.weak_entity();
        let label = self.caption(chosen);
        let selected = std::mem::discriminant(chosen);
        setting_row(
            self.kind().0,
            hint,
            p,
            Button::new(("open-entry", self as usize))
                .outline()
                .small()
                .label(label)
                .child(icon("down").size(px(13.)))
                .disabled(settings.choosing_home)
                .dropdown_menu(move |mut menu, _, _| {
                    use OpenLocation::*;
                    let mut values = Vec::with_capacity(7);
                    if matches!(self, Self::Plus | Self::Double) {
                        values.extend([Inherit, Current]);
                    }
                    #[cfg(windows)]
                    {
                        if self == Self::WinE {
                            values.push(Inherit);
                        }
                        if matches!(self, Self::Computer | Self::WinE) {
                            values.push(Activate);
                        }
                        values.push(Computer);
                    }
                    values.extend([Dashboard, Home, Directory(PathBuf::new())]);
                    for value in values {
                        let owner = owner.clone();
                        menu = menu.item(
                            PopupMenuItem::new(self.caption(&value))
                                .checked(std::mem::discriminant(&value) == selected)
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |s, cx| {
                                        s.location_error = None;
                                        if matches!(value, Directory(_)) {
                                            s.choose_destination(Some(self), w, cx)
                                        } else {
                                            s.apply(Change::OpenEntry(self, value.clone()), w, cx)
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
    }
}

impl Settings {
    pub(super) fn tab_opening(&self, opts: &ViewOptions, p: Palette, cx: &Context<Self>) -> Div {
        let modes = [TabLayout::Line, TabLayout::Tree, TabLayout::Levels];
        div()
            .child(radio_row(
                tr("标签页布局"),
                if opts.tab_layout() == TabLayout::Levels {
                    tr("仅有标签组的分栏显示两层, 其他分栏显示一层")
                } else if opts.tab_layout() == TabLayout::Line {
                    tr("点组首或上推标签收起, 按住组首下拉选页")
                } else {
                    tr("名称颜色和工作区窗口随布局切换")
                },
                p,
                RadioGroup::horizontal("tab-layout")
                    .children([tr("横排连线"), tr("竖向树形"), tr("双层分组")])
                    .selected_index(modes.iter().position(|x| *x == opts.tab_layout()))
                    .on_click(cx.listener(move |this, i, w, cx| {
                        if let Some(&mode) = modes.get(*i) {
                            this.apply(Change::TabLayout(mode), w, cx)
                        }
                    })),
            ))
            .child(divider(p))
            .when(opts.tab_layout() != TabLayout::Levels, |d| {
                d.child(self.view_switch(
                    tr("单组展开"),
                    tr("切换组时自动收起本栏其他组, 固定的组保持展开"),
                    visibility::OptionKey::SingleGroup,
                    if opts.vertical_tabs {
                        opts.single_tree_group
                    } else {
                        opts.single_tab_group
                    },
                    p,
                    cx,
                ))
                .child(divider(p))
            })
            .child(Entry::Plus.row(opts, p, self, cx))
            .child(divider(p))
            .child(Entry::Double.row(opts, p, self, cx))
            .child(divider(p))
            .child(radio_row(
                tr("新标签页插入位置"),
                "",
                p,
                RadioGroup::horizontal("tab-insertion")
                    .children([tr("本栏末尾"), tr("活动标签之后")])
                    .selected_index(Some(usize::from(opts.tab_opening.adjacent)))
                    .on_click(
                        cx.listener(|this, i, w, cx| this.apply(Change::Adjacent(*i == 1), w, cx)),
                    ),
            ))
    }

    pub(super) fn breadcrumb_settings(
        &self,
        opts: &ViewOptions,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let row = div().child(self.view_switch(
            tr("保留子目录虚影"),
            tr("返回上级后, 可点击淡显的路径重新进入"),
            visibility::OptionKey::GhostCrumbs,
            opts.ghost_crumbs,
            p,
            cx,
        ));
        #[cfg(windows)]
        let row = {
            use xfm_core::DriveLabel::*;
            let modes = [Letter, Volume, LetterFirst, VolumeFirst];
            let label = |m: xfm_core::DriveLabel| m.display('C', tr("本地磁盘"));
            let owner = cx.weak_entity();
            let current = opts.drive_label;
            row.child(divider(p)).child(setting_row(
                tr("驱动器显示格式"),
                tr("只影响地址栏显示, 输入和复制使用真实路径"),
                p,
                Button::new("drive-label")
                    .small()
                    .outline()
                    .label(label(current))
                    .child(icon("down").size(px(13.)))
                    .dropdown_menu(move |mut menu, _, _| {
                        for mode in modes {
                            let owner = owner.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label(mode))
                                    .checked(current == mode)
                                    .on_click(move |_, w, cx| {
                                        let _ = owner.update(cx, |s, cx| {
                                            s.apply(Change::DriveLabel(mode), w, cx)
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            ))
        };
        row.child(divider(p))
    }
}
