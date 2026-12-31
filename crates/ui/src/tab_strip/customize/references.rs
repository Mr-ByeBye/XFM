//! 分组的注册记录按名称与工作区关联. 修改名称时只同步关联, 不重建标签或布局
use super::*;
use std::sync::Arc;
use xfm_core::{PaneState, WorkspaceLayout, Workspaces};

fn refers(layout: &WorkspaceLayout, name: &str) -> bool {
    layout.panes.iter().any(|pane| {
        pane.tabs.iter().any(|t| t.group == name)
            || pane.collapsed_groups.contains(name)
            || pane.line_groups.contains_key(name)
            || pane.tree_pins.contains(name)
    })
}

fn referenced(workspaces: &Workspaces, name: &str) -> bool {
    workspaces.saved.iter().any(|ws| refers(&ws.layout, name))
        || workspaces
            .previous
            .as_ref()
            .is_some_and(|layout| refers(layout, name))
}

fn update_pane(pane: &mut PaneState, old: &str, new: &str) {
    if let Some(line) = pane.line_groups.remove(old)
        && !new.is_empty()
    {
        pane.line_groups.insert(new.to_owned(), line);
    }
    for set in [&mut pane.tree_pins, &mut pane.collapsed_groups] {
        if set.remove(old) && !new.is_empty() {
            set.insert(new.to_owned());
        }
    }
    if new.is_empty() {
        pane.group_last
            .retain(|&i| pane.tabs.get(i).is_some_and(|t| t.group != old));
    }
    for t in &mut pane.tabs {
        if t.group == old {
            t.group = new.to_owned();
            if new.is_empty() {
                t.group_member = None;
            }
        }
    }
}

impl Workspace {
    pub(crate) fn group_shared(&self, id: PaneId, name: &str) -> bool {
        let other = self.pane(id.other());
        other.tabs.iter().any(|t| t.group == name)
            || other.collapsed_groups.contains(name)
            || referenced(&self.workspaces, name)
    }

    pub(super) fn rename_group_members(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        self.group_peek = None;
        if referenced(&self.workspaces, old) {
            let spaces = Arc::make_mut(&mut self.workspaces);
            for layout in spaces
                .saved
                .iter_mut()
                .map(|ws| &mut ws.layout)
                .chain(spaces.previous.iter_mut())
            {
                for pane in &mut layout.panes {
                    update_pane(pane, old, new);
                }
            }
        }
        for pane in &mut self.panes[..2] {
            pane.line.rename(old, new);
            if let Some(closed) = &pane.closed_batch {
                closed.rename_group(old, new);
            }
            if pane.collapsed_groups.remove(old) && !new.is_empty() {
                pane.collapsed_groups.insert(new.to_owned());
            }
            for tab in &mut pane.tabs {
                if tab.group == old {
                    tab.group = new.to_owned();
                    if new.is_empty() {
                        tab.group_member = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::{LineGroup, TabState};
    #[test]
    fn workspace_group_rename_and_removal_only_change_membership() {
        let tab = TabState {
            group: "A".into(),
            group_member: Some(8),
            path: "unchanged".into(),
            split_pair: Some((5, true)),
            locked: true,
            ..Default::default()
        };
        let mut pane = PaneState {
            tabs: vec![
                tab.clone(),
                TabState {
                    group: "B".into(),
                    ..Default::default()
                },
            ],
            group_last: vec![0, 1],
            ..Default::default()
        };
        pane.collapsed_groups.insert("A".into());
        pane.tree_pins.insert("A".into());
        pane.line_groups.insert(
            "A".into(),
            LineGroup {
                last: 0,
                pinned: true,
                folded: false,
            },
        );
        update_pane(&mut pane, "A", "Renamed");
        assert!(
            pane.line_groups["Renamed"].pinned
                && pane.collapsed_groups.contains("Renamed")
                && pane.tree_pins.contains("Renamed")
        );
        assert_eq!(
            pane.tabs[0],
            TabState {
                group: "Renamed".into(),
                ..tab.clone()
            }
        );
        assert_eq!(pane.group_last, [0, 1]);
        update_pane(&mut pane, "Renamed", "");
        assert!(
            pane.line_groups.is_empty()
                && pane.tree_pins.is_empty()
                && pane.collapsed_groups.is_empty()
        );
        assert_eq!(
            pane.tabs[0],
            TabState {
                group: String::new(),
                group_member: None,
                ..tab
            }
        );
        assert_eq!(pane.tabs[1].group, "B");
        assert_eq!(pane.group_last, [1]);
    }
}
