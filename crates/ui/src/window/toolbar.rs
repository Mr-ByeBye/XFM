use super::*;
use gpui_component::menu::{ContextMenuExt, PopupMenu};

mod editor;
mod layout;
mod order;
mod placement;
pub(super) use layout::button_size;
pub(crate) use order::{
    ROW_BREAK, auto_rows, can_add_gap, can_add_separator, fix_rows, insert_gap, insert_separator,
    is_fixed, is_gap, is_separator, ordered, remove_gap, reposition, reset,
};
use placement::{Drag, Edit, Target};

// 查询已安装键表, 包含用户改绑,取消分配及冲突处理后的实际结果
fn command_tip(label: &str, key: Option<&str>) -> String {
    match key.filter(|s| !s.is_empty()) {
        Some(key) => format!("{label} ({})", shortcuts::display(key)),
        None => label.to_owned(),
    }
}

fn action_tip(label: &str, action: &dyn gpui::Action, cx: &gpui::App) -> String {
    let key = cx
        .key_bindings()
        .borrow()
        .bindings_for_action(action)
        .next_back()
        .and_then(|binding| binding.keystrokes().first())
        .map(|stroke| stroke.unparse());
    command_tip(label, key.as_deref())
}

fn appearance_item(choice: Appearance) -> (&'static str, &'static str) {
    match choice {
        Appearance::System => ("theme", xfm_core::tr("自动")),
        Appearance::Light => ("sun", choice.label()),
        Appearance::Dark => ("moon", choice.label()),
    }
}

impl Workspace {
    fn appearance_indicator(&self) -> (&'static str, &'static str) {
        match self.desktop.view.theme_schedule.mode {
            xfm_core::ThemeCycle::Manual => appearance_item(self.appearance),
            xfm_core::ThemeCycle::Clock => ("history", xfm_core::tr("定时")),
            xfm_core::ThemeCycle::Solar => ("sun", xfm_core::tr("日出日落")),
        }
    }
}

fn choice_item(
    symbol: &'static str,
    label: &'static str,
    hint: Option<(String, bool)>,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(theme::GAP)
            .whitespace_nowrap()
            .child(crate::icons::icon(symbol).size(px(15.)))
            .child(label)
            .when_some(hint.clone(), |row, (hint, checked)| {
                // 未勾选的行也留出菜单右侧对勾及其间距, 让组合键右对齐.
                row.when(!checked, |d| d.pr(gpui::rems(1.75)))
                    .child(div().flex_1().min_w(theme::GAP))
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(
                                theme::Palette::new(gpui_component::Theme::global(cx).is_dark())
                                    .muted,
                            )
                            .child(hint),
                    )
            })
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Item {
    pub id: &'static str,
    pub symbol: &'static str,
    pub label: &'static str,
}

const fn item(id: &'static str, symbol: &'static str, label: &'static str) -> Item {
    Item { id, symbol, label }
}
const ITEMS: &[Item] = &[
    item("back", "back", "后退"),
    item("forward", "forward", "前进"),
    item("up", "up", "上级"),
    item("refresh", "refresh", "刷新"),
    item("sep1", "", "分隔线 1"),
    item("create-folder", "folder-new", "新建文件夹"),
    item("create-file", "file", "新建文件"),
    item("copy", "copy", "复制"),
    item("paste", "paste", "粘贴"),
    item("rename", "rename", "重命名"),
    item("batch-rename", "batch-rename", "批量重命名"),
    item("copy-other", "forward", "跨栏复制"),
    item("move", "move", "移动"),
    item("delete", "trash", "删除"),
    #[cfg(windows)]
    item("terminal", "terminal", "终端 (Ctrl+Alt+T)"),
    #[cfg(target_os = "macos")]
    item("terminal", "terminal", "终端 (Cmd+Option+T)"),
    item("gap", "", "弹性间隔"),
    item("search-box", "search", "搜索栏"),
    item("hidden", "hidden", "隐藏项"),
    item("sidebar", "sidebar", "侧边栏"),
    item("preview-pane", "preview-pane", "预览窗格"),
    item("sep2", "", "分隔线 2"),
    item("single", "single", "单栏"),
    item("dual", "dual", "左右"),
    item("stacked", "stacked", "上下"),
    item("link-browse", "link-browse", "同步浏览"),
    item("compare-panes", "compare-panes", "双栏比较"),
    item("workspace-new", "workspace-new", "新建工作区"),
    item("sep3", "", "分隔线 3"),
    item("columns", "columns", "分栏浏览"),
    item("tree", "tree", "树形列表"),
    item("display", "view-details", "显示"),
    #[cfg(target_os = "macos")]
    item("mac-window-pin", "pushpin", "窗口置顶"),
    item("command-palette", "keyboard", "命令面板"),
    item("file-tags", "tag", "文件标签"),
    item("appearance", "theme", "颜色模式"),
    item("settings", "settings", "设置"),
];

