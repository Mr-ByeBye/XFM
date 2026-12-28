use super::*;

use xfm_core::tr;

impl Settings {
    pub(super) fn controls(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let t = &main.toolbar_settings;
        match self.category {
            Category::Appearance => self.appearance(main, p, cx),
            Category::Panels => self.panels(main, p, cx),
            Category::Dashboard => self.dashboard_settings(main, p, cx),
            Category::Visibility => self.sidebar_settings(p, cx),
            Category::Toolbar => div()
                .child(self.section(Group::TabButtons, p, cx, || self.tab_buttons(main, p, cx)))
                .child(self.section(Group::Footer, p, cx, || self.footer_settings(main, p, cx)))
                .child(self.section(Group::Buttons, p, cx, || self.toolbar_editor(t, p, cx)))
                .child(self.section(Group::Labels, p, cx, || {
                    div()
                        .child(setting_row(
                            xfm_core::tr("左侧工具栏显示文字"),
                            xfm_core::tr(
                                "显示第一个弹性间隔前的按钮名称, 没有间隔时适用于全部按钮",
                            ),
                            p,
                            Switch::new("toolbar-left-labels")
                                .small()
                                .checked(t.left_labels)
                                .on_click(cx.listener(|this, checked, window, cx| {
                                    this.apply(Change::ToolbarLeftLabels(*checked), window, cx);
                                })),
                        ))
                        .child(divider(p))
                        .child(setting_row(
                            xfm_core::tr("右侧工具栏显示文字"),
                            xfm_core::tr("显示第一个弹性间隔后的按钮名称"),
                            p,
                            Switch::new("toolbar-right-labels")
                                .small()
                                .checked(t.right_labels)
                                .on_click(cx.listener(|this, checked, window, cx| {
                                    this.apply(Change::ToolbarRightLabels(*checked), window, cx);
                                })),
                        ))
                        .child(divider(p))
                        .child(setting_row(
                            xfm_core::tr("工具栏图标大小 (px)"),
                            xfm_core::tr("同时调整左右两侧的彩色和线条图标"),
                            p,
                            RadioGroup::horizontal("toolbar-icon-size")
                                .children(ToolbarSettings::ICON_SIZES.map(|size| size.to_string()))
                                .selected_index(
                                    ToolbarSettings::ICON_SIZES
                                        .iter()
                                        .position(|&size| size == t.icon_size()),
                                )
                                .on_click(cx.listener(|this, index, window, cx| {
                                    if let Some(&size) = ToolbarSettings::ICON_SIZES.get(*index) {
                                        this.apply(Change::ToolbarIconSize(size), window, cx);
                                    }
                                })),
                        ))
                })),
            Category::Preview => self.preview_settings(p, cx),
            Category::Search => {
                div().child(self.section(Group::Results, p, cx, || self.result_settings(t, p, cx)))
            }
            Category::Operations => self.operations(p, cx, main),
            Category::Headers => self.header_settings(),
            Category::Menu => self.menu(main, p, cx),
            Category::Integration => self.integration_controls(p, cx),
            Category::Keys => self.key_controls(p, cx),
            Category::Backup => {
                let rows = self.backup_controls(p, cx);
                #[cfg(windows)]
                let rows = rows
                    .child(self.section(Group::Storage, p, cx, || self.profile_rows(main, p, cx)));
                rows
            }
            Category::About => self.about(p, cx),
        }
    }
    fn footer_settings(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        use xfm_core::FooterStyle::*;
        let q = &main.desktop.quick_tools;
        let footer = q.footer;
        let mut rows = div();
        for (i, (name, style, active)) in [
            ("命令面板", footer.commands, true),
            ("文件标签", footer.tags, !q.disable_tags),
            (
                "文件驿站",
                footer.collection,
                !main.desktop.view.hide_collection,
            ),
            ("功能指引", footer.guide, true),
            ("侧边栏", footer.sidebar, true),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                rows = rows.child(divider(p));
            }
            if !active {
                rows = rows.child(setting_row(
                    tr(name),
                    tr("可在侧边栏设置中启用"),
                    p,
                    div().text_color(p.muted).child(tr("已关闭")),
                ));
                continue;
            }
            let styles = [Hidden, Icon, Labeled];
            rows = rows.child(setting_row(
                tr(name),
                "",
                p,
                RadioGroup::horizontal(("footer-style", i))
                    .children([tr("隐藏"), tr("仅图标"), tr("图标和文字")])
                    .selected_index(styles.iter().position(|v| *v == style))
                    .on_click(cx.listener(move |this, index, w, cx| {
                        let Some(&value) = styles.get(*index) else {
                            return;
                        };
                        let mut next = footer;
                        match i {
                            0 => next.commands = value,
                            1 => next.tags = value,
                            2 => next.collection = value,
                            3 => next.guide = value,
                            _ => next.sidebar = value,
                        }
                        this.apply(Change::Footer(next), w, cx)
                    })),
            ));
        }
        rows
    }
    fn appearance(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let prefs = &main.desktop;
        let system_file_icons = main.system_file_icons();
        let macos = main.macos_settings;
        let appearances = [Appearance::System, Appearance::Light, Appearance::Dark];
        div()
            .child(self.section(Group::General, p, cx, || {
                let rows = div()
                    .child(self.language_menu(&prefs.language, p, cx))
                    .map(|rows| {
                        let owner = cx.weak_entity();
                        let current = prefs.view.zoom_percent();
                        let button = Button::new("interface-zoom")
                            .small()
                            .label(format!("{current}%"))
                            .dropdown_caret(true)
                            .dropdown_menu_with_anchor(
                                gpui::Corner::TopRight,
                                move |mut menu, _, _| {
                                    menu = menu.min_w(px(112.)).max_h(px(260.)).scrollable(true);
                                    for n in xfm_core::ViewOptions::SCALES {
                                        let weak = owner.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(format!("{n}%"))
                                                .checked(n == current)
                                                .on_click(move |_, w, cx| {
                                                    let _ = weak.update(cx, |this, cx| {
                                                        this.apply(Change::UiScale(n), w, cx)
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                },
                            );
                        rows.child(divider(p)).child(setting_row(
                            tr("界面缩放"),
                            tr("在系统缩放基础上调整 XFM 的文字, 图标和控件大小"),
                            p,
                            button,
                        ))
                    })
                    .when(cfg!(windows), |rows| {
                        rows.child(divider(p)).child(setting_row(
                            tr("隐藏快捷方式扩展名"),
                            tr("仅在列表中隐藏 .lnk, 重命名和文件操作仍使用原名"),
                            p,
                            Switch::new("hide-lnk")
                                .small()
                                .checked(prefs.view.hide_lnk_extension)
                                .on_click(cx.listener(|this, checked, w, cx| {
                                    this.apply(Change::HideShortcutExtension(*checked), w, cx);
                                })),
                        ))
                    })
                    .child(divider(p))
                    .child(setting_row(
                        xfm_core::tr("XFM 图标风格"),
                        xfm_core::tr("应用于工具栏, 侧边栏和 XFM 自带的文件图标"),
                        p,
                        RadioGroup::horizontal("xfm-icon-style")
                            .children(
                                [xfm_core::tr("线框"), xfm_core::tr("彩色")]
                                    .map(|name| Radio::new(name).small().label(name)),
                            )
                            .selected_index(Some(usize::from(prefs.view.color_icons)))
                            .on_click(cx.listener(|this, index, window, cx| {
                                this.apply(
                                    Change::View(visibility::OptionKey::ColorIcons, *index == 1),
                                    window,
                                    cx,
                                )
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        xfm_core::tr("文件列表图标"),
                        xfm_core::tr("选择 XFM 时, 文件和文件夹跟随上方图标风格"),
                        p,
                        RadioGroup::horizontal("file-icon-source")
                            .children(
                                ["XFM", if cfg!(windows) { "Windows" } else { "macOS" }]
                                    .map(|name| Radio::new(name).small().label(name)),
                            )
                            .selected_index(Some(usize::from(system_file_icons)))
                            .on_click(cx.listener(|this, index, window, cx| {
                                this.apply(Change::FileIcons(*index == 1), window, cx)
                            })),
                    ))
                    .child(divider(p));
                rows.when(!system_file_icons, |rows| {
                    rows.child(self.file_icons.row(p)).child(divider(p))
                })
            }))
            .child(self.section(Group::Window, p, cx, || {
                div()
                    .child(setting_row(
                        xfm_core::tr("窗口外观"),
                        xfm_core::tr("应用于 XFM 的所有窗口"),
                        p,
                        RadioGroup::horizontal("window-appearance")
                            .children(
                                appearances.map(|item| {
                                    Radio::new(item.label()).small().label(item.label())
                                }),
                            )
                            .selected_index(
                                appearances.iter().position(|item| *item == main.appearance),
                            )
                            .on_click(cx.listener(move |this, index, window, cx| {
                                if let Some(&value) = appearances.get(*index) {
                                    this.apply(Change::Appearance(value), window, cx);
                                }
                            })),
                    ))
                    .when(cfg!(target_os = "macos"), |rows| {
                        rows.child(divider(p))
                            .child(setting_row(
                                xfm_core::tr("在标题栏显示完整路径"),
                                xfm_core::tr("关闭后显示当前文件夹名称"),
                                p,
                                Switch::new("mac-title-path")
                                    .small()
                                    .checked(macos.title_path)
                                    .on_click(cx.listener(|this, checked, window, cx| {
                                        this.apply(Change::MacTitlePath(*checked), window, cx);
                                    })),
                            ))
                            .child(divider(p))
                            .child(setting_row(
                                xfm_core::tr("标题栏显示文件夹图标"),
                                xfm_core::tr("使用 macOS 的窗口文件夹图标"),
                                p,
                                Switch::new("mac-folder-icon")
                                    .small()
                                    .checked(macos.title_folder_icon)
                                    .on_click(cx.listener(|this, checked, window, cx| {
                                        this.apply(Change::MacFolderIcon(*checked), window, cx);
                                    })),
                            ))
                    })
                    .when(cfg!(windows), |rows| {
                        rows.child(divider(p))
                            .child(setting_row(
                                xfm_core::tr("标题栏图标"),
                                xfm_core::tr("主窗口左上角的图标"),
                                p,
                                RadioGroup::horizontal("title-icon")
                                    .children(
                                        ["XFM", xfm_core::tr("Windows 文件夹")]
                                            .map(|name| Radio::new(name).small().label(name)),
                                    )
                                    .selected_index(Some(usize::from(
                                        main.windows_title_folder_icon,
                                    )))
                                    .on_click(cx.listener(|this, index, window, cx| {
                                        this.apply(
                                            Change::TitleFolderIcon(*index == 1),
                                            window,
                                            cx,
                                        );
                                    })),
                            ))
                            .child(divider(p))
                            .child(setting_row(
                                xfm_core::tr("在标题栏显示路径"),
                                xfm_core::tr("显示当前活动标签页的完整目录路径"),
                                p,
                                Switch::new("title-path")
                                    .small()
                                    .checked(main.windows_title_path)
                                    .on_click(cx.listener(|this, checked, window, cx| {
                                        this.apply(Change::TitlePath(*checked), window, cx);
                                    })),
                            ))
                            .child(divider(p))
                            .child(setting_row(
                                tr("隐藏顶部文字导航栏"),
                                tr("隐藏文件, 操作, 视图和导航菜单, 保留工具栏和快捷键"),
                                p,
                                Switch::new("hide-text-menu")
                                    .small()
                                    .checked(main.windows_hide_menu)
                                    .on_click(cx.listener(|this, checked, w, cx| {
                                        this.apply(Change::HideMenu(*checked), w, cx);
                                    })),
                            ))
                            .when(main.windows_hide_menu && main.windows_title_path, |rows| {
                                rows.child(divider(p)).child(child_setting(
                                    tr("标题栏路径靠左显示"),
                                    tr("将当前路径显示在标题栏图标右侧"),
                                    p,
                                    Switch::new("title-path-left")
                                        .small()
                                        .checked(main.windows_title_path_left)
                                        .on_click(cx.listener(|this, checked, w, cx| {
                                            this.apply(Change::TitlePathLeft(*checked), w, cx);
                                        })),
                                ))
                            })
                            .child(divider(p))
                            .child(setting_row(
                                xfm_core::tr("在任务栏显示文件夹名称"),
                                xfm_core::tr("使用活动标签页的文件夹名称作为任务栏标题"),
                                p,
                                Switch::new("taskbar-folder-name")
                                    .small()
                                    .checked(main.windows_taskbar_folder_name)
                                    .on_click(cx.listener(|this, checked, window, cx| {
                                        this.apply(Change::TaskbarFolderName(*checked), window, cx);
                                    })),
                            ))
                            .child(divider(p))
                            .child(setting_row(
                                tr("任务栏图标"),
                                tr("选择程序图标或文件夹图标, 不影响托盘图标"),
                                p,
                                RadioGroup::horizontal("taskbar-icon")
                                    .children(
                                        ["XFM", tr("XFM 文件夹"), tr("Windows 文件夹")]
                                            .map(|name| Radio::new(name).small().label(name)),
                                    )
                                    .selected_index(Some(if main.windows_taskbar_app_icon {
                                        0
                                    } else if main.windows_taskbar_folder_icon {
                                        2
                                    } else {
                                        1
                                    }))
                                    .on_click(cx.listener(|this, index, window, cx| {
                                        this.apply(Change::TaskbarIcon(*index), window, cx);
                                    })),
                            ))
                    })
            }))
    }

    pub(super) fn startup_controls(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        self.section(Group::Startup, p, cx, || {
            let prefs = &main.desktop;
            let rows = div().child(self.password_row(p, cx)).child(divider(p));
            #[cfg(windows)]
            let rows = rows.when(!main.privacy.enabled(), |rows| {
                rows.child(self.view_switch(
                    xfm_core::tr("允许多个 XFM 实例"),
                    xfm_core::tr("不带路径启动时生效, 主窗口负责保存全局设置"),
                    visibility::OptionKey::Multiple,
                    prefs.view.allow_multiple,
                    p,
                    cx,
                ))
                .child(divider(p))
            });
            let rows = rows.when(!main.privacy.enabled(), |rows| {
                rows.child(self.view_switch(
                    xfm_core::tr("恢复其他窗口"),
                    xfm_core::tr("下次启动时恢复上次退出时打开的独立窗口, 最多 8 个"),
                    visibility::OptionKey::RestoreWindows,
                    prefs.view.restore_windows,
                    p,
                    cx,
                ))
                .child(divider(p))
            });
            let (tray, close) = (prefs.tray_icon, prefs.close_to_tray);
            let (icon_label, close_label) = if cfg!(windows) {
                (
                    xfm_core::tr("显示托盘图标"),
                    xfm_core::tr("关闭时最小化到托盘"),
                )
            } else {
                (
                    xfm_core::tr("显示菜单栏图标"),
                    xfm_core::tr("关闭时隐藏到菜单栏"),
                )
            };
            rows.child(setting_row(
                icon_label,
                xfm_core::tr("单击恢复窗口, 右键可退出 XFM"),
                p,
                Switch::new("tray-icon")
                    .small()
                    .checked(tray)
                    .on_click(cx.listener(|this, value, window, cx| {
                        this.apply(Change::TrayIcon(*value), window, cx)
                    })),
            ))
            .child(divider(p))
            .child(child_setting(
                close_label,
                xfm_core::tr("关闭图标后, 关闭窗口将退出"),
                p,
                Switch::new("close-to-tray")
                    .small()
                    .checked(tray && close)
                    .disabled(!tray)
                    .on_click(cx.listener(|this, value, window, cx| {
                        this.apply(Change::CloseToTray(*value), window, cx)
                    })),
            ))
        })
    }
    pub(super) fn page_link(&self, page: Category, cx: &Context<Self>) -> Div {
        div().p(theme::GAP).child(
            Button::new(("jump-to-category", page as usize))
                .small()
                .ghost()
                .label(page.label())
                .child(crate::icons::icon("forward"))
                .on_click(cx.listener(move |this, _, w, cx| this.navigate(page, w, cx))),
        )
    }
    fn panels(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        use xfm_core::{TabClose, TabOutlines};
        let opts = &main.desktop.view;
        let layout = match (main.dual, main.stacked) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        };
        let modes = [TabClose::Always, TabClose::Hover, TabClose::Never];
        let outlines = [TabOutlines::All, TabOutlines::Selected, TabOutlines::Off];
        div()
        .child(self.section(Group::Layout,p,cx,||div()
            .child(setting_row(
                    xfm_core::tr("面板布局"),
                    xfm_core::tr("切回双栏会恢复另一侧标签"),
                    p,
                    RadioGroup::horizontal("pane-layout")
                        .children([xfm_core::tr("单栏"), xfm_core::tr("左右双栏"), xfm_core::tr("上下双栏")])
                        .selected_index(Some(layout))
                        .on_click(cx.listener(|this, index, window, cx| {
                            this.apply(Change::Layout(*index), window, cx);
                        })),
                ))
                .child(divider(p))
            .when(cfg!(windows),|r|r.child(self.view_switch(xfm_core::tr("此电脑独占显示"),xfm_core::tr("双栏时占满文件区域, 离开后恢复原布局"),visibility::OptionKey::ComputerExclusive,main.desktop.view.computer_exclusive,p,cx)).child(divider(p)))
.child(self.tree_defaults(main,p,cx))
            .child(divider(p))
                .child(setting_row(
                    xfm_core::tr("主目录"),
                    main.home().to_string_lossy().into_owned(),
                    p,
                    div()
                        .flex()
                        .gap(theme::GAP)
                        .child(
                            Button::new("choose-home")
                                .small()
                                .outline()
                                .label(xfm_core::tr("选择目录..."))
                                .disabled(self.choosing_home)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.choose_home(window, cx)),
                                ),
                        )
                        .when(main.home_directory.is_some(), |row| {
                            row.child(
                                Button::new("reset-home")
                                    .small()
                                    .outline()
                                    .label(xfm_core::tr("恢复系统主目录"))
                                    .disabled(self.choosing_home)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.home_error = false;
                                        this.apply(Change::Home(None), window, cx);
                                    })),
                            )
                        }),
                ))
                .when(self.home_error, |rows| {
                    rows.child(
                        div()
                            .px(theme::INSET)
                            .pb(theme::INSET)
                            .text_color(p.error)
                            .child(xfm_core::tr("无法读取所选目录, 请重新选择")),
                    )
                })
        ))
        .child(self.section(Group::Tabs,p,cx,||{
            div().child(setting_group(xfm_core::tr("标签页布局"))
                 .child(RadioGroup::horizontal("tab-layout").w_full().flex_none()
                    .children([xfm_core::tr("横向"),xfm_core::tr("竖向")])
                    .selected_index(Some(usize::from(opts.vertical_tabs)))
                    .on_click(cx.listener(|this,i,w,cx|this.apply(Change::VerticalTabs(*i==1),w,cx)))))
                 .when(opts.vertical_tabs,|d|{
                    use xfm_core::TabSide::*;
                    let sides=[Auto,Left,Right];
                    let mut d=d;
                    for (i,title) in [xfm_core::tr("左栏标签位置"),xfm_core::tr("右栏标签位置")].into_iter().enumerate(){
                        d=d.child(divider(p)).child(setting_group(title).child(
                          RadioGroup::horizontal(("tab-side",i)).w_full().flex_none()
                            .children([xfm_core::tr("自动"),xfm_core::tr("左侧"),xfm_core::tr("右侧")])
                            .selected_index(sides.iter().position(|s|*s==opts.tab_sides[i]))
                            .on_click(cx.listener(move |this,index,w,cx|{
                                if let Some(&side)=sides.get(*index){this.apply(Change::TabSide(i,side),w,cx)}
                            }))));
                    }
                    d.child(div().px(theme::INSET).text_color(p.muted).child(xfm_core::tr("自动时左右双栏靠外, 其他布局靠左, 拖动标签栏边缘可调整宽度")))
                 })
                 .child(divider(p))
                 .child(setting_group(xfm_core::tr("标签页轮廓"))
                        .child(RadioGroup::horizontal("tab-outlines")
                            .w_full().flex_none()
                            .children([xfm_core::tr("全部标签页"),xfm_core::tr("仅选中标签页"),xfm_core::tr("关闭")])
                            .selected_index(outlines.iter().position(|mode|*mode==opts.tab_outlines))
                            .on_click(cx.listener(move |this,index,w,cx|{
                                if let Some(&mode)=outlines.get(*index){this.apply(Change::TabOutlines(mode),w,cx);}
                            }))))
                    .when(!opts.vertical_tabs,|row|row.child(divider(p)).child(setting_group(xfm_core::tr("新建标签页按钮位置"))
                        .child(RadioGroup::horizontal("tab-plus-position")
                            .w_full().flex_none()
                            .children([xfm_core::tr("跟随最后一个标签页"),xfm_core::tr("始终固定在最右侧")])
                            .selected_index(Some(usize::from(!opts.tab_plus_at_end)))
                            .on_click(cx.listener(|this,index,w,cx|{
                                this.apply(Change::TabPlusAtEnd(*index==0),w,cx);
                            })))))
                    .child(divider(p))
                    .child(setting_group(xfm_core::tr("标签页关闭按钮"))
                        .child(RadioGroup::horizontal("tab-close")
                            .w_full().flex_none()
                            .children([xfm_core::tr("始终显示"), xfm_core::tr("悬停时显示"), xfm_core::tr("始终隐藏")])
                            .selected_index(modes.iter().position(|mode|*mode==opts.tab_close))
                            .on_click(cx.listener(move |this,index,w,cx|{
                                if let Some(&mode)=modes.get(*index){this.apply(Change::TabClose(mode),w,cx);}
                            }))))
                    .child(divider(p))
            .child(self.view_switch(xfm_core::tr("双击关闭标签页"),xfm_core::tr("锁定的标签页和面板内的最后一页不会关闭"),visibility::OptionKey::DoubleClickClose,opts.double_click_close,p,cx))
        }))
        .child(self.section(Group::Address,p,cx,||div().child(self.view_switch(xfm_core::tr("地址栏回车在新标签页打开"),xfm_core::tr("仅影响手动输入的新路径, 原地址回车仍刷新当前页"),visibility::OptionKey::AddressNewTab,opts.address_new_tab,p,cx))
                    .child(divider(p))
                    .child(self.view_switch(xfm_core::tr("地址栏路径补全"),xfm_core::tr("输入路径分隔符后列出子目录, 按 Tab 补全, 按 Enter 打开"),visibility::OptionKey::AddressCompletion,opts.address_completion,p,cx))
                    .child(divider(p))
                    .child(self.view_switch(xfm_core::tr("在地址栏显示导航按钮"),xfm_core::tr("分别控制每栏的后退, 前进, 向上和刷新, 编辑地址时隐藏"),visibility::OptionKey::AddressNavigation,opts.address_navigation,p,cx))))
        .child(self.section(Group::List,p,cx,||div()
            .child(self.view_switch(xfm_core::tr("显示隐藏项数量"),xfm_core::tr("在文件列表底栏显示当前目录中未显示的隐藏项数量"),visibility::OptionKey::HiddenCount,opts.hidden_count,p,cx))
                    .child(divider(p))
                    .child(self.view_switch(xfm_core::tr("显示文件夹大小"),xfm_core::tr("后台统计本地文件夹, 大目录可能增加磁盘读取和 CPU 占用, 按大小排序会统计整个列表"),visibility::OptionKey::FolderSizes,opts.folder_sizes,p,cx))
                    .child(divider(p))
                    .child(self.view_switch(xfm_core::tr("整行选择"),xfm_core::tr("关闭后, 列表和详情视图仅点击图标或名称选中, 可从右侧空白或其他列拖动框选"),visibility::OptionKey::FullRowSelection,opts.full_row_selection,p,cx))
                    .child(divider(p))
                    .child(self.view_switch(xfm_core::tr("双击空白处返回上一级目录"),xfm_core::tr("在文件列表空白处双击鼠标左键, 和点击上级按钮效果相同"),visibility::OptionKey::DoubleClickUp,opts.double_click_up,p,cx))
                    .child(divider(p))
            .child(self.view_switch(xfm_core::tr("显示行分割线"),xfm_core::tr("在列表和详情视图中显示行间横线"),visibility::OptionKey::Lines,!opts.hide_lines,p,cx))
                            .child(divider(p)).child(self.view_switch(xfm_core::tr("交替行颜色"),xfm_core::tr("在详情视图中区分相邻行"),visibility::OptionKey::Stripes,!opts.hide_stripes,p,cx)).child(divider(p))
            .child(setting_row(
                    xfm_core::tr("显示文件列表滚动条"),
                    xfm_core::tr("内容超出可见区域时显示, 详情视图可用 Shift + 滚轮横向滚动"),
                    p,
                    Switch::new("file-list-scrollbar")
                        .small()
                        .checked(main.file_scrollbar)
                        .on_click(cx.listener(|this, checked, window, cx| {
                            this.apply(Change::FileScrollbar(*checked), window, cx);
                        })),
                ))
        ))
        .child(self.section(Group::Photos,p,cx,||div()
                    .child(self.view_switch(xfm_core::tr("照片流显示文件夹"),xfm_core::tr("可直接拖入照片进行整理"),visibility::OptionKey::PhotoFolders,opts.photo_folders,p,cx))
                    .child(divider(p))
                    .child(self.view_switch(xfm_core::tr("照片流显示其他文件"),xfm_core::tr("同时显示非图片文件"),visibility::OptionKey::PhotoOthers,opts.photo_others,p,cx))
        ))
        .when(cfg!(windows),|d|d.child(self.section(Group::View,p,cx,||self.view_key_controls(p,cx))))
    }
    fn operations(&self, p: Palette, cx: &Context<Self>, main: &Workspace) -> Div {
        let rename_policy = main.rename_policy;
        div().child(self.section(Group::Rename,p,cx,||div()
            .child(setting_row(tr("直接新建文件夹"),tr("创建后就地重命名, 批量创建可从新建文件对话框切换到文件夹"),p,
                Switch::new("direct-folder").small().checked(main.desktop.direct_folder)
                .on_click(cx.listener(|this,v,w,cx| this.apply(Change::DirectFolder(*v), w,cx)))))
            .child(divider(p))
            .child(setting_row(tr("慢速双击重命名"),tr("单选文件或文件夹后, 稍等再单击名称, 双击仍然打开"),p,
                Switch::new("click-rename").small().checked(main.desktop.click_rename)
                .on_click(cx.listener(|this,v,w,cx| this.apply(Change::ClickRename(*v), w,cx)))))
            .child(divider(p))
            .child(setting_row(
                    xfm_core::tr("重命名时分开编辑扩展名"),
                    xfm_core::tr("关闭后, 按 F2 可直接编辑完整文件名"),
                    p,
                    Switch::new("separate-extension")
                        .small()
                        .checked(self.owner.upgrade().is_none_or(|o| o.read(cx).desktop.separate_extension))
                        .on_click(cx.listener(|this, checked, w, cx| {
                            this.apply(Change::SeparateExtension(*checked), w, cx);
                        })),
                ))
                .child(divider(p))
            .child(setting_group(xfm_core::tr("重命名遇到非法字符时")).child(
                    RadioGroup::vertical("rename-policy")
                        .flex_none()
                        .child(
                            Radio::new("reject").small().label(xfm_core::tr("拒绝并提示")).child(
                                div()
                                    .text_color(p.muted)
                                    .text_size(theme::SMALL_TEXT)
                                    .child(xfm_core::tr("保留输入, 在文件行继续修改")),
                            ),
                        )
                        .child(
                            Radio::new("remove-after-confirmation")
                                .small()
                                .label(xfm_core::tr("移除后确认"))
                                .child(
                                    div()
                                        .text_color(p.muted)
                                        .text_size(theme::SMALL_TEXT)
                                        .child(xfm_core::tr("确认清理后的名称再提交, 保留扩展名")),
                                ),
                        )
                        .selected_index(Some(usize::from(
                            rename_policy == RenamePolicy::RemoveUnsupported,
                        )))
                        .on_click(cx.listener(|this, index, window, cx| {
                            let value = if *index == 1 {
                                RenamePolicy::RemoveUnsupported
                            } else {
                                RenamePolicy::Reject
                            };
                            this.apply(Change::Rename(value), window, cx);
                        })),
                ))
        ))
        .child(self.section(Group::Transfer, p, cx, || {
            let Some(owner) = self.owner.upgrade() else { return div() };
            let desktop = &owner.read(cx).desktop;
            let preview = desktop.preview;
            div()
                .child(setting_group(xfm_core::tr("粘贴图片或文字为文件"))
                    .child(RadioGroup::horizontal("paste-content").w_full()
                        .children(["关闭", "自动", "询问"].map(|key| Radio::new(key).small().label(xfm_core::tr(key))))
                        .selected_index(Some(desktop.paste_content as usize))
                        .on_click(cx.listener(|this, index, w, cx| this.apply(Change::PasteContent(*index as u8), w, cx))))
                    .child(div().text_size(theme::SMALL_TEXT).text_color(p.muted)
                        .child(xfm_core::tr("优先粘贴文件, 纯图片保存为 PNG, 文字保存为 UTF-8 TXT"))))
                .child(divider(p))
                .child(setting_row(
                    tr("复制后校验"),
                    tr("提交前读取源文件和副本并比对 SHA-256, 适用于普通文件和文件夹, 会增加读取量"),
                    p,
                    Switch::new("verify-copy").small().checked(desktop.verify_copy)
                        .on_click(cx.listener(|this, checked, w, cx| {
                            this.apply(Change::VerifyCopy(*checked), w, cx)
                        })),
                ))
                .map(|page| page.child(divider(p))
                .child(setting_row(
                    tr("后台传输完成通知"),
                    tr(if cfg!(windows){"窗口在后台时提醒复制或移动结果, 关闭托盘图标时改为闪烁任务栏"}else{"窗口在后台时通过程序坞提醒复制或移动结果"}),
                    p,
                    Switch::new("transfer-notifications").small().checked(desktop.transfer_notifications)
                        .on_click(cx.listener(|this, checked, w, cx| {
                            this.apply(Change::TransferNotifications(*checked), w, cx)
                        })),
                )))
                .when(cfg!(windows), |page| page.child(divider(p))
                .child(setting_row(
                    xfm_core::tr("设备复制和拖出兼容模式"),
                    xfm_core::tr("仅供需要本地路径的应用, 请求时暂存最多 1 GiB, 默认直接流式传输"),
                    p,
                    Switch::new("device-compat").small().checked(preview.device.export_compat)
                        .on_click(cx.listener(move |this, checked, w, cx| {
                            let mut next = preview;
                            next.device.export_compat = *checked;
                            this.apply(Change::Preview(next), w, cx)
                        })),
                )))
        }))
        .child(self.section(Group::ZipSave, p, cx, || {
            use xfm_core::ZipSaveMode::{Full, Quick};
            let modes = [Quick, Full];
            div().p(theme::INSET).flex().flex_col().gap(theme::INSET)
                .child(RadioGroup::horizontal("zip-save-mode").w_full().flex_none()
                    .child(Radio::new("zip-quick").small().label(tr("快速保存")))
                    .child(Radio::new("zip-full").small().label(tr("完整校验")))
                    .selected_index(modes.iter().position(|mode| *mode == main.desktop.zip_save_mode))
                    .on_click(cx.listener(move |this, index, w, cx| {
                        if let Some(&mode) = modes.get(*index) {
                            this.apply(Change::ZipSaveMode(mode), w, cx);
                        }
                    })))
                .child(div().whitespace_normal().text_size(theme::SMALL_TEXT).text_color(p.muted)
                    .child(tr("快速保存检查 ZIP 结构, 并解压核对新增和替换的文件\n完整校验还会回读并比对原样复制的数据, 大压缩包耗时更长")))
        }))
        .child(self.section(Group::Safety,p,cx,||div()
            .map(|rows| {
                    if let Some(owner) = self.owner.upgrade() {
                        let current = owner.read(cx).desktop.delete_mode;
                        let modes = xfm_core::DeleteMode::ALL;
                        let group = setting_group(xfm_core::tr("默认删除方式"))
                            .child(
                                RadioGroup::horizontal("delete-mode")
                                    .w_full()
                                    .flex_none()
                                    .children(modes.map(|mode| {
                                        Radio::new(mode.label()).small().label(mode.label())
                                    }))
                                    .selected_index(modes.iter().position(|mode| *mode == current))
                                    .on_click(cx.listener(move |this, index, window, cx| {
                                        if let Some(&mode) = modes.get(*index) {
                                            this.apply(Change::DeleteMode(mode), window, cx);
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .whitespace_normal()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(p.muted)
                                    .child(xfm_core::tr("远程删除始终确认, 无法回收时不会自动永久删除")),
                            );
                        let rows = rows.child(group).child(divider(p));
                        let flags=owner.read(cx).desktop.skip_delete_prompt;
                        let rows=rows.child(setting_group(xfm_core::tr("删除前确认")).child(div().flex().flex_wrap().gap_4().children(modes.map(|mode|{
                            div().flex().items_center().gap_2().child(Switch::new(("delete-before",mode as usize)).small().checked(!flags[mode as usize]).on_click(cx.listener(move|s,on:&bool,w,cx|{
                                if !*on && mode!=xfm_core::DeleteMode::Recycle {s.ask(Confirm::Skip(mode),cx)} else {s.apply(Change::SkipPrompt(mode,!*on),w,cx)}
                            }))).child(mode.label())
                        })))).child(divider(p));
                        let rows = rows.child(setting_row(xfm_core::tr("回收非空文件夹时确认"),xfm_core::tr("永久或快速删除非空文件夹, 以及无法判断是否为空时始终确认"),p,Switch::new("protect-folder").small().checked(!owner.read(cx).desktop.allow_nonempty_without_prompt).on_click(cx.listener(|s,on:&bool,w,cx|s.apply(Change::ProtectFolders(*on),w,cx))))).child(divider(p));
                        let rows = rows.child(setting_row(
                            xfm_core::tr("删除确认键"),
                            xfm_core::tr("适用于全部三种删除方式, Esc 取消"),
                            p,
                            RadioGroup::horizontal("delete-confirm-key")
                                .children([xfm_core::tr("空格"), xfm_core::tr("回车")])
                                .selected_index(Some(usize::from(owner.read(cx).desktop.delete_with_enter)))
                                .on_click(cx.listener(|this, index, w, cx| {
                                    this.apply(Change::DeleteWithEnter(*index == 1), w, cx);
                                })),
                        )).child(divider(p));
                        let rows = rows.child(setting_row(
                            xfm_core::tr("移动前确认"),
                            xfm_core::tr(if cfg!(windows) {"关闭后本窗口发起的移动直接排队, 同名冲突仍会提示"} else {"关闭后本窗口发起的移动直接排队, 外部剪切和同名冲突仍会提示"}),
                            p,
                            Switch::new("confirm-move").small()
                                .checked(owner.read(cx).desktop.confirm_move)
                                .on_click(cx.listener(|this, checked, w, cx| {
                                    this.apply(Change::ConfirmMove(*checked), w, cx);
                                })),
                        )).child(divider(p));
                        #[cfg(windows)]
                        let rows = rows.child(setting_row(
                            xfm_core::tr("外部剪切到本机同盘时确认"),
                            xfm_core::tr("适用于其他窗口或应用的剪切, 跨盘或无法确认时仍提示"),
                            p,
                            Switch::new("confirm-external-same-volume").small()
                                .checked(owner.read(cx).desktop.confirm_external_same_volume)
                                .on_click(cx.listener(|this, checked, w, cx| {
                                    this.apply(Change::ConfirmExternalSameVolume(*checked), w, cx);
                                })),
                        )).child(divider(p));
                        return rows;
                    }
                    rows
                })
        ))
        .child(self.page_link(Category::Menu,cx))
    }
    fn menu(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let macos = main.macos_settings;
        let page = div();
        #[cfg(windows)]
        let page = page.child(self.section(Group::MenuItems, p, cx, || self.menu_controls(p, cx)));
        page.child(self.section(Group::SystemMenu, p, cx, || {
            div()
                .when(cfg!(target_os = "macos"), |rows| {
                    rows.child(setting_row(
                        xfm_core::tr("使用 macOS 原生右键菜单"),
                        xfm_core::tr("使用 AppKit 菜单和系统外观"),
                        p,
                        Switch::new("mac-context-menu")
                            .small()
                            .checked(macos.native_menu)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::MacNativeMenu(*checked), window, cx);
                                #[cfg(target_os = "macos")]
                                this.load_catalog(cx);
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        xfm_core::tr("在右键菜单显示终端"),
                        xfm_core::tr("在所选目录打开 macOS 终端"),
                        p,
                        Switch::new("mac-menu-terminal")
                            .small()
                            .checked(macos.show_terminal)
                            .disabled(!macos.native_menu)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::MacTerminal(*checked), window, cx);
                            })),
                    ))
                    .child(divider(p))
                })
                .when(cfg!(windows), |rows| {
                    rows.child(setting_row(
                        xfm_core::tr("使用 Windows 原生右键菜单"),
                        xfm_core::tr("启用后由 Windows 排列菜单, 关闭后使用上方布局"),
                        p,
                        Switch::new("windows-native-menu")
                            .small()
                            .checked(main.windows_native_menu)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::WindowsNativeMenu(*checked), window, cx)
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        xfm_core::tr("完整 Windows 菜单跟随 XFM 主题"),
                        xfm_core::tr("仅影响原生菜单, 包括手动打开的完整 Windows 菜单"),
                        p,
                        Switch::new("shell-menu-theme")
                            .small()
                            .checked(main.windows_shell_menu_follows_theme)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::ShellMenuTheme(*checked), window, cx);
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        xfm_core::tr("在右键菜单显示终端"),
                        xfm_core::tr("可在当前目录打开 CMD 或 PowerShell"),
                        p,
                        Switch::new("shell-terminals")
                            .small()
                            .checked(main.windows_shell_terminals)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::ShellTerminals(*checked), window, cx);
                            })),
                    ))
                    .child(divider(p))
                })
        }))
        .map(|d| {
            #[cfg(windows)]
            let d =
                d.child(self.section(Group::MenuHealth, p, cx, || self.menu_health(main, p, cx)));
            d
        })
        .when(cfg!(target_os = "macos"), |page| {
            page.child(self.section(Group::MenuItems, p, cx, || self.menu_controls(p, cx)))
        })
    }
    fn result_settings(&self, t: &ToolbarSettings, p: Palette, cx: &Context<Self>) -> Div {
        div()
            .child(setting_row(
                tr("独立显示搜索结果"),
                tr("关闭时在当前标签页显示结果, 切换会改变当前搜索的显示区域"),
                p,
                Switch::new("separate-results")
                    .small()
                    .checked(t.separate_results)
                    .on_click(
                        cx.listener(|this, v, w, cx| {
                            this.apply(Change::SeparateResults(*v), w, cx)
                        }),
                    ),
            ))
            .child(divider(p))
            .child(self.position_row(false, t.positions().results, p, cx))
    }
    pub(super) fn position_row(
        &self,
        pane: bool,
        saved: xfm_core::ToolPosition,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        use xfm_core::ToolPosition::{Auto, Bottom, Left, Right};
        let positions = [Auto, Left, Right, Bottom];
        setting_row(
            if pane {
                tr("预览窗格位置")
            } else {
                tr("搜索结果位置")
            },
            if pane {
                tr("自动避开同时打开的工具面板")
            } else {
                tr("独立显示时生效, 自动位置跟随面板布局")
            },
            p,
            RadioGroup::horizontal(if pane { "preview-dock" } else { "results-dock" })
                .children([tr("自动"), tr("左侧"), tr("右侧"), tr("底部")])
                .selected_index(positions.iter().position(|v| *v == saved))
                .on_click(cx.listener(move |this, i, w, cx| {
                    if let Some(&pos) = positions.get(*i) {
                        this.apply(Change::Position(pane, pos), w, cx);
                    }
                })),
        )
    }
    fn about(&self, p: Palette, cx: &Context<Self>) -> Div {
        const PROJECT: &str = "https://github.com/Mr-ByeBye/XFM";
        let version = format!(
            "v{}{:0>4}{:0>2}",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH")
        );
        let link_row =
            |label: &'static str, id: &'static str, url: &'static str, text: &'static str| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::GAP)
                    .text_color(p.muted)
                    .child(label)
                    .child(
                        Link::new(id)
                            .href(url)
                            .text_color(p.accent)
                            .underline()
                            .child(text),
                    )
            };
        div()
            .child(self.section(Group::About, p, cx, || {
                div()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::INSET)
                            .p(theme::INSET)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(theme::INSET)
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("XFM  /  X File Manager"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(theme::INSET)
                                            .text_color(p.accent)
                                            .text_size(theme::SMALL_TEXT)
                                            .child(version),
                                    ),
                            )
                            .child(link_row(
                                xfm_core::tr("作者"),
                                "xfm-author",
                                "https://mrx.la",
                                "Mobius",
                            ))
                            .child(link_row(
                                xfm_core::tr("项目地址"),
                                "xfm-project",
                                PROJECT,
                                PROJECT,
                            )),
                    )
                    .child(divider(p))
                    .child(self.update_row(p, cx))
            }))
            .child(self.section(Group::Tech, p, cx, || {
                div()
                    .child(
                        setting_group(xfm_core::tr("技术说明"))
                            .child(xfm_core::tr(
                                "Rust 核心与平台适配层分离, 分别接入 Windows 和 macOS 原生 API",
                            ))
                            .child(xfm_core::tr(
                                "GPUI + gpui-component 构建界面, 文件列表采用虚拟化渲染",
                            )),
                    )
                    .child(divider(p))
                    .child(
                        setting_group(xfm_core::tr("为什么写 XFM?"))
                            .child(xfm_core::tr("因为穷!!!")),
                    )
            }))
    }
}
