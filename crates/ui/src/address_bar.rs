use std::path::Path;

mod completion;
mod navigation;
mod picker;
pub(crate) use completion::Completion;
pub(crate) use picker::Picker;

use gpui::{App, Context, Div, Entity, Focusable, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};

use crate::{
    commands,
    icons::icon,
    tab::path_title,
    theme::{self, Palette},
    window::{Pane, PaneId, Workspace, tool},
};

pub fn subscribe_filter(
    id: PaneId,
    input: &Entity<InputState>,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> Subscription {
    cx.subscribe_in(
        input,
        window,
        move |this, input, event, window, cx| match event {
            InputEvent::Change => {
                let value = input.read(cx).value();
                this.update_filter(id, value.as_ref(), window, cx);
            }
            InputEvent::Focus => {
                let search = &this.pane(id).tab().search;
                let (scope, regex) = (search.scope, search.regex);
                if this.leave_rename_before(window, cx, move |this, w, cx| {
                    this.search_mode(id, scope, regex, w, cx)
                }) {
                    if let Some(edit) = this
                        .operations
                        .inline_rename(this.file_target(), this.pane(this.file_target()).tab().id)
                    {
                        edit.name.update(cx, |input, cx| input.focus(window, cx));
                    }
                    return;
                }
                this.panes[id.index()].editing_address = false;
                this.panes[id.index()].completion = None;
                this.activate_pane(id, window, cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                // 清空再输入时搜索框一直持有焦点, 重新显示结果不会再次触发 Focus.
                this.activate_pane(id, window, cx);
                this.pane(this.file_target()).list_focus.focus(window);
            }
            InputEvent::Blur => if !this.pane(id).tab().search.active() {},
        },
    )
}

impl Workspace {
    pub(crate) fn edit_address(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.leave_rename_before(window, cx, move |this, w, cx| this.edit_address(id, w, cx)) {
            return;
        }
        self.cancel_inline_rename(cx);
        self.activate_pane(id, window, cx);
        let pane = &mut self.panes[id.index()];
        pane.sync_address(window, cx);
        pane.editing_address = true;
        let input = pane.address.clone();
        // 等地址输入框挂载到焦点树后再选择文本, 避免全选动作落到文件列表
        window.on_next_frame(move |window, cx| {
            input.update(cx, |state, cx| state.focus(window, cx));
            window.on_next_frame(move |window, cx| {
                if input.read(cx).focus_handle(cx).is_focused(window) {
                    window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
                }
            });
        });
        cx.notify();
    }
}

pub fn new_input(path: &Path, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        let mut input = InputState::new(window, cx).placeholder(xfm_core::tr("输入目录路径"));
        input.set_value(path.to_string_lossy().into_owned(), window, cx);
        input
    })
}

