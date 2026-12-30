//! 一次拖放只保存一份布局. 二级菜单和提升项沿用原有顺序, 隐藏及分组数据, 不持久化 Shell 编号
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Place<'a> {
    Before(Option<&'a str>),
    MoveGroup(Option<&'a str>),
    Group(&'a str),
    Remove,
}

fn insert(ids: &mut Vec<String>, moving: &[String], target: Option<&str>) {
    let anchor = target.or_else(|| {
        ids.iter()
            .find(|s| s.as_str() == "more")
            .map(String::as_str)
    });
    let at = anchor
        .and_then(|t| ids.iter().position(|v| v == t))
        .unwrap_or(ids.len());
    let index = ids[..at].iter().filter(|v| !moving.contains(v)).count();
    ids.retain(|v| !moving.contains(v));
    ids.splice(index..index, moving.iter().cloned());
}

fn adjust_parents(state: &State, layout: &mut Layout, changed: &[String]) {
    let sample = &state.sample;
    for (parent, rows) in &sample.children {
        if !layout.order.contains(parent)
            || !rows
                .iter()
                .any(|child| child.id.as_ref().is_some_and(|id| changed.contains(id)))
        {
            continue;
        }
        let empty = sample.exhausted(parent, &layout.order);
        if state.scene() != Scope::File {
            if empty {
                layout.order.retain(|k| k != parent);
            }
            continue;
        }
        let ext = state.extension();
        // 用户自行隐藏的组保持原样. 只有拆空时生成的分组规则会在移回子项时自动撤销
        let prefix = format!("{} / ", layout::title(parent));
        if empty {
            layout
                .rules
                .entry(ext.into())
                .or_default()
                .entry(parent.clone())
                .or_insert_with(|| format!("{prefix}{}", tr("展开到主菜单")));
        } else if let Some(rules) = layout.rules.get_mut(ext)
            && rules.get(parent).is_some_and(|v| v.starts_with(&prefix))
        {
            rules.remove(parent);
            if rules.is_empty() {
                layout.rules.remove(ext);
            }
        }
    }
}

// 整组展开后仍然可以直接把父项拖回来. 只有完全展开的组需要收拢,
// 原本就由用户单独提升的少量常用项保持在首层
fn restore_group(sample: &sample::Snapshot, layout: &mut Layout, id: &str) {
    if !sample.exhausted(id, &layout.order) {
        return;
    }
    let promoted = &sample.children[id];
    layout
        .order
        .retain(|row| !promoted.iter().any(|child| child.id.as_ref() == Some(row)));
}

impl Settings {
    pub(super) fn can_arrange(&self, ws: &Workspace) -> bool {
        ws.session_writer.is_some()
            && !ws.windows_native_menu
            && !self.catalog.programs.busy()
            && ws.menu_programs.is_ok()
    }

    pub(super) fn flatten_menu(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let Some(children) = self.catalog.studio.sample.children.get(id) else {
            return;
        };
        let moving: Vec<_> = children
            .iter()
            .filter_map(|c| c.id.clone())
            .filter(|k| !ws.menu_order.contains(k))
            .collect();
        let at = ws.menu_order.iter().any(|k| k == id).then_some(id);
        self.arrange(&moving, Place::Before(at), w, cx);
    }
    pub(super) fn arrange(
        &mut self,
        moving: &[String],
        place: Place<'_>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if !self.can_arrange(ws) || moving.is_empty() {
            return;
        }
        let s = &self.catalog.studio;
        let m = Model::new(ws, s);
        let mut next = Layout::capture(ws);
        next.order = editor::marked(m.all);
        let mut seen = HashSet::new();
        if moving.iter().any(|id| {
            !seen.insert(id)
                || !(next.order.contains(id)
                    || m.other.contains(id)
                    || s.sample.has_leaf(id)
                    || s.sample
                        .entries
                        .iter()
                        .any(|(k, _)| k == id && !s.sample.locked.contains(id)))
        }) {
            return;
        }
        let mut group_changed = None;
        let mut focus = moving[0].clone();
        match place {
            Place::Remove => {
                if moving.iter().any(|k| !external(k)) {
                    return;
                }
                next.order.retain(|k| !moving.contains(k));
                next.other.retain(|k| !moving.contains(k));
                focus.clear();
            }
            Place::Before(target) | Place::MoveGroup(target) => {
                if target.is_some_and(|k| !next.order.iter().any(|v| v == k)) {
                    return;
                }
                insert(&mut next.order, moving, target);
                next.other.retain(|k| !moving.contains(k));
                if matches!(place, Place::Before(_)) {
                    for k in moving {
                        restore_group(&s.sample, &mut next, k);
                        next.groups.remove(k);
                    }
                }
            }
            Place::Group(raw) => {
                let Some(group) = layout::group_name(raw) else {
                    return;
                };
                if moving.iter().any(|k| !groups::groupable(k)) {
                    return;
                }
                let missing = moving
                    .iter()
                    .filter(|k| !next.order.contains(k))
                    .cloned()
                    .collect::<Vec<_>>();
                insert(&mut next.order, &missing, None);
                next.other.retain(|k| !moving.contains(k));
                for k in moving {
                    next.groups.insert(k.clone(), group.to_owned());
                }
                group_changed = Some(format!("group:{group}"));
            }
        }
        if next.order.len() > layout::LIMIT {
            self.catalog.studio.notice = Some("已达到菜单项上限");
            cx.notify();
            return;
        }
        if !matches!(place, Place::Remove | Place::MoveGroup(_)) {
            for id in moving {
                let label = plan::label(id);
                let normal = key(&label);
                let prefixed = key(&format!("XFM - {label}"));
                next.hidden.retain(|v| {
                    let k = key(v);
                    k != normal && k != prefixed
                });
            }
            // 添加本次类型曾隐藏的项时, 仍保留其他类型上独立配置的例外
            for k in moving.iter().filter(|k| m.scoped.has(k)) {
                for scope in [filter::ALL_FILES, filter::ONLY, s.extension()] {
                    if let Some(rules) = next.rules.get_mut(scope) {
                        rules.remove(k);
                        if rules.is_empty() {
                            next.rules.remove(scope);
                        }
                    }
                }
            }
            if moving.len() == 1
                && moving[0].starts_with("line:")
                && let Some(index) = next.order.iter().position(|key| key == &moving[0])
            {
                focus = format!("line:{index}");
            }
        }
        editor::unmark(&mut next.order);
        groups::align(&mut next.order, &next.groups);
        next.groups.retain(|id, _| next.order.contains(id));
        adjust_parents(s, &mut next, moving);
        next.origins.retain(|id, _| next.order.contains(id));
        for id in &next.order {
            if let Some(source) = s.sample.origins.get(id) {
                next.origins.insert(id.clone(), *source);
            }
        }
        let old = Layout::capture(ws);
        if next == old {
            return;
        }
        self.catalog.history.borrow_mut().push(old);
        let s = &mut self.catalog.studio;
        s.inspecting = false;
        s.picked.clear();
        s.notice = None;
        s.select(&focus);
        s.reveal.set(true);
        if let Some(group) = group_changed {
            s.opened.insert(group);
            self.menu_group_input
                .update(cx, |field, cx| field.set_value("", w, cx));
        }
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.apply(Change::MenuRestore(Box::new(next)), w, cx);
        cx.notify();
    }

    pub(super) fn drop_entry(
        &mut self,
        moving: &editor::Moving,
        target: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if moving.1 != self.catalog.editor.revision || target == Some(moving.0.as_str()) {
            return;
        }
        let id = &moving.0;
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let s = &self.catalog.studio;
        if let Some(group) = id.strip_prefix("group:") {
            let ids = order(ws);
            let members = ids
                .iter()
                .filter(|key| *key == id || preview::group_of(ws, key) == Some(group))
                .cloned()
                .collect::<Vec<_>>();
            let target = target.and_then(|key| match key.strip_prefix("group:") {
                Some(other) => ids
                    .iter()
                    .find(|k| {
                        layout::marker(k) == Some(other) || preview::group_of(ws, k) == Some(other)
                    })
                    .map(String::as_str),
                None => Some(key),
            });
            self.arrange(&members, Place::MoveGroup(target), w, cx);
            return;
        }
        let chosen = if s.picked.contains(id) {
            s.picked.clone()
        } else {
            vec![id.clone()]
        };
        if let Some(group) = target.and_then(|t| t.strip_prefix("group:")) {
            if layout::program_id(id).is_some() {
                self.group_entry(id, group, w, cx);
            } else {
                self.arrange(&chosen, Place::Group(group), w, cx);
            }
            return;
        }
        if let Some(parent) = target
            && chosen.iter().all(|item| {
                s.sample
                    .children
                    .get(parent)
                    .is_some_and(|v| v.iter().any(|c| c.id.as_ref() == Some(item)))
            })
            && chosen.iter().all(|k| ws.menu_order.contains(k))
        {
            self.arrange(&chosen, Place::Remove, w, cx);
            return;
        }
        if target == Some("more") && movable(id) && !secondary(ws, id) {
            if external(id) {
                self.arrange(&chosen, Place::Remove, w, cx);
            } else {
                self.move_menu(id, true, None, w, cx)
            }
            return;
        }
        let hidden = !layout::allowed(
            &ws.hidden_native_menu_items.iter().map(|v| key(v)).collect(),
            &plan::label(id),
        );
        if hidden
            || (external(id) || groups::groupable(id))
                && (secondary(ws, id)
                    || preview::group_of(ws, id).is_some()
                    || chosen.len() > 1
                    || s.sample.exhausted(id, &ws.menu_order)
                    || filter::Hidden::for_type(&ws.menu_hides, s.extension()).has(id))
        {
            self.arrange(&chosen, Place::Before(target), w, cx);
        } else if let Some(target) = target {
            if layout::program_id(id).is_some() && preview::group_of(ws, id).is_some() {
                self.group_entry(id, "", w, cx);
                return;
            }
            // 同一列表下移时, 将项目放到目标行之后
            self.move_menu_unscoped(id, false, Some(target), w, cx);
        } else {
            self.arrange(&chosen, Place::Before(None), w, cx);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_preserves_order_and_positions() {
        let mut ids = ["open", "a", "|", "b", "more"].map(str::to_owned).to_vec();
        insert(&mut ids, &["a".into(), "c".into()], Some("b"));
        assert_eq!(ids, ["open", "|", "a", "c", "b", "more"]);
        insert(&mut ids, &["b".into(), "a".into()], None);
        assert_eq!(ids, ["open", "|", "c", "b", "a", "more"]);
    }
    #[test]
    fn restoring_a_leaf_does_not_change_manual_hides() {
        let mut s = State::default();
        let parent = "branch:Example".to_owned();
        s.sample.children.insert(
            parent.clone(),
            vec![sample::Child {
                id: Some("one".into()),
                label: "Example".into(),
            }],
        );
        let mut plan = Layout {
            order: vec![parent.clone(), "one".into()],
            ..Default::default()
        };
        let items = ["one".into()];
        adjust_parents(&s, &mut plan, &items);
        assert!(plan.rules["zip"].contains_key(&parent));
        plan.order.pop();
        adjust_parents(&s, &mut plan, &items);
        assert!(plan.rules.is_empty());
        plan.rules
            .entry("zip".into())
            .or_default()
            .insert(parent.clone(), "Example".into());
        adjust_parents(&s, &mut plan, &items);
        assert!(plan.rules["zip"].contains_key(&parent));
    }
    #[test]
    fn regrouping_keeps_individual_shortcuts_unless_the_whole_group_was_expanded() {
        let mut sample = sample::Snapshot::default();
        let parent = "branch:Example".to_owned();
        sample.children.insert(
            parent.clone(),
            ["one", "two"]
                .into_iter()
                .map(|name| sample::Child {
                    id: Some(name.into()),
                    label: name.into(),
                })
                .collect(),
        );
        let mut plan = Layout {
            order: vec![parent.clone(), "one".into(), "other".into()],
            ..Default::default()
        };
        restore_group(&sample, &mut plan, &parent);
        assert_eq!(plan.order, ["branch:Example", "one", "other"]);
        plan.order.push("two".into());
        restore_group(&sample, &mut plan, &parent);
        assert_eq!(plan.order, ["branch:Example", "other"]);
    }
}
