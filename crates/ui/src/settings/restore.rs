//! 仅恢复当前页展示的偏好.桌面偏好共享一个结构,不能把整个结构替换成默认值.
use super::*;
use xfm_core::{DesktopPreferences, tr};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Confirm {
    All,
    Page(Category),
    Buttons,
    #[cfg(windows)]
    Reload,
    #[cfg(windows)]
    Migrate(bool),
    Import,
    Skip(xfm_core::DeleteMode),
    Close,
}

fn reset_preferences(d: &mut DesktopPreferences, page: Category) {
    // Session 的新用户默认值和旧配置缺字段时的保守回退不同,尤其是网络预览.
    let defaults = Session::default().desktop;
    let v = &mut d.view;
    let source = defaults.view;
    match page {
        Category::Appearance => {
            d.language = defaults.language;
            v.pane_glow = source.pane_glow;
            v.theme_schedule = source.theme_schedule;
            v.color_icons = source.color_icons;
            v.ui_scale = source.ui_scale;
            v.hide_lnk_extension = source.hide_lnk_extension;
            v.native_icon_extensions = source.native_icon_extensions;
        }
        Category::Panels => {
            v.computer_exclusive = source.computer_exclusive;
            v.tab_close = source.tab_close;
            v.vertical_tabs = source.vertical_tabs;
            v.level_tabs = source.level_tabs;
            v.single_tab_group = source.single_tab_group;
            v.single_tree_group = source.single_tree_group;
            v.tab_opening = source.tab_opening;
            v.ghost_crumbs = source.ghost_crumbs;
            #[cfg(windows)]
            {
                v.drive_label = source.drive_label;
            }
            v.tab_sides = source.tab_sides;
            v.tab_widths = source.tab_widths;
            v.tab_outlines = source.tab_outlines;
            v.tab_plus_at_end = source.tab_plus_at_end;
            v.double_click_close = source.double_click_close;
            v.address_new_tab = source.address_new_tab;
            v.address_completion = source.address_completion;
            v.address_navigation = source.address_navigation;
            v.hidden_count = source.hidden_count;
            v.photo_folders = source.photo_folders;
            v.photo_others = source.photo_others;
            v.full_row_selection = source.full_row_selection;
            v.double_click_up = source.double_click_up;
            v.folder_sizes = source.folder_sizes;
            v.hide_lines = source.hide_lines;
            v.hide_stripes = source.hide_stripes;
        }
        Category::Visibility => {
            d.quick_tools.disable_tags = false;
            d.quick_tools.tag_display = xfm_core::TagDisplay::Dots;
            d.quick_tools.previous_tag_display = xfm_core::TagDisplay::Dots;
            d.sidebar_right = defaults.sidebar_right;
            d.show_capacity = defaults.show_capacity;
            v.hide_collection = source.hide_collection;
            v.compact_station = source.compact_station;
            v.station_thumbnails = source.station_thumbnails;
            v.station_thumb_size = source.station_thumb_size;
            v.ask_collection_format = source.ask_collection_format;
            v.collection_in_tools = source.collection_in_tools;
            v.sidebar_layout = source.sidebar_layout;
            v.compact_drives = source.compact_drives;
            v.drive_one_line = source.drive_one_line;
            v.capacity_total = source.capacity_total;
            v.capacity_percent = source.capacity_percent;
            v.capacity_inside = source.capacity_inside;
            v.network_sidebar_group = source.network_sidebar_group;
            v.hidden_sidebar = source.hidden_sidebar;
        }
        Category::Preview => {
            d.quick_preview = defaults.quick_preview;
            // 设备拖出是文件操作偏好, 旧配置仍沿用原存储位置.
            let export_compat = d.preview.device.export_compat;
            d.preview = defaults.preview;
            d.preview.device.export_compat = export_compat;
            v.document_line_numbers = source.document_line_numbers;
            v.code_line_numbers = source.code_line_numbers;
            v.hex_line_numbers = source.hex_line_numbers;
        }
        Category::Operations => {
            d.direct_folder = defaults.direct_folder;
            d.click_rename = defaults.click_rename;
            d.separate_extension = defaults.separate_extension;
            d.delete_mode = defaults.delete_mode;
            d.allow_nonempty_without_prompt = false;
            d.skip_delete_prompt = [cfg!(windows), false, false];
            d.delete_with_enter = defaults.delete_with_enter;
            d.zip_save_mode = defaults.zip_save_mode;
            d.verify_copy = defaults.verify_copy;
            d.transfer_notifications = defaults.transfer_notifications;
            d.paste_content = defaults.paste_content;
            d.confirm_move = defaults.confirm_move;
            #[cfg(windows)]
            {
                d.confirm_external_same_volume = defaults.confirm_external_same_volume;
                d.preview.device.export_compat = defaults.preview.device.export_compat;
            }
        }
        Category::Integration => {
            #[cfg(windows)]
            let preserved = std::mem::take(&mut v.external.exclusions);
            d.close_to_tray = defaults.close_to_tray;
            d.tray_icon = defaults.tray_icon;
            v.external = source.external;
            v.restore_windows = source.restore_windows;
            #[cfg(windows)]
            {
                v.allow_multiple = source.allow_multiple;
                v.external.exclusions = preserved;
            }
        }
        Category::Keys => {
            d.shortcuts.clear();
            #[cfg(windows)]
            if !v.external.summon.is_empty() {
                // 全局呼出属于系统集成,本页还原不能抢占它,即使该键原是某命令的默认组合.
                for spec in crate::commands::shortcuts::catalog() {
                    if spec.default == v.external.summon
                        && !crate::commands::views::is_view(&spec.id)
                    {
                        d.shortcuts.insert(spec.id, String::new());
                    }
                }
            }
            d.view_keys = defaults.view_keys;
        }
        Category::Dashboard => {
            d.dashboard.exclusive = false;
            d.dashboard.reset_layout()
        }
        Category::Backup => d.backup = defaults.backup,
        // 索引需要调用 Workspace 的切换逻辑,不能提前改偏好.
        Category::Search | Category::About => {}
        Category::Toolbar => d.quick_tools.footer = defaults.quick_tools.footer,
        Category::Headers => {
            d.view_zoom_wheel = defaults.view_zoom_wheel;
            d.view_keys = defaults.view_keys;
            d.shortcuts
                .retain(|id, _| !crate::commands::views::is_view(id));
        }
        Category::Menu => {
            v.menu_color_icons = source.menu_color_icons;
            v.hide_menu_icons = source.hide_menu_icons;
        }
    }
}

