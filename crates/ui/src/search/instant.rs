use super::*;
use crate::{icons::icon, theme};
use gpui::{Div, Entity, Subscription, div, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Escape, Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use std::collections::{BTreeMap, BTreeSet};
use xfm_core::{Entry, Kind, tr};

#[derive(Default, Clone)]
pub(super) struct Rule {
    kind: usize,
    extensions: BTreeSet<String>,
    text: String,
}
fn extension(e: &Entry) -> String {
    e.extension
        .as_ref()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}
impl Rule {
    fn accepts(&self, e: &Entry) -> bool {
        if e.kind == Kind::Directory {
            return self.kind != 1 && self.extensions.is_empty();
        }
        self.kind != 2 && (self.extensions.is_empty() || self.extensions.contains(&extension(e)))
    }
    pub(super) fn matches(&self, dir: Directory, sort: Sort) -> Listing {
        let mut list = Listing::filtered(dir, sort, &self.text);
        if self.kind != 0 || !self.extensions.is_empty() {
            let indices: Vec<_> = list
                .order
                .iter()
                .copied()
                .filter(|&i| self.accepts(&list.directory.entries[i]))
                .collect();
            list.has_folders = indices
                .iter()
                .any(|&i| list.directory.entries[i].kind == Kind::Directory);
            list.order = indices.into();
            list.normal_order = list.order.clone();
        }
        list
    }
}
pub(super) struct Quick {
    pub(super) rule: Rule,
    input: Entity<InputState>,
    _watch: Subscription,
    counts: Arc<Vec<(String, usize)>>,
    _task: gpui::Task<()>,
}
impl Quick {
    pub(super) fn enabled(&self) -> bool {
        self.rule.kind != 0 || !self.rule.extensions.is_empty() || !self.rule.text.is_empty()
    }
}
fn label(s: &str) -> String {
    if s.is_empty() {
        tr("无扩展名").to_owned()
    } else {
        format!(".{s}")
    }
}
impl Workspace {
    pub(crate) fn instant_button(
        &self,
        id: PaneId,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let tab = self.pane(id).tab();
        let p = self.palette;
        if id == PaneId::Results
            || tab.virtual_location()
            || tab.search.active()
            || tab.normal_listing().is_none()
        {
            return None;
        }
        Some(
            div()
                .id(("instant-filter", id.index()))
                .h_full()
                .w(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .hover(move |s| s.bg(p.hover))
                .child(icon("filter").size(px(15.)).text_color(p.accent))
                .tooltip(|w, cx| Tooltip::new(tr("筛选当前目录")).build(w, cx))
                .on_click(cx.listener(move |this, _, w, cx| this.open_instant(id, w, cx))),
        )
    }
    fn open_instant(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pane(id).tab();
        if self.privacy.active() || tab.search.active() || tab.navigation.pending().is_some() {
            return;
        }
        let Some(list) = tab.normal_listing() else {
            return;
        };
        let directory = list.directory.clone();
        let order = list.normal_order.clone();
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(tr("筛选当前目录")));
        let watch = cx.subscribe_in(&input, w, move |this, input, ev, w, cx| {
            if let InputEvent::Change = ev {
                let text = input.read(cx).value().to_string();
                if let Some(pane) = [PaneId::Left, PaneId::Right].into_iter().find(|&i| {
                    this.pane(i)
                        .tab()
                        .search
                        .quick
                        .as_ref()
                        .is_some_and(|q| q.input == *input)
                }) {
                    this.apply_instant(pane, |r| r.text = text, w, cx);
                }
            }
        });
        let owner = input.clone();
        let job = cx.background_spawn(async move {
            let mut counts = BTreeMap::<String, usize>::new();
            for &i in order.iter() {
                let e = &directory.entries[i];
                if e.kind != Kind::Directory {
                    *counts.entry(extension(e)).or_default() += 1;
                }
            }
            let mut rows: Vec<_> = counts.into_iter().collect();
            rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            rows
        });
        let task = cx.spawn(async move |weak, cx| {
            let counts = Arc::new(job.await);
            let _ = weak.update(cx, |this, cx| {
                for p in &mut this.panes {
                    for tab in &mut p.tabs {
                        if let Some(q) = &mut tab.search.quick
                            && q.input == owner
                        {
                            q.counts = counts;
                            cx.notify();
                            return;
                        }
                    }
                }
            });
        });
        let tab = self.panes[id.index()].tab_mut();
        tab.search.quick = Some(Quick {
            input: input.clone(),
            _watch: watch,
            _task: task,
            rule: Default::default(),
            counts: Default::default(),
        });
        input.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
    fn apply_instant(
        &mut self,
        id: PaneId,
        f: impl FnOnce(&mut Rule),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.panes[id.index()].tab_mut();
        let Some(q) = &mut tab.search.quick else {
            return;
        };
        f(&mut q.rule);
        if q.enabled() {
            tab.search.scope = Scope::List;
            tab.search.regex = false;
            tab.search.exact = false;
            self.start_search(id, w, cx);
        } else {
            tab.restore_listing();
        }
        cx.notify();
    }
    pub(crate) fn instant_bar(&self, id: PaneId, cx: &Context<Self>) -> Option<Div> {
        let tab = self.pane(id).tab();
        let q = tab.search.quick.as_ref()?;
        let input = q.input.clone();
        let p = self.palette;
        let choices = [tr("全部"), tr("文件"), tr("文件夹")];
        let kind = q.rule.kind;
        let exts = q.rule.extensions.clone();
        let counts = q.counts.clone();
        let owner = cx.weak_entity();
        let other = owner.clone();
        let hint = match exts.len() {
            0 => tr("扩展名").to_owned(),
            1 => label(exts.first()?).chars().take(10).collect(),
            n => format!("{} {n}", tr("扩展名")),
        };
        let idx = id.index();
        let tab_id = tab.id;
        let summary = self.pane_message(id).unwrap_or_else(|| {
            tab.visible()
                .map_or(0, |l| l.order.len())
                .to_string()
                .into()
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .px(px(5.))
                .h(theme::FOOTER)
                .flex_none()
                .bg(p.header)
                .border_t_1()
                .border_color(p.border)
                .capture_action(cx.listener(move |this, _: &Escape, w, cx| {
                    cx.stop_propagation();
                    this.close_filter(id, w, cx)
                }))
                .child(
                    Button::new(("instant-kind", idx))
                        .ghost()
                        .xsmall()
                        .label(choices[kind])
                        .dropdown_caret(true)
                        .dropdown_menu_with_anchor(gpui::Corner::BottomLeft, move |m, _, _| {
                            choices.into_iter().enumerate().fold(m, |m, (i, title)| {
                                let owner = owner.clone();
                                m.item(PopupMenuItem::new(title).checked(i == kind).on_click(
                                    move |_, w, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            if this.pane(id).tab().id == tab_id {
                                                this.apply_instant(
                                                    id,
                                                    |r| {
                                                        r.kind = i;
                                                        if i != 1 {
                                                            r.extensions.clear();
                                                        }
                                                    },
                                                    w,
                                                    cx,
                                                )
                                            }
                                        });
                                    },
                                ))
                            })
                        }),
                )
                .child(
                    Button::new(("instant-ext", idx))
                        .ghost()
                        .xsmall()
                        .label(hint)
                        .dropdown_caret(true)
                        .dropdown_menu_with_anchor(gpui::Corner::BottomLeft, move |m, _, _| {
                            let mut menu = m.scrollable(true).max_h(px(300.)).min_w(px(146.));
                            let reset = other.clone();
                            menu = menu.item(
                                PopupMenuItem::new(tr("所有类型"))
                                    .checked(exts.is_empty())
                                    .on_click(move |_, w, cx| {
                                        let _ = reset.update(cx, |this, cx| {
                                            if this.pane(id).tab().id == tab_id {
                                                this.apply_instant(
                                                    id,
                                                    |r| r.extensions.clear(),
                                                    w,
                                                    cx,
                                                )
                                            }
                                        });
                                    }),
                            );
                            for (ext, n) in counts.iter() {
                                let owner = other.clone();
                                let key = ext.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{}    {n}", label(ext)))
                                        .checked(exts.contains(ext))
                                        .on_click(move |_, w, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                if this.pane(id).tab().id == tab_id {
                                                    this.apply_instant(
                                                        id,
                                                        |r| {
                                                            if r.kind == 2 {
                                                                r.kind = 0;
                                                            }
                                                            if !r.extensions.remove(&key) {
                                                                r.extensions.insert(key.clone());
                                                            }
                                                        },
                                                        w,
                                                        cx,
                                                    )
                                                }
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&input).xsmall().cleanable(true)),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(100.))
                        .truncate()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(summary),
                )
                .child(
                    Button::new(("close-instant", idx))
                        .ghost()
                        .xsmall()
                        .child(icon("close").size(px(14.)))
                        .on_click(cx.listener(move |this, _, w, cx| this.close_filter(id, w, cx))),
                ),
        )
    }
}
#[test]
fn instant_filter_combines_kind_extensions_and_name_without_mutating_snapshot() {
    let entries = [
        "Docs",
        "Draft.JPG",
        "draft.png",
        "Draft.zip",
        "Readme",
        "other.png",
    ]
    .map(|name| {
        let path = std::path::PathBuf::from(name);
        Entry {
            name: name.into(),
            extension: path.extension().map(|s| s.to_owned()),
            path,
            kind: if name == "Docs" {
                Kind::Directory
            } else {
                Kind::File
            },
            hidden: false,
            symlink: false,
            size: None,
            modified: None,
            details: Default::default(),
        }
    });
    let dir = Directory {
        entries: entries.into(),
        skipped: 0,
    };
    let mut rule = Rule {
        kind: 1,
        text: "draft".into(),
        extensions: ["jpg".into(), "png".into()].into(),
    };
    let list = rule.matches(dir.clone(), Sort::default());
    assert_eq!(list.order.len(), 2);
    assert!(list.order.contains(&1) && list.order.contains(&2));
    assert!(Arc::ptr_eq(&list.directory.entries, &dir.entries));
    rule.extensions.clear();
    rule.text.clear();
    rule.kind = 2;
    assert_eq!(&*rule.matches(dir.clone(), Sort::default()).order, &[0]);
    rule.kind = 0;
    rule.extensions.insert(String::new());
    assert_eq!(&*rule.matches(dir, Sort::default()).order, &[4]);
}
