//! 按下右键时获取本次选区的原生菜单. 同一次查询同时服务于一级, 分组和其他 Windows 操作
use super::*;
use xfm_platform::{ShellRow, shell_caption};

pub(super) fn applies(
    paths: &[PathBuf],
    dir: bool,
    title: &str,
    scope: &str,
    verified: bool,
) -> bool {
    !paths.is_empty()
        && !matches!(scope, "@" | "#")
        && !(paths.len() > 1 && title.contains("XFM Sample"))
        && (scope == "*"
            || verified
            || if dir {
                scope == "/" && paths.len() == 1
            } else {
                paths
                    .iter()
                    .all(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case(scope)))
            })
}

pub(super) struct Link {
    id: String,
    origin: Option<u64>,
    parent: String,
    label: String,
    verb: String,
    pub child: Option<u32>,
    pub(super) full: Option<u32>,
}

fn resolve(label: &str, verb: &str, rows: &[ShellRow]) -> Option<u32> {
    let mut matches = rows.iter().filter(|r| {
        !r.submenu
            && r.id % QUICK > 0
            && r.id % QUICK < 0x10000
            && r.verb.eq_ignore_ascii_case(verb)
            && shell_caption(&r.label) == label
    });
    let row = matches.next()?;
    (row.enabled && matches.next().is_none()).then_some(row.id)
}

fn render_label(title: &str, path: &Path, folder: bool) -> Option<String> {
    if !title.contains("XFM Sample") {
        return Some(title.to_owned());
    }
    let stem = if folder {
        path.file_name()
    } else {
        path.file_stem()
    }?
    .to_str()?;
    Some(title.replace("XFM Sample", stem))
}

fn unique_child(parent: &str, rows: &[ShellRow]) -> Option<u32> {
    let mut same = rows
        .iter()
        .filter(|r| shell_caption(&r.label).eq_ignore_ascii_case(parent));
    let child = same.next()?;
    (same.next().is_none() && child.submenu && child.enabled && child.id % QUICK > 0x10000)
        .then_some(child.id)
}

impl Popup {
    pub(super) fn shortcut_row(
        &mut self,
        id: &str,
        dir: bool,
        blank: bool,
        origin: Option<u64>,
    ) -> Option<Row> {
        let (parent, title, verb, scope) = layout::leaf_parts(id)?;
        let path = if self.drive {
            if scope != "#" {
                return None;
            }
            self.paths.first()?
        } else if blank {
            if scope != "@" {
                return None;
            }
            &self.dir
        } else {
            let path = self.paths.first()?;
            if !applies(&self.paths, dir, title, scope, origin.is_some()) {
                return None;
            }
            path
        };
        if self.paths.len() > 1 && title.contains("XFM Sample") {
            return None;
        }
        let label = render_label(title, path, dir || blank)?;
        let mut row = Row::new(label.clone(), Action::Shortcut(self.shortcuts.len()));
        row.binding = Some(id.to_owned());
        row.icon = "menu-windows";
        self.shortcuts.push(Link {
            origin,
            id: id.to_owned(),
            parent: parent.into(),
            label,
            verb: verb.into(),
            child: None,
            full: None,
        });
        Some(row)
    }

    pub(super) fn cascade_name(&self, route: u32) -> Option<String> {
        self.root
            .iter()
            .find(|r| native::slot(r) == Some(route))
            .map(|r| r.label.clone())
    }

    pub(super) fn bind_shortcuts(
        &mut self,
        route: u32,
        parent: u32,
        rows: &[ShellRow],
        cache: &mut std::collections::BTreeMap<String, u64>,
    ) {
        let source = priority::leaf(route)
            .then(|| self.origins[((route - priority::LEAF) / QUICK) as usize]);
        let mirror = if route == 0 && parent != 0 {
            self.native
                .as_ref()
                .and_then(|batch| layout::mirrored_source(&batch.root, rows))
        } else {
            None
        };
        for link in &mut self.shortcuts {
            if source.is_some() && source != link.origin.map(|v| v & !layout::FLAT) {
                continue;
            }
            let flattened = source.is_some()
                && link.origin.is_some_and(|v| v & layout::FLAT != 0)
                && rows.iter().any(|r| r.origin == source);
            let found = if parent == 0 && !link.parent.is_empty() && !flattened {
                link.child = unique_child(&link.parent, rows);
                link.child
            } else if parent == 0 && (link.parent.is_empty() || flattened)
                || link.child == Some(route + parent)
            {
                link.full = resolve(&link.label, &link.verb, rows);
                link.full
            } else {
                continue;
            };
            if !flattened
                && let Some(id) = found
                && let Some(origin) =
                    mirror.or_else(|| rows.iter().find(|r| r.id == id).and_then(|r| r.origin))
            {
                cache.insert(link.id.clone(), origin);
            }
        }
    }

