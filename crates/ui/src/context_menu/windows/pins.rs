//! 只保存扩展的名称或模板和分组, 每次弹出都重新绑定当前选择的 Shell 命令.
use super::*;
use xfm_platform::menu_label_key as key;

pub(super) const GROUP: u32 = priority::END;
pub(super) const MANAGE: u32 = GROUP + (layout::LIMIT + xfm_core::menu_apps::LIMIT) as u32;
pub(super) const CASCADE: u32 = MANAGE + 1;
pub(super) fn is_group(id: u32) -> bool {
    (GROUP..MANAGE).contains(&id)
}

pub(super) struct Edit {
    id: String,
    choices: Vec<Change>,
}
enum Change {
    Pin,
    Remove,
    Group(String),
    Ungroup,
}

fn group_for(row: &Row) -> Option<u32> {
    if let Action::Branch(id) = row.action
        && is_group(id)
    {
        Some(id)
    } else {
        None
    }
}
fn unavailable(r: &Row) -> bool {
    !r.enabled
        && (r.binding.as_deref().is_some_and(|k| k.starts_with("ext:")) || group_for(r).is_some())
}

// 同一层按原序保留选中项, 不把按键或鼠标松开交给顶替旧位置的命令.
pub(super) fn compact(rows: &mut Vec<Row>, selected: &mut Option<usize>) -> bool {
    if !rows.iter().any(unavailable) {
        return false;
    }
    let mut prev = true;
    let mut last = 0;
    let mut next = None;
    let mut index = 0;
    rows.retain(|r| {
        let keep = !unavailable(r) && (!r.line() || !prev);
        if keep {
            if *selected == Some(index) {
                next = Some(last);
            }
            last += 1;
            prev = r.line();
        }
        index += 1;
        keep
    });
    if rows.last().is_some_and(Row::line) {
        rows.pop();
    }
    *selected = next.filter(|i| *i < rows.len());
    true
}

impl Popup {
    pub(super) fn add_grouped(&mut self, root: &mut Vec<Row>, name: &str, item: Row) {
        let id = root
            .iter()
            .find_map(|r| group_for(r).filter(|_| r.label == name))
            .unwrap_or_else(|| {
                let id = GROUP + self.group_count;
                self.group_count += 1;
                let mut r = Row::new(name, Action::Branch(id));
                r.enabled = false;
                r.icon = "menu-submenu";
                root.push(r);
                id
            });
        self.branches.entry(id).or_default().push(item);
    }
    pub(super) fn refresh_groups(&mut self) {
        if self.group_count == 0 {
            return;
        }
        for r in &mut self.root {
            if let Some(id) = group_for(r)
                && let Some(items) = self.branches.get_mut(&id)
            {
                r.enabled = self.routes.contains_key(&id) || items.iter().any(|r| r.enabled);
                access::assign(items, &[]);
            }
        }
    }
    // 子菜单分开绑定, 只在各层首次显示前压缩
    pub(super) fn hide_unavailable(&mut self) {
        compact(&mut self.root, &mut self.levels[0].selected);
    }
}

fn pin_target(p: &Popup, id: u32, i: usize) -> Option<(String, bool)> {
    let r = p.rows(id).get(i)?;
    if let Some(k) = r
        .binding
        .as_ref()
        .filter(|id| layout::extension_name(id).is_some() || layout::leaf_parts(id).is_some())
    {
        return Some((k.clone(), true));
    }
    if matches!(r.action, Action::Branch(OTHER_EXTENSIONS | OPEN_WITH)) {
        return None;
    }
    if !r.enabled || !matches!(r.action, Action::Shell(_) | Action::Branch(_)) {
        return None;
    }
    let top = matches!(id, 0 | OTHER_EXTENSIONS | ROOT);
    let name = key(&r.label);
    let tag = if matches!(r.action, Action::Branch(_)) {
        if !top {
            return None;
        }
        format!("branch:{}", r.label)
    } else {
        let parent = if top {
            String::new()
        } else if is_quick(id) && priority::base(id) == id {
            p.cascade_name(id)?
        } else {
            let mut matches = p.rows(0).iter().chain(p.rows(OTHER_EXTENSIONS)).chain(&p.root)
                .filter(|entry| matches!(entry.action, Action::Branch(child) if p.resolved(child) == id));
            let entry = matches.next()?;
            if matches.next().is_some() || !(0x10001..QUICK).contains(&id) {
                return None;
            }
            entry.label.clone()
        };
        let (scope, stem) = match &p.hit {
            None => ("@", p.dir.file_name()),
            Some(hit) if hit.kind == Kind::Directory => ("/", hit.path.file_name()),
            Some(hit) => (hit.path.extension()?.to_str()?, hit.path.file_stem()),
        };
        let label = match stem.and_then(|s| s.to_str()).filter(|s| !s.is_empty()) {
            Some(s) if s.chars().count() >= 3 || r.label.contains(&format!("{s}\\")) => {
                r.label.replace(s, "XFM Sample")
            }
            _ => r.label.clone(),
        };
        layout::leaf_id(&parent, &label, &r.verb, scope)?
    };
    if name.is_empty()
        || tag.len() > 512
        || r.label.starts_with("XFM - ")
        || layout::builtin(&r.label)
        || p.rows(if id == ROOT { 0 } else { id })
            .iter()
            .filter(|x| key(&x.label) == name)
            .count()
            != 1
    {
        return None;
    }
    Some((tag, false))
}