impl Item {
    fn localized(mut self) -> Self {
        self.label = xfm_core::tr(self.label);
        self
    }
    pub fn hidden(self, opts: &ToolbarSettings) -> bool {
        if ToolbarSettings::opt_in(self.id) {
            return !opts.pinned_tools.contains(self.id);
        }
        if self.id == "tree" {
            return !opts.show_tree;
        }
        if self.id == "columns" {
            return !opts.show_columns;
        }
        self.id != ROW_BREAK && !is_gap(self.id) && opts.hidden.contains(self.id)
    }
    pub fn glyph(self, p: Palette) -> gpui::AnyElement {
        match self.id {
            id if is_gap(id) => div().text_color(p.muted).child("< >").into_any_element(),
            _ if self.symbol.is_empty() => separator(p).bg(p.muted).into_any_element(),
            _ => icon(self.symbol).into_any_element(),
        }
    }
}

impl Workspace {
    pub(super) fn toolbar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (gpui::AnyElement, Pixels) {
        let p = self.palette;
        let view = cx.weak_entity();
        let pane = self.pane(self.search_target());
        let mut style = window.text_style();
        style.font_family = theme::FONT.into();
        let rem = window.rem_size();
        let layout = layout::Layout::new(
            &self.toolbar_settings,
            self.dual,
            self.editing_toolbar,
            pane.reveal_search || pane.tab().search.active(),
            f32::from(window.viewport_size().width),
            |item| {
                let label = if item.id == "appearance" {
                    self.appearance_indicator().1
                } else {
                    item.label
                };
                // 与 small + compact 按钮一致: text_sm, 两侧内边距和图文间隙共 1rem, 边框各 1px
                let line = window.text_system().shape_line(
                    label.into(),
                    rem * 0.875,
                    &[style.to_run(label.len())],
                    None,
                );
                f32::from(line.width + rem + px(2.)).ceil()
            },
        );
        let rows = layout.rows();
        let edit = self
            .editing_toolbar
            .then(|| Edit::new(&self.toolbar_settings, layout.auto_wrap));
        let show_empty = self.editing_toolbar && is_fixed(&self.toolbar_settings);
        let height = if !show_empty && rows.iter().any(|row| row.is_empty()) {
            theme::TOOLBAR
        } else {
            theme::TOOLBAR + px(button_size(self.toolbar_settings.icon_size()).1 + 2.)
        };
        let mut tools = div().flex().flex_col().flex_1().min_w_0().h_full();
        for (index, slots) in rows.into_iter().enumerate() {
            if slots.is_empty() && !show_empty {
                continue;
            }
            let scroll = &self.toolbar_scroll[index];
            let mut row = div()
                .id(("primary-toolbar", index))
                .flex()
                .size_full()
                .items_center()
                .when(!self.editing_toolbar, |row| row.gap(px(layout.gap)))
                .track_scroll(scroll)
                .overflow_x_scroll();
            let mut after_gap = false;
            for (position, slot) in slots.iter().enumerate() {
                let it = slot.item;
                if it.id == "file-tags"
                    && self.desktop.quick_tools.disable_tags
                    && !self.editing_toolbar
                {
                    continue;
                }
                if let Some(edit) = edit {
                    if position > 0 {
                        row = row.child(edit.between(it.id, layout.gap, self.palette, cx));
                    }
                    row = row.child(self.edit_item(slot, edit, after_gap, cx));
                    after_gap |= is_gap(it.id);
                } else if it.id == "search-box" {
                    row = row.child(self.search_box(cx));
                } else if is_gap(it.id) {
                    row = row.child(div().flex_1().min_w(theme::INSET));
                } else if it.symbol.is_empty() {
                    row = row.child(separator(p).flex_shrink_0());
                } else {
                    row = row.child(self.toolbar_button(it, slot.label, cx));
                }
            }
            if let Some(edit) = edit {
                row = edit.fill(row, index, slots.is_empty(), after_gap, p, cx);
            }
            let content =
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .w_full()
                    .h_full()
                    .child(row)
                    .child(
                        div().absolute().left_0().right_0().bottom_0().child(
                            Scrollbar::horizontal(scroll).scrollbar_show(ScrollbarShow::Hover),
                        ),
                    );
            let mut line = div().flex().flex_1().min_h_0().w_full();
            if let Some(edit) = edit {
                line = line
                    .child(edit.edge(index, false, p, cx))
                    .child(content)
                    .child(edit.edge(index, true, p, cx));
            } else {
                line = line.px(theme::INSET).child(content);
            }
            tools = tools.child(line);
        }
        let bar = div()
            .flex()
            .items_center()
            .h(height)
            .flex_shrink_0()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .child(tools);
        if let Some(edit) = edit {
            let height = height + editor::CONTROLS;
            return (
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .h(height)
                    .flex_shrink_0()
                    .child(bar)
                    .child(self.toolbar_controls(edit, cx))
                    .into_any_element(),
                height,
            );
        }
        (
            bar.context_menu(move |menu, _, _| {
                let view = view.clone();
                menu.item(PopupMenuItem::new(xfm_core::tr("编辑工具栏")).on_click(
                    move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.editing_toolbar = true;
                            cx.notify()
                        });
                    },
                ))
            })
            .into_any_element(),
            height,
        )
    }

    fn search_width(&self) -> u16 {
        self.toolbar_settings
            .search_width
            .clamp(theme::SEARCH_MIN, theme::SEARCH_MAX)
    }
    fn search_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::search::Scope;
        use gpui_component::input::Input;
        let icon_size = self.toolbar_settings.icon_size();
        let search_height = (button_size(icon_size).1 - 4.).max(24.);
        let id = self.search_target();
        let separate = self.toolbar_settings.separate_results;
        let pane = self.pane(id);
        let case = pane.tab().search.case_sensitive;
        let exact = pane.tab().search.exact;
        let scope = pane.tab().search.scope;
        let regex = pane.tab().search.regex;
        let weak = cx.weak_entity();
        let remote = pane.remote_search;
        let restricted = pane.restricted_search;
        let menu = ToolbarMenuTrigger(
            tool("search-scope", "down", None).xsmall(),
            scope.label(restricted, remote),
        )
        .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |menu, _, _| {
            let menu = [Scope::List, Scope::Tree].into_iter().fold(
                menu.check_side(Side::Right).min_w(px(238.)),
                |menu, s| {
                    let weak = weak.clone();
                    let item = PopupMenuItem::new(s.label(restricted, remote));
                    let item = match s {
                        Scope::Tree => item.action(Box::new(FocusSearch)),
                        Scope::List | Scope::Local => item,
                    };
                    menu.item(item.checked(scope == s).on_click(move |_, window, cx| {
                        let _ =
                            weak.update(cx, |this, cx| this.search_mode(id, s, regex, window, cx));
                    }))
                },
            );
            let mut menu = menu.separator();
            for (label, checked, kind) in [
                (xfm_core::tr("区分大小写"), case, 0),
                (xfm_core::tr("匹配完整名称"), exact, 1),
                (xfm_core::tr("独立显示搜索结果"), separate, 2),
            ] {
                if kind == 2 {
                    menu = menu.separator();
                }
                let view = weak.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if kind == 2 {
                                this.set_separate(!separate, window, cx);
                                return;
                            }
                            let s = &mut this.panes[id.index()].tab_mut().search;
                            if kind == 0 {
                                s.case_sensitive = !case
                            } else {
                                s.exact = !exact
                            }
                            this.start_search(id, window, cx);
                            cx.notify()
                        });
                    },
                ));
            }
            let view = weak.clone();
            menu.separator()
                .item(
                    PopupMenuItem::new(xfm_core::tr("搜索语法示例")).on_click(|_, w, cx| {
                        use gpui_component::WindowExt;
                        let drag = crate::operations::dialog_drag::DialogDrag::named(
                            "search-examples",
                            true,
                            cx,
                        );
                        w.open_dialog(cx, move |d, win, cx| {
                            let theme = gpui_component::Theme::global(cx);
                            let p = crate::theme::Palette::new(theme.is_dark());
                            let examples = [
                                "report",
                                "*.jpg",
                                "IMG_????.png",
                                "content:\"XFM\"",
                                r"^report[0-9]+\.pdf$",
                            ];
                            drag.standard(d, win, xfm_core::tr("搜索语法示例"), 445., 258.)
                                .child(
                                    div()
                                        .border_1()
                                        .border_color(p.border)
                                        .rounded_sm()
                                        .children(examples.into_iter().enumerate().map(
                                            |(i, s)| {
                                                div()
                                                    .px_2()
                                                    .py_1()
                                                    .font_family(theme.mono_font_family.clone())
                                                    .when(i % 2 == 0, |row| row.bg(p.alternate))
                                                    .child(s)
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .text_color(p.muted)
                                        .pt_2()
                                        .child(xfm_core::tr("内容搜索请先选择本地目录")),
                                )
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(xfm_core::tr("搜索结果位置")).on_click(move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| this.open_search_settings(w, cx));
                    }),
                )
        });
        let suffix = div()
            .flex()
            .items_center()
            .child(
                Button::new("search-regex")
                    .ghost()
                    .xsmall()
                    .compact()
                    .label(".*")
                    .selected(regex)
                    .tooltip(xfm_core::tr("正则表达式"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.search_mode(id, scope, !regex, window, cx)
                    })),
            )
            .child(
                div()
                    .h(px(search_height - 10.))
                    .w(px(1.))
                    .bg(self.palette.border),
            )
            .child(menu);
        let search_box = div().id(("toolbar-search", id.index()));
        search_box
            .key_context(commands::FILTER)
            .w(px(self.search_width() as f32))
            .min_w(px(theme::SEARCH_MIN as f32))
            .child(
                Input::new(&pane.filter)
                    .disabled(pane.tab().computer())
                    .small()
                    // 单行输入框的 h 仅对多行模式生效, 这里保留紧凑字号
                    .min_h(px(search_height))
                    .w_full()
                    .min_w_0()
                    .cleanable(true)
                    .prefix(
                        div()
                            .id("advanced-search")
                            .flex()
                            .items_center()
                            .px(px(2.))
                            .cursor_pointer()
                            .rounded(theme::RADIUS)
                            .hover({
                                let p = self.palette;
                                move |d| d.bg(p.selected)
                            })
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(xfm_core::tr("高级搜索"))
                                    .build(w, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                w.prevent_default();
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.advanced_search(w, cx)
                            }))
                            .child(
                                icon("search")
                                    .size(px(15. + (search_height - 24.) * 0.5))
                                    .text_color(self.palette.accent),
                            ),
                    )
                    .when(
                        pane.tab().analysis.is_none() && !xfm_core::is_bin(pane.tab().path()),
                        |input| input.suffix(suffix),
                    ),
            )
    }

    pub(crate) fn display_menu(
        &self,
        pane: PaneId,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        use crate::display::Display;
        let active = self.pane(pane).tab();
        let mode = active.display.preset();
        let columns = active.columns_active();
        let enabled = active.can_columns();
        let photos = self.photos_available(pane);
        let saved =
            !active.search.active() && self.desktop.view.directory_view(active.path()).is_some();
        let reset = if active.computer() {
            xfm_core::tr("恢复此电脑默认视图")
        } else {
            xfm_core::tr("恢复此目录默认视图")
        };
        let weak = cx.weak_entity();
        move |menu, _, cx| {
            let choices = Display::MODES
                .into_iter()
                .chain(photos.then_some(Display::Photos))
                .map(|choice| {
                    let hint = crate::commands::views::hint(choice, cx)
                        .map(|key| (key, choice == mode && !columns));
                    (choice, hint)
                })
                .collect::<Vec<_>>();
            let column_hint =
                crate::commands::views::command_hint("ColumnBrowser", cx).map(|key| (key, columns));
            let min = if column_hint.is_some() || choices.iter().any(|(_, hint)| hint.is_some()) {
                240.
            } else {
                154.
            };
            let menu = choices.into_iter().fold(
                menu.min_w(px(min)).check_side(Side::Right),
                |menu, (choice, hint)| {
                    let weak = weak.clone();
                    let (symbol, label) = choice.item();
                    menu.item(
                        choice_item(symbol, label, hint)
                            .checked(choice == mode && !columns)
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_display(pane, choice, window, cx)
                                });
                            }),
                    )
                },
            );

            let owner = weak.clone();
            let menu = menu.item(
                choice_item("columns", xfm_core::tr("分栏浏览"), column_hint)
                    .checked(columns)
                    .disabled(!enabled)
                    .on_click(move |_, w, cx| {
                        let _ = owner.update(cx, |this, cx| this.toggle_columns(pane, w, cx));
                    }),
            );
            let menu = crate::folder_views::shortcuts(menu, weak.clone(), pane);
            if !saved {
                return menu;
            }
            let target = weak.clone();
            menu.separator()
                .item(
                    gpui_component::menu::PopupMenuItem::new(reset).on_click(move |_, w, cx| {
                        let _ =
                            target.update(cx, |this, cx| this.reset_directory_view(pane, w, cx));
                    }),
                )
        }
    }

    fn copy_other_direction(&self) -> (&'static str, &'static str) {
        match (self.file_target(), self.dual && self.stacked) {
            (PaneId::Results, _) => ("forward", xfm_core::tr("复制到活动面板")),
            (PaneId::Left, false) => ("forward", xfm_core::tr("从左面板复制到右面板")),
            (PaneId::Right, false) => ("back", xfm_core::tr("从右面板复制到左面板")),
            (PaneId::Left, true) => ("down", xfm_core::tr("从上面板复制到下面板")),
            (PaneId::Right, true) => ("up", xfm_core::tr("从下面板复制到上面板")),
        }
    }

    fn compare_tool(&self, it: Item, label: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        use xfm_core::tr;
        let ready = self.pair_ready();
        let active = self.current_compare();
        let complete = active && !self.comparing();
        let disabled = !active && !ready;
        let tip = if disabled {
            tr("请先在双栏打开普通目录").to_owned()
        } else {
            let label = if active {
                tr("取消比较并清除标记")
            } else {
                tr("快速比较双栏")
            };
            action_tip(label, &ToggleCompare, cx)
        };
        let main = self
            .toolbar_tool(it.id, it.symbol, None, Some(it.label), label)
            .tooltip(tip)
            .selected(active)
            .disabled(disabled)
            .when(disabled && self.desktop.view.color_icons, |b| {
                b.opacity(0.38)
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_compare(cx)));
        let height = button_size(self.toolbar_settings.icon_size()).1;
        let more = ToolbarMenuTrigger(
            Button::new("compare-options")
                .ghost()
                .small()
                .compact()
                .flex_shrink_0()
                .px_0()
                .w(px(layout::ARROW_WIDTH))
                .h(px(height))
                .child(icon("down").monochrome(true).size(px(13.))),
            tr("双栏比较选项"),
        )
        .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |menu, _, _| {
            // 已经有结果时仍允许从下拉菜单明确重跑快速比较.
            let quick: Box<dyn gpui::Action> = if active {
                Box::new(CompareQuick)
            } else {
                Box::new(ToggleCompare)
            };
            menu.min_w(px(288.))
                .menu_with_enable(tr("快速比较双栏"), quick, ready)
                .menu_with_enable(tr("递归比较双栏"), Box::new(CompareDeep), ready)
                .menu_with_enable(tr("递归比较内容 (SHA-256)"), Box::new(CompareHash), ready)
                .separator()
                .menu_with_enable(
                    tr("选中两栏差异项"),
                    Box::new(SelectDiff),
                    ready && complete,
                )
                .menu_with_enable(tr("取消比较并清除标记"), Box::new(ClearDiff), active)
        });
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .child(main)
            .child(more)
            .into_any_element()
    }

    fn toolbar_button(
        &self,
        it: Item,
        label_visible: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let active = self.pane(self.active).tab();
        let id = it.id;
        if id == "compare-panes" {
            return self.compare_tool(it, label_visible, cx);
        }
        if id == "appearance" {
            let view = cx.weak_entity();
            let appearance = self.appearance;
            let manual = self.desktop.view.theme_schedule.mode == xfm_core::ThemeCycle::Manual;
            let (appearance_icon, appearance_label) = self.appearance_indicator();
            let mode_menu = ToolbarMenuTrigger(
                self.toolbar_tool(
                    "appearance",
                    appearance_icon,
                    None,
                    Some(appearance_label),
                    label_visible,
                ),
                xfm_core::tr("切换颜色模式"),
            )
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |menu, _, _| {
                [Appearance::System, Appearance::Light, Appearance::Dark]
                    .into_iter()
                    .fold(
                        menu.min_w(px(92.)).check_side(Side::Right),
                        |menu, choice| {
                            let view = view.clone();
                            let (symbol, label) = appearance_item(choice);
                            menu.item(
                                choice_item(symbol, label, None)
                                    .checked(manual && appearance == choice)
                                    .on_click(move |_, window, cx| {
                                        view.update(cx, |this, cx| {
                                            this.set_appearance(choice, window, cx)
                                        })
                                        .ok();
                                    }),
                            )
                        },
                    )
            });
            return mode_menu.into_any_element();
        }
        if id == "display" {
            if active.analysis.is_some() || xfm_core::is_bin(active.path()) {
                return self
                    .toolbar_tool(
                        "display",
                        it.symbol,
                        None,
                        Some(xfm_core::tr("显示")),
                        label_visible,
                    )
                    .disabled(true)
                    .opacity(0.45)
                    .into_any_element();
            }
            let menu = ToolbarMenuTrigger(
                self.toolbar_tool(
                    "display",
                    if active.columns_active() && !self.toolbar_settings.show_columns {
                        "columns"
                    } else {
                        active.display.item().0
                    },
                    None,
                    Some(xfm_core::tr("显示")),
                    label_visible,
                ),
                if self.desktop.view_zoom_wheel {
                    xfm_core::tr("切换显示方式 (Ctrl + 滚轮缩放图标)")
                } else {
                    xfm_core::tr("切换显示方式")
                },
            )
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, self.display_menu(self.active, cx));
            return menu.into_any_element();
        }
        #[cfg(target_os = "macos")]
        if id == "mac-window-pin" {
            return self
                .toolbar_tool(
                    "mac-window-pin",
                    "pushpin",
                    Some(if self.mac_pinned {
                        xfm_core::tr("取消置顶")
                    } else {
                        xfm_core::tr("窗口置顶")
                    }),
                    Some(it.label),
                    label_visible,
                )
                .selected(self.mac_pinned)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_mac_pin(window, cx)))
                .into_any_element();
        }
        let show_hidden = self.pane(self.file_target()).tab().sort.show_hidden;
        let (symbol, tip) = match id {
            "copy-other" => self.copy_other_direction(),
            "sidebar" => (
                if self.sidebar_right() {
                    "sidebar-right"
                } else {
                    "sidebar"
                },
                xfm_core::tr("显示 / 隐藏侧边栏"),
            ),
            "preview-pane" => (it.symbol, xfm_core::tr("显示 / 隐藏预览窗格")),
            "hidden" if show_hidden => (it.symbol, xfm_core::tr("不显示隐藏项")),
            "hidden" => ("hidden-off", xfm_core::tr("显示隐藏项")),
            "up" => (it.symbol, xfm_core::tr("返回上级")),
            "refresh" => (it.symbol, xfm_core::tr("刷新当前目录")),
            "create-file" => (it.symbol, xfm_core::tr("新建空文件")),
            "copy" => (it.symbol, xfm_core::tr(operations::COPY_FILES_LABEL)),
            "paste" => (it.symbol, xfm_core::tr("粘贴到当前目录")),
            "move" => (it.symbol, xfm_core::tr("移动到另一面板")),
            "delete" => (it.symbol, self.desktop.delete_mode.label()),
            "link-browse" => (
                it.symbol,
                xfm_core::tr(if self.linked_browsing() {
                    "关闭同步浏览"
                } else {
                    "开启同步浏览"
                }),
            ),
            "dual" => (it.symbol, xfm_core::tr("左右双栏")),
            "stacked" => (it.symbol, xfm_core::tr("上下双栏")),
            "workspace-new" => (it.symbol, xfm_core::tr("新建工作区, 保存当前布局和标签页")),
            "settings" => (it.symbol, xfm_core::tr("打开 XFM 设置")),
            _ => (it.symbol, it.label),
        };
        let mut b = self.toolbar_tool(id, symbol, tip, Some(it.label), label_visible);
        let action: Option<&dyn gpui::Action> = match id {
            "workspace-new" => Some(&NewWorkspace),
            "link-browse" => Some(&LinkBrowse),
            "move" => Some(&MoveOtherPane),
            "copy-other" => Some(&CopyOtherPane),
            _ => None,
        };
        if let Some(action) = action {
            b = b.tooltip(action_tip(tip, action, cx));
        }
        // Button 的禁用色只影响单色图标, 彩色图片需要同步减淡
        let disabled = |button: Button, value| {
            button
                .disabled(value)
                .when(value && self.desktop.view.color_icons, |b| b.opacity(0.38))
        };
        let command = match id {
            "create-folder" => Some(FileCommand::Create(true)),
            "create-file" => Some(FileCommand::Create(false)),
            "copy" => Some(FileCommand::Copy),
            "paste" => Some(FileCommand::Paste),
            "rename" => Some(FileCommand::Rename),
            "batch-rename" => Some(FileCommand::BatchRename),
            "copy-other" => Some(FileCommand::CopyOther),
            "move" => Some(FileCommand::MoveOther),
            "delete" => Some(FileCommand::Delete(None)),
            _ => None,
        };
        if let Some(cmd) = command {
            return disabled(b, !self.can_file_command(self.file_target(), cmd, None))
                .on_click(cx.listener(move |this, _, win, cx| {
                    this.file_command(this.file_target(), cmd, None, win, cx)
                }))
                .into_any_element();
        }
        match id {
            "tree" => disabled(b, !active.tree_available())
                .selected(active.tree_active())
                .tooltip(xfm_core::tr("树形列表, 单击切换当前标签页"))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_tree(this.active, w, cx))),
            "columns" => disabled(b, !active.can_columns())
                .selected(active.columns_active())
                .tooltip(active.columns_tip(cx))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_columns(this.active, w, cx))),
            "terminal" => disabled(b, active.virtual_location())
                .selected(self.tools.visible && self.tools.terminal().is_some())
                .on_click(cx.listener(|this, _, w, cx| this.open_console(w, cx))),
            "back" | "forward" => disabled(b, !active.can_step(id == "forward"))
                .on_click(cx.listener(move |this, _, win, cx| this.step(id == "forward", win, cx))),
            "up" => disabled(b, !active.can_go_up())
                .on_click(cx.listener(|this, _, win, cx| this.up(win, cx))),
            "refresh" => {
                b.on_click(cx.listener(|this, _, win, cx| {
                    this.refresh_directory(this.file_target(), win, cx)
                }))
            }
            "hidden" => disabled(b, active.virtual_location())
                .selected(show_hidden)
                .on_click(cx.listener(|this, _, win, cx| this.toggle_hidden(win, cx))),
            "preview-pane" => b
                .selected(self.toolbar_settings.preview_pane.visible)
                .on_click(cx.listener(|this, _, win, cx| this.toggle_preview_pane(win, cx))),
            "sidebar" => b
                .selected(self.sidebar_visible)
                .on_click(cx.listener(|this, _, w, cx| this.toggle_sidebar_button(w, cx))),
            "command-palette" => {
                b.on_click(cx.listener(|this, _, w, cx| this.command_palette(w, cx)))
            }
            "file-tags" => b.on_click(cx.listener(|this, _, w, cx| this.edit_selected_tags(w, cx))),
            "link-browse" => disabled(b, !self.linked_browsing() && !self.pair_ready())
                .selected(self.linked_browsing())
                .on_click(cx.listener(|this, _, _, cx| this.link_browse(cx))),
            "single" | "dual" | "stacked" => b
                .selected(if !self.dual_visible() {
                    id == "single"
                } else if self.stacked {
                    id == "stacked"
                } else {
                    id == "dual"
                })
                .on_click(cx.listener(move |this, _, win, cx| {
                    this.set_dual_layout(id != "single", win, cx);
                    if this.dual {
                        this.stacked = id == "stacked"
                    }
                    this.remember(win);
                    cx.notify()
                })),
            "workspace-new" => disabled(b, !self.can_save_workspace())
                .on_click(cx.listener(|this, _, win, cx| this.new_workspace(win, cx))),
            "settings" => b.on_click(cx.listener(|this, _, win, cx| this.open_settings(win, cx))),
            _ => b.disabled(true),
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_tool_is_opt_in_even_for_preexisting_custom_layouts() {
        let mut opts = ToolbarSettings {
            order: vec!["display".into(), "up".into()],
            ..Default::default()
        };
        assert_eq!(
            ordered(&opts)
                .iter()
                .filter(|it| it.id == "columns" && it.hidden(&opts))
                .count(),
            1
        );
        assert!(
            ordered(&opts)
                .iter()
                .any(|it| it.id == "tree" && it.hidden(&opts))
        );
        opts.show_tree = true;
        assert!(
            ordered(&opts)
                .iter()
                .any(|it| it.id == "tree" && !it.hidden(&opts))
        );
        opts.show_columns = true;
        reposition(&mut opts, "columns", "up", true);
        let items = ordered(&opts);
        let up = items.iter().position(|it| it.id == "up").unwrap();
        assert_eq!(items[up + 1].id, "columns");
        assert!(!items[up + 1].hidden(&opts));
        assert!(items.iter().position(|it| it.id == "display").unwrap() < up);
        assert_eq!(items.iter().filter(|it| it.id == "tree").count(), 1);
        reset(&mut opts);
        assert!(!opts.show_columns && !opts.show_tree);
    }
    #[test]
    fn optional_tools_are_independent() {
        let mut opts = ToolbarSettings::default();
        for id in ["sidebar", "command-palette", "file-tags"] {
            let it = ordered(&opts).into_iter().find(|it| it.id == id).unwrap();
            assert!(it.hidden(&opts));
            opts.set_button(id, true);
            assert!(!it.hidden(&opts));
            opts.set_button(id, false);
            assert!(it.hidden(&opts));
        }
    }
    #[test]
    fn independent_toolbar_buttons_follow_both_flags() {
        for mask in 0..4 {
            let bar = ToolbarSettings {
                show_tree: mask & 1 != 0,
                show_columns: mask & 2 != 0,
                ..Default::default()
            };
            for (id, bit) in [("tree", 1), ("columns", 2)] {
                let count = ordered(&bar)
                    .iter()
                    .filter(|it| it.id == id && !it.hidden(&bar))
                    .count();
                assert_eq!(count, usize::from(mask & bit != 0));
            }
        }
    }
    #[test]
    fn transfer_tooltip_uses_only_the_assigned_key() {
        assert_eq!(command_tip("Move", Some("ctrl-f8")), "Move (Ctrl + F8)");
        assert_eq!(command_tip("Move", None), "Move");
        assert_eq!(command_tip("Move", Some("")), "Move");
    }
    #[test]
    fn preview_pane_button_upgrades_once_and_respects_custom_layout() {
        let mut opts = ToolbarSettings {
            order: vec![
                "sidebar".into(),
                "sep2".into(),
                ROW_BREAK.into(),
                "up".into(),
            ],
            ..Default::default()
        };
        let items = ordered(&opts);
        assert_eq!(items[1].id, "preview-pane");
        assert_eq!(items[1].symbol, "preview-pane");
        assert_eq!(items[2].id, "sep2");
        assert_eq!(items[3].id, ROW_BREAK);
        assert!(!items[1].hidden(&opts));
        opts.preview_pane.visible = true;
        opts.hidden.insert("preview-pane".into());
        reposition(&mut opts, "preview-pane", "up", true);
        let items = ordered(&opts);
        assert_eq!(items[4].id, "preview-pane");
        assert!(items[4].hidden(&opts));
        assert_eq!(items.iter().filter(|it| it.id == "preview-pane").count(), 1);
        reset(&mut opts);
        assert_eq!(ordered(&opts), ITEMS);
        assert!(opts.preview_pane.visible);
    }

    #[test]
    fn new_workspace_follows_layout_until_customized() {
        let mut opts = ToolbarSettings {
            order: vec!["stacked".into(), "sep3".into(), "up".into()],
            ..Default::default()
        };
        let items = ordered(&opts);
        assert_eq!(items[1].id, "link-browse");
        assert_eq!(items[2].id, "compare-panes");
        assert_eq!(items[3].id, "workspace-new");
        assert_eq!(items[4].id, "sep3");
        assert!(!items[3].hidden(&opts));
        opts.hidden.insert("workspace-new".into());
        reposition(&mut opts, "workspace-new", "stacked", false);
        let items = ordered(&opts);
        assert_eq!(items[0].id, "workspace-new");
        assert!(items[0].hidden(&opts));
        assert_eq!(
            items.iter().filter(|it| it.id == "workspace-new").count(),
            1
        );
        reset(&mut opts);
        assert_eq!(ordered(&opts), ITEMS);
    }

    #[test]
    fn existing_toolbar_gets_exactly_one_resizable_search() {
        let mut opts = ToolbarSettings {
            order: vec!["settings".into(), "gap".into(), "up".into()],
            search_width: 448,
            ..Default::default()
        };
        let items = ordered(&opts);
        assert_eq!(items[2].id, "search-box");
        assert_eq!(items.iter().filter(|it| it.id == "search-box").count(), 1);
        reposition(&mut opts, "search-box", "settings", false);
        assert_eq!(ordered(&opts)[0].id, "search-box");
        assert_eq!(opts.search_width, 448);
        reset(&mut opts);
        assert_eq!(opts.search_width, 320);
    }
    #[test]
    fn layout_reorders_across_spacer_and_recovers() {
        let mut opts = ToolbarSettings {
            order: vec!["up".into(), "up".into(), "unknown".into()],
            ..Default::default()
        };
        assert_eq!(ordered(&opts).len(), ITEMS.len());
        opts.hidden.insert("copy".into());
        reposition(&mut opts, "settings", "up", false);
        assert_eq!(ordered(&opts)[0].id, "settings");
        reposition(&mut opts, "up", "appearance", true);
        assert_eq!(ordered(&opts).last().unwrap().id, "up");
        assert!(
            ordered(&opts)
                .iter()
                .find(|i| i.id == "copy")
                .unwrap()
                .hidden(&opts)
        );
        reset(&mut opts);
        assert_eq!(ordered(&opts), ITEMS);
        assert!(opts.hidden.is_empty());
    }
}
