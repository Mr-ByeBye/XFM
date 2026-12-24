use super::*;
use gpui::{Entity, Render, Subscription, WeakEntity};
use gpui_component::Disableable;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
};
use xfm_core::tr;

fn parse(raw: &str) -> Option<Vec<String>> {
    let mut result = Vec::new();
    for token in raw
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if token.chars().count() > 40 || token.contains('"') || token.chars().any(char::is_control)
        {
            return None;
        }
        if !result
            .iter()
            .any(|v: &String| v.to_lowercase() == token.to_lowercase())
        {
            result.push(token.to_owned());
            if result.len() > 16 {
                return None;
            }
        }
    }
    Some(result)
}

fn change(old: &[String], names: &[String], add: bool) -> Option<Arc<[String]>> {
    let mut tags = old.to_vec();
    for name in names {
        if let Some(i) = tags
            .iter()
            .position(|s| s.to_lowercase() == name.to_lowercase())
        {
            if !add {
                tags.remove(i);
            }
        } else if add {
            tags.push(name.clone());
        }
    }
    (!add || tags.len() <= 16).then(|| tags.into())
}

impl Marks {
    pub(crate) fn tags(&self) -> xfm_filesystem::search::Tags {
        self.items
            .iter()
            .filter(|(_, m)| !m.tags.is_empty())
            .map(|(path, m)| (path.clone(), m.tags.clone()))
            .collect()
    }
}

struct Editor {
    owner: WeakEntity<Workspace>,
    paths: Arc<Vec<PathBuf>>,
    field: Entity<InputState>,
    _watch: Subscription,
    error: bool,
    known: Vec<(String, usize)>,
}
impl Workspace {
    pub(crate) fn edit_selected_tags(&self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pane(self.file_target()).tab();
        if tab.virtual_location() || tab.navigation.pending().is_some() {
            return;
        }
        self.edit_tags(
            Arc::new(tab.selection.paths().map(Path::to_owned).collect()),
            w,
            cx,
        )
    }
    pub(super) fn edit_tags(
        &self,
        paths: Arc<Vec<PathBuf>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.privacy.active() {
            return;
        }
        let owner = cx.weak_entity();
        let field = cx.new(|cx| InputState::new(w, cx).placeholder(tr("多个标签用逗号分隔")));
        let mut labels = BTreeMap::new();
        for mark in self.marks.items.values() {
            for name in mark.tags.iter() {
                labels
                    .entry(name.to_lowercase())
                    .or_insert((name.clone(), 0));
            }
        }
        for path in paths.iter() {
            for name in self.marks.get(path).tags.iter() {
                if let Some((_, count)) = labels.get_mut(&name.to_lowercase()) {
                    *count += 1;
                }
            }
        }
        let mut known: Vec<_> = labels.into_values().collect();
        known.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let panel = cx.new(|cx| {
            let watch = cx.subscribe_in(
                &field,
                w,
                |this: &mut Editor, _, event: &InputEvent, w, cx| match event {
                    InputEvent::Change => {
                        this.error = false;
                        cx.notify()
                    }
                    InputEvent::PressEnter { secondary: false } => this.apply(true, w, cx),
                    _ => {}
                },
            );
            Editor {
                owner,
                paths,
                field: field.clone(),
                known,
                _watch: watch,
                error: false,
            }
        });
        let drag = DialogDrag::named("file-tags", true, cx);
        w.open_dialog(cx, move |d, w, _| {
            drag.standard(d, w, tr("管理文件标签"), 454., 354.)
                .child(panel.clone())
        });
        field.update(cx, |i, cx| i.focus(w, cx));
    }
}
impl Editor {
    fn apply(&mut self, add: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(names) = parse(&self.field.read(cx).value()).filter(|s| !s.is_empty()) else {
            self.error = true;
            cx.notify();
            return;
        };
        let ok = self.owner.update(cx, |main, cx| {
            if main.privacy.active() {
                return false;
            }
            // 所有路径先完成校验再写回. 多选时只增删指定标签, 保留各自其余标签和颜色
            let mut updates = Vec::with_capacity(self.paths.len());
            for path in self.paths.iter() {
                let mut mark = main.marks.get(path);
                let Some(tags) = change(&mark.tags, &names, add) else {
                    return false;
                };
                mark.tags = tags;
                updates.push((path.clone(), mark));
            }
            for (path, mark) in updates {
                main.marks.set(path, mark);
            }
            main.remember(w);
            for id in [
                crate::window::PaneId::Left,
                crate::window::PaneId::Right,
                crate::window::PaneId::Results,
            ] {
                if main.pane(id).tab().search.query.contains("tag:") {
                    main.start_search(id, w, cx);
                }
            }
            cx.notify();
            true
        });
        if matches!(ok, Ok(true)) {
            w.close_dialog(cx);
        } else {
            self.error = true;
            cx.notify();
        }
    }
}
impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let field = self.field.read(cx).value();
        let target = self.paths.len();
        let title = if target == 1 {
            crate::tab::path_title(&self.paths[0])
        } else {
            xfm_core::i18n::render("已选 {} 项", &[target.to_string()])
        };
        let filter = field
            .split([',', ';'])
            .next_back()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().truncate().text_color(p.muted).child(title))
            .child(Input::new(&self.field))
            .child(
                div().id("tag-items").h(px(104.)).overflow_y_scroll().child(
                    div().flex().flex_wrap().gap_1().children(
                        self.known
                            .iter()
                            .enumerate()
                            .filter(|(_, (name, _))| name.to_lowercase().contains(&filter))
                            .take(128)
                            .map(|(i, (name, count))| {
                                let name = name.clone();
                                Button::new(("tag", i))
                                    .small()
                                    .label(if *count > 0 {
                                        format!("{name}  {count}/{target}")
                                    } else {
                                        name.clone()
                                    })
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.field.update(cx, |input, cx| {
                                            let raw = input.value();
                                            let prefix =
                                                raw.rfind([',', ';']).map_or("", |n| &raw[..=n]);
                                            input.set_value(format!("{prefix}{name}"), w, cx);
                                            input.focus(w, cx);
                                        });
                                    }))
                            }),
                    ),
                ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if self.error { p.error } else { p.muted })
                    .child(if self.error {
                        tr("每项最多 16 个标签, 每个 1 到 40 个字符, 不含双引号")
                    } else {
                        tr("标签仅存于 XFM, 用 tag:名称 搜索")
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel-tags")
                            .label(tr("取消"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("remove-tags")
                            .label(tr("移除标签"))
                            .disabled(field.trim().is_empty())
                            .on_click(cx.listener(|this, _, w, cx| this.apply(false, w, cx))),
                    )
                    .child(
                        Button::new("add-tags")
                            .primary()
                            .label(tr("添加标签"))
                            .disabled(field.trim().is_empty())
                            .on_click(cx.listener(|this, _, w, cx| this.apply(true, w, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_keeps_unrelated_tags_and_rejects_overflow() {
        let old = parse("blue, Green, BLUE").unwrap();
        assert_eq!(old, ["blue", "Green"]);
        let tags = change(&old, &parse("green,Read later").unwrap(), true).unwrap();
        assert_eq!(tags.as_ref(), ["blue", "Green", "Read later"]);
        assert_eq!(
            change(&tags, &["BLUE".into()], false).unwrap().as_ref(),
            ["Green", "Read later"]
        );
        assert!(parse("bad\"").is_none());
        assert!(change(&vec!["x".into(); 16], &["y".into()], true).is_none());
    }
}