pub(super) fn restore_page(
    ws: &mut Workspace,
    page: Category,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let defaults = Session::default();
    reset_preferences(&mut ws.desktop, page);
    match page {
        Category::Appearance => {
            ws.windows_title_path = defaults.windows_title_path;
            ws.windows_hide_menu = defaults.windows_hide_menu;
            ws.windows_title_path_left = defaults.windows_title_path_left;
            ws.windows_title_folder_icon = defaults.windows_title_folder_icon;
            ws.windows_file_icons = defaults.windows_file_icons;
            ws.windows_taskbar_folder_name = defaults.windows_taskbar_folder_name;
            ws.windows_taskbar_folder_icon = defaults.windows_taskbar_folder_icon;
            ws.windows_taskbar_app_icon = defaults.windows_taskbar_app_icon;
            ws.macos_settings.file_icons = defaults.macos.file_icons;
            ws.macos_settings.title_path = defaults.macos.title_path;
            ws.macos_settings.title_folder_icon = defaults.macos.title_folder_icon;
            ws.set_appearance(defaults.theme, w, cx);
        }
        Category::Panels => {
            ws.set_tree_default(PaneId::Left, true, false, w, cx);
            ws.set_dual_layout(defaults.dual, w, cx);
            ws.stacked = defaults.stacked;
            ws.file_scrollbar = defaults.file_scrollbar;
            ws.home_directory = defaults.home_directory;
        }
        Category::Visibility => {
            ws.hidden_common_places = defaults.hidden_common_places;
            ws.sidebar_visible = defaults.sidebar_visible;
            ws.refresh_space(cx);
        }
        Category::Toolbar => {
            ws.toolbar_settings.tab_button_order.clear();
            ws.desktop.view.hide_tree_button = false;
            ws.desktop.view.tab_display = false;
            ws.desktop.view.hide_column_button = false;
            let t = &mut ws.toolbar_settings;
            crate::window::toolbar::reset(t);
            t.left_labels = defaults.toolbar.left_labels;
            t.right_labels = defaults.toolbar.right_labels;
            t.large_icons = defaults.toolbar.large_icons;
            t.icon_size = defaults.toolbar.icon_size;
        }
        Category::Search => {
            ws.apply_search_settings(defaults.desktop.search, w, cx);
            ws.set_separate(defaults.toolbar.separate_results, w, cx);
            let mut positions = ws.toolbar_settings.positions();
            positions.results = defaults.toolbar.positions().results;
            ws.toolbar_settings.tool_positions = Some(positions);
        }
        Category::Preview => {
            ws.toolbar_settings.preview_pane.position = defaults.toolbar.preview_pane.position
        }
        Category::Operations => ws.rename_policy = defaults.rename_policy,
        Category::Menu => {
            ws.windows_shell_menu_follows_theme = defaults.windows_shell_menu_follows_theme;
            ws.windows_shell_terminals = defaults.windows_shell_terminals;
            ws.hidden_native_menu_items = defaults.hidden_native_menu_items;
            ws.menu_order.clear();
            #[cfg(windows)]
            ws.menu_secondary.clear();
            ws.menu_hides.clear();
            ws.menu_groups.clear();
            #[cfg(windows)]
            ws.reset_menu_health();
            ws.windows_native_menu = defaults.windows_native_menu;
            ws.macos_settings.native_menu = defaults.macos.native_menu;
            ws.macos_settings.show_terminal = defaults.macos.show_terminal;
        }
        Category::Backup => ws.schedule_backups(w, cx),
        Category::Integration => ws.sync_tray(w, cx),
        Category::Headers | Category::Dashboard | Category::Keys | Category::About => {}
    }
}

