use super::{Workspace, shortcuts, views};
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::{
    WindowExt,
    input::{Input, InputEvent, InputState},
};

struct Choice {
    id: String,
    title: &'static str,
    keys: String,
    search: CommandSearch,
    enabled: bool,
    action: Box<dyn Action>,
}
struct CommandSearch {
    name: String,
    key: String,
    terms: String,
}

pub(crate) fn phonetic_keys(name: &str) -> (String, String) {
    use pinyin::ToPinyin;
    let mut full = String::new();
    let mut short = String::new();
    for (i, ch) in name.char_indices() {
        if name[i..].starts_with("重命名") || name[i..].starts_with("重新") {
            full.push_str("chong");
            short.push('c');
        } else if let Some(syllable) = ch.to_pinyin() {
            full.push_str(syllable.plain());
            short.push_str(syllable.first_letter());
        } else {
            full.push(ch);
            short.push(ch);
        }
    }
    (full, short)
}
impl CommandSearch {
    fn new(title: &str, id: &str, key: &str) -> Self {
        let name = title.to_lowercase();
        let (full, short) = phonetic_keys(&name);
        let key = key.to_lowercase().replace('-', "+");
        let terms = format!("{name} {} {key} {full} {short}", id.to_lowercase());
        Self { name, key, terms }
    }
    fn score(&self, query: &str) -> Option<u8> {
        if query.is_empty() || self.name == query || self.key == query {
            Some(0)
        } else if self.name.starts_with(query) {
            Some(1)
        } else if self.name.contains(query) {
            Some(2)
        } else if query
            .split_whitespace()
            .all(|term| self.terms.contains(term))
        {
            Some(3)
        } else {
            None
        }
    }
}
struct Panel {
    owner: WeakEntity<Workspace>,
    field: Entity<InputState>,
    choices: Vec<Choice>,
    cursor: usize,
    focus: FocusHandle,
    _watch: Subscription,
}

