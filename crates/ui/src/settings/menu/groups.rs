//! 空组是布局锚点, 实际右键菜单只根据可执行的成员生成分组
use super::*;
use gpui_component::menu::{PopupMenu, PopupMenuItem};

pub(super) fn actions(menu: PopupMenu, view: gpui::WeakEntity<Settings>, name: &str) -> PopupMenu {
    let rename = name.to_owned();
    let delete = rename.clone();
    let weak = view.clone();
    menu.label(rename.clone())
        .item(PopupMenuItem::new(tr("重命名")).on_click(move |_, w, cx| {
            let _ = weak.update(cx, |this, cx| this.begin_group_edit(&rename, w, cx));
        }))
        .item(
            PopupMenuItem::new(tr("删除子菜单")).on_click(move |_, w, cx| {
                let _ = view.update(cx, |this, cx| this.change_group(&delete, "", w, cx));
            }),
        )
}

use std::collections::BTreeMap;

type Groups = BTreeMap<String, String>;

pub(super) fn groupable(id: &str) -> bool {
    id.starts_with("ext:")
        || id.starts_with("svc:")
        || id.starts_with("leaf:")
        || matches!(
            id,
            "copy"
                | "cut"
                | "path"
                | "name"
                | "favorite"
                | "tags"
                | "pin"
                | "color"
                | "rename"
                | "batch"
                | "delete"
                | "collect"
                | "file-checksum"
                | "properties"
                | "analyze-space"
                | "folder"
                | "create"
                | "tab"
                | "other"
                | "refresh"
        )
}

// 调整顺序只在编辑时执行. 锚点后连续保存成员, 运行时跳过锚点即可
pub(super) fn align(order: &mut Vec<String>, groups: &Groups) {
    if groups.is_empty() {
        return;
    }
    let markers: Vec<_> = order
        .iter()
        .filter_map(|s| layout::marker(s).map(str::to_owned))
        .collect();
    for name in markers {
        let mut kids = Vec::new();
        order.retain(|k| {
            if groups.get(k) == Some(&name) {
                kids.push(k.clone());
                false
            } else {
                true
            }
        });
        if let Some(i) = order.iter().position(|s| layout::marker(s) == Some(&name)) {
            order.splice(i + 1..i + 1, kids);
        }
    }
}

pub(super) fn choice_key(name: &str) -> String {
    format!("choice:{}", key(name))
}
pub(super) fn hidden(rules: &xfm_core::MenuHides, ext: &str, id: &str) -> bool {
    ["*", ext]
        .into_iter()
        .any(|k| rules.get(k).is_some_and(|set| set.contains_key(id)))
}
fn visibility(rules: &mut xfm_core::MenuHides, scope: &str, id: String, name: String, on: bool) {
    if scope == "*" {
        rules.retain(|_, set| {
            set.remove(&id);
            !set.is_empty()
        });
    } else if let Some(set) = rules.get_mut(scope) {
        set.remove(&id);
        if set.is_empty() {
            rules.remove(scope);
        }
    }
    if !on {
        rules.entry(scope.into()).or_default().insert(id, name);
    }
}

// 程序命令单独保存. 涉及程序时, 等写入成功后再更新当前布局
pub(in crate::settings) struct EditGroup {
    old: String,
    new: String,
}
impl EditGroup {
    fn update(&self, order: &mut Vec<String>, groups: &mut Groups, hidden: &mut Vec<String>) {
        let rename = !self.new.is_empty();
        order.retain_mut(|id| {
            if layout::marker(id) != Some(&self.old) {
                return true;
            }
            if rename {
                *id = format!("group:{}", self.new);
            }
            rename
        });
        groups.retain(|_, name| {
            if name != &self.old {
                return true;
            }
            if rename {
                name.clone_from(&self.new);
            }
            rename
        });
        let old_key = key(&self.old);
        hidden.retain_mut(|label| {
            if key(label) != old_key {
                return true;
            }
            if rename {
                label.clone_from(&self.new);
            }
            rename
        });
    }
    pub(in crate::settings) fn apply(self, ws: &mut Workspace) {
        self.update(
            &mut ws.menu_order,
            &mut ws.menu_groups,
            &mut ws.hidden_native_menu_items,
        );
    }
    fn update_apps(&self, commands: &mut [xfm_core::menu_apps::Command]) -> bool {
        let mut changed = false;
        for app in commands {
            if app.pinned
                || app.group.is_empty()
                || app.group_label() != self.old
                || (cfg!(windows) && app.opener() && app.group == "打开方式")
            {
                continue;
            }
            app.pinned = self.new.is_empty();
            if app.command_group().is_some() {
                app.set_command_group(&self.new)
            } else {
                app.group.clone_from(&self.new)
            }
            changed = true;
        }
        changed
    }
}
fn unavailable(ws: &Workspace, name: &str) -> bool {
    let normalized = key(name);
    normalized.is_empty()
        || name.starts_with("@mac:")
        || layout::group_name(name).is_none()
        || layout::builtin_keys().any(|k| k == normalized)
        || ws
            .menu_order
            .iter()
            .filter_map(|k| layout::marker(k))
            .any(|g| key(g) == normalized)
        || ws.menu_groups.values().any(|g| key(g) == normalized)
        || programs::configured(ws)
            .iter()
            .any(|c| !c.pinned && !c.group.is_empty() && key(c.group_label()) == normalized)
}

