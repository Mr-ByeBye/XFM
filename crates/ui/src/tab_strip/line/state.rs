use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use xfm_core::{LineGroup, TabLayout, ViewOptions};

type Groups = BTreeMap<String, LineGroup>;

/// 运行期间按标签 ID 记忆, 只有保存和恢复时才和会话中的下标互转
#[derive(Default)]
pub(crate) struct State {
    pub(in crate::tab_strip) groups: Groups,
    dirty: bool,
    observed: Option<usize>,
    single: Option<bool>,
    temporary: bool,
    // 树形和双层共用查找入口, 记忆最近成员时不改写横排的折叠和固定状态
    finder_last: HashMap<String, usize>,
    finder_observed: Option<usize>,
    pub(crate) tree_pins: BTreeSet<String>,
    tree_single: Option<bool>,
}

impl State {
    pub(crate) fn from_pane(saved: &mut xfm_core::PaneState, first: usize) -> Self {
        let mut state = Self::restore(std::mem::take(&mut saved.line_groups), &saved.tabs, first);
        for i in std::mem::take(&mut saved.group_last) {
            if let Some(t) = saved.tabs.get(i) {
                state.finder_last.insert(t.group.clone(), first + i);
            }
        }
        state.tree_pins = std::mem::take(&mut saved.tree_pins);
        state
            .tree_pins
            .retain(|g| !g.is_empty() && saved.tabs.iter().any(|t| &t.group == g));
        saved
            .collapsed_groups
            .retain(|g| !state.tree_pins.contains(g));
        state
    }

    pub(crate) fn recent_snapshot(&self, tabs: &[DirectoryTab]) -> Vec<usize> {
        let mut saved = Vec::new();
        if !self.finder_last.is_empty() {
            for (i, t) in tabs.iter().enumerate() {
                if self.finder_last.get(&t.group) == Some(&t.id) {
                    saved.push(i);
                }
            }
        }
        saved
    }

    pub(crate) fn restore(mut groups: Groups, tabs: &[xfm_core::TabState], first: usize) -> Self {
        groups.retain(|name, item| {
            if name.is_empty() || tabs.get(item.last).is_none_or(|t| t.group != *name) {
                return false;
            }
            item.last += first;
            item.folded &= !item.pinned;
            true
        });
        Self {
            groups,
            ..Self::default()
        }
    }

    pub(crate) fn snapshot(&self, tabs: &[DirectoryTab]) -> Groups {
        let mut saved = Groups::new();
        if self.groups.is_empty() {
            return saved;
        }
        for (i, tab) in tabs.iter().enumerate() {
            if let Some(g) = self.groups.get(&tab.group)
                && g.last == tab.id
            {
                saved.insert(tab.group.clone(), LineGroup { last: i, ..*g });
            }
        }
        saved
    }

