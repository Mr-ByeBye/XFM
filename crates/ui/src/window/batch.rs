//! 批量关闭只保留一份可恢复布局, 不持有列表, 搜索结果和后台任务
use super::*;
use gpui_component::{
    WindowExt,
    menu::{PopupMenu, PopupMenuItem},
    notification::Notification,
};
use std::{
    collections::BTreeSet,
    rc::{Rc, Weak},
};
use xfm_core::{TabState, tr};

struct Removed {
    index: usize,
    state: TabState,
    peer: Option<usize>,
    active: bool,
}
// 撤销通知用 Weak 识别原批次, 更名时不能替换外层 Rc
pub(crate) struct Closed(std::cell::RefCell<Batch>);
struct Batch {
    tabs: Vec<Removed>,
    folded: BTreeSet<String>,
    fallback: Option<(usize, TabState)>,
}
impl Batch {
    // 先按组和成员编号索引已经重开的标签, 不受后续插入导致的下标变化影响
    fn skip_reopened(&mut self, tabs: &[DirectoryTab]) -> Option<usize> {
        let existing: std::collections::HashMap<_, _> = tabs
            .iter()
            .filter_map(|tab| {
                let key = tab.group_member.filter(|&k| k != 0)?;
                Some(((tab.group.as_str(), key), tab))
            })
            .collect();
        let mut select = None;
        self.tabs.retain_mut(|removed| {
            let state = &mut removed.state;
            let Some(key) = state.group_member else {
                return true;
            };
            let Some(tab) = existing.get(&(state.group.as_str(), key)) else {
                return true;
            };
            if state.split_pair.is_none() && !tab.detaching && tab.snapshot() == *state {
                if removed.active {
                    select = Some(tab.id);
                }
                return false;
            }
            // 同一成员已浏览到其他位置或锁定状态不同, 保留两份并将恢复的页标为临时成员
            state.group_member = Some(0);
            true
        });
        select
    }
}

impl Closed {
    pub(crate) fn rename_group(&self, old: &str, new: &str) {
        let mut batch = self.0.borrow_mut();
        if batch.folded.remove(old) && !new.is_empty() {
            batch.folded.insert(new.to_owned());
        }
        for removed in &mut batch.tabs {
            if removed.state.group == old {
                removed.state.group = new.to_owned();
                if new.is_empty() {
                    removed.state.group_member = None;
                }
            }
        }
    }
}

struct Targets {
    group: Option<String>,
    ids: BTreeSet<usize>,
}
impl Targets {
    fn capture(tabs: &[DirectoryTab], group: Option<&str>, detach: bool) -> Self {
        Self {
            group: group.map(str::to_owned),
            ids: tabs
                .iter()
                .filter(|t| {
                    group.is_none_or(|g| t.group == g) && !t.detaching && (detach || !t.locked)
                })
                .map(|t| t.id)
                .collect(),
        }
    }
    fn contains(&self, t: &DirectoryTab, detach: bool) -> bool {
        self.ids.contains(&t.id)
            && !t.detaching
            && (detach || !t.locked)
            && self.group.as_ref().is_none_or(|g| *g == t.group)
    }
}

pub(crate) fn actions(
    mut menu: PopupMenu,
    id: PaneId,
    group: Option<&str>,
    ws: &Workspace,
    owner: &gpui::WeakEntity<Workspace>,
) -> PopupMenu {
    let pane = ws.pane(id);
    let scope = group.into_iter().flat_map(|g| {
        [
            (Some(g), false, "关闭此组标签 ({})"),
            (
                Some(g),
                true,
                if ws.group_shared(id, g) {
                    "解散本栏分组..."
                } else {
                    "删除组..."
                },
            ),
        ]
    });
    for (g, detach, label) in scope.chain([(None, false, "关闭本栏全部标签 ({})")]) {
        let target = Rc::new(Targets::capture(&pane.tabs, g, detach));
        let view = owner.clone();
        let text = if detach {
            tr(label).to_owned()
        } else {
            xfm_core::i18n::render(label, &[target.ids.len().to_string()])
        };
        menu = menu.item(
            PopupMenuItem::new(text)
                .disabled(target.ids.is_empty())
                .on_click(move |_, w, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.close_batch(id, target.clone(), detach, w, cx)
                    });
                }),
        );
    }
    if let Some(closed) = &pane.closed_batch {
        let key = Rc::downgrade(closed);
        let view = owner.clone();
        menu = menu.item(
            PopupMenuItem::new(tr("撤销批量关闭")).on_click(move |_, w, cx| {
                let _ = view.update(cx, |this, cx| this.undo_batch(id, key.clone(), w, cx));
            }),
        );
    }
    menu.separator()
}

