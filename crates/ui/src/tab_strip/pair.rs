use super::*;

impl Workspace {
    pub(super) fn pair_index(&self, id: PaneId, tab: &DirectoryTab) -> Option<usize> {
        let (pair, origin) = tab.split_pair?;
        self.pane(id.other())
            .tabs
            .iter()
            .position(|t| t.split_pair == Some((pair, !origin)))
    }
    pub(crate) fn unlink_pair(&mut self, id: PaneId, index: usize) {
        if let Some(peer) = self.pair_index(id, &self.pane(id).tabs[index]) {
            self.panes[id.other().index()].tabs[peer].split_pair = None;
        }
        self.panes[id.index()].tabs[index].split_pair = None;
    }
    pub(crate) fn follow_tab_pair(
        &mut self,
        id: PaneId,
        old: Option<(u64, bool)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if id == PaneId::Results {
            return;
        }
        let other = id.other();
        let Some(peer) = self.pair_index(id, self.pane(id).tab()) else {
            self.panes[id.index()].tab_mut().split_pair = None;
            if let Some((n, true)) = old
                && self.dual
                && self
                    .pane(other)
                    .tab()
                    .split_pair
                    .is_none_or(|pair| pair == (n, false))
            {
                self.leave_locked_path(other);
                self.set_dual_layout(false, w, cx);
            }
            return;
        };
        self.reset_dual_tools();
        if self.pane(other).current != peer {
            self.leave_locked_path(other);
            let p = &mut self.panes[other.index()];
            p.current = peer;
            let group = p.tab().group.clone();
            p.collapsed_groups.remove(&group);
            p.sync_address(w, cx);
            p.sync_filter(w, cx);
        }
        self.set_dual_layout(true, w, cx);
        self.refresh_activated_tab(other, w, cx);
        self.sync_watch(other, w, cx);
    }
    pub(super) fn toggle_tab_pair(
        &mut self,
        id: PaneId,
        key: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active()
            || self.leave_rename_before(w, cx, move |ws, w, cx| ws.toggle_tab_pair(id, key, w, cx))
        {
            return;
        }
        let Some(index) = self.pane(id).tabs.iter().position(|t| t.id == key) else {
            return;
        };
        let other = id.other();
        let tab = &self.pane(id).tabs[index];
        if let Some(peer) = self.pair_index(id, tab) {
            let Some((_, origin)) = tab.split_pair else {
                return;
            };
            let (root, aux, aux_idx, root_idx) = if origin {
                (id, other, peer, index)
            } else {
                (other, id, index, peer)
            };
            if self.pane(aux).tabs[aux_idx].detaching || self.pane(root).tabs[root_idx].detaching {
                return;
            }
            let move_id = self.pane(aux).tabs[aux_idx].id;
            let before = self.pane(root).tabs.get(root_idx + 1).map(|t| t.id);
            self.unlink_pair(id, index);
            self.move_directory_tab(
                aux,
                move_id,
                Insertion {
                    pane: root,
                    group: None,
                    before,
                },
                w,
                cx,
            );
            self.set_dual_layout(false, w, cx);
            if root == id {
                self.switch_tab(root, root_idx, w, cx);
            }
            self.focus_directory_tab(root, w, cx);
        } else {
            if tab.virtual_location() || tab.listing.is_none() || tab.navigation.pending().is_some()
            {
                return;
            }
            let mut next = DirectoryTab::new(self.pane(other).next_id, tab.path().to_owned());
            next.display = tab.base_display();
            next.sort = tab.sort;
            next.apply_tree_default(self.pane(other).tree_default);
            let pair = self
                .panes
                .iter()
                .flat_map(|p| p.tabs.iter())
                .filter_map(|t| t.split_pair.map(|x| x.0))
                .max()
                .unwrap_or_default()
                .saturating_add(1);
            self.switch_tab(id, index, w, cx);
            if self.pane(id).tab().id != key {
                return;
            }
            self.panes[id.index()].tab_mut().split_pair = Some((pair, true));
            next.split_pair = Some((pair, false));
            self.panes[other.index()].next_id += 1;
            self.panes[other.index()].tabs.push(next);
            self.follow_tab_pair(id, None, w, cx);
            self.focus_directory_tab(id, w, cx);
        }
        self.remember(w);
        cx.notify();
    }
}