impl Settings {
    pub(super) fn scope_button(&self, cx: &Context<Self>) -> Button {
        #[cfg(windows)]
        let ext = self.catalog.studio.extension();
        #[cfg(target_os = "macos")]
        let ext = self.catalog.extension.as_str();
        let local = self.catalog.local_choices && !ext.is_empty();
        let title = if local {
            xfm_core::i18n::render("仅 .{}", &[ext.to_string()])
        } else {
            tr("所有文件").to_owned()
        };
        Button::new("choice-scope")
            .xsmall()
            .outline()
            .label(title)
            .tooltip(tr("应用显示范围"))
            .disabled(ext.is_empty())
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.catalog.local_choices = !this.catalog.local_choices;
                cx.notify();
            }))
    }
    pub(super) fn set_choice(
        &mut self,
        id: String,
        name: String,
        on: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut rules = owner.read(cx).menu_hides.clone();
        #[cfg(windows)]
        let ext = self.catalog.studio.extension();
        #[cfg(target_os = "macos")]
        let ext = self.catalog.extension.as_str();
        let scope = if self.catalog.local_choices && !ext.is_empty() {
            ext
        } else {
            "*"
        };
        visibility(&mut rules, scope, id, name, on);
        self.apply(Change::MenuHides(rules), w, cx);
        cx.notify();
    }
    pub(in crate::settings) fn submit_group(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.catalog.group_edit.clone() else {
            return;
        };
        let value = self.menu_group_input.read(cx).value();
        if let Some(name) = layout::group_name(&value) {
            self.change_group(&old, name, w, cx);
        }
    }
    pub(super) fn begin_group_edit(&mut self, old: &str, w: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        self.catalog.studio.finish_grouping();
        self.catalog.group_edit = Some(old.to_owned());
        self.menu_group_input.update(cx, |s, cx| {
            s.set_value(old.to_owned(), w, cx);
            s.focus(w, cx);
        });
        cx.notify()
    }
    pub(super) fn group_controls_bar(
        &self,
        ws: &Workspace,
        active: &str,
        cx: &Context<Self>,
    ) -> Div {
        let mut bar = div().flex().items_center().gap(px(4.));
        let Some(old) = &self.catalog.group_edit else {
            if let Some(group) = layout::marker(active) {
                let name = group.to_owned();
                let remove = name.clone();
                bar = bar
                    .child(
                        Button::new("rename-group")
                            .xsmall()
                            .ghost()
                            .label(tr("重命名"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.begin_group_edit(&name, w, cx)
                            })),
                    )
                    .child(
                        Button::new("delete-group")
                            .xsmall()
                            .ghost()
                            .label(tr("删除子菜单"))
                            .tooltip(tr("保留所有命令并移回主菜单"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.change_group(&remove, "", w, cx)
                            })),
                    );
            }
            return bar.child(
                Button::new("add-empty-group")
                    .xsmall()
                    .outline()
                    .label(tr("新建子菜单"))
                    .on_click(cx.listener(|this, _, w, cx| this.begin_group_edit("", w, cx))),
            );
        };
        let value = self.menu_group_input.read(cx).value();
        let name = layout::group_name(&value).unwrap_or_default().to_owned();
        let used = !name.is_empty() && unavailable(ws, &name);
        let old = old.clone();
        bar.child(
            div()
                .w(px(126.))
                .child(Input::new(&self.menu_group_input).small()),
        )
        .child(
            Button::new("create-menu-group")
                .xsmall()
                .primary()
                .label(tr("确定"))
                .disabled(
                    name.is_empty()
                        || used
                        || old.is_empty() && ws.menu_order.len() >= layout::LIMIT,
                )
                .tooltip(tr(if used {
                    "子菜单名称已使用"
                } else {
                    "确定"
                }))
                .on_click(cx.listener(move |this, _, w, cx| this.change_group(&old, &name, w, cx))),
        )
        .child(
            Button::new("cancel-menu-group")
                .ghost()
                .xsmall()
                .child(crate::icons::icon("close"))
                .tooltip(tr("取消"))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.catalog.group_edit = None;
                    this.menu_group_input
                        .update(cx, |s, cx| s.set_value("", w, cx));
                    cx.notify()
                })),
        )
    }
    pub(super) fn change_group(
        &mut self,
        old: &str,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        #[cfg(windows)]
        let busy = self.catalog.programs.busy() || self.catalog.programs.editing();
        #[cfg(target_os = "macos")]
        let busy = self.mac_program_pending();
        if busy
            || ws.session_writer.is_none()
            || ws.menu_programs.is_err()
            || (!name.is_empty() && unavailable(ws, name))
        {
            return;
        }
        let id = format!("group:{name}");
        if old.is_empty() {
            if name.is_empty() {
                return;
            }
            #[cfg(windows)]
            let mut order = layout::effective_order(&ws.menu_order, programs::configured(ws));
            #[cfg(target_os = "macos")]
            let mut order = layout::program_order(&ws.menu_order, programs::configured(ws));
            if order.len() >= layout::LIMIT {
                return;
            }
            let pos = order.iter().position(|v| v == "open").map_or(0, |i| i + 1);
            order.insert(pos, id.clone());
            self.apply(Change::MenuTree(order, ws.menu_groups.clone()), w, cx);
        } else {
            let edit = EditGroup {
                old: old.to_owned(),
                new: name.to_owned(),
            };
            let mut commands = programs::configured(ws).to_vec();
            if edit.update_apps(&mut commands) {
                self.commit_group(commands, edit, cx);
            } else {
                self.apply(Change::EditGroup(edit), w, cx);
            }
            self.catalog.opened.remove(&format!("group:{old}"));
            #[cfg(windows)]
            self.catalog
                .studio
                .focus_group(&format!("group:{old}"), false);
        }
        self.catalog.group_edit = None;
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.catalog.editor.at = None;
        self.menu_group_input
            .update(cx, |s, cx| s.set_value("", w, cx));
        if !name.is_empty() {
            self.catalog.opened.insert(id.clone());
            #[cfg(windows)]
            self.catalog.studio.focus_group(&id, true);
            if self.catalog.uses_catalog() {
                self.locate_native(&id, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_groups_and_order_survive_reload() {
        let mut ids = vec![
            "open".into(),
            "group:Tools".into(),
            "copy".into(),
            "ext:Example".into(),
            "group:Empty".into(),
        ];
        align(
            &mut ids,
            &Groups::from([("ext:Example".into(), "Tools".into())]),
        );
        assert_eq!(&ids[1..4], ["group:Tools", "ext:Example", "copy"]);
        let restored = layout::order(&ids);
        assert!(restored.contains(&"group:Empty".into()));
        assert_eq!(layout::order(&restored), restored);
    }
    #[test]
    fn rename_then_delete_keeps_members_order_and_other_groups() {
        let mut order = [
            "open",
            "group:Tools",
            "copy",
            "ext:Example",
            "|",
            "group:Other",
            "cut",
        ]
        .map(String::from)
        .to_vec();
        let mut groups = Groups::from([
            ("copy".into(), "Tools".into()),
            ("ext:Example".into(), "Tools".into()),
            ("cut".into(), "Other".into()),
        ]);
        let mut hidden = vec!["Tools".to_owned(), "Example".to_owned()];
        let mut app = xfm_core::menu_apps::Command::custom("Example".into());
        app.pinned = false;
        app.set_command_group("Tools");
        let rename = EditGroup {
            old: "Tools".into(),
            new: "Work".into(),
        };
        rename.update(&mut order, &mut groups, &mut hidden);
        assert!(rename.update_apps(std::slice::from_mut(&mut app)));
        assert_eq!(app.command_group(), Some("Work"));
        assert_eq!(order[1], "group:Work");
        assert_eq!(groups["copy"], "Work");
        assert_eq!(groups["ext:Example"], "Work");
        assert_eq!(hidden, ["Work", "Example"]);
        let delete = EditGroup {
            old: "Work".into(),
            new: String::new(),
        };
        delete.update(&mut order, &mut groups, &mut hidden);
        assert!(delete.update_apps(std::slice::from_mut(&mut app)));
        assert!(app.pinned);
        assert_eq!(app.command_group(), Some(""));
        assert_eq!(
            order,
            ["open", "copy", "ext:Example", "|", "group:Other", "cut"]
        );
        assert_eq!(hidden, ["Example"]);
        assert_eq!(groups, Groups::from([("cut".into(), "Other".into())]));
    }

    #[test]
    fn choices_match_the_selected_scope() {
        let mut rules = xfm_core::MenuHides::new();
        let id = choice_key("Viewer");
        visibility(&mut rules, "zip", id.clone(), "Viewer".into(), false);
        assert!(hidden(&rules, "zip", &id));
        assert!(!hidden(&rules, "rar", &id));
        visibility(&mut rules, "*", id.clone(), "Viewer".into(), false);
        assert!(hidden(&rules, "rar", &id));
        visibility(&mut rules, "*", id.clone(), "Viewer".into(), true);
        assert!(rules.is_empty());
    }
}