impl Workspace {
    fn close_batch(
        &mut self,
        id: PaneId,
        targets: Rc<Targets>,
        detach: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let pending = targets.clone();
        if self.leave_rename_before(w, cx, move |this, w, cx| {
            this.close_batch(id, pending, detach, w, cx)
        }) {
            return;
        }
        if detach {
            if let Some(name) = &targets.group {
                let mut members = self.pane(id).tabs.iter().filter(|tab| tab.group == *name);
                if members.clone().count() == targets.ids.len()
                    && members.all(|t| targets.contains(t, true))
                {
                    self.prompt_dissolve_group(id, name, w, cx);
                }
            }
            return;
        }
        let pane = self.pane(id);
        let current = pane.current;
        let active = pane.tab().id;
        let mut batch = Batch {
            tabs: Vec::new(),
            folded: BTreeSet::new(),
            fallback: None,
        };
        let mut removed = BTreeSet::new();
        for (index, tab) in pane.tabs.iter().enumerate() {
            if !targets.contains(tab, false) {
                continue;
            }
            removed.insert(tab.id);
            if pane.collapsed_groups.contains(&tab.group) {
                batch.folded.insert(tab.group.clone());
            }
            batch.tabs.push(Removed {
                index,
                state: tab.snapshot(),
                active: index == current,
                peer: self
                    .pair_index(id, tab)
                    .map(|i| self.pane(id.other()).tabs[i].id),
            });
        }
        if removed.is_empty() {
            return;
        }
        self.focus_directory_tab(id, w, cx);
        for entry in &batch.tabs {
            if entry.peer.is_some() {
                self.unlink_pair(id, entry.index)
            }
        }
        self.cancel_batch_reads(id, &removed);
        let pane = &mut self.panes[id.index()];
        let next = pane
            .tabs
            .iter()
            .take(current)
            .filter(|t| !removed.contains(&t.id))
            .count();
        if pane.tabs.len() == removed.len() {
            let path = if self.desktop.dashboard.enabled {
                xfm_core::DASHBOARD.into()
            } else {
                self.home_directory
                    .as_deref()
                    .unwrap_or(&self.system_home)
                    .to_owned()
            };
            let mut fallback = DirectoryTab::new(pane.next_id, path);
            fallback.apply_tree_default(pane.tree_default);
            batch.fallback = Some((pane.next_id, fallback.snapshot()));
            pane.next_id += 1;
            pane.tabs.push(fallback);
        }
        // 一次关闭多个大目录时, 让后台统一释放最后一份列表引用, 不为每页创建任务
        let mut retired = Vec::new();
        pane.tabs.retain_mut(|tab| {
            if !removed.contains(&tab.id) {
                return true;
            }
            if let Some(list) = tab.listing.take()
                && list.directory.entries.len() >= 8192
            {
                retired.push(list);
            }
            false
        });
        if !retired.is_empty() {
            cx.background_spawn(async move { drop(retired) }).detach()
        }
        for group in &batch.folded {
            pane.forget_empty_group(group)
        }
        pane.current = next.min(pane.tabs.len() - 1);
        let batch = Rc::new(Closed(std::cell::RefCell::new(batch)));
        let key = Rc::downgrade(&batch);
        pane.closed_batch = Some(batch);
        self.finish_batch(id, removed.contains(&active), w, cx);
        let view = cx.weak_entity();
        w.push_notification(
            Notification::info(xfm_core::i18n::render(
                "已关闭 {} 个标签, 点击撤销",
                &[removed.len().to_string()],
            ))
            .id1::<Closed>(id.index())
            .on_click(move |_, w, cx| {
                let _ = view.update(cx, |this, cx| this.undo_batch(id, key.clone(), w, cx));
            }),
            cx,
        );
    }