    pub(crate) fn rename(&mut self, old: &str, new: &str) {
        if self.tree_pins.remove(old) && !new.is_empty() {
            self.tree_pins.insert(new.to_owned());
        }
        if let Some(id) = self.finder_last.remove(old)
            && !new.is_empty()
        {
            self.finder_last.insert(new.to_owned(), id);
        }
        if let Some(g) = self.groups.remove(old)
            && !new.is_empty()
        {
            self.groups.insert(new.to_owned(), g);
        }
        self.invalidate();
    }

    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
        self.finder_observed = None;
    }

    pub(in crate::tab_strip) fn finder_target(
        &self,
        group: &str,
        layout: TabLayout,
    ) -> Option<usize> {
        if layout != TabLayout::Line
            && let Some(id) = self.finder_last.get(group)
        {
            return Some(*id);
        }
        self.groups.get(group).map(|g| g.last)
    }

    pub(crate) fn folded(&self, name: &str) -> bool {
        self.groups.get(name).is_none_or(|g| g.folded)
    }

    pub(crate) fn pinned(&self, name: &str) -> bool {
        self.groups.get(name).is_some_and(|g| g.pinned)
    }

    #[cfg(test)]
    fn last(&self, tabs: &[DirectoryTab], name: &str) -> Option<usize> {
        self.preferred(tabs, name, TabLayout::Line)
    }

    pub(in crate::tab_strip) fn preferred(
        &self,
        tabs: &[DirectoryTab],
        name: &str,
        layout: TabLayout,
    ) -> Option<usize> {
        let id = self.finder_target(name, layout);
        let mut first = None;
        for (i, t) in tabs.iter().enumerate().filter(|(_, t)| t.group == name) {
            if Some(t.id) == id {
                return Some(i);
            }
            first.get_or_insert(i);
        }
        first
    }

    // 全部展开只影响本栏, 保留单组偏好直到用户切到另一组
    pub(super) fn spread(&mut self, fold: bool) {
        for g in self.groups.values_mut() {
            g.folded = fold && !g.pinned;
        }
        self.temporary = !fold && self.single == Some(true);
    }

    pub(super) fn isolate(&mut self, name: &str) {
        self.temporary = false;
        for (key, item) in &mut self.groups {
            if !item.pinned {
                item.folded = key != name;
            }
        }
    }

    pub(crate) fn select(&mut self, tab: &DirectoryTab, single: bool, keep: bool) {
        let stay = self.temporary
            && self
                .observed
                .is_some_and(|id| self.groups.get(&tab.group).is_some_and(|g| g.last == id));
        self.observed = Some(tab.id);
        if tab.group.is_empty() {
            return;
        }
        if !keep && single && !stay {
            self.isolate(&tab.group);
        }
        if let Some(g) = self.groups.get_mut(&tab.group) {
            g.last = tab.id;
            if !keep {
                g.folded = false;
            }
        } else {
            self.groups.insert(
                tab.group.clone(),
                LineGroup {
                    last: tab.id,
                    folded: keep,
                    pinned: false,
                },
            );
        }
    }

    // 只在换页或布局改变时协调状态, 空闲重绘不遍历标签
    pub(crate) fn sync(
        &mut self,
        tabs: &[DirectoryTab],
        current: usize,
        opts: &ViewOptions,
        legacy: &BTreeSet<String>,
    ) {
        let tab = &tabs[current];
        if opts.tab_layout() != TabLayout::Line {
            self.dirty = true;
            if self.finder_observed != Some(tab.id) {
                self.finder_observed = Some(tab.id);
                if !tab.group.is_empty() || opts.level_tabs {
                    if let Some(last) = self.finder_last.get_mut(&tab.group) {
                        *last = tab.id;
                    } else {
                        self.finder_last.insert(tab.group.clone(), tab.id);
                    }
                }
            }
            return;
        }
        self.finder_observed = None;
        let single = opts.single_tab_group;
        if !self.dirty && self.observed == Some(tab.id) && self.single == Some(single) {
            return;
        }
        if self.dirty {
            self.dirty = false;
            self.groups.retain(|name, g| {
                let mut live = tabs.iter().filter(|t| t.group == *name);
                let Some(first) = live.next() else {
                    return false;
                };
                if first.id != g.last && !live.any(|t| t.id == g.last) {
                    g.last = first.id;
                }
                true
            });
        }
        let first = self.single.is_none();
        let changed = self.observed != Some(tab.id)
            || (!tab.group.is_empty()
                && self.groups.get(&tab.group).is_none_or(|g| g.last != tab.id));
        let enforce = single && self.single != Some(true);
        self.single = Some(single);
        self.temporary &= single;
        let mut open = None;
        for t in tabs.iter().filter(|t| !t.group.is_empty()) {
            if !self.groups.contains_key(&t.group) {
                let folded =
                    legacy.contains(&t.group) || (single && !first && t.group != tab.group);
                self.groups.insert(
                    t.group.clone(),
                    LineGroup {
                        last: t.id,
                        pinned: false,
                        folded,
                    },
                );
            }
            if open.is_none() && !self.folded(&t.group) && !self.pinned(&t.group) {
                open = Some(t.group.as_str());
            }
        }
        if changed && !first && !tab.group.is_empty() {
            self.select(tab, single, false);
        } else {
            self.observed = Some(tab.id);
            if let Some(g) = self.groups.get_mut(&tab.group) {
                g.last = tab.id;
            }
            if enforce {
                let keep = if !tab.group.is_empty() && !self.folded(&tab.group) {
                    Some(tab.group.as_str())
                } else {
                    open
                };
                if let Some(name) = keep {
                    self.isolate(name);
                }
            }
        }
    }
}

impl crate::window::Pane {
    pub(crate) fn select_group_tab(&mut self, opts: &ViewOptions, keep_folded: bool) {
        let tab = &self.tabs[self.current];
        if opts.vertical_tabs && !keep_folded && !tab.group.is_empty() {
            let opening = self.collapsed_groups.remove(&tab.group);
            let same = self
                .line
                .finder_observed
                .is_some_and(|id| self.line.finder_last.get(&tab.group) == Some(&id));
            if opts.single_tree_group && (opening || !same) {
                super::super::tree::isolate(
                    &self.tabs,
                    &self.line.tree_pins,
                    &mut self.collapsed_groups,
                    Some(&tab.group),
                );
            }
        }
        self.line
            .sync(&self.tabs, self.current, opts, &self.collapsed_groups);
    }