impl Workspace {
    pub(crate) fn command_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_active_dialog(cx) {
            return;
        }
        let specs = shortcuts::catalog();
        let resolved = views::resolve(
            &specs,
            &self.desktop,
            &self.workspaces,
            cx.keyboard_mapper().as_ref(),
        );
        let mut choices: Vec<_> = specs
            .iter()
            .filter(|s| {
                !(self.desktop.quick_tools.disable_tags && s.id == "ManageFileTags")
                    && !s.id.contains(".alternate")
                    && !matches!(s.id.as_str(), "CommandPalette" | "CancelFileDrag")
                    && s.enabled(
                        self.desktop.quick_preview,
                        !self.desktop.view.hide_collection,
                    )
            })
            .map(|s| {
                let keys = shortcuts::display(s.value(&resolved.keys));
                Choice {
                    id: s.id.clone(),
                    enabled: self.menu_state(s.binding.action()).0,
                    title: s.title,
                    search: CommandSearch::new(s.title, &s.id, &keys),
                    keys,
                    action: s.binding.action().boxed_clone(),
                }
            })
            .collect();
        choices.sort_by_key(|item| {
            self.desktop
                .quick_tools
                .recent
                .iter()
                .position(|id| id == &item.id)
                .unwrap_or(usize::MAX)
        });
        let owner = cx.weak_entity();
        let focus = self.pane(self.file_target()).list_focus.clone();
        let field =
            cx.new(|cx| InputState::new(w, cx).placeholder(xfm_core::tr("搜索命令或快捷键")));
        let panel = cx.new(|cx| {
            let watch = cx.subscribe(&field, |this: &mut Panel, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.cursor = 0;
                    cx.notify()
                }
            });
            Panel {
                owner,
                field: field.clone(),
                choices,
                cursor: 0,
                focus,
                _watch: watch,
            }
        });
        let drag = crate::operations::dialog_drag::DialogDrag::named("palette", true, cx);
        w.open_dialog(cx, move |d, win, _| {
            drag.standard(d, win, xfm_core::tr("命令面板"), 490., 455.)
                .child(panel.clone())
        });
        field.update(cx, |i, cx| i.focus(w, cx));
    }
}
impl Panel {
    fn run(&self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.choices[index].enabled {
            return;
        }
        let action = self.choices[index].action.boxed_clone();
        let id = self.choices[index].id.clone();
        let _ = self.owner.update(cx, |main, _| {
            let recent = &mut main.desktop.quick_tools.recent;
            recent.retain(|v| v != &id);
            recent.insert(0, id);
            recent.truncate(8);
            main.remember(w);
        });
        let focus = self.focus.clone();
        w.close_dialog(cx);
        w.defer(cx, move |w, cx| {
            focus.focus(w);
            w.dispatch_action(action, cx)
        });
    }
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let q = self
            .field
            .read(cx)
            .value()
            .trim()
            .to_lowercase()
            .replace('-', "+");
        let mut ids: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((!c.enabled, c.search.score(&q)?, i)))
            .collect();
        ids.sort_unstable();
        let ids: Vec<_> = ids.into_iter().map(|(_, _, i)| i).collect();
        let n = ids.len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        let start = self.cursor / 9 * 9;
        let selected = ids.get(self.cursor).copied();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(&self.field))
            .when(n == 0, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_color(p.muted)
                        .child(xfm_core::tr("没有匹配项")),
                )
            })
            .capture_action(
                cx.listener(move |this, _: &gpui_component::input::MoveUp, _, cx| {
                    cx.stop_propagation();
                    if n > 0 {
                        this.cursor = (this.cursor + n - 1) % n;
                        cx.notify()
                    }
                }),
            )
            .capture_action(
                cx.listener(move |this, _: &gpui_component::input::MoveDown, _, cx| {
                    cx.stop_propagation();
                    if n > 0 {
                        this.cursor = (this.cursor + 1) % n;
                        cx.notify()
                    }
                }),
            )
            .capture_action(
                cx.listener(move |this, _: &gpui_component::input::Enter, w, cx| {
                    cx.stop_propagation();
                    if let Some(index) = selected {
                        this.run(index, w, cx)
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                if e.delta.pixel_delta(px(24.)).y < px(0.) {
                    this.cursor = (this.cursor + 9).min(n.saturating_sub(1))
                } else {
                    this.cursor = this.cursor.saturating_sub(9)
                }
                cx.notify()
            }))
            .children(ids.into_iter().skip(start).take(9).map(|i| {
                let c = &self.choices[i];
                div()
                    .id(i)
                    .flex()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(c.enabled, |d| d.cursor_pointer())
                    .when(!c.enabled, |d| d.opacity(0.48))
                    .when(Some(i) == selected, |d| d.bg(p.selected))
                    .hover(move |d| d.bg(p.hover))
                    .child(c.title)
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_size(px(12.))
                            .child(if c.enabled {
                                c.keys.clone()
                            } else {
                                xfm_core::tr("当前不可用").into()
                            }),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| this.run(i, w, cx)))
            }))
            .child(
                div()
                    .border_t_1()
                    .border_color(p.border)
                    .pt_1()
                    .text_right()
                    .text_color(p.muted)
                    .text_size(px(12.))
                    .child(format!(
                        "{} / {}",
                        selected.map_or(0, |_| self.cursor + 1),
                        n
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::CommandSearch;
    #[test]
    fn command_lookup_handles_chinese_initials_and_full_key_names() {
        let s = CommandSearch::new("批量重命名", "BatchRename", "Ctrl-Shift-R");
        assert_eq!(s.score("plcmm"), Some(3));
        assert_eq!(s.score("chongmingming"), Some(3));
        assert_eq!(s.score("ctrl+shift+r"), Some(0));
        assert_eq!(s.score("批量"), Some(1));
        assert_eq!(s.score("batch 命名"), Some(3));
        assert_eq!(s.score("unknown"), None);
    }
}
