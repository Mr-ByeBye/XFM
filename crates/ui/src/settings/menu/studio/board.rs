//! 原生分支按需读取. XFM 命令和已保存的应用直接取自布局, 搜索不唤醒扩展
use super::arrange::Place;
use super::editor::{Ghost, Moving};
use super::*;
use gpui_component::{checkbox::Checkbox, tooltip::Tooltip};
use plan::Origin;

struct Source<'a> {
    id: &'a str,
    title: &'a str,
    child: bool,
    branch: bool,
    expanded: bool,
}

fn matches_text(label: &str, query: &str) -> bool {
    query.is_empty() || label.to_lowercase().contains(query)
}

fn sources<'a>(s: &'a State, query: &str) -> Vec<Source<'a>> {
    let mut rows = vec![];
    for (id, title) in &s.sample.entries {
        let branch =
            id == OPEN_AS || id.starts_with("branch:") || layout::source_handler(id).is_some();
        let children = s.sample.children.get(id);
        let direct = matches_text(title, query);
        if !direct
            && !children.is_some_and(|items| items.iter().any(|c| matches_text(&c.label, query)))
        {
            continue;
        }
        let expanded = s.expanded.contains(id) || !query.is_empty() && children.is_some();
        rows.push(Source {
            id,
            title,
            child: false,
            branch,
            expanded,
        });
        if !expanded {
            continue;
        }
        for row in children.into_iter().flatten() {
            if direct || matches_text(&row.label, query) {
                rows.push(Source {
                    id: row.id.as_deref().unwrap_or("system"),
                    title: &row.label,
                    child: true,
                    branch: false,
                    expanded: false,
                });
            }
        }
    }
    rows
}

impl Settings {
    fn toggle_pick(&mut self, id: &str, cx: &mut Context<Self>) {
        let s = &mut self.catalog.studio;
        if s.picked.iter().any(|k| k == id) {
            s.picked.retain(|k| k != id);
            if s.picked.is_empty() {
                s.grouping = false;
            }
        } else {
            s.picked.push(id.to_owned());
        }
        cx.notify();
    }