impl Settings {
    pub(super) fn ask(&mut self, action: Confirm, cx: &mut Context<Self>) {
        self.keys = Default::default();
        if matches!(action, Confirm::Page(_)) {
            // 从搜索结果定位的分组恢复时,先还原完整页面,明确恢复所覆盖的范围.
            self.nav.only = None;
        }
        self.confirm = Some(action);
        cx.notify();
    }
    pub(super) fn pending_drafts(&self) -> bool {
        #[cfg(windows)]
        {
            self.integration.dirty()
        }
        #[cfg(not(windows))]
        {
            self.mac_program_pending()
        }
    }
    pub(super) fn allow_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.finish_backup(w, cx);
        if self.pending_drafts() {
            self.ask(Confirm::Close, cx);
            false
        } else {
            true
        }
    }

    fn confirmed(&mut self, action: Confirm, w: &mut Window, cx: &mut Context<Self>) {
        if self.confirm != Some(action) {
            return;
        }
        self.confirm = None;
        cx.notify();
        let page = match action {
            Confirm::Import => {
                self.restore_import(w, cx);
                return;
            }
            Confirm::Skip(mode) => {
                self.apply(Change::SkipPrompt(mode, true), w, cx);
                return;
            }
            Confirm::Close => {
                w.remove_window();
                return;
            }
            #[cfg(windows)]
            Confirm::Migrate(existing) => {
                self.migrate(existing, cx);
                return;
            }
            #[cfg(windows)]
            Confirm::Reload => {
                self.sync_integration(false, cx);
                return;
            }
            Confirm::Buttons => {
                if let Some(owner) = self.owner.upgrade() {
                    let mut t = owner.read(cx).toolbar_settings.clone();
                    crate::window::toolbar::reset(&mut t);
                    self.toolbar_selection = None;
                    self.toolbar_visible_scroll.scroll_to_item(0);
                    self.apply(Change::ToolbarLayout(t), w, cx);
                }
                return;
            }
            Confirm::Page(Category::Keys) => {
                self.reset_key_category(w, cx);
                return;
            }
            Confirm::Page(page) => Some(page),
            Confirm::All => None,
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if owner.read(cx).session_writer.is_none() {
            return;
        }
        #[cfg(windows)]
        if matches!(page, None | Some(Category::Integration))
            && !owner.read(cx).desktop.view.external.summon.is_empty()
            && let Err(err) = self.save_summon(String::new(), cx)
        {
            self.navigate(Category::Integration, w, cx);
            self.integration.error = Some(err);
            return;
        }
        if page.is_none_or(|p| p == Category::Toolbar) {
            self.toolbar_selection = None;
            self.toolbar_visible_scroll.scroll_to_item(0);
        }
        if page.is_none_or(|p| p == Category::Panels) {
            self.home_error = false;
        }
        if page.is_none_or(|p| p == Category::Backup) {
            self.backup = backup::Editor::new(Default::default(), w, cx);
        }
        if page.is_none_or(|p| p == Category::Headers) {
            self.header_form = None;
        }
        if page.is_none_or(|p| p == Category::Menu) {
            self.catalog.reset_selection();
        }
        self.apply(page.map_or(Change::Restore, Change::RestorePage), w, cx);
    }

    fn warning(&self, action: Confirm, _main: &Workspace) -> String {
        match action {
            Confirm::All => {
                if cfg!(windows) {
                    tr("恢复全部偏好和目录视图, 重置快捷键, 关闭自动备份, 网络文件改为自动预览常用类型. 保留收藏夹, 标签页, 密码, 排除目录和已应用的 Windows 设置").into()
                } else {
                    tr("恢复全部偏好和目录视图, 重置快捷键并关闭自动备份. 保留收藏夹, 标签页和密码")
                        .into()
                }
            }
            Confirm::Page(page) => {
                let detail = match page {
                    Category::Preview if cfg!(windows) => {
                        tr("网络文件将自动预览常用类型, 不清除已有缓存")
                    }
                    Category::Backup => tr("关闭自动备份并清空计划和目录, 保留已有备份文件"),
                    Category::Integration if cfg!(windows) => tr(
                        "恢复启动与托盘, 外部打开与呼出, 保留启动密码, 排除目录, 系统设置和未应用草稿",
                    ),
                    Category::Dashboard => {
                        tr("仅恢复首页布局和筛选, 保留目录组合, 固定项和记录设置")
                    }
                    Category::Panels => tr("含树形列表, 保留按目录记忆的视图"),
                    Category::Keys => tr("仅恢复当前快捷键分类, 保留其他分类和工作区绑定"),
                    Category::Integration => tr("保留启动密码"),
                    Category::Search => tr("还原范围和位置, 停用网络索引, 保留原索引文件"),
                    _ => tr("其他页面的偏好保持不变"),
                };
                format!("{} · {detail}", page.label())
            }
            Confirm::Buttons => tr("恢复按钮顺序, 隐藏项和搜索框宽度, 保留文字与图标大小").into(),
            #[cfg(windows)]
            Confirm::Migrate(existing) => {
                let target = _main
                    .profile
                    .target
                    .as_deref()
                    .unwrap_or_else(|| std::path::Path::new(""));
                let backup = if existing {
                    tr("两份配置都备份到 %LOCALAPPDATA%\\XFM\\migration-backups")
                } else {
                    tr("原配置备份到 %LOCALAPPDATA%\\XFM\\migration-backups")
                };
                format!(
                    "{} {}\n{backup}, {}",
                    tr("迁移到"),
                    target.display(),
                    tr("默认索引和缩略图按需重建")
                )
            }
            #[cfg(windows)]
            Confirm::Reload => tr("重新读取会放弃未应用的系统设置").into(),
            Confirm::Import => {
                let mut warning =
                    tr("还原前将自动备份当前配置, 选中项目会被替换, 下次启动生效").to_owned();
                if let Some(on) = self.backup.import.as_ref().and_then(|v| {
                    v.recording_change(_main.desktop.view.remember_files, self.backup.mask)
                }) {
                    warning.push('\n');
                    warning.push_str(if on {
                        tr("还原历史后将开启最近文件记录")
                    } else {
                        tr("还原历史后将关闭最近文件记录")
                    });
                }
                warning
            }
            Confirm::Skip(mode) => xfm_core::i18n::render(
                "关闭{}确认后, 本地文件将直接删除, 无法从回收站恢复",
                &[mode.label().to_string()],
            ),
            Confirm::Close => tr("关闭会放弃未应用的系统设置").into(),
        }
    }

    pub(super) fn delete_prompts(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        use xfm_core::DeleteMode;

        let pending = self.confirm.filter(|c| matches!(c, Confirm::Skip(_)));
        // 确认前保留开关的实际状态. 窄窗口中两个操作按钮作为整体换行
        let controls = div()
            .flex_none()
            .min_w_0()
            .max_w_full()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_4()
            .children(DeleteMode::ALL.map(|mode| {
                let action = Confirm::Skip(mode);
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(pending == Some(action), |d| d.text_color(p.error))
                    .child(
                        Switch::new(("delete-before", mode as usize))
                            .small()
                            .checked(!main.desktop.skip_delete_prompt[mode as usize])
                            .on_click(cx.listener(move |this, on: &bool, w, cx| {
                                if !*on && mode != DeleteMode::Recycle {
                                    if this.confirm == Some(action) {
                                        this.confirm = None;
                                        cx.notify();
                                    } else {
                                        this.ask(action, cx);
                                    }
                                } else {
                                    this.confirm = None;
                                    this.apply(Change::SkipPrompt(mode, !*on), w, cx);
                                }
                            })),
                    )
                    .child(mode.label())
            }))
            .when_some(pending, |d, action| {
                d.child(self.confirmation_buttons(action, false, cx))
            });
        let Some(action) = pending else {
            return setting_row_content(tr("删除前确认"), "", p, controls);
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::INSET)
            .p(theme::INSET)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::INSET)
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("删除前确认")),
                    )
                    .child(self.confirmation_warning(action, main, p)),
            )
            .child(controls)
    }

    fn confirmation_warning(&self, action: Confirm, main: &Workspace, p: Palette) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .text_size(theme::SMALL_TEXT)
            .text_color(p.error)
            .child(self.warning(action, main))
    }

    fn confirmation_buttons(&self, action: Confirm, disabled: bool, cx: &Context<Self>) -> Div {
        let label = match action {
            Confirm::All => tr("恢复全部设置"),
            Confirm::Page(Category::Keys) => tr("恢复当前分类"),
            Confirm::Page(_) => tr("仅恢复本页"),
            Confirm::Buttons => tr("恢复工具栏布局"),
            Confirm::Import => tr("确认还原"),
            Confirm::Skip(_) => tr("确认关闭"),
            Confirm::Close => tr("放弃并关闭"),
            #[cfg(windows)]
            Confirm::Migrate(_) => tr("迁移并重启"),
            #[cfg(windows)]
            Confirm::Reload => tr("放弃并重新读取"),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::INSET)
            .child(
                Button::new("cancel-settings-action")
                    .small()
                    .outline()
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("confirm-settings-action")
                    .small()
                    .primary()
                    .label(label)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, w, cx| this.confirmed(action, w, cx))),
            )
    }

    pub(super) fn footer(&self, searching: bool, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let writable = main.session_writer.is_some();
        let safe = !self.choosing_home
            && !self.backup.choosing
            && !main.backup.busy
            && !main.session_writer.as_ref().is_some_and(|s| s.restoring());
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::INSET)
            .border_t_1()
            .border_color(p.border)
            .bg(p.chrome)
            .px(theme::SETTINGS_PADDING)
            .py(theme::INSET);
        if let Some(action) = self.confirm.filter(|c| !matches!(c, Confirm::Skip(_))) {
            let reset = matches!(action, Confirm::All | Confirm::Page(_) | Confirm::Buttons);
            return row
                .child(self.confirmation_warning(action, main, p))
                .child(self.confirmation_buttons(action, reset && (!safe || !writable), cx));
        }
        let message = if !writable {
            tr("当前窗口不保存设置")
        } else if self.pending_drafts() {
            tr("有未保存的更改")
        } else {
            ""
        };
        if searching && message.is_empty() {
            return div();
        }
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_color(p.muted)
                .text_size(theme::SMALL_TEXT)
                .child(message),
        )
        .when(!searching && writable, |d| {
            d.when(self.category != Category::About, |d| {
                d.child(
                    Button::new("restore-page")
                        .small()
                        .outline()
                        .label(if self.category == Category::Keys {
                            tr("恢复当前分类...")
                        } else {
                            tr("仅恢复本页...")
                        })
                        .disabled(!safe)
                        .on_click(
                            cx.listener(|this, _, _, cx| {
                                this.ask(Confirm::Page(this.category), cx)
                            }),
                        ),
                )
            })
            .child(
                Button::new("restore-settings")
                    .small()
                    .ghost()
                    .label(tr("恢复全部设置..."))
                    .disabled(!safe)
                    .on_click(cx.listener(|this, _, _, cx| this.ask(Confirm::All, cx))),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_icons_follow_appearance_until_overridden_and_reset_independently() {
        let mut prefs = DesktopPreferences::default();
        for global in [false, true] {
            prefs.view.color_icons = global;
            assert_eq!(prefs.view.menu_uses_color(), global);
            prefs.view.menu_color_icons = Some(!global);
            prefs.view.hide_menu_icons = true;
            assert_eq!(prefs.view.menu_uses_color(), !global);
            reset_preferences(&mut prefs, Category::Appearance);
            assert_eq!(prefs.view.menu_color_icons, Some(!global));
            assert!(prefs.view.hide_menu_icons);
            prefs.view.color_icons = global;
            reset_preferences(&mut prefs, Category::Menu);
            assert_eq!(prefs.view.menu_color_icons, None);
            assert!(!prefs.view.hide_menu_icons);
            assert_eq!(prefs.view.color_icons, global);
        }
    }

    #[test]
    fn page_resets_preserve_legacy_menu_and_folder_settings() {
        let mut prefs = DesktopPreferences::default();
        prefs.header_menu.toggle(xfm_core::SortKey::Duration);
        reset_preferences(&mut prefs, Category::Toolbar);
        assert!(
            !prefs
                .header_menu
                .shown()
                .contains(&xfm_core::SortKey::Duration)
        );
        reset_preferences(&mut prefs, Category::Menu);
        assert!(
            !prefs
                .header_menu
                .shown()
                .contains(&xfm_core::SortKey::Duration)
        );
        reset_preferences(&mut prefs, Category::Headers);
        assert!(
            !prefs
                .header_menu
                .shown()
                .contains(&xfm_core::SortKey::Duration)
        );
    }

    #[test]
    fn zoom_reset_follows_the_view_page() {
        let mut prefs = DesktopPreferences::default();
        let initial = prefs.view_zoom_wheel;
        prefs.view_zoom_wheel = !initial;
        reset_preferences(&mut prefs, Category::Panels);
        assert_ne!(prefs.view_zoom_wheel, initial);
        reset_preferences(&mut prefs, Category::Headers);
        assert_eq!(prefs.view_zoom_wheel, initial);
    }

    #[test]
    fn page_restore_does_not_reset_shared_unrelated_fields() {
        let mut prefs = DesktopPreferences {
            quick_preview: false,
            ..Default::default()
        };
        prefs.view.full_row_selection = true;
        prefs.view.double_click_up = true;
        prefs.backup.enabled = true;
        prefs.shortcuts.insert("QuickPreview".into(), "f8".into());
        prefs.shortcuts.insert("ViewDetails".into(), "f9".into());
        reset_preferences(&mut prefs, Category::Preview);
        assert!(prefs.quick_preview && prefs.backup.enabled && prefs.view.full_row_selection);
        assert_eq!(prefs.preview, Session::default().desktop.preview);
        assert_eq!(prefs.shortcuts["QuickPreview"], "f8");
        reset_preferences(&mut prefs, Category::Panels);
        assert!(!prefs.view.full_row_selection && prefs.backup.enabled);
        assert!(!prefs.view.double_click_up);
        assert_eq!(prefs.shortcuts["ViewDetails"], "f9");
        reset_preferences(&mut prefs, Category::Headers);
        assert!(!prefs.shortcuts.contains_key("ViewDetails"));
        assert_eq!(prefs.shortcuts["QuickPreview"], "f8");
        reset_preferences(&mut prefs, Category::Backup);
        assert!(!prefs.backup.enabled);
        assert_eq!(prefs.shortcuts["QuickPreview"], "f8");
    }
    #[cfg(windows)]
    #[test]
    fn shortcut_page_reset_never_overrides_summon() {
        let mut d = DesktopPreferences::default();
        d.view.external.summon = "ctrl-f".into();
        reset_preferences(&mut d, Category::Keys);
        let commands = crate::commands::shortcuts::catalog();
        assert!(commands.iter().any(|s| s.default == "ctrl-f"));
        assert!(commands.iter().all(|s| s.value(&d.shortcuts) != "ctrl-f"));
        assert_eq!(d.view.external.summon, "ctrl-f");
    }
    #[cfg(windows)]
    #[test]
    fn settings_reset_respects_startup_and_transfer_categories() {
        let mut d = Session::default().desktop;
        let old = d.clone();
        d.tray_icon = !old.tray_icon;
        d.close_to_tray = !old.close_to_tray;
        d.view.allow_multiple = !old.view.allow_multiple;
        d.preview.auto_exif = true;
        d.preview.device.export_compat = true;
        d.zip_save_mode = xfm_core::ZipSaveMode::Full;
        d.verify_copy = true;
        d.transfer_notifications = false;
        reset_preferences(&mut d, Category::Appearance);
        assert_ne!(d.tray_icon, old.tray_icon);
        assert_ne!(d.close_to_tray, old.close_to_tray);
        assert_ne!(d.view.allow_multiple, old.view.allow_multiple);
        reset_preferences(&mut d, Category::Integration);
        assert_eq!(d.tray_icon, old.tray_icon);
        assert_eq!(d.close_to_tray, old.close_to_tray);
        assert_eq!(d.view.allow_multiple, old.view.allow_multiple);
        assert!(d.preview.auto_exif);
        reset_preferences(&mut d, Category::Preview);
        assert!(!d.preview.auto_exif && d.preview.device.export_compat);
        assert_eq!(d.zip_save_mode, xfm_core::ZipSaveMode::Full);
        assert!(d.verify_copy && !d.transfer_notifications);
        d.preview.auto_exif = true;
        reset_preferences(&mut d, Category::Operations);
        assert!(d.preview.auto_exif && !d.preview.device.export_compat);
        assert_eq!(d.zip_save_mode, xfm_core::ZipSaveMode::Quick);
        assert!(!d.verify_copy && d.transfer_notifications);
    }

    #[cfg(windows)]
    #[test]
    fn integration_reset_keeps_exclusions() {
        let mut d = DesktopPreferences::default();
        d.view
            .external
            .exclusions
            .push(xfm_core::ExcludedDirectory(PathBuf::from(r"C:\sample")));
        d.view.external.new_window = true;
        reset_preferences(&mut d, Category::Integration);
        assert!(!d.view.external.new_window);
        assert_eq!(d.view.external.exclusions.len(), 1);
    }
}