pub fn subscribe(
    id: PaneId,
    input: &Entity<InputState>,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> Subscription {
    cx.subscribe_in(
        input,
        window,
        move |this, _, event, window, cx| match event {
            InputEvent::Focus => {
                this.activate_pane(id, window, cx);
            }
            InputEvent::PressEnter { .. } => {
                this.accept_address(id, None, window, cx);
            }
            InputEvent::Blur => {
                this.panes[id.index()].editing_address = false;
                this.panes[id.index()].completion = None;
                cx.notify();
            }
            InputEvent::Change => this.suggest_address(id, window, cx),
        },
    )
}

pub fn render(
    id: PaneId,
    workspace: &Workspace,
    width: f32,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> Div {
    let pane = workspace.pane(id);
    let p = workspace.palette;
    let joined = workspace.united_pane(id);
    let bar = div()
        .h(theme::ADDRESS)
        .flex_shrink_0()
        .px(theme::INSET)
        .flex()
        .items_center()
        .bg(joined.map_or_else(
            || gpui::Background::from(p.canvas),
            |colors| colors.address(),
        ))
        .border_b_1()
        .border_color(joined.map_or(p.border, |colors| colors.stroke))
        .min_w_0();
    if xfm_core::is_station(pane.tab().path()) && !pane.editing_address {
        return bar
            .gap_2()
            .child(icon("collection").size(px(15.)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(workspace.collection_title()),
            )
            .child(div().flex_1())
            .when(width >= 410., |d| {
                d.child(
                    div()
                        .truncate()
                        .text_color(p.muted)
                        .child(xfm_core::tr("仅在本窗口保留")),
                )
            })
            .when(workspace.station_tab() == Some(id), |d| {
                d.child(workspace.station_view_controls(width, cx))
            });
    }
    if xfm_core::is_dashboard(pane.tab().path()) && !pane.editing_address {
        return bar
            .gap_2()
            .child(icon("dashboard").size(px(15.)))
            .child(xfm_core::tr("首页"))
            .child(div().flex_1())
            .child(
                tool(
                    ("home-layout", id.index()),
                    "settings",
                    Some(xfm_core::tr("首页布局")),
                )
                .on_click(cx.listener(|ws, _, w, cx| ws.open_home_settings(w, cx))),
            );
    }
    if pane.editing_address {
        return completion::editor(bar, id, pane, width, p, window, cx);
    }
    let (bar, width) = workspace.network_address(id, bar, width, cx);
    let (bar, width) = if workspace.desktop.view.address_navigation {
        let (buttons, used) = navigation::buttons(id, pane.tab(), width, p, cx);
        (bar.child(buttons), width - used)
    } else {
        (bar, width)
    };

    if xfm_core::is_network(pane.tab().path()) {
        return workspace.network_path_bar(id, bar, width, cx);
    }
    #[cfg(windows)]
    if let Some(page) = pane.tab().device() {
        return bar.child(page.crumbs(id, width, p, cx));
    }
    let path = pane.tab().path();
    let clouds = &workspace.browser.clouds;
    let (cloud, ancestors) = clouds.path_parts(path);
    let title = |p: &Path| {
        #[cfg(windows)]
        if cloud.is_none()
            && p.parent().is_none()
            && p.has_root()
            && let Some(std::path::Component::Prefix(prefix)) = p.components().next()
            && let std::path::Prefix::Disk(drive) = prefix.kind()
        {
            // 复用侧栏和此电脑的异步缓存, 绘制时不访问磁盘或离线共享
            let label = workspace
                .browser
                .drives
                .rows
                .iter()
                .find(|(root, _)| root == p)
                .and_then(|(_, info)| info.as_ref())
                .map_or("", |info| info.label.as_str());
            return workspace
                .desktop
                .view
                .drive_label
                .display(drive as char, label);
        }
        cloud
            .filter(|root| crate::window::cloud::same(p, &root.path))
            .map_or_else(|| path_title(p), |root| root.label.clone())
    };
    // 始终为编辑保留空白热区, 溢出的祖先目录放入省略菜单
    let expandable = path.is_absolute() && !pane.tab().virtual_location();
    let mut budget = width - if expandable { 174. } else { 138. };
    let mut start = ancestors.len().saturating_sub(1);
    let cost = |path: &Path| {
        48. + title(path)
            .chars()
            .map(|c| if c.is_ascii() { 7. } else { 13. })
            .sum::<f32>()
    };
    budget -= cost(path);
    if start > 0 {
        budget -= cost(ancestors[0]) - 48.;
    }
    // 为刚退出的子目录预留空间. 路径显示由完成导航时的状态决定, 不请求子目录元数据
    let ghost = pane
        .tab()
        .navigation
        .ghost()
        .filter(|_| expandable && workspace.desktop.view.ghost_crumbs);
    let suffix = ghost.and_then(|end| end.strip_prefix(path).ok());
    let mut reserved = 0.;
    if let Some(rel) = suffix {
        for name in rel.iter() {
            let item = cost(Path::new(name)) - 22.;
            if reserved + item > budget.min((width * 0.33).max(120.)) {
                break;
            }
            reserved += item;
        }
    }
    budget -= reserved;
    while start > 1 && budget >= cost(ancestors[start - 1]) {
        start -= 1;
        budget -= cost(ancestors[start]);
    }
    let mut row = div().flex().min_w_0().overflow_hidden().items_center();
    if expandable || pane.tab().computer() {
        row = row.child(picker::arrow(workspace, id, None, 0, cx));
    }
    for (i, location) in ancestors.iter().enumerate() {
        if i == 1 && start > 1 {
            let hidden: Vec<_> = ancestors[1..start]
                .iter()
                .map(|p| p.to_path_buf())
                .collect();
            let weak = cx.weak_entity();
            row = row.child(tool("more-crumbs", "down", None).xsmall().dropdown_menu(
                move |menu, _, _| {
                    hidden.iter().fold(menu, |menu, dest| {
                        let weak = weak.clone();
                        let path = dest.clone();
                        menu.item(PopupMenuItem::new(path_title(dest)).on_click(
                            move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.navigate(id, path.clone(), window, cx)
                                });
                            },
                        ))
                    })
                },
            ));
        }
        if i > 0 && i < start {
            continue;
        }
        if i > 0 && !expandable {
            row = row.child(icon("chevron").size(px(11.)).text_color(p.muted));
        }
        let dest = location.to_path_buf();
        let current = dest == path;
        let label = title(location);
        let mut short = label.clone();
        if current && cost(location) > (width - 140.).max(100.) {
            let keep = ((width - 194.) / 13.).max(3.) as usize;
            short = format!("{}...", label.chars().take(keep).collect::<String>());
        }
        let symbol = if xfm_core::is_dashboard(pane.tab().path()) {
            "dashboard"
        } else if xfm_core::is_network(pane.tab().path()) {
            "database"
        } else if xfm_core::is_bin(pane.tab().path()) {
            "trash"
        } else if pane.tab().computer() {
            "desktop"
        } else if i == 0 {
            "disk"
        } else {
            "folder"
        };
        // 两套图标共用尺寸和文字基线, 切换样式时路径不重新错位
        use gpui_component::button::{Button, ButtonVariants};
        let crumb = Button::new(("crumb", i))
            .ghost()
            .compact()
            .child(
                if i == 0
                    && let Some(root) = cloud
                {
                    clouds.glyph(root, 14.)
                } else {
                    icon(symbol).size(px(14.)).into_any_element()
                },
            )
            .child(if let Some(colors) = joined.filter(|_| current) {
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(colors.accent)
                    .child(short)
                    .into_any_element()
            } else {
                short.into_any_element()
            });
        row = row.child(
            crumb
                .tooltip(if i == 0 && cloud.is_none() && expandable {
                    dest.to_string_lossy().into_owned()
                } else {
                    label
                })
                .xsmall()
                .when(current, |button| button.text_color(p.accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if current {
                        this.edit_address(id, window, cx)
                    } else {
                        this.navigate(id, dest.clone(), window, cx)
                    }
                })),
        );
        if expandable && (!current || pane.tab().show_child_arrow()) {
            row = row.child(picker::arrow(
                workspace,
                id,
                Some(location.to_path_buf()),
                i + 1,
                cx,
            ));
        }
    }
    if let Some(suffix) = suffix {
        use gpui_component::button::{Button, ButtonVariants};
        let mut dest = path.to_owned();
        budget += reserved;
        let mut need_arrow = !pane.tab().show_child_arrow();
        for (i, part) in suffix.iter().enumerate() {
            dest.push(part);
            let width = cost(&dest) - 22.;
            if width > budget {
                break;
            }
            budget -= width;
            if need_arrow {
                row = row.child(icon("chevron").size(px(11.)).text_color(p.muted));
            }
            need_arrow = true;
            let target = dest.clone();
            let tab_id = pane.tab().id;
            row = row.child(
                Button::new(("ghost-crumb", i))
                    .ghost()
                    .compact()
                    .xsmall()
                    .child(div().italic().text_color(p.muted).child(path_title(&dest)))
                    .tooltip(dest.to_string_lossy().into_owned())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.pane(id).tab().id == tab_id {
                            this.navigate(id, target.clone(), w, cx)
                        }
                    })),
            );
        }
    }
    bar.child(row).child(
        div()
            .id("edit-path")
            .flex_1()
            .min_w(px(30.))
            .h_full()
            .cursor_text()
            .on_click(cx.listener(move |this, _, window, cx| this.edit_address(id, window, cx))),
    )
}