    fn source_foot(&self, p: Palette, cx: &Context<Self>) -> Div {
        let s = &self.catalog.studio;
        let n = s.picked.len();
        let bar = row()
            .px(px(8.))
            .h(px(41.))
            .gap(px(4.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.line)
            .bg(p.sidebar);
        if n == 0 {
            return bar.child(
                small(p)
                    .truncate()
                    .child(tr("拖到右侧添加, 勾选多项可分组")),
            );
        }
        let reset = Button::new("clear-pick")
            .ghost()
            .small()
            .compact()
            .w_6()
            .child(icon("close").size(px(13.)))
            .tooltip(tr("取消选择"))
            .on_click(cx.listener(|this, _, _, cx| {
                let s = &mut this.catalog.studio;
                s.picked.clear();
                s.grouping = false;
                cx.notify()
            }));
        if s.grouping {
            return bar
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.menu_group_input).small()),
                )
                .child(
                    Button::new("save-picked-group")
                        .small()
                        .primary()
                        .label(tr("加入分组"))
                        .disabled(
                            layout::group_name(&self.menu_group_input.read(cx).value()).is_none(),
                        )
                        .on_click(cx.listener(|this, _, w, cx| {
                            let group = this.menu_group_input.read(cx).value();
                            let items = this.catalog.studio.picked.clone();
                            this.arrange(&items, Place::Group(&group), w, cx)
                        })),
                )
                .child(reset);
        }
        bar.child(
            small(p)
                .truncate()
                .flex_1()
                .child(format!("{} {n}", tr("已选择"))),
        )
        .child(
            Button::new("pin-marked")
                .small()
                .outline()
                .when(s.narrow, |b| {
                    b.compact()
                        .w_6()
                        .tooltip(tr("固定到主菜单"))
                        .child(icon("plus").size(px(14.)))
                })
                .when(!s.narrow, |b| b.label(tr("主菜单")))
                .on_click(cx.listener(|this, _, w, cx| {
                    let items = this.catalog.studio.picked.clone();
                    this.arrange(&items, Place::Before(None), w, cx)
                })),
        )
        .child(
            Button::new("group-marked")
                .small()
                .primary()
                .label(tr("组成子菜单"))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.catalog.group_edit = None;
                    this.catalog.studio.grouping = true;
                    this.menu_group_input.update(cx, |field, cx| {
                        field.set_value("", w, cx);
                        field.focus(w, cx)
                    });
                    cx.notify()
                })),
        )
        .child(reset)
    }

    pub(super) fn source_board(
        &self,
        ws: &Workspace,
        m: &Model,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let s = &self.catalog.studio;
        let query = self
            .hidden_menu_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let filter = self.catalog.editor.origin;
        let mut origins = vec![Origin::All, Origin::Windows, Origin::Xfm];
        let mut items = if matches!(filter, Origin::All | Origin::Windows) {
            sources(s, &query)
        } else {
            Vec::new()
        };
        let file = sample_name(s.extension());
        let path = std::path::Path::new(&file);
        let local = m
            .all
            .iter()
            .filter_map(|id| {
                if id == "|"
                    || layout::marker(id).is_some()
                    || external(id)
                    || s.sample.entries.iter().any(|(k, _)| k == id)
                    || !m.scene.allows(id, false) && layout::program_id(id).is_none()
                {
                    return None;
                }
                let app = programs::command(ws, id);
                let origin = app.map_or(Origin::Xfm, Origin::app);
                if !origins.contains(&origin) {
                    origins.push(origin);
                }
                if filter != Origin::All && filter != origin {
                    return None;
                }
                let title = name(ws, id);
                if !matches_text(&title, &query) && !matches_text(&origin.title(), &query) {
                    return None;
                }
                let disabled = app.is_some_and(|cmd| !cmd.enabled);
                let hidden = m.scoped.has(id) || !layout::allowed(&m.hidden, &title);
                let reason = if disabled {
                    Some("已禁用")
                } else if hidden {
                    Some("已隐藏")
                } else if !m.visible(ws, id, path) {
                    Some("不适用")
                } else {
                    None
                };
                Some((id, title, origin, reason))
            })
            .collect::<Vec<_>>();
        if filter != Origin::All && !origins.contains(&filter) {
            origins.push(filter);
        }

        let rank = |row: &Source<'_>| {
            let id = row.id;
            if m.scoped.has(id) || !layout::allowed(&m.hidden, row.title) {
                2
            } else if m.all.iter().any(|k| k == id)
                && !secondary(ws, id)
                && !s.sample.exhausted(id, &m.all)
            {
                0
            } else {
                1
            }
        };
        if !self.catalog.editor.original_order {
            let mut parent_rank = 0;
            let mut section = 0;
            let mut sorted = Vec::with_capacity(items.len());
            for item in items {
                let priority = rank(&item);
                if !item.child {
                    section += 1;
                    parent_rank = priority;
                }
                sorted.push(((parent_rank, section, item.child, priority), item));
            }
            sorted.sort_by_key(|(k, _)| *k);
            items = sorted.into_iter().map(|(_, item)| item).collect();
        }
        let native_count = items.len();
        let mut extra = local.iter().collect::<Vec<_>>();
        extra.sort_by_key(|(_, _, origin, reason)| {
            (
                !self.catalog.editor.original_order && reason.is_some(),
                *origin,
            )
        });
        items.extend(extra.iter().map(|(id, title, _, _)| Source {
            id,
            title,
            child: false,
            branch: false,
            expanded: false,
        }));
        let rev = self.catalog.editor.revision;
        let edit = self.can_arrange(ws);
        let header = self.source_heading(origins, p, cx);
        let mut list = stack()
            .id("menu-source")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&s.source_scroll)
            .px(px(6.))
            .py(px(4.))
            .text_size(px(13.));
        if items.is_empty()
            || (s.sample.failed
                && native_count == 0
                && matches!(filter, Origin::Windows | Origin::All))
        {
            let reason = if s.scene() == Scope::Drive {
                "仅预览 XFM 磁盘命令"
            } else if s.loading() {
                "正在读取..."
            } else if s.sample.failed {
                "无法读取 Windows 菜单扩展"
            } else if query.is_empty() {
                "没有可用的扩展命令"
            } else {
                "没有匹配的菜单项"
            };
            list = list.child(small(p).p(theme::INSET).child(tr(reason)));
        }
        let mut section = None;
        for (i, entry) in items.iter().enumerate() {
            let meta = i.checked_sub(native_count).and_then(|n| extra.get(n));
            let reason = meta.and_then(|(_, _, _, r)| *r);
            if let Some((_, _, origin, _)) = meta
                && filter == Origin::All
                && section != Some(*origin)
            {
                section = Some(*origin);
                list = list.child(small(p).px(px(5.)).py(px(4.)).child(origin.title()));
            }

            let id = entry.id;
            let title = entry.title.to_owned();
            let enabled = edit
                && !matches!(reason, Some("已禁用" | "不适用"))
                && id != "system"
                && !s.sample.locked.contains(id);
            let checked = s.picked.iter().any(|k| k == id);
            let pickable = enabled && !entry.branch && layout::leaf_parts(id).is_some();
            let selected = reason.is_none()
                && layout::allowed(&m.hidden, &title)
                && m.all.iter().any(|k| k == id)
                && !secondary(ws, id)
                && !m.scoped.has(id)
                && !s.sample.exhausted(id, &m.all);
            let branch = entry.branch;
            let toggle = id.to_owned();
            let key = id.to_owned();
            let add = id.to_owned();
            let hint = if enabled || !edit {
                title.clone()
            } else {
                format!("{} / {}", title, tr("由 Windows 动态提供"))
            };
            let mut cell = row()
                .id(("source-row", i))
                .flex_shrink_0()
                .h(px(29.))
                .px(px(5.))
                .gap(px(6.))
                .when(entry.child, |d| d.pl(px(22.)).bg(p.chrome))
                .rounded(px(4.))
                .when(checked, |d| d.bg(p.selected))
                .when(enabled, |d| {
                    d.cursor_pointer().hover(move |d| d.bg(p.hover))
                })
                .when(!enabled, |d| d.text_color(p.muted))
                .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx));
            if branch {
                cell = cell.child(
                    icon(if entry.expanded { "down" } else { "chevron" })
                        .size(px(13.))
                        .text_color(p.muted),
                );
            } else if pickable {
                cell = cell.child(
                    Checkbox::new(("source-check", i))
                        .checked(checked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_pick(&toggle, cx)
                        })),
                );
            } else {
                cell = cell.child(div().w(px(14.)));
            }
            if branch || meta.is_some() {
                cell = cell.child(symbol_size(ws, id, p, 15.));
            }
            cell = cell.child(
                div()
                    .flex_1()
                    .truncate()
                    .when(branch, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(title.clone()),
            );
            if let Some(reason) = reason {
                cell = cell.child(small(p).child(tr(reason)));
            }
            if let Some(app) = programs::command(ws, id).filter(|cmd| !cmd.enabled && edit) {
                let app_id = app.id;
                cell = cell.child(
                    Button::new(("source-enable", i))
                        .xsmall()
                        .ghost()
                        .label(tr("启用"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.catalog.editor.revision == rev {
                                this.program_update(app_id, programs::Update::Enable(true), cx)
                            }
                        })),
                );
            }
            if enabled {
                cell = cell
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, w, cx| {
                        if this.catalog.editor.revision != rev {
                            return;
                        }
                        if branch {
                            let s = &mut this.catalog.studio;
                            if !s.expanded.remove(&key) {
                                s.expanded.insert(key.clone());
                            }
                            cx.notify();
                        } else if ev.click_count() == 2 {
                            this.arrange(std::slice::from_ref(&key), Place::Before(None), w, cx);
                        } else if pickable {
                            this.toggle_pick(&key, cx);
                        }
                    }))
                    .on_drag(Moving(id.to_owned(), rev), move |_, _, _, cx| {
                        cx.new(|_| Ghost(title.clone(), p))
                    });
                if branch
                    && entry.expanded
                    && s.sample.children.get(id).is_some_and(|v| {
                        v.iter()
                            .any(|c| c.id.as_ref().is_some_and(|k| !m.all.contains(k)))
                    })
                {
                    let parent = id.to_owned();
                    cell = cell.child(
                        Button::new(("spread", i))
                            .xsmall()
                            .ghost()
                            .when(s.narrow, |b| {
                                b.compact()
                                    .w_6()
                                    .tooltip(tr("展开到主菜单"))
                                    .child(icon("up").size(px(14.)))
                            })
                            .when(!s.narrow, |b| b.label(tr("展开到主菜单")))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.flatten_menu(&parent, w, cx)
                            })),
                    );
                }
                let destination = layout::marker(&s.active)
                    .filter(|_| groups::groupable(id) || layout::program_id(id).is_some())
                    .map(str::to_owned);
                cell = cell.child(
                    Button::new(("source-pin", i))
                        .xsmall()
                        .ghost()
                        .compact()
                        .w_6()
                        .tooltip(tr(if selected {
                            "已在主菜单"
                        } else if destination.is_some() {
                            "加入分组"
                        } else {
                            "固定到主菜单"
                        }))
                        .child(
                            icon(if selected { "check" } else { "plus" })
                                .size(px(14.))
                                .text_color(if selected { p.accent } else { p.muted }),
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            if this.catalog.editor.revision != rev {
                                return;
                            }
                            if selected {
                                let s = &mut this.catalog.studio;
                                s.select(&add);
                                s.reveal.set(true);
                                if let Some(owner) = this.owner.upgrade()
                                    && let Some(g) = preview::group_of(owner.read(cx), &add)
                                {
                                    s.opened.insert(format!("group:{g}"));
                                }
                                cx.notify();
                            } else if let Some(group) = destination.as_deref()
                                && layout::program_id(&add).is_some()
                            {
                                this.group_entry(&add, group, w, cx);
                            } else {
                                this.arrange(
                                    std::slice::from_ref(&add),
                                    destination
                                        .as_deref()
                                        .map_or(Place::Before(None), Place::Group),
                                    w,
                                    cx,
                                );
                            }
                        })),
                );
            } else if id == "system" {
                cell = cell.child(icon("lock").size(px(12.)).text_color(p.muted));
            }
            list = list.child(cell);
        }
        stack()
            .child(header)
            .child(list)
            .child(self.source_foot(p, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_includes_the_parent_and_only_matching_children() {
        let mut s = State::default();
        let group = "branch:Unknown".to_owned();
        s.sample.entries.push((group.clone(), "Unknown".into()));
        s.sample.children.insert(
            group,
            ["Extract", "Compress"]
                .into_iter()
                .map(|title| sample::Child {
                    id: Some(title.into()),
                    label: title.into(),
                })
                .collect(),
        );
        assert_eq!(sources(&s, "").len(), 1);
        assert_eq!(sources(&s, "unknown").len(), 3);
        let filtered = sources(&s, "ext");
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[1].title, "Extract");
        assert!(filtered[1].child);
    }
}