    pub(crate) fn sync_line(&mut self, opts: &ViewOptions) {
        if opts.vertical_tabs && self.line.tree_single != Some(opts.single_tree_group) {
            self.line.tree_single = Some(opts.single_tree_group);
            if opts.single_tree_group {
                let group = &self.tabs[self.current].group;
                super::super::tree::isolate(
                    &self.tabs,
                    &self.line.tree_pins,
                    &mut self.collapsed_groups,
                    Some(group),
                );
            }
        }
        self.line
            .sync(&self.tabs, self.current, opts, &self.collapsed_groups);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tabs() -> Vec<DirectoryTab> {
        ["A", "B", "A", "B", "", "C"]
            .into_iter()
            .enumerate()
            .map(|(i, g)| {
                let mut t = DirectoryTab::new(20 + i, "same".into());
                t.group = g.to_string();
                t
            })
            .collect()
    }
    fn setup() -> (Vec<DirectoryTab>, State) {
        let tabs = tabs();
        let mut line = State::default();
        line.sync(&tabs, 2, &ViewOptions::default(), &BTreeSet::new());
        (tabs, line)
    }
    #[test]
    fn single_switch_keeps_pin_and_ungrouped_tab_does_not_change_folds() {
        let (tabs, mut line) = setup();
        assert!(!line.folded("A") && line.folded("B") && line.folded("C"));
        line.groups.get_mut("A").unwrap().pinned = true;
        line.select(&tabs[3], true, false);
        assert!(!line.folded("A") && !line.folded("B") && line.folded("C"));
        line.select(&tabs[4], true, false);
        assert!(!line.folded("B"));
        line.select(&tabs[5], true, false);
        assert!(!line.folded("A") && line.folded("B") && !line.folded("C"));
        assert_eq!(line.last(&tabs, "B"), Some(3));
        assert_eq!(line.last(&tabs, "A"), Some(2));
    }
    #[test]
    fn stack_select_and_restore_use_live_identity_even_for_duplicate_paths() {
        let (mut tabs, mut line) = setup();
        line.select(&tabs[3], true, true);
        assert!(line.folded("B") && !line.folded("A"));
        tabs.swap(1, 3);
        assert_eq!(line.last(&tabs, "B"), Some(1));
        let saved = line.snapshot(&tabs);
        let session = tabs.iter().map(DirectoryTab::snapshot).collect::<Vec<_>>();
        let mut restored = State::restore(saved, &session, 90);
        for (i, t) in tabs.iter_mut().enumerate() {
            t.id = 90 + i;
        }
        restored.sync(&tabs, 1, &ViewOptions::default(), &BTreeSet::new());
        assert_eq!(restored.last(&tabs, "B"), Some(1));
        assert!(restored.folded("B") && !restored.folded("A"));
        restored.rename("B", "Next");
        assert!(restored.groups.contains_key("Next"));
        restored.rename("Next", "");
        assert!(!restored.groups.contains_key("Next"));
    }

    #[test]
    fn temporary_expansion_survives_same_group_but_respects_the_next_switch() {
        let (tabs, mut state) = setup();
        state.spread(false);
        state.select(&tabs[0], true, false);
        assert!(!state.folded("B") && !state.folded("C"));
        state.select(&tabs[1], true, false);
        assert!(!state.folded("B") && state.folded("A") && state.folded("C"));
        state.groups.get_mut("C").unwrap().pinned = true;
        state.spread(true);
        assert!(state.folded("B") && !state.folded("C"));
    }

    #[test]
    fn manual_mode_preserves_expanded_groups_and_tree_is_independent() {
        let (tabs, mut line) = setup();
        let mut opts = ViewOptions {
            single_tab_group: false,
            ..Default::default()
        };
        let legacy = BTreeSet::from(["A".to_owned()]);
        line.sync(&tabs, 2, &opts, &legacy);
        line.select(&tabs[3], false, false);
        assert!(!line.folded("A") && !line.folded("B"));
        let snapshot = line.snapshot(&tabs);
        for mode in [TabLayout::Tree, TabLayout::Levels] {
            opts.set_tab_layout(mode);
            line.sync(&tabs, 5, &opts, &legacy);
            assert_eq!(line.snapshot(&tabs), snapshot);
            assert_eq!(line.finder_target("C", mode), Some(tabs[5].id));
            line.sync(&tabs, 2, &opts, &legacy);
            assert_eq!(line.finder_target("A", mode), Some(tabs[2].id));
            assert_eq!(line.snapshot(&tabs), snapshot);
        }
        opts.set_tab_layout(TabLayout::Line);
        opts.single_tab_group = true;
        line.sync(&tabs, 5, &opts, &legacy);
        assert!(line.folded("A") && line.folded("B") && !line.folded("C"));
        assert_eq!(legacy.len(), 1);
    }

    #[test]
    fn levels_remember_members_by_id_across_moves_and_session_restore() {
        let mut tabs = tabs();
        let mut opts = ViewOptions::default();
        opts.set_tab_layout(TabLayout::Levels);
        let mut state = State::default();
        for i in [4, 2, 3] {
            state.sync(&tabs, i, &opts, &BTreeSet::new());
        }
        tabs.swap(0, 2);
        assert_eq!(state.preferred(&tabs, "A", TabLayout::Levels), Some(0));
        let mut saved = xfm_core::PaneState {
            tabs: tabs.iter().map(DirectoryTab::snapshot).collect(),
            group_last: state.recent_snapshot(&tabs),
            tree_pins: BTreeSet::from(["A".into(), "missing".into()]),
            collapsed_groups: BTreeSet::from(["A".into(), "B".into()]),
            ..Default::default()
        };
        assert_eq!(saved.group_last, vec![0, 3, 4]);
        saved.group_last.push(999);
        let mut restored = State::from_pane(&mut saved, 100);
        for (i, t) in tabs.iter_mut().enumerate() {
            t.id = 100 + i;
        }
        assert_eq!(restored.preferred(&tabs, "B", TabLayout::Tree), Some(3));
        assert_eq!(restored.preferred(&tabs, "", TabLayout::Levels), Some(4));
        assert_eq!(restored.preferred(&tabs, "C", TabLayout::Levels), Some(5));
        assert_eq!(restored.tree_pins, BTreeSet::from(["A".into()]));
        assert_eq!(saved.collapsed_groups, BTreeSet::from(["B".into()]));
        restored.rename("A", "Renamed");
        assert!(restored.tree_pins.contains("Renamed"));
        assert_eq!(
            restored.finder_target("Renamed", TabLayout::Tree),
            Some(100)
        );
        tabs.remove(3);
        assert_eq!(restored.preferred(&tabs, "B", TabLayout::Levels), Some(1));
    }

    #[test]
    fn drag_expansion_is_per_group_and_never_writes_folds() {
        use groups::Slot::*;
        let (tabs, mut line) = setup();
        let groups = ["A", "B", "C"].map(|name| xfm_core::TabGroup {
            name: name.into(),
            tabs: vec![tabs[0].snapshot()],
            ..Default::default()
        });
        line.select(&tabs[3], true, true);
        let prior = line.snapshot(&tabs);
        let folded = BTreeSet::from(["B".to_owned(), "C".to_owned()]);
        for mode in [None, Some(&line)] {
            let live = groups::mapped(&tabs, &groups, &folded, 0, mode, Some("B"));
            assert!(live.windows(3).any(|s| s == [Group(1, 2), Tab(1), Tab(3)]));
            assert!(!live.contains(&Tab(5)));
            let restored = groups::mapped(&tabs, &groups, &folded, 0, mode, None);
            assert!(!restored.contains(&Tab(1)) && !restored.contains(&Tab(3)));
        }
        assert_eq!(prior, line.snapshot(&tabs));
    }
    #[test]
    fn folded_current_has_one_slot_and_snapshot_only_remains_reopenable() {
        use groups::Slot::*;
        let (tabs, mut line) = setup();
        let groups = ["A", "B", "C", "Saved"].map(|name| xfm_core::TabGroup {
            name: name.into(),
            tabs: vec![tabs[0].snapshot()],
            ..Default::default()
        });
        line.select(&tabs[3], true, true);
        let saved = BTreeSet::from(["Saved".to_owned()]);
        let slots = groups::mapped(&tabs, &groups, &saved, 3, Some(&line), None);
        assert_eq!(
            slots,
            [
                Group(0, 2),
                Tab(0),
                Tab(2),
                Group(3, 1),
                Stack(1, 2, 3),
                Tab(4),
                Stack(2, 1, 5)
            ]
        );
    }
}
