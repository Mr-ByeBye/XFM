use super::plan::{Plan, Scope, label};
use super::*;
use crate::icons::icon;
use gpui_component::{
    Selectable,
    checkbox::Checkbox,
    scroll::{Scrollbar, ScrollbarShow},
};
use xfm_core::tr;

mod columns;

#[derive(Default)]
pub(super) struct Editor {
    pub(super) scope: Scope,
    pub(super) kind: Scope,
    pub(super) multi: bool,
    pub(super) revision: u64,
    pub(super) at: Option<usize>,
    scroll: gpui::UniformListScrollHandle,
    pub(super) source_scroll: gpui::UniformListScrollHandle,
    pub(super) origin: plan::Origin,
    limit: bool,
}

#[derive(Clone)]
struct Drag {
    index: usize,
    id: String,
    revision: u64,
}

struct Preview(String, Palette);
impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.selected)
            .border_1()
            .border_color(self.1.accent)
            .rounded(theme::RADIUS)
            .px(theme::INSET)
            .py(theme::GAP)
            .text_color(self.1.text)
            .child(self.0.clone())
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Move(usize, usize),
    Insert,
    Remove,
    Reset,
    Group,
    Ungroup,
    Pin(usize),
    #[cfg(windows)]
    Inline(bool),
}

impl Settings {
    fn menu_plan(&self, ws: &Workspace, cx: &Context<Self>) -> Plan {
        let c = &self.catalog;
        let scope = if c.editor.scope == Scope::All {
            Scope::All
        } else {
            c.editor.kind
        };
        let mut plan = Plan::new(
            &ws.menu_order,
            &ws.hidden_native_menu_items,
            &c.labels,
            scope,
            c.editor.multi,
            "",
        );
        #[cfg(target_os = "macos")]
        if !ws.macos_settings.native_menu || ws.active == PaneId::Results {
            plan.visible.retain(|&i| {
                let id = plan.ids[i].as_str();
                !matches!(
                    id,
                    "mac-open-with"
                        | "view"
                        | "sort"
                        | "terminal"
                        | "mac-hidden"
                        | "mac-scroll"
                        | "mac-sidebar"
                ) && !id.starts_with("ext:")
            });
        }
        if scope != Scope::All {
            let result = ws.active == PaneId::Results;
            let mut separator = true;
            plan.visible.retain(|&index| {
                let id = plan.ids[index].as_str();
                let show = match id {
                    "reveal" => {
                        !c.editor.multi && (result || ws.pane(ws.active).tab().search.recursive())
                    }
                    "transfer" => ws.dual || result,
                    "terminal" => {
                        if cfg!(windows) {
                            ws.windows_shell_terminals
                        } else {
                            ws.macos_settings.show_terminal
                        }
                    }
                    "collect" => !ws.desktop.view.hide_collection,
                    "tags" => !ws.desktop.quick_tools.disable_tags,
                    "paste" => !result,
                    #[cfg(windows)]
                    id if id.starts_with("source:") => !c.mixed_parents,
                    "|" => !separator,
                    _ => true,
                };
                if show {
                    separator = id == "|";
                }
                show
            });
            if separator {
                plan.visible.pop();
            }
        }
        #[cfg(windows)]
        plan.sample_submenus(&c.submenus);
        plan.split_sources(c.editor.origin, &self.hidden_menu_input.read(cx).value());
        plan
    }

