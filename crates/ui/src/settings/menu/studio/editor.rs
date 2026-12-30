use super::*;

#[derive(Clone)]
pub(super) struct Moving(pub String, pub u64);
pub(super) struct Ghost(pub String, pub Palette);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        row()
            .bg(self.1.selected)
            .rounded(theme::RADIUS)
            .px(theme::INSET)
            .h(theme::MENU)
            .child(self.0.clone())
    }
}

// 临时标识区分同一菜单中的多条分隔线, 保存前还原, 不改变现有配置格式
pub(super) fn marked(mut ids: Vec<String>) -> Vec<String> {
    for (i, id) in ids.iter_mut().enumerate() {
        if id == "|" {
            *id = format!("line:{i}")
        }
    }
    ids
}
pub(super) fn unmark(ids: &mut [String]) -> Option<String> {
    let mut selected = None;
    for (i, id) in ids.iter_mut().enumerate() {
        if id.starts_with("line:") {
            if id == "line:new" {
                selected = Some(format!("line:{i}"));
            }
            *id = "|".into();
        }
    }
    selected
}
// Windows 提供的动态项只保存用户调过的位置
fn move_item(
    ids: &mut Vec<String>,
    other: &mut Vec<String>,
    id: &str,
    to_other: bool,
    target: Option<&str>,
) {
    if target == Some(id) {
        return;
    }
    let external = external(id);
    let prev = if to_other { &*other } else { &*ids };
    let after = target.is_some_and(|t| {
        prev.iter()
            .position(|s| s == id)
            .zip(prev.iter().position(|s| s == t))
            .is_some_and(|(a, b)| a < b)
    });
    if external || !to_other {
        ids.retain(|s| s != id)
    }
    other.retain(|s| s != id);
    let destination = if to_other { other } else { ids };
    let at = target
        .and_then(|t| destination.iter().position(|s| s == t))
        .map(|i| i + usize::from(after))
        .or_else(|| destination.iter().position(|s| s == "more"))
        .unwrap_or(destination.len());
    destination.insert(at, id.to_owned())
}

impl Settings {
    pub(in crate::settings::menu) fn move_menu(
        &mut self,
        id: &str,
        to_other: bool,
        target: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if layout::leaf_parts(id).is_some() {
            self.arrange(
                &[id.to_owned()],
                if to_other {
                    arrange::Place::Remove
                } else {
                    arrange::Place::Before(target)
                },
                w,
                cx,
            );
            return;
        }
        self.move_menu_unscoped(id, to_other, target, w, cx);
    }
    pub(super) fn move_menu_unscoped(
        &mut self,
        id: &str,
        to_other: bool,
        target: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if ws.menu_programs.is_err()
            || ws.session_writer.is_none()
            || ws.windows_native_menu
            || (to_other && !movable(id))
            || self.catalog.programs.busy()
        {
            return;
        }
        let m = Model::new(ws, &self.catalog.studio);
        let mut ids = marked(m.all);
        if !(ids.iter().chain(&m.other).any(|k| k == id))
            || target == Some(id)
            || target.is_some_and(|t| {
                !if to_other { &m.other } else { &ids }
                    .iter()
                    .any(|k| k == t)
            })
            || target.is_none() && secondary(ws, id) == to_other
        {
            return;
        }
        let mut other = ws.menu_secondary.clone();
        if to_other && target.is_some() {
            // 仅记录此次移动经过的前缀, 不把其他动态命令固化为主菜单
            let upto = m
                .other
                .iter()
                .position(|s| Some(s.as_str()) == target)
                .unwrap_or(0);
            for entry in m.other.iter().take(upto + 1) {
                if !other.contains(entry) {
                    other.push(entry.clone())
                }
            }
        }
        move_item(&mut ids, &mut other, id, to_other, target);
        if ids.len() > layout::LIMIT || other.len() > layout::LIMIT {
            return;
        }
        let selected = if id.starts_with("line:") {
            ids.iter()
                .position(|k| k == id)
                .map(|i| format!("line:{i}"))
        } else {
            None
        };
        unmark(&mut ids);
        self.catalog
            .studio
            .select(selected.as_deref().unwrap_or(id));
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.apply(Change::MenuPlacement(ids, other), w, cx);
        cx.notify()
    }