    // 一个来源只保留一个执行会话, 仅查询固定单项实际依赖的子菜单.
    // 无关菜单不进入首帧, 也不能占用其他 Windows 操作的完整菜单会话
    pub(super) fn receive_leaves(&mut self, route: u32, parent: u32) {
        if self.routes.get(&ROOT) != Some(&priority::LEAF) {
            return;
        }
        self.awaiting.retain(|id| *id != route + parent);
        if parent == 0 {
            for child in self
                .shortcuts
                .iter()
                .filter_map(|l| l.child)
                .filter(|&id| priority::base(id) == route)
            {
                if self.requested.insert(child) && self.dispatch(child) {
                    self.awaiting.push(child);
                }
            }
        }
        if self.awaiting.is_empty() {
            self.routes.remove(&ROOT);
            self.feedback = None;
        }
    }

    // 只在首帧前转交当前会话的编号. 超时或失败时不显示候选项, 晚到的命令仍可从原生入口使用
    pub(super) fn finish_shortcuts(&mut self) {
        if self.shortcuts.is_empty() {
            return;
        }
        let links = std::mem::take(&mut self.shortcuts);
        let bind = |rows: &mut Vec<Row>| {
            rows.retain_mut(|r| {
                let Action::Shortcut(i) = r.action else {
                    return true;
                };
                let Some(command) = links[i].full else {
                    return false;
                };
                r.action = Action::Shell(command);
                true
            });
        };
        bind(&mut self.root);
        for group in pins::GROUP..pins::GROUP + self.group_count {
            if let Some(items) = self.branches.get_mut(&group) {
                bind(items);
            }
        }
        self.root = layout::clip(std::mem::take(&mut self.root));
        self.refresh_groups();
        for link in &links {
            let container = link.child.unwrap_or(0);
            let Some(command) = link.full else { continue };
            let Some(rows) = self.branches.get_mut(&container) else {
                continue;
            };
            let size = rows.len();
            rows.retain(|r| !matches!(r.action, Action::Shell(id) if id == command));
            if size == rows.len() {
                continue;
            }
            *rows = layout::clip(std::mem::take(rows));
            if rows.is_empty() {
                rows.push(Row::disabled(tr("没有可用的扩展命令")));
                if container != 0
                    && let Some(root) = self.branches.get_mut(&0)
                {
                    root.retain(|r| !matches!(r.action,Action::Branch(id) if id==container));
                    *root = layout::clip(std::mem::take(root));
                    if root.is_empty() {
                        root.push(Row::disabled(tr("没有可用的扩展命令")));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cross_format_source_keeps_scope_boundaries_and_dynamic_selection_safe() {
        let files = [PathBuf::from("one.zip"), PathBuf::from("two.rar")];
        assert!(!applies(&files, false, "Title", "zip", false));
        assert!(applies(&files, false, "Title", "zip", true));
        assert!(!applies(&files, false, "XFM Sample", "*", true));
        assert!(!applies(&files, false, "Title", "@", true));
        assert!(applies(&files[..1], false, "Title", "zip", false));
        let second = priority::LEAF + QUICK;
        let mut parent = item(second + 0x10001, "Tools", "");
        parent.submenu = true;
        assert_eq!(unique_child("Tools", &[parent]), Some(second + 0x10001));
        assert_eq!(
            resolve("Pack", "pack", &[item(second + 2, "Pack", "pack")]),
            Some(second + 2)
        );
    }
    fn item(id: u32, title: &str, verb: &str) -> ShellRow {
        ShellRow {
            origin: None,
            id,
            label: title.into(),
            verb: verb.into(),
            submenu: false,
            enabled: true,
            checked: false,
        }
    }
    #[test]
    fn shortcut_matches_current_selection_and_never_uses_a_saved_offset() {
        let id = layout::leaf_id("Example", "Extract XFM Sample\\", "", "ZIP").unwrap();
        let (_, title, verb, scope) = layout::leaf_parts(&id).unwrap();
        assert_eq!(scope, "*");
        assert!(
            layout::order(&[id.clone(), id.clone()])
                .iter()
                .filter(|k| k.starts_with("leaf:"))
                .eq([&id])
        );
        let label = render_label(title, Path::new("New.name.zip"), false).unwrap();
        let rows = [
            item(1, "Extract old\\", ""),
            item(4, "Extract New.name\\(&E)", ""),
        ];
        assert_eq!(resolve(&label, verb, &rows), Some(4));
        assert_eq!(
            resolve(&label, verb, &[item(10, &label, ""), item(11, &label, "")]),
            None
        );
        assert_eq!(resolve(&label, verb, &[item(10, &label, "delete")]), None);
        assert_eq!(resolve(&label, "edit", &[item(10, &label, "print")]), None);
        assert_eq!(layout::leaf_id("Fake", "test", "delete", "zip"), None);
        assert_eq!(layout::leaf_id("A|B", "test", "", "zip"), None);
    }
    #[test]
    fn only_one_enabled_parent_and_one_enabled_child_can_be_promoted() {
        let mut group = item(0x10002, "Example", "");
        group.submenu = true;
        assert_eq!(
            unique_child("Example", std::slice::from_ref(&group)),
            Some(group.id)
        );
        assert_eq!(unique_child("Example", &[group.clone(), group]), None);
        let mut disabled = item(5, "View", "view");
        disabled.enabled = false;
        assert_eq!(resolve("View", "view", &[disabled]), None);
    }
}