    fn undo_batch(
        &mut self,
        id: PaneId,
        key: Weak<Closed>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active()
            || w.has_active_dialog(cx)
            || self
                .pane(id)
                .closed_batch
                .as_ref()
                .is_none_or(|b| !key.ptr_eq(&Rc::downgrade(b)))
        {
            return;
        }
        let pending = key.clone();
        if self.leave_rename_before(w, cx, move |this, w, cx| {
            this.undo_batch(id, pending, w, cx)
        }) {
            return;
        }
        let Some(batch) = self.panes[id.index()]
            .closed_batch
            .take()
            .and_then(Rc::into_inner)
        else {
            return;
        };
        let mut batch = batch.0.into_inner();
        let active = self.pane(id).tab().id;
        let mut select = batch.skip_reopened(&self.pane(id).tabs).unwrap_or(active);
        if let Some((key, state)) = batch.fallback
            && let Some(index) = self.pane(id).tabs.iter().position(|t| {
                t.id == key
                    && t.snapshot() == state
                    && !t.detaching
                    && !t.search.active()
                    && t.navigation.pending().is_none()
                    && t.navigation.ghost().is_none()
            })
        {
            self.cancel_tab(id, key);
            self.panes[id.index()].tabs.remove(index);
        }
        for Removed {
            index,
            mut state,
            peer,
            active: was_active,
        } in batch.tabs
        {
            if let Some((n, side)) = state.split_pair {
                if let Some(other) = self.panes[id.other().index()]
                    .tabs
                    .iter_mut()
                    .find(|t| Some(t.id) == peer && t.split_pair.is_none())
                {
                    other.split_pair = Some((n, !side));
                } else {
                    state.split_pair = None;
                }
            }
            if !state.group.is_empty() && !self.tab_groups.iter().any(|g| g.name == state.group) {
                state.group.clear();
                state.group_member = None;
            }
            let pane = &mut self.panes[id.index()];
            if batch.folded.contains(&state.group) {
                pane.collapsed_groups.insert(state.group.clone());
            }
            let path = state.path.clone();
            let tab = DirectoryTab::restored(pane.next_id, state, &path);
            if was_active {
                select = tab.id
            }
            pane.next_id += 1;
            pane.tabs.insert(index.min(pane.tabs.len()), tab);
        }
        let pane = &mut self.panes[id.index()];
        pane.current = pane.tabs.iter().position(|t| t.id == select).unwrap_or(0);
        self.finish_batch(id, active != select, w, cx);
    }

    fn finish_batch(&mut self, id: PaneId, changed: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.panes[id.index()].line.invalidate();
        self.panes[id.index()].sync_line(&self.desktop.view);
        if changed {
            let pane = &mut self.panes[id.index()];
            pane.sync_address(w, cx);
            pane.sync_filter(w, cx);
            self.refresh_activated_tab(id, w, cx);
        }
        self.sync_watch(id, w, cx);
        self.remember(w);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn closed(tab: &DirectoryTab) -> Closed {
        Closed(std::cell::RefCell::new(Batch {
            tabs: vec![Removed {
                index: 0,
                active: true,
                peer: None,
                state: tab.snapshot(),
            }],
            folded: BTreeSet::from([tab.group.clone()]),
            fallback: None,
        }))
    }

    #[test]
    fn rename_then_delete_also_updates_undo_without_reviving_old_names() {
        let mut tab = DirectoryTab::new(1, "same".into());
        tab.group = "A".into();
        tab.group_member = Some(3);
        let record = Rc::new(closed(&tab));
        let action = Rc::downgrade(&record);
        record.rename_group("A", "B");
        assert!(record.0.borrow().folded.contains("B"));
        assert_eq!(record.0.borrow().tabs[0].state.group, "B");
        record.rename_group("B", "");
        let pending = action.upgrade().unwrap();
        let state = pending.0.borrow();
        assert!(state.folded.is_empty());
        assert!(state.tabs[0].state.group.is_empty() && state.tabs[0].state.group_member.is_none());
    }

    #[test]
    fn undo_matches_exact_reopened_members_without_losing_different_or_duplicate_paths() {
        let mut tab = DirectoryTab::new(1, "same".into());
        tab.group = "A".into();
        tab.group_member = Some(3);
        let mut matched = closed(&tab).0.into_inner();
        let mut changed = closed(&tab).0.into_inner();
        let mut different = closed(&tab).0.into_inner();
        tab.id = 79;
        assert_eq!(matched.skip_reopened(std::slice::from_ref(&tab)), Some(79));
        assert!(matched.tabs.is_empty());
        tab.alias = "another".into();
        assert!(changed.skip_reopened(std::slice::from_ref(&tab)).is_none());
        assert_eq!(changed.tabs[0].state.group_member, Some(0));
        tab.alias.clear();
        tab.group_member = Some(4);
        assert!(different.skip_reopened(&[tab]).is_none());
        assert_eq!(different.tabs[0].state.group_member, Some(3));
    }

    #[test]
    fn targets_follow_ids_and_recheck_group_and_locks() {
        let mut tabs = (0..6)
            .map(|i| DirectoryTab::new(i, "same".into()))
            .collect::<Vec<_>>();
        for tab in &mut tabs[..5] {
            tab.group = "A".into()
        }
        tabs[1].locked = true;
        tabs[2].detaching = true;
        let close = Targets::capture(&tabs, Some("A"), false);
        let detach = Targets::capture(&tabs, Some("A"), true);
        assert_eq!(close.ids, BTreeSet::from([0, 3, 4]));
        assert!(detach.contains(&tabs[1], true));
        tabs[0].group.clear();
        tabs[3].locked = true;
        tabs[5].group = "A".into();
        tabs.reverse();
        assert_eq!(
            tabs.iter()
                .filter(|t| close.contains(t, false))
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            [4]
        );
    }
}