    fn edit_order(&mut self, op: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut plan = self.menu_plan(owner.read(cx), cx);
        let current = self.catalog.editor.at.filter(|i| plan.can_move(*i));
        let mut group = None;
        let mut move_to = None;
        let mut changed = String::new();
        match op {
            Edit::Move(a, b) if a != b && plan.can_move(a) && plan.visible.contains(&b) => {
                let id = plan.ids.remove(a);
                changed.clone_from(&id);
                plan.ids.insert(b, id);
                move_to = plan.visible.iter().position(|&i| i == b);
            }
            Edit::Pin(i) if plan.can_move(i) => {
                let id = &plan.ids[i];
                if layout::extension_name(id).is_none() && !id.starts_with("source:") {
                    return;
                }
                if plan.implicit(i) {
                    changed.clone_from(id);
                } else {
                    plan.ids.remove(i);
                }
            }
            #[cfg(windows)]
            Edit::Inline(inline) => {
                if !plan.set_inline(inline) {
                    return;
                }
            }
            Edit::Insert => {
                let at = current.map_or(0, |i| i + 1);
                plan.ids.insert(at, "|".into());
                move_to = current
                    .and_then(|i| plan.visible.iter().position(|&j| j == i))
                    .map(|v| v + 1)
                    .or(Some(0));
            }
            Edit::Remove
                if let Some(i) = current
                    && plan.ids[i] == "|" =>
            {
                plan.ids.remove(i);
            }
            Edit::Group | Edit::Ungroup
                if let Some(i) = current
                    && plan.ids[i].starts_with("ext:") =>
            {
                let value = self.menu_group_input.read(cx).value();
                let name = if matches!(op, Edit::Group) {
                    let Some(name) = layout::group_name(&value) else {
                        return;
                    };
                    name.to_owned()
                } else {
                    String::new()
                };
                changed.clone_from(&plan.ids[i]);
                group = Some((changed.clone(), name));
                move_to = plan.visible.iter().position(|&j| j == i);
            }
            Edit::Reset => plan.ids.clear(),
            _ => return,
        }
        let reveal = layout::extension_name(&changed).is_some()
            && plan.implicit.contains(&changed)
            && plan.hidden(&changed);
        let Some(order) = plan.save(&changed) else {
            self.catalog.editor.limit = true;
            cx.notify();
            return;
        };
        self.catalog.editor.limit = false;
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.apply(Change::MenuOrder(order), w, cx);
        if let Some((id, name)) = group {
            self.apply(Change::MenuGroup(id, name), w, cx);
        }
        if reveal {
            self.transfer(true, label(&changed), w, cx);
        }
        let new = self.menu_plan(owner.read(cx), cx);
        if !changed.is_empty() && changed != "|" {
            move_to = new.visible.iter().position(|&i| new.ids[i] == changed);
        }
        self.catalog.editor.at = move_to.and_then(|i| new.visible.get(i).copied());
        if let Some(i) = move_to {
            self.catalog
                .editor
                .scroll
                .scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn toggle_menu(&mut self, id: &str, visible: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let plan = self.menu_plan(owner.read(cx), cx);
        if id == "|" || plan.hidden(id) != visible || !plan.ids.iter().any(|s| s == id) {
            return;
        }
        self.transfer(visible, label(id), w, cx);
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.catalog.editor.at = None;
        cx.notify();
    }

    pub(super) fn edit_layout(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let ws = owner.read(cx);
        let plan = self.menu_plan(ws, cx);
        let editor = &self.catalog.editor;
        let at = editor
            .at
            .and_then(|idx| plan.visible.iter().position(|&j| idx == j));
        let selected = editor
            .at
            .filter(|i| plan.can_move(*i))
            .map(|i| &plan.ids[i]);
        let native = selected.is_some_and(|id| id.starts_with("ext:"));
        let grouped = selected.is_some_and(|id| ws.menu_groups.contains_key(id));
        let divider = selected.is_some_and(|id| id == "|");
        let search = self.hidden_menu_input.read(cx).value();
        let title = if cfg!(windows) && ws.windows_native_menu {
            tr("已启用原生菜单, 关闭下方开关后使用此布局").to_owned()
        } else if editor.limit {
            tr("菜单项过多或名称过长, 本次排序未保存").to_owned()
        } else if self.catalog.loading {
            tr(if cfg!(windows) {
                "正在读取 Windows 菜单..."
            } else {
                "正在读取..."
            })
            .to_owned()
        } else if self.catalog.failed {
            tr("读取扩展失败, 请重新读取").to_owned()
        } else {
            format!("{}  /  {}", editor.kind.label(), self.catalog.sample)
        };
        let tabs = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(4.))
            .children(Scope::VALUES.into_iter().enumerate().map(|(i, scope)| {
                Button::new(("menu-scope", i))
                    .small()
                    .ghost()
                    .selected(scope == editor.scope)
                    .disabled(self.catalog.loading)
                    .label(scope.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.catalog.loading || this.catalog.editor.scope == scope {
                            return;
                        }
                        this.catalog.editor.scope = scope;
                        this.load_catalog(cx)
                    }))
            }))
            .child(div().flex_1())
            .child(
                Button::new("menu-reload")
                    .small()
                    .ghost()
                    .child(icon("refresh"))
                    .tooltip(tr("重新读取"))
                    .disabled(self.catalog.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx))),
            )
            .child(
                Button::new("menu-reset")
                    .small()
                    .ghost()
                    .label(tr("恢复默认顺序"))
                    .disabled(ws.menu_order.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.edit_order(Edit::Reset, w, cx))),
            );
        let mut footer = div().flex().items_center().gap(theme::GAP).flex_wrap();
        for (k, dir, name, disabled) in [
            (0usize, "up", "上移", at.is_none_or(|i| i == 0)),
            (
                1,
                "down",
                "下移",
                at.is_none_or(|i| i + 1 >= plan.visible.len()),
            ),
        ] {
            let op = at.and_then(|i| {
                plan.visible
                    .get(if k == 0 { i.checked_sub(1)? } else { i + 1 })
                    .map(|&j| Edit::Move(plan.visible[i], j))
            });
            footer = footer.child(
                Button::new(("menu-shift", k))
                    .small()
                    .outline()
                    .child(icon(dir))
                    .tooltip(tr(name))
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(op) = op {
                            this.edit_order(op, w, cx)
                        }
                    })),
            );
        }
        footer = footer
            .child(
                Button::new("menu-divider")
                    .small()
                    .outline()
                    .label(tr(if divider {
                        "移除分隔线"
                    } else {
                        "插入分隔线"
                    }))
                    .disabled(selected.is_some() && at.is_none())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.edit_order(if divider { Edit::Remove } else { Edit::Insert }, w, cx)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(90.))
                    .child(Input::new(&self.menu_group_input).small()),
            )
            .child(
                Button::new("menu-group")
                    .small()
                    .outline()
                    .label(tr("加入分组"))
                    .disabled(
                        !native
                            || layout::group_name(&self.menu_group_input.read(cx).value())
                                .is_none(),
                    )
                    .on_click(cx.listener(|this, _, w, cx| this.edit_order(Edit::Group, w, cx))),
            )
            .child(
                Button::new("menu-ungroup")
                    .small()
                    .outline()
                    .label(tr("移出分组"))
                    .disabled(!native || !grouped)
                    .on_click(cx.listener(|this, _, w, cx| this.edit_order(Edit::Ungroup, w, cx))),
            );
        let rows = self.menu_columns(plan, p, cx);
        div()
            .flex()
            .flex_col()
            .px(theme::INSET)
            .py(px(9.))
            .gap(px(8.))
            .child(tabs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .w(px(206.))
                            .child(Input::new(&self.hidden_menu_input).small()),
                    )
                    .when(!search.trim().is_empty(), |d| {
                        d.child(
                            Button::new("manual-hide")
                                .small()
                                .outline()
                                .label(tr("按名称隐藏"))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    let name =
                                        this.hidden_menu_input.read(cx).value().trim().to_owned();
                                    if !name.is_empty() {
                                        this.transfer(false, name, w, cx)
                                    }
                                    this.hidden_menu_input
                                        .update(cx, |s, cx| s.set_value("", w, cx));
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(
                                if self.catalog.failed
                                    || editor.limit
                                    || cfg!(windows) && ws.windows_native_menu
                                {
                                    p.error
                                } else {
                                    p.muted
                                },
                            )
                            .child(title),
                    ),
            )
            .child(rows)
            .child(footer)
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .whitespace_normal()
                    .child(tr(
                        "拖动程序或命令到右侧, 勾选显示. 各场景共用布局, 更改自动保存",
                    )),
            )
    }
}