    pub(super) fn separator(&mut self, remove: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if ws.menu_programs.is_err() || ws.session_writer.is_none() || ws.windows_native_menu {
            return;
        }
        let m = Model::new(ws, &self.catalog.studio);
        let mut ids = marked(m.all);
        let Some(at) = ids.iter().position(|k| k == &m.active) else {
            return;
        };
        if remove {
            if !m.active.starts_with("line:") {
                return;
            }
            ids.remove(at);
        } else {
            if ids.len() >= layout::LIMIT {
                return;
            }
            ids.insert(at + 1, "line:new".into());
        }
        let selection = unmark(&mut ids);
        self.catalog
            .studio
            .select(selection.as_deref().unwrap_or(""));
        self.catalog.search_changed();
        self.apply(Change::MenuOrder(ids), w, cx);
        cx.notify()
    }
    pub(super) fn group_entry(
        &mut self,
        id: &str,
        group: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if ws.menu_programs.is_err()
            || ws.session_writer.is_none()
            || ws.windows_native_menu
            || secondary(ws, id)
            || self.catalog.programs.busy()
        {
            return;
        }
        if !group.is_empty() && layout::group_name(group).is_none() {
            return;
        }
        if let Some(app) = layout::program_id(id) {
            self.program_update(app, programs::Update::Group(group.to_owned()), cx)
        } else if groups::groupable(id) && ws.menu_order.iter().any(|k| k == id) {
            let mut map = ws.menu_groups.clone();
            if group.is_empty() {
                map.remove(id);
            } else {
                map.insert(id.to_owned(), group.into());
            }
            let mut order = ws.menu_order.clone();
            groups::align(&mut order, &map);
            self.apply(Change::MenuTree(order, map), w, cx);
        } else {
            return;
        }
        self.catalog.studio.select(id);
        self.catalog.search_changed();
        cx.notify()
    }
    pub(super) fn placement(
        &self,
        ws: &Workspace,
        id: &str,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let opener = programs::command(ws, id).is_some_and(Command::opener);
        let only = opener
            && ws
                .menu_hides
                .get(filter::ALL_FILES)
                .is_some_and(|r| r.contains_key(id));
        let current = if only {
            2
        } else {
            usize::from(secondary(ws, id))
        };
        let editable = ws.session_writer.is_some() && !ws.windows_native_menu;
        stack().gap(px(5.)).children(
            [
                ("list", "XFM 主菜单"),
                ("menu-windows", "其他 Windows 操作"),
                ("application", "仅在打开方式中显示"),
            ]
            .into_iter()
            .take(if opener { 3 } else { 2 })
            .enumerate()
            .map(|(i, (glyph, t))| {
                let k = id.to_owned();
                let active = i == current;
                row()
                    .id(SharedString::from(format!("place-{id}-{i}")))
                    .h(px(32.))
                    .text_size(px(12.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.border)
                    .when(active, |d| {
                        d.bg(p.inactive_selected)
                            .border_color(p.accent)
                            .text_color(p.accent)
                    })
                    .when(!active && editable, |d| {
                        d.cursor_pointer()
                            .hover(move |h| h.bg(p.hover))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if i == 2 {
                                    let Some(owner) = this.owner.upgrade() else {
                                        return;
                                    };
                                    let label = name(owner.read(cx), &k);
                                    this.set_preview_rule(
                                        filter::ALL_FILES,
                                        &k,
                                        Some(&label),
                                        w,
                                        cx,
                                    );
                                } else {
                                    if only {
                                        this.set_preview_rule(filter::ALL_FILES, &k, None, w, cx);
                                    }
                                    this.move_menu(&k, i == 1, None, w, cx)
                                }
                            }))
                    })
                    .child(icon(glyph).size(px(14.)).text_color(p.accent))
                    .child(div().flex_1().truncate().child(tr(t)))
                    .child(
                        div()
                            .rounded_full()
                            .size(px(13.))
                            .border_1()
                            .border_color(p.muted)
                            .when(active, |d| {
                                d.border_color(p.accent)
                                    .bg(p.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(div().size(px(5.)).rounded_full().bg(p.canvas))
                            }),
                    )
            }),
        )
    }
    pub(super) fn add_opener(&self, ws: &Workspace, cx: &Context<Self>) -> Button {
        Button::new("studio-add")
            .small()
            .primary()
            .child(button_label("plus", tr("添加应用")))
            .disabled(
                self.catalog.programs.busy()
                    || ws.session_writer.is_none()
                    || ws.menu_programs.is_err(),
            )
            .on_click(cx.listener(|this, _, w, cx| this.begin_open_with(w, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_dragged_separator_moves() {
        let mut ids = marked(
            ["open", "|", "path", "|", "more"]
                .map(str::to_owned)
                .to_vec(),
        );
        move_item(&mut ids, &mut vec![], "line:3", false, Some("open"));
        unmark(&mut ids);
        assert_eq!(ids, ["|", "open", "|", "path", "more"]);
    }
    #[test]
    fn independent_placement_preserves_order_and_removes_duplicates() {
        let mut ids = ["open", OPEN_AS, "app:1", "source:bandizip", "more"]
            .map(str::to_owned)
            .to_vec();
        let mut other = Vec::new();
        for id in [OPEN_AS, "source:bandizip", "app:1"] {
            move_item(&mut ids, &mut other, id, true, None)
        }
        assert_eq!(other, [OPEN_AS, "source:bandizip", "app:1"]);
        assert_eq!(ids, ["open", OPEN_AS, "app:1", "more"]);
        move_item(
            &mut ids,
            &mut other,
            "source:bandizip",
            false,
            Some(OPEN_AS),
        );
        move_item(&mut ids, &mut other, OPEN_AS, false, Some("app:1"));
        assert_eq!(ids, ["open", "source:bandizip", "app:1", OPEN_AS, "more"]);
        assert_eq!(other, ["app:1"]);
    }
}
