use super::*;

pub(super) struct Item {
    pub id: String,
    pub text: String,
    pub branch: bool,
}
impl Item {
    fn new(ws: &Workspace, id: &str) -> Self {
        let branch = matches!(
            id,
            "more" | OPEN_AS | "terminal" | "transfer" | "sort" | "view"
        ) || id.starts_with("branch:")
            || layout::source_handler(id).is_some();
        Self {
            id: id.into(),
            text: name(ws, id),
            branch,
        }
    }
    fn line() -> Self {
        Self {
            id: "|".into(),
            text: String::new(),
            branch: false,
        }
    }
}
pub(super) fn children(
    ws: &Workspace,
    state: &State,
    model: &Model,
    path: &std::path::Path,
    id: &str,
) -> Vec<Item> {
    let mut list = Vec::new();
    let mut seen = HashSet::new();
    if id == "more" {
        for entry in &model.other {
            if !model.visible(ws, entry, path) || state.sample.exhausted(entry, &model.all) {
                continue;
            }
            if external(entry) {
                let Some((_, name)) = state.sample.entries.iter().find(|(s, _)| s == entry) else {
                    continue;
                };
                let mut item = Item::new(ws, entry);
                item.text = name.clone();
                list.push(item)
            } else {
                list.push(Item::new(ws, entry))
            }
        }
        return list;
    }
    if id == OPEN_AS {
        for app in programs::configured(ws).iter().filter(|c| {
            c.opener()
                && c.matches(
                    &[Target {
                        path,
                        folder: false,
                    }],
                    false,
                )
        }) {
            if seen.insert(key(app.app_name())) {
                list.push(Item {
                    id: format!("app:{}", app.id),
                    text: app.app_name().into(),
                    branch: false,
                });
            }
        }
    }
    if let Some(values) = state.sample.children.get(id) {
        for child in values {
            let text = &child.label;
            if child.id.as_ref().is_some_and(|k| model.all.contains(k)) {
                continue;
            }
            if id == OPEN_AS
                && (model.scoped.has(filter::SYSTEM_CHOICES) || !seen.insert(key(text)))
            {
                continue;
            }
            list.push(Item {
                id: child.id.clone().unwrap_or_else(|| "system".into()),
                text: text.clone(),
                branch: false,
            })
        }
    } else if let Some(group) = id.strip_prefix("group:") {
        for entry in &model.all {
            if group_of(ws, entry) == Some(group)
                && model.visible(ws, entry, path)
                && !secondary(ws, entry)
            {
                list.push(Item::new(ws, entry));
            }
        }
    }
    if id == OPEN_AS {
        if let Some((_, label)) = state.sample.entries.iter().find(|(s, _)| s == OPEN_AS)
            && !state.sample.children.contains_key(id)
            && !model.scoped.has(filter::SYSTEM_CHOICES)
            && model.scoped.choice_visible(label)
            && seen.insert(key(label))
        {
            list.push(Item {
                id: "system".into(),
                text: label.clone(),
                branch: false,
            })
        }
        {
            list.sort_by_key(|item| {
                groups::hidden(
                    &ws.menu_hides,
                    state.extension(),
                    &groups::choice_key(&item.text),
                )
            });
            if !list.is_empty() {
                list.push(Item::line())
            }
            list.push(Item {
                id: "manage".into(),
                text: tr("管理打开方式...").into(),
                branch: false,
            });
        }
    }
    list
}
pub(super) fn group_of<'a>(ws: &'a Workspace, id: &str) -> Option<&'a str> {
    if let Some(cmd) = programs::command(ws, id) {
        return (!cmd.pinned
            && !cmd.group.is_empty()
            && !(cmd.opener() && cmd.group == "打开方式"))
            .then(|| cmd.group_label());
    }
    ws.menu_groups.get(id).map(String::as_str)
}
fn roots(ws: &Workspace, s: &State, model: &Model, path: &std::path::Path) -> Vec<Item> {
    let mut rows: Vec<Item> = vec![];
    let mut groups = HashSet::new();
    for (index, entry) in model.all.iter().enumerate() {
        if let Some(group) = layout::marker(entry) {
            if groups.insert(group) {
                rows.push(Item {
                    id: entry.clone(),
                    text: group.into(),
                    branch: true,
                });
            }
            continue;
        }
        if secondary(ws, entry)
            || !model.visible(ws, entry, path)
            || s.sample.exhausted(entry, &model.all)
        {
            continue;
        }
        if let Some(label) = layout::extension_name(entry)
            && (layout::builtin(label)
                || !s
                    .sample
                    .entries
                    .iter()
                    .any(|(_, item)| key(item) == key(label)))
        {
            continue;
        }
        if entry == "|" {
            if rows.last().is_some_and(|r| !r.id.starts_with("line:")) {
                rows.push(Item {
                    id: format!("line:{index}"),
                    ..Item::line()
                })
            }
            continue;
        }
        if let Some(group) = group_of(ws, entry) {
            if groups.insert(group) {
                rows.push(Item {
                    id: format!("group:{group}"),
                    text: group.into(),
                    branch: true,
                });
            }
        } else {
            let mut item = Item::new(ws, entry);
            if let Some((_, label)) = s.sample.entries.iter().find(|(k, _)| k == entry) {
                item.text = label.clone();
            }
            match (model.scene, entry.as_str()) {
                (Scope::Blank, "favorite") => item.text = tr("收藏当前目录").into(),
                (Scope::Blank, "path") => item.text = tr("复制当前目录路径").into(),
                (Scope::Folder, "paste") => item.text = tr("粘贴到此文件夹").into(),
                _ => {}
            }
            rows.push(item)
        }
    }
    if rows.last().is_some_and(|r| r.id.starts_with("line:")) {
        rows.pop();
    }
    rows
}