impl Workspace {
    pub(super) fn edit_pin_menu(&mut self, n: usize, i: usize, w: &Window, cx: &mut Context<Self>) {
        let Some(p) = self.menus.open.as_mut() else {
            return;
        };
        let Some(l) = p.levels.get(n) else { return };
        let Some((id, pinned)) = pin_target(p, l.id, i) else {
            return;
        };
        let mut entries = Vec::new();
        let mut choices = Vec::new();
        let mut add = |label: String, change: Change| {
            entries.push(Row::new(label, Action::EditPin(choices.len())));
            choices.push(change);
        };
        if pinned {
            add(tr("取消固定").into(), Change::Remove);
            if self.menu_groups.contains_key(&id) {
                add(tr("移出分组").into(), Change::Ungroup);
            }
        } else {
            if layout::order(&self.menu_order).len() >= layout::LIMIT
                || self.menu_order.contains(&id)
                || self.menu_order.iter().any(|k| {
                    layout::extension_name(k).is_some_and(|s| {
                        layout::extension_name(&id).is_some_and(|name| key(s) == key(name))
                    })
                })
            {
                return;
            }
            add(tr("固定到主菜单").into(), Change::Pin);
        }
        let mut seen = HashSet::new();
        for item in &self.menu_order {
            if !id.starts_with("branch:")
                && let Some(group) = self
                    .menu_groups
                    .get(item)
                    .and_then(|s| layout::group_name(s))
                && seen.insert(group)
                && !self.menu_groups.get(&id).is_some_and(|s| s == group)
            {
                add(
                    format!("{} · {}", tr("加入分组"), group),
                    Change::Group(group.into()),
                );
            }
        }
        access::assign(&mut entries, &[]);
        p.edit = Some(Edit { id, choices });
        p.branches.insert(MANAGE, entries);
        p.hover_task = None;
        p.hover = None;
        p.levels.truncate(n + 1);
        p.levels[n].selected = Some(i);
        p.push(MANAGE, p.anchor(n + 1), w);
        cx.notify()
    }

    pub(super) fn update_pin(
        &mut self,
        edit: Edit,
        index: usize,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(choice) = edit.choices.get(index) else {
            return;
        };
        let mut list = layout::order(&self.menu_order);
        let id = edit.id;
        if matches!(choice, Change::Remove) {
            list.retain(|s| s != &id);
            self.menu_groups.remove(&id);
        } else {
            if !list.contains(&id) {
                if list.len() >= layout::LIMIT {
                    return;
                }
                let i = list
                    .iter()
                    .position(|s| matches!(s.as_str(), "more" | "win:inline"))
                    .unwrap_or(list.len());
                list.insert(i, id.clone());
            }
            if let Change::Group(group) = choice {
                self.menu_groups.insert(id, group.clone());
            } else {
                self.menu_groups.remove(&id);
            }
        }
        self.menu_order = list;
        self.remember(w);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(name: &str, enabled: bool) -> Row {
        let mut r = Row::new(name, Action::Shell(100));
        r.enabled = enabled;
        r.binding = Some(format!("ext:{name}"));
        r
    }

    #[test]
    fn missing_extensions_and_empty_groups_do_not_leave_separators() {
        let mut empty = Row::new("Unavailable", Action::Branch(GROUP));
        empty.enabled = false;
        let mut rows = vec![
            ext("Missing", false),
            Row::separator(),
            ext("Archive", true),
            Row::separator(),
            empty,
            Row::separator(),
            Row::disabled("Paste"),
            Row::separator(),
            ext("Unpack", false),
        ];
        let mut selected = Some(6);
        assert!(compact(&mut rows, &mut selected));
        assert_eq!(rows.len(), 3);
        assert_eq!(selected, Some(2));
        assert_eq!(rows[2].label, "Paste");
        assert!(rows[1].line());
        assert!(!compact(&mut rows, &mut selected));
    }

    #[test]
    fn losing_a_highlighted_extension_does_not_select_its_neighbor() {
        let mut rows = vec![ext("Old", false), ext("Next", true)];
        let mut selected = Some(0);
        assert!(compact(&mut rows, &mut selected));
        assert_eq!(selected, None);
        assert_eq!(rows[0].label, "Next");
    }

    #[test]
    fn group_ids_do_not_overlap_windows_or_early_commands() {
        assert!(!is_group(QUICK * 2 - 1));
        assert!(is_group(GROUP + 127));
        assert!(!is_group(MANAGE));
        for id in [GROUP, MANAGE, ROOT, TERMINAL, SORT, PANES, VIEW] {
            assert!(!is_quick(id));
        }
    }

    #[test]
    fn group_labels_are_bounded_single_line_text() {
        assert_eq!(layout::group_name("  Bandizip  "), Some("Bandizip"));
        assert!(layout::group_name("   ").is_none());
        assert!(layout::group_name("Group\nName").is_none());
        assert!(layout::group_name(&"组".repeat(32)).is_some());
        assert!(layout::group_name(&"组".repeat(33)).is_none());
    }
}
