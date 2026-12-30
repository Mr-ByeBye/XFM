use super::plan::{Plan, Scope, label};
use super::*;
use crate::icons::icon;
use gpui_component::{
    checkbox::Checkbox,
    scroll::{Scrollbar, ScrollbarShow},
};
use xfm_core::tr;

mod columns;
mod tree;

#[derive(Default)]
pub(super) struct Editor {
    #[cfg(target_os = "macos")]
    pub(super) scope: Scope,
    pub(super) kind: Scope,
    pub(super) multi: bool,
    pub(super) revision: u64,
    pub(super) at: Option<usize>,
    pub(super) scroll: gpui::UniformListScrollHandle,
    pub(super) source_scroll: gpui::UniformListScrollHandle,
    pub(super) origin: plan::Origin,
    pub(super) limit: bool,
    pub(super) original_order: bool,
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
    #[cfg(windows)]
    Group,
    #[cfg(windows)]
    Ungroup,
    Pin(usize),
}

impl Settings {
    pub(super) fn menu_plan(&self, ws: &Workspace, cx: &Context<Self>) -> Plan {
        let c = &self.catalog;
        let scope = if c.scope() == Scope::All {
            Scope::All
        } else {
            c.editor.kind
        };
        #[cfg(windows)]
        let ids = layout::effective_order(&ws.menu_order, programs::configured(ws));
        #[cfg(not(windows))]
        let ids = layout::program_order(&ws.menu_order, programs::configured(ws));
        let ids = tree::markers(ws, ids);
        let mut plan = Plan::from_order(
            ids,
            &ws.hidden_native_menu_items,
            &c.labels,
            scope,
            c.editor.multi,
            "",
        );
        #[cfg(target_os = "macos")]
        plan.add_services(ws.mac_file_services.keys(), scope);
        plan.visible.retain(|&i| {
            use xfm_core::menu_apps::Scope as Targets;
            let Some(app) = programs::command(ws, &plan.ids[i]) else {
                return true;
            };
            #[cfg(windows)]
            if layout::replaced_preset(app, &ws.menu_order) {
                return false;
            }
            match scope {
                Scope::All => true,
                Scope::File => matches!(app.scope, Targets::Files | Targets::Both),
                Scope::Folder => matches!(app.scope, Targets::Folders | Targets::Both),
                Scope::Blank => app.scope == Targets::Background,
                _ => false,
            }
        });
        #[cfg(target_os = "macos")]
        if ws.active == PaneId::Results {
            plan.visible.retain(|&i| {
                let id = plan.ids[i].as_str();
                !matches!(
                    id,
                    "view" | "sort" | "mac-hidden" | "mac-scroll" | "mac-sidebar"
                )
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
        let disabled = if c.editor.original_order {
            Vec::new()
        } else {
            plan.ids
                .iter()
                .map(|id| {
                    #[cfg(target_os = "macos")]
                    if plan.implicit.contains(id)
                        && id.starts_with("ext:")
                        && groups::hidden(
                            &ws.menu_hides,
                            &c.extension,
                            &groups::choice_key(&layout::title(id)),
                        )
                    {
                        return true;
                    }
                    id != "|"
                        && programs::command(ws, id)
                            .map_or_else(|| plan.hidden(id), |app| !app.enabled)
                })
                .collect()
        };
        plan.split_ranked(
            c.editor.origin,
            &self.hidden_menu_input.read(cx).value(),
            &disabled,
            programs::configured(ws),
        );
        tree::tree(&mut plan, ws, &c.opened, &disabled);
        plan
    }

    pub(super) fn locate_program(&mut self, id: u64, cx: &mut Context<Self>) {
        self.locate_native(&format!("app:{id}"), cx);
    }
    pub(super) fn locate_native(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if !self.catalog.uses_catalog() {
            return;
        }
        if self.catalog.scope() != Scope::All {
            self.catalog.set_scope(Scope::All);
            self.load_catalog(cx);
        }
        if let Some(g) = tree::group(owner.read(cx), id) {
            self.catalog.opened.insert(format!("group:{g}"));
        }
        let plan = self.menu_plan(owner.read(cx), cx);
        if let Some(pos) = plan.visible.iter().position(|&i| plan.ids[i] == id) {
            self.catalog.editor.at = Some(plan.visible[pos]);
            self.catalog
                .editor
                .scroll
                .scroll_to_item(pos, gpui::ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn edit_order(&mut self, op: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut plan = self.menu_plan(owner.read(cx), cx);
        let current = self.catalog.editor.at.filter(|i| plan.can_move(*i));
        #[cfg(windows)]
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
                #[cfg(windows)]
                if layout::leaf_parts(id).is_some() {
                    self.move_menu(id, true, None, w, cx);
                    return;
                }
                if layout::extension_name(id).is_none()
                    && !id.starts_with("source:")
                    && !(cfg!(target_os = "macos") && id.starts_with("svc:"))
                {
                    return;
                }
                if plan.implicit(i) {
                    changed.clone_from(id);
                } else {
                    plan.ids.remove(i);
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
            #[cfg(windows)]
            Edit::Group | Edit::Ungroup
                if let Some(i) = current
                    && (plan.ids[i].starts_with("ext:")
                        || cfg!(target_os = "macos") && plan.ids[i].starts_with("svc:")
                        || plan.ids[i].starts_with("app:")
                        || cfg!(windows) && plan.ids[i].starts_with("leaf:")) =>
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
                if let Some(id) = layout::program_id(&changed) {
                    self.program_update(id, programs::Update::Group(name), cx);
                    return;
                }
                group = Some((changed.clone(), name));
                move_to = plan.visible.iter().position(|&j| j == i);
            }
            _ => return,
        }
        let reveal = (layout::extension_name(&changed).is_some() || changed.starts_with("svc:"))
            && plan.implicit.contains(&changed)
            && plan.hidden(&changed);
        let Some(order) = plan.save(&changed) else {
            self.catalog.editor.limit = true;
            cx.notify();
            return;
        };
        self.catalog.editor.limit = false;
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        let order = {
            let mut ids = order;
            groups::align(&mut ids, &owner.read(cx).menu_groups);
            ids
        };
        self.apply(Change::MenuOrder(order), w, cx);
        #[cfg(windows)]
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
        if let Some(key) = layout::program_id(id) {
            if plan.ids.iter().any(|s| s == id) {
                self.program_update(key, programs::Update::Enable(visible), cx)
            }
            return;
        }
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
        #[cfg(windows)]
        let native = selected.is_some_and(|id| {
            id.starts_with("ext:")
                || cfg!(target_os = "macos") && id.starts_with("svc:")
                || id.starts_with("app:")
                || cfg!(windows) && id.starts_with("leaf:")
        });
        #[cfg(windows)]
        let grouped = selected.is_some_and(|id| ws.menu_groups.contains_key(id));
        #[cfg(windows)]
        let grouped = grouped
            || selected
                .and_then(|id| programs::command(ws, id))
                .is_some_and(|c| !c.pinned && !c.group.is_empty());
        let divider = selected.is_some_and(|id| id == "|");
        let mut footer = div().flex().items_center().gap(theme::GAP).flex_wrap();
        for (k, dir, name) in [(0usize, "up", "上移"), (1, "down", "下移")] {
            // 只在同级可见行之间移动, 跳过展开后的子项和不能重排的系统推荐项
            let op = at.and_then(|i| {
                let from = plan.visible[i];
                if plan.implicit(from) {
                    return None;
                }
                let group = tree::group(ws, &plan.ids[from]);
                let sibling =
                    |&&to: &&usize| !plan.implicit(to) && tree::group(ws, &plan.ids[to]) == group;
                let to = if k == 0 {
                    plan.visible[..i].iter().rev().find(sibling)
                } else {
                    plan.visible[i + 1..].iter().find(sibling)
                }?;
                Some(Edit::Move(from, *to))
            });
            footer = footer.child(
                Button::new(("menu-shift", k))
                    .small()
                    .outline()
                    .child(icon(dir))
                    .tooltip(tr(name))
                    .disabled(op.is_none())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(op) = op {
                            this.edit_order(op, w, cx)
                        }
                    })),
            );
        }
        footer = footer.child(
            Button::new("menu-divider")
                .small()
                .outline()
                .label(tr(if divider {
                    "移除分隔线"
                } else {
                    "插入分隔线"
                }))
                .disabled(
                    selected.is_some()
                        && (at.is_none()
                            || editor.at.is_some_and(|i| plan.implicit(i))
                            || selected.is_some_and(|id| tree::group(ws, id).is_some())),
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.edit_order(if divider { Edit::Remove } else { Edit::Insert }, w, cx)
                })),
        );
        #[cfg(windows)]
        if native && self.catalog.group_edit.is_none() {
            footer = footer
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
                        .on_click(
                            cx.listener(|this, _, w, cx| this.edit_order(Edit::Group, w, cx)),
                        ),
                )
                .child(
                    Button::new("menu-ungroup")
                        .small()
                        .outline()
                        .label(tr("移出分组"))
                        .disabled(!native || !grouped)
                        .on_click(
                            cx.listener(|this, _, w, cx| this.edit_order(Edit::Ungroup, w, cx)),
                        ),
                );
        }
        let rows = self.menu_columns(plan, ws, p, cx);
        div()
            .flex()
            .flex_col()
            .flex_grow()
            .flex_shrink_0()
            .child(rows)
            .child(
                footer
                    .px(theme::INSET)
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(p.line),
            )
            .child(
                div()
                    .px(theme::INSET)
                    .py(px(5.))
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .whitespace_normal()
                    .child(tr(if cfg!(target_os = "macos") {
                        "拖动排序, 拖到子菜单名称上可加入"
                    } else {
                        "拖动程序或命令到右侧, 勾选显示. 各场景共用布局, 更改自动保存"
                    })),
            )
    }
}
