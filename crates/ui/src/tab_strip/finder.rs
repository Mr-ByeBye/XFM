use super::*;
use gpui::{Entity, Render, Subscription, WeakEntity, anchored, point};
use gpui_component::{
    WindowExt,
    input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp},
    tooltip::Tooltip,
};
use std::collections::HashMap;
use xfm_core::tr;

pub(crate) struct Finder {
    owner: WeakEntity<Workspace>,
    pane: PaneId,
    field: Entity<InputState>,
    cursor: usize,
    scroll: ScrollHandle,
    _watch: Subscription,
    terms: HashMap<(usize, usize), TabTerms>,
}
type Target = (PaneId, usize);
fn keys(s: &str) -> String {
    let (full, short) = crate::commands::phonetic_keys(s);
    format!("{s} {full} {short}")
}
#[derive(Default)]
struct TabTerms {
    raw: String,
    title: String,
    all: String,
}
impl TabTerms {
    fn rank(&mut self, title: &str, raw: String, q: &str) -> Option<u8> {
        if self.raw != raw {
            self.title = keys(&title.to_lowercase());
            self.all = keys(&raw);
            self.raw = raw;
        }
        if self.title.split(' ').any(|part| part == q) {
            Some(0)
        } else if q.split_whitespace().all(|word| self.title.contains(word)) {
            Some(1)
        } else if q.split_whitespace().all(|word| self.all.contains(word)) {
            Some(2)
        } else {
            None
        }
    }
}
impl Workspace {
    pub(crate) fn find_tab(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let id = if id == PaneId::Results {
            self.active
        } else {
            id
        };
        let field = cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索标签页, 路径或拼音")));
        let owner = cx.weak_entity();
        let cursor = self.pane(id).current;
        self.tab_finder = Some(cx.new(|cx| {
            let watch = cx.subscribe(&field, |this: &mut Finder, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.cursor = 0;
                    this.scroll.scroll_to_item(0);
                    cx.notify();
                }
            });
            Finder {
                owner,
                pane: id,
                field: field.clone(),
                cursor,
                scroll: Default::default(),
                _watch: watch,
                terms: Default::default(),
            }
        }));
        field.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
}
impl Finder {
    fn choose(&self, target: Option<Target>, close: bool, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |main, cx| {
            if !close {
                main.tab_finder = None;
            }
            if let Some((pane, id)) = target
                && let Some(index) = main.pane(pane).tabs.iter().position(|t| t.id == id)
            {
                if close {
                    main.close_tab(pane, index, w, cx);
                    self.field.update(cx, |s, cx| s.focus(w, cx));
                } else {
                    main.tab_targets[pane.index()].borrow_mut().active_tab = None;
                    main.switch_tab(pane, index, w, cx);
                }
            } else {
                main.pane(main.active).list_focus.focus(w);
            }
            cx.notify();
        });
        cx.notify();
    }
}
impl Render for Finder {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(main) = self.owner.upgrade() else {
            return div();
        };
        let ws = main.read(cx);
        let p = ws.palette;
        let q = self.field.read(cx).value().trim().to_lowercase();
        let mut counts = HashMap::<String, usize>::new();
        let panes = [self.pane, self.pane.other()]
            .into_iter()
            .take(if ws.dual { 2 } else { 1 });
        let mut found = Vec::new();
        let mut best = [u8::MAX; 3];
        for pane in panes {
            for (index, tab) in ws.pane(pane).tabs.iter().enumerate() {
                let title = ws.tab_title(tab);
                *counts.entry(title.to_lowercase()).or_default() += 1;
                let path = tab.address();
                let rank = if q.is_empty() {
                    0
                } else {
                    let raw = format!(
                        "{} {} {} {}",
                        title,
                        path,
                        tab.group,
                        tab.path().to_string_lossy()
                    )
                    .to_lowercase();
                    let cache = self.terms.entry((pane.index(), tab.id)).or_default();
                    let Some(rank) = cache.rank(&title, raw, &q) else {
                        continue;
                    };
                    rank
                };
                best[pane.index()] = best[pane.index()].min(rank);
                found.push((pane, index, tab, title, path, rank));
            }
        }
        // 优先显示标题命中的面板, 保留面板分组和同分标签的原有顺序
        if !q.is_empty() {
            found.sort_by_key(|(pane, _, _, _, _, rank)| {
                (best[pane.index()], *pane != self.pane, *rank)
            });
        }
        let n = found.len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        let selected = found
            .get(self.cursor)
            .map(|(pane, _, tab, _, _, _)| (*pane, tab.id));
        let mut rows = div()
            .id("found-tabs")
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .max_h((w.viewport_size().height - px(204.)).clamp(px(84.), px(402.)));
        let mut last = None;
        for (i, (pane, index, tab, title, path, _)) in found.into_iter().enumerate() {
            let target = (pane, tab.id);
            let current = index == ws.pane(pane).current;
            let duplicate = counts[&title.to_lowercase()] > 1;
            let group = last != Some(pane);
            last = Some(pane);
            let symbol = tab_symbol(tab);
            let glyph = if matches!(symbol, "folder" | "disk")
                && tab.analysis.is_none()
                && !tab.locked
                && let Some(row) = ws.browser.clouds.root(tab.path())
            {
                ws.browser.clouds.glyph(row, 16.)
            } else {
                icon(symbol)
                    .size(px(16.))
                    .monochrome(tab.color != TabColor::Default)
                    .text_color(p.tab_color(tab.color))
                    .into_any_element()
            };
            let tip = path.clone();
            let path = if path.chars().count() > 40 {
                format!(
                    "...{}",
                    path.chars()
                        .skip(path.chars().count() - 38)
                        .collect::<String>()
                )
            } else {
                path
            };
            rows = rows.child(
                div()
                    .flex_none()
                    .when(group && ws.dual, |d| {
                        d.child(
                            div()
                                .px_2()
                                .py_1()
                                .text_color(p.muted)
                                .text_size(px(11.))
                                .child(pane.label(ws.stacked)),
                        )
                    })
                    .child(
                        div()
                            .id(("found", i))
                            .group("found-row")
                            .flex()
                            .items_center()
                            .px_2()
                            .py_1()
                            .gap_2()
                            .rounded(theme::RADIUS)
                            .cursor_pointer()
                            .when(self.cursor == i, |d| d.bg(p.selected))
                            .hover(move |s| s.bg(p.hover))
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                            .child(glyph)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .flex_1()
                                    .child(div().truncate().child(title))
                                    .when(duplicate || !q.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.))
                                                .text_color(p.muted)
                                                .child(path),
                                        )
                                    }),
                            )
                            .when(!tab.group.is_empty(), |d| {
                                d.child(
                                    div()
                                        .max_w(px(80.))
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(tab.group.clone()),
                                )
                            })
                            .when(current, |d| {
                                d.child(icon("check").size(px(13.)).text_color(p.accent))
                            })
                            .when(tab.locked && symbol != "lock", |d| {
                                d.child(icon("lock").size(px(13.)))
                            })
                            .when(!tab.locked && ws.pane(pane).tabs.len() > 1, |d| {
                                d.child(
                                    div()
                                        .id(("close-found", i))
                                        .p_1()
                                        .opacity(0.)
                                        .group_hover("found-row", |s| s.opacity(1.))
                                        .child(icon("close").size(px(13.)))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.choose(Some(target), true, w, cx)
                                        })),
                                )
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.choose(Some(target), false, w, cx)
                            })),
                    ),
            );
        }
        let owner = self.owner.clone();
        let pane = self.pane;
        let menu = Button::new("found-groups")
            .ghost()
            .small()
            .label(tr("标签页组"))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |menu, w, cx| {
                customize::groups(menu, pane, None, &owner, w, cx)
            });
        let panel = div()
            .id("find-tabs")
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .w(px(370.).min(w.viewport_size().width - px(14.)))
            .bg(p.canvas)
            .text_color(p.text)
            .rounded(px(6.))
            .border_1()
            .border_color(p.border)
            .shadow_lg()
            .occlude()
            .child(Input::new(&self.field).small())
            .when(n == 0, |d| {
                d.child(div().p_2().text_color(p.muted).child(tr("没有匹配项")))
            })
            .child(rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl_2()
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_size(px(12.))
                            .child(xfm_core::i18n::render("{} 个标签页", &[n.to_string()])),
                    )
                    .child(menu),
            )
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                if n > 0 {
                    this.cursor = (this.cursor + 1) % n;
                    this.scroll.scroll_to_item(this.cursor);
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                if n > 0 {
                    this.cursor = (this.cursor + n - 1) % n;
                    this.scroll.scroll_to_item(this.cursor);
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(move |this, _: &Enter, w, cx| {
                cx.stop_propagation();
                if selected.is_some() {
                    this.choose(selected, false, w, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, w, cx| {
                cx.stop_propagation();
                this.choose(None, false, w, cx)
            }));
        let anchor = ws.tab_targets[pane.index()]
            .borrow()
            .strip
            .map(|b| point(b.right() + px(20.), b.bottom()))
            .unwrap_or(point(w.viewport_size().width - px(12.), px(96.)));
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("dismiss-finder")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.choose(None, false, w, cx)
                        }),
                    ),
            )
            .child(
                anchored()
                    .position(anchor)
                    .anchor(gpui::Corner::TopRight)
                    .snap_to_window()
                    .child(panel),
            )
    }
}
#[test]
fn find_tabs_by_pinyin_and_path() {
    let key = keys("项目文件 安装包 d:/src/xfm");
    for term in ["xmwj", "xiangmu", "azb", "src/xfm"] {
        assert!(key.contains(term));
    }
}
#[cfg(test)]
mod tests {
    use super::TabTerms;
    #[test]
    fn tab_titles_outrank_a_shared_parent_even_in_pinyin() {
        let mut terms = TabTerms::default();
        assert_eq!(
            terms.rank("Docs", "docs /项目文件夹/docs".into(), "xmwj"),
            Some(2)
        );
        assert_eq!(
            terms.rank("项目文件", "项目文件 /项目文件夹/docs".into(), "xmwj"),
            Some(0)
        );
        assert_eq!(
            terms.rank("项目文件", "项目文件 /项目文件夹/docs".into(), "xiangmu"),
            Some(1)
        );
        assert_eq!(
            terms.rank("项目文件", "项目文件 /项目文件夹/docs".into(), "readme"),
            None
        );
    }
}
