use super::*;
use std::collections::HashSet;
pub(super) fn group<'a>(ws: &'a Workspace, id: &str) -> Option<&'a str> {
    if let Some(app) = programs::command(ws, id) {
        return (!app.pinned
            && !app.group.is_empty()
            && !(cfg!(windows) && app.opener() && app.group == "打开方式"))
            .then(|| app.group_label());
    }
    ws.menu_groups
        .get(id)
        .filter(|s| !s.starts_with("@mac:"))
        .and_then(|s| layout::group_name(s))
}
pub(super) fn markers(ws: &Workspace, ids: Vec<String>) -> Vec<String> {
    let mut known = ids
        .iter()
        .filter_map(|s| layout::marker(s).map(str::to_owned))
        .collect::<HashSet<_>>();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(g) = group(ws, &id)
            && known.insert(g.to_owned())
        {
            out.push(format!("group:{g}"))
        }
        out.push(id);
    }
    out
}
#[cfg(target_os = "macos")]
pub(super) fn provider<'a>(ws: &'a Workspace, id: &str) -> Option<&'a std::path::Path> {
    if let Some(g) = layout::marker(id) {
        let mut members = ws
            .menu_order
            .iter()
            .filter(|s| layout::marker(s).is_none() && group(ws, s) == Some(g));
        let path = provider(ws, members.next()?)?;
        return members
            .all(|k| provider(ws, k) == Some(path))
            .then_some(path);
    }
    if let Some(app) = programs::command(ws, id) {
        return Some(&app.program);
    }
    if let Some(name) = layout::extension_name(id) {
        return ws.mac_app_paths.get(name).map(|p| p.as_path());
    }
    ws.mac_file_services.get(id).map(|p| p.as_path())
}
pub(super) fn tree(plan: &mut Plan, ws: &Workspace, opened: &HashSet<String>, disabled: &[bool]) {
    #[cfg(windows)]
    let _ = disabled;
    let list = std::mem::take(&mut plan.visible);
    for &i in &list {
        let id = &plan.ids[i];
        if group(ws, id).is_some() {
            continue;
        }
        plan.visible.push(i);
        if !opened.contains(id) {
            continue;
        }
        #[cfg(target_os = "macos")]
        if id == "mac-open-with" {
            let start = plan.visible.len();
            plan.visible
                .extend(plan.ids.iter().enumerate().filter_map(|(j, k)| {
                    let name = layout::extension_name(k)?;
                    (plan.implicit.contains(k) && ws.mac_app_paths.contains_key(name)).then_some(j)
                }));
            if !disabled.is_empty() {
                plan.visible[start..].sort_by_key(|&j| disabled[j]);
            }
        }

        if let Some(g) = layout::marker(id) {
            plan.visible.extend(
                list.iter()
                    .copied()
                    .filter(|&j| group(ws, &plan.ids[j]) == Some(g)),
            );
        }
    }
}
impl Settings {
    pub(super) fn group_drop(
        &mut self,
        plan: &Plan,
        from: &Drag,
        to: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(owner) = self.owner.upgrade() else {
            return true;
        };
        let ws = owner.read(cx);
        let id = &from.id;
        let target = &plan.ids[to];
        let dest = layout::marker(target).or_else(|| group(ws, target));
        if let Some(k) = layout::program_id(id)
            && dest != group(ws, id)
        {
            let group = dest.map(str::to_owned);
            self.program_update(
                k,
                programs::Update::Group(dest.unwrap_or_default().into()),
                cx,
            );
            if let Some(g) = group {
                self.catalog.opened.insert(format!("group:{g}"));
            }
            return true;
        }
        #[cfg(target_os = "macos")]
        if target == "mac-open-with" && layout::extension_name(id).is_some() {
            if !plan.implicit(from.index) {
                self.edit_order(Edit::Pin(from.index), w, cx)
            }
            return true;
        }
        if plan.implicit(to) {
            return true;
        }
        if layout::marker(id).is_some() && group(ws, target).is_some() {
            return true;
        }
        if from.index == to || !groups::groupable(id) || dest.is_none() && group(ws, id).is_none() {
            return false;
        }
        let mut order = plan
            .ids
            .iter()
            .filter(|k| *k == id || !plan.implicit.contains(*k))
            .cloned()
            .collect::<Vec<_>>();
        if order.len() > layout::LIMIT {
            self.catalog.editor.limit = true;
            cx.notify();
            return true;
        }
        let mut groups = ws.menu_groups.clone();
        groups.remove(id);
        order.retain(|k| k != id);
        if let Some(g) = dest {
            groups.insert(id.clone(), g.into());
            self.catalog.opened.insert(format!("group:{g}"));
        }
        let pos = if layout::marker(target).is_some() {
            order.len()
        } else {
            order
                .iter()
                .position(|k| k == target)
                .map_or(order.len(), |i| i + usize::from(from.index < to))
        };
        order.insert(pos, id.clone());
        groups::align(&mut order, &groups);
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.catalog.editor.at = None;
        let reveal = plan.implicit(from.index) && plan.hidden(id);
        self.apply(Change::MenuTree(order, groups), w, cx);
        if reveal {
            self.transfer(true, label(id), w, cx);
        }
        cx.notify();
        true
    }
}
