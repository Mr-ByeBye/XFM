use super::*;
use gpui::{Entity, Render, Subscription, WeakEntity, anchored, point};
use gpui::{ScrollStrategy, UniformListScrollHandle};
use gpui_component::{
    WindowExt,
    input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp},
    tooltip::Tooltip,
};
use std::collections::HashMap;
use xfm_core::tr;
mod sections;
use sections::Sections;
mod result;
use result::result_row;

pub(crate) struct Finder {
    owner: WeakEntity<Workspace>,
    pane: PaneId,
    field: Entity<InputState>,
    cursor: usize,
    scroll: UniformListScrollHandle,
    preview: Option<(PaneId, String)>,
    delay: Option<gpui::Task<()>>,
    rail: ScrollHandle,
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
    fn finder_panes(&self, first: PaneId) -> impl Iterator<Item = PaneId> + use<> {
        [first, first.other()]
            .into_iter()
            .take(if self.dual { 2 } else { 1 })
    }

    // 查找仅统计可见分栏内已打开的组, 不依赖横排折叠状态或保存的快照
    fn finder_has_groups(&self, first: PaneId) -> bool {
        !self.tab_groups.is_empty()
            && self
                .finder_panes(first)
                .any(|id| self.pane(id).tabs.iter().any(|tab| !tab.group.is_empty()))
    }

    pub(crate) fn find_tab(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let id = if id == PaneId::Results {
            self.active
        } else {
            id
        };
        let hint = if self.finder_has_groups(id) {
            tr("查找标签页, 组名, 路径或拼音")
        } else {
            tr("搜索标签页, 路径或拼音")
        };
        let field = cx.new(|cx| InputState::new(w, cx).placeholder(hint));
        let owner = cx.weak_entity();
        let cursor = self.pane(id).current;
        self.tab_finder = Some(cx.new(|cx| {
            let watch = cx.subscribe(&field, |this: &mut Finder, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.cursor = 0;
                    this.preview = None;
                    this.delay = None;
                    this.rail.set_offset(Default::default());
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            });
            let scroll = UniformListScrollHandle::new();
            scroll.scroll_to_item(cursor, ScrollStrategy::Center);
            Finder {
                owner,
                preview: None,
                delay: None,
                rail: Default::default(),
                pane: id,
                field: field.clone(),
                cursor,
                scroll,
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
                && !main.privacy.active()
                && (main.dual || pane == main.active)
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
        let q = self
            .field
            .read(cx)
            .value()
            .trim()
            .to_lowercase()
            .replace('\\', "/");
        let grouped = ws.finder_has_groups(self.pane);
        let mut titles = std::collections::HashSet::new();
        let mut duplicate = false;
        let panes = ws.finder_panes(self.pane);
        let mut found = Vec::new();
        let mut best = [u8::MAX; 3];
        for pane in panes {
            for (index, tab) in ws.pane(pane).tabs.iter().enumerate() {
                let rank = if q.is_empty() {
                    if !grouped && !duplicate {
                        duplicate = !titles.insert(ws.tab_title(tab).to_lowercase());
                    }
                    0
                } else {
                    let title = ws.tab_title(tab);
                    let path = tab.address();
                    let raw = format!(
                        "{} {} {} {}",
                        title,
                        path,
                        tab.group,
                        tab.path().to_string_lossy()
                    )
                    .to_lowercase()
                    .replace('\\', "/");
                    let cache = self.terms.entry((pane.index(), tab.id)).or_default();
                    let Some(rank) = cache.rank(&title, raw, &q) else {
                        continue;
                    };
                    rank
                };
                best[pane.index()] = best[pane.index()].min(rank);
                found.push((pane, index, tab.id, rank));
            }
        }
        // 优先显示标题命中的面板, 保留面板分组和同分标签的原有顺序
        if !q.is_empty() {
            found.sort_by_key(|(pane, _, _, rank)| (best[pane.index()], *pane != self.pane, *rank));
        }

        let max_h = (w.viewport_size().height - px(142.)).clamp(px(64.), px(402.));
        let width = px(if grouped { 570. } else { 370. }).min(w.viewport_size().width - px(14.));
        let sidebar = grouped && width >= px(364.);
        let mut sections = Sections::default();
        if sidebar {
            for &(pane, index, _, _) in &found {
                sections.add(ws, pane, index);
            }
        }
        let total = found.len();
        if let Some(key) = &self.preview {
            if sidebar && sections.contains(key) {
                found.retain(|(pane, index, _, _)| {
                    *pane == key.0 && ws.pane(*pane).tabs[*index].group == key.1
                });
            } else {
                self.preview = None;
            }
        }
        let n = found.len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        let selected = found.get(self.cursor).map(|(pane, _, id, _)| (*pane, *id));
        let details = grouped || !q.is_empty() || duplicate;
        let height = px(if details { 41. } else { 28. });
        let size = if sidebar {
            max_h.min(px(186.).max(height * total as f32))
        } else {
            max_h.min(height * n.max(1) as f32)
        };
        let entity = cx.entity();
        let rows = gpui::uniform_list("found-tabs", n, move |range, _, cx| {
            entity.update(cx, |this, cx| {
                let Some(owner) = this.owner.upgrade() else {
                    return Vec::new();
                };
                let ws = owner.read(cx);
                range
                    .filter_map(|i| {
                        let &(pane, index, id, _) = found.get(i)?;
                        let tab = ws.pane(pane).tabs.get(index).filter(|t| t.id == id)?;
                        Some(result_row(
                            ws,
                            pane,
                            tab,
                            i == this.cursor,
                            height,
                            details,
                            cx,
                        ))
                    })
                    .collect()
            })
        })
        .track_scroll(self.scroll.clone())
        .h(size)
        .w_full();
        let results = div()
            .flex()
            .h(size)
            .when(sidebar, |d| {
                d.child(self.group_list(ws, sections, width, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(n == 0, |d| {
                        d.child(div().p_2().text_color(p.muted).child(tr("没有匹配项")))
                    })
                    .when(n > 0, |d| d.child(rows)),
            );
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
            .w(width)
            .bg(p.canvas)
            .text_color(p.text)
            .rounded(px(6.))
            .border_1()
            .border_color(p.border)
            .shadow_lg()
            .occlude()
            .child(Input::new(&self.field).small())
            .child(results)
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
                    this.scroll
                        .scroll_to_item(this.cursor, ScrollStrategy::Center);
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                if n > 0 {
                    this.cursor = (this.cursor + n - 1) % n;
                    this.scroll
                        .scroll_to_item(this.cursor, ScrollStrategy::Center);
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
            .map(|b| {
                // 竖向标签栏占满整栏高度, 查找按钮固定在顶端, 面板向文件列表一侧展开
                if ws.desktop.view.vertical_tabs {
                    let right = if ws.tabs_on_right(pane) {
                        b.right()
                    } else {
                        b.left() + width
                    };
                    point(right, b.top() + theme::TAB_HEIGHT)
                } else {
                    point(b.right(), b.bottom())
                }
            })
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