pub(super) struct Stage {
    pub roots: Vec<Item>,
    sub: Vec<Item>,
    anchor: String,
    pub(super) selection: String,
    pub compact: bool,
}
impl Stage {
    pub(super) fn new(ws: &Workspace, s: &State, m: &Model, compact: bool) -> Self {
        let file = sample_name(s.extension());
        let path = std::path::Path::new(&file);
        let roots = roots(ws, s, m, path);
        let exists = |id: &str| roots.iter().any(|r| r.id == id);
        let mut selection = m.active.clone();
        let group = group_of(ws, &selection).map(|g| format!("group:{g}"));
        let mut anchor = selection.clone();
        if !exists(&selection) {
            if programs::command(ws, &selection).is_some_and(Command::opener)
                && m.scoped.has(&selection)
                && exists(OPEN_AS)
            {
                anchor = OPEN_AS.into()
            } else if secondary(ws, &selection) && exists("more") && m.other.contains(&selection) {
                anchor = "more".into();
            } else if let Some(g) = group.filter(|g| exists(g)) {
                anchor = g;
            } else if s.active.is_empty()
                || !(m.scoped.has(&selection) || programs::command(ws, &selection).is_some())
            {
                selection = roots.first().map(|r| r.id.clone()).unwrap_or_default();
                anchor = selection.clone();
            }
        }
        let mut branch = anchor.clone();
        if anchor == "more"
            && selection != anchor
            && (selection == OPEN_AS || s.sample.children.contains_key(&selection))
        {
            branch = selection.clone()
        }
        let sub = children(ws, s, m, path, &branch);
        Self {
            compact,
            roots,
            sub,
            anchor,
            selection,
        }
    }
    pub(super) fn neighbor(&self, down: bool) -> Option<String> {
        if self.anchor == OPEN_AS && self.selection != self.anchor {
            return None;
        }
        let rows = if self.selection == self.anchor {
            &self.roots
        } else {
            &self.sub
        };
        let i = rows.iter().position(|r| r.id == self.selection)?;
        let r = rows.get(if down { i + 1 } else { i.checked_sub(1)? })?;
        (!r.id.starts_with("group:") && r.id != "system").then(|| r.id.clone())
    }
    pub(super) fn can_insert(&self) -> bool {
        self.roots
            .iter()
            .position(|r| r.id == self.selection)
            .is_some_and(|i| {
                !self.selection.starts_with("line:")
                    && !self.selection.starts_with("group:")
                    && self
                        .roots
                        .get(i + 1)
                        .is_some_and(|r| !r.id.starts_with("line:"))
            })
    }
}
