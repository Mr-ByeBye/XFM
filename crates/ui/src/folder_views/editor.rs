use super::*;
use crate::icons::icon;
use crate::settings::{divider, setting_row};
use gpui::AnyWindowHandle;
use gpui::{Entity, Render, Subscription};
use gpui_component::switch::Switch;
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    menu::DropdownMenu,
};
use xfm_core::FolderViews;
mod columns;
mod filters;
mod grouping;
mod modes;
fn section(p: theme::Palette, title: &'static str) -> Div {
    div()
        .border_1()
        .border_color(p.border)
        .rounded_sm()
        .overflow_hidden()
        .child(
            row()
                .bg(p.sidebar)
                .px(theme::INSET)
                .py(theme::GAP)
                .border_b_1()
                .border_color(p.border)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.accent)
                .child(tr(title)),
        )
}
fn hint(p: theme::Palette, s: &'static str) -> Div {
    div()
        .px(theme::INSET)
        .py_2()
        .text_size(theme::SMALL_TEXT)
        .text_color(p.muted)
        .child(tr(s))
}
mod pages;
mod scope;
mod target;

impl Form {
    pub(crate) fn create(
        main: &Entity<Workspace>,
        owner_window: AnyWindowHandle,
        id: PaneId,
        page: usize,
        w: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let ws = main.read(cx);
        let owner = main.downgrade();
        let rule = Self::initial(ws, id);
        let prefs = ws.desktop.view.folders.clone();
        let tags = !ws.desktop.quick_tools.disable_tags;
        cx.new(|cx| {
            let mut watch = Vec::new();
            let width = rule
                .view
                .columns
                .iter()
                .find(|c| c.key == Name)
                .and_then(|c| c.width)
                .map(|n| n.to_string())
                .unwrap_or_default();
            let fields = [
                ("", "搜索列"),
                (&rule.options.include, "显示筛选"),
                (&rule.options.exclude, "隐藏筛选"),
                ("", "模板名称"),
                (width.as_str(), "自动宽度"),
                (&rule.options.include_dirs, "显示筛选"),
                (rule.options.exclude_dirs(), "隐藏筛选"),
            ]
            .map(|(v, h)| {
                let index = watch.len();
                let input = cx.new(|cx| {
                    let s = InputState::new(w, cx);
                    let s = if matches!(index, 1 | 2 | 5 | 6) {
                        s.multi_line(true).rows(3)
                    } else {
                        s
                    };
                    s.default_value(v.to_owned()).placeholder(tr(h))
                });
                watch.push(cx.subscribe(
                    &input,
                    move |f: &mut Form, input, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            if index == 0 {
                                f.scroll[0].set_offset(Default::default());
                            }
                            if index == 4
                                && let Some(c) =
                                    f.rule.view.columns.iter_mut().find(|c| c.key == f.chosen)
                            {
                                let v = input.read(cx).value();
                                if f.error == Some(tr("请输入有效宽度")) {
                                    f.error = None
                                }
                                if v.trim().is_empty() {
                                    c.width = None;
                                } else if let Ok(n) = v.trim().parse::<u16>() {
                                    c.width = Some(n.clamp(48, 2048));
                                } else {
                                    f.error = Some(tr("请输入有效宽度"))
                                }
                            }
                        }
                        cx.notify()
                    },
                ));
                input
            });
            Form {
                owner,
                owner_window,
                baseline: rule.clone(),
                original: prefs.clone(),
                pending: None,
                choosing: false,
                saving_template: false,
                rule,
                prefs,
                tags,
                page,
                scroll: Default::default(),
                group: 0,
                chosen: Name,
                fields,
                _watch: watch,
                full: false,
                remove: None,
                error: None,
            }
        })
    }
}
pub(crate) struct Form {
    owner_window: AnyWindowHandle,
    owner: WeakEntity<Workspace>,
    baseline: FolderRule,
    original: FolderViews,
    pending: Option<std::path::PathBuf>,
    choosing: bool,
    saving_template: bool,
    rule: FolderRule,
    prefs: FolderViews,
    tags: bool,
    page: usize,
    scroll: [gpui::ScrollHandle; 3],
    group: usize,
    chosen: SortKey,
    fields: [Entity<InputState>; 7],
    _watch: Vec<Subscription>,
    full: bool,
    remove: Option<(bool, usize)>,
    error: Option<&'static str>,
}
fn row() -> Div {
    div().flex().items_center().gap_2().flex_none()
}
fn stack() -> Div {
    div().flex().flex_col().min_w_0().gap_2()
}
fn btn(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> Button {
    Button::new(id).small().label(label)
}
impl Form {
    fn value(&self, i: usize, cx: &App) -> String {
        self.fields[i].read(cx).value().to_string()
    }
    fn set(&self, i: usize, v: String, w: &mut Window, cx: &mut Context<Self>) {
        self.fields[i].update(cx, |s, cx| s.set_value(v, w, cx))
    }
    fn draft(&self, cx: &App) -> FolderRule {
        let mut r = self.rule.clone();
        r.options.include = self.value(1, cx);
        r.options.exclude = self.value(2, cx);
        r.options.include_dirs = self.value(5, cx);
        let dirs = self.value(6, cx);
        if r.options.exclude_dirs.is_some()
            || dirs != r.options.exclude
            || r.options.regex[1] != r.options.regex[3]
        {
            r.options.exclude_dirs = Some(dirs)
        }
        r
    }
    fn choose(&mut self, key: SortKey, w: &mut Window, cx: &mut Context<Self>) {
        self.chosen = key;
        self.set(
            4,
            self.rule
                .view
                .columns
                .iter()
                .find(|c| c.key == key)
                .and_then(|c| c.width)
                .map(|w| w.to_string())
                .unwrap_or_default(),
            w,
            cx,
        );
        cx.notify()
    }
    fn load(&mut self, mut r: FolderRule, w: &mut Window, cx: &mut Context<Self>) {
        r.view.path = self.rule.view.path.clone();
        r.scope = self.rule.scope;
        if let Some(main) = self.owner.upgrade() {
            main.read(cx)
                .sync_tag_column(&r.view.path, r.options.tag_column, &mut r.view.columns);
        }
        if !self.tags {
            r.view.columns.retain(|c| c.key != Tags)
        }
        self.set(1, r.options.include.clone(), w, cx);
        self.set(2, r.options.exclude.clone(), w, cx);
        self.set(5, r.options.include_dirs.clone(), w, cx);
        self.set(6, r.options.exclude_dirs().to_owned(), w, cx);
        self.rule = r;
        self.choose(Name, w, cx);
        self.page = 0;
    }
    fn menu(
        &self,
        id: &'static str,
        title: String,
        items: Vec<String>,
        action: fn(&mut Form, usize, &mut Window, &mut Context<Form>),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        btn(id, title)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |mut m, _, _| {
                for (i, label) in items.iter().enumerate() {
                    let weak = weak.clone();
                    m = m.item(PopupMenuItem::new(label.clone()).on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |f, cx| {
                            action(f, i, w, cx);
                            cx.notify()
                        });
                    }));
                }
                m
            })
    }
}
impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(main) = self.owner.upgrade() else {
            return div();
        };
        let ws = main.read(cx);
        let p = ws.palette;
        let target = self.target_bar(ws, p, cx);
        if self.rule.view.path.as_os_str().is_empty() {
            return div().size_full().child(target).child(
                div()
                    .p_3()
                    .text_color(p.muted)
                    .child(tr("请先打开普通文件夹, 再设置文件夹视图")),
            );
        }
        let mut tabs = row()
            .gap_1()
            .flex_wrap()
            .border_b_1()
            .border_color(p.border)
            .px_3();
        for (i, title) in ["显示列", "排序", "分组", "视图", "筛选", "应用范围"]
            .iter()
            .enumerate()
        {
            tabs = tabs.child(
                div()
                    .id(("view-page", i))
                    .px_2()
                    .py_2()
                    .text_size(theme::BODY_TEXT)
                    .border_b_2()
                    .border_color(if self.page == i {
                        p.accent
                    } else {
                        p.border.opacity(0.)
                    })
                    .text_color(if self.page == i { p.accent } else { p.text })
                    .when(self.page == i, |v| {
                        v.font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .hover(move |s| s.bg(p.hover))
                    .child(tr(title))
                    .on_click(cx.listener(move |f, _, _, cx| {
                        f.page = i;
                        f.scroll[2].set_offset(Default::default());
                        if f.error != Some(tr("请输入有效宽度")) {
                            f.error = None
                        }
                        cx.notify()
                    })),
            )
        }
        let mut presets = PRESETS
            .iter()
            .map(|(label, _)| tr(label).to_owned())
            .collect::<Vec<_>>();
        presets.extend(self.prefs.templates.iter().map(|t| t.label.clone()));
        let top = row()
            .px_3()
            .pt_2()
            .flex_wrap()
            .child(self.menu(
                "presets",
                tr("选择预设").into(),
                presets,
                |f, i, w, cx| {
                    let mut r = f.draft(cx);
                    if i < PRESETS.len() {
                        preset(&mut r, i, f.full)
                    } else if let Some(t) = f.prefs.templates.get(i - PRESETS.len()) {
                        if f.full {
                            r = t.clone()
                        } else {
                            r.view.columns = t.view.columns.clone();
                            r.options.align = t.options.align.clone();
                            r.options.tag_column = t.options.tag_column;
                            r.label = t.label.clone()
                        }
                    }
                    f.load(r, w, cx)
                },
                cx,
            ))
            .child(
                Checkbox::new("full")
                    .checked(self.full)
                    .label(tr("应用完整视图"))
                    .on_click(cx.listener(|f, v: &bool, _, cx| {
                        f.full = *v;
                        cx.notify()
                    })),
            )
            .child(div().flex_1())
            .when(!self.saving_template, |d| {
                d.child(
                    btn("save-as", tr("另存为模板"))
                        .ghost()
                        .on_click(cx.listener(|f, _, w, cx| {
                            f.saving_template = true;
                            f.fields[3].update(cx, |s, cx| s.focus(w, cx));
                            cx.notify()
                        })),
                )
            })
            .when(self.saving_template, |d| {
                d.child(div().w(px(138.)).child(Input::new(&self.fields[3]).small()))
                    .child(
                        btn("template", tr("保存"))
                            .disabled(self.value(3, cx).trim().is_empty())
                            .on_click(cx.listener(|f, _, w, cx| {
                                let mut t = f.draft(cx);
                                if !f.validate_filters(&t, w, cx) {
                                    return;
                                }
                                t.label = f.value(3, cx).trim().to_owned();
                                if f.prefs.templates.iter().any(|p| p.label == t.label) {
                                    f.error = Some(tr("模板名称已存在"));
                                    cx.notify();
                                    return;
                                }
                                t.options.manual.clear();
                                t.view.extra.manual = false;
                                t.scope = ViewScope::Here;
                                t.view.path.clear();
                                f.prefs.templates.push(t);
                                f.set(3, String::new(), w, cx);
                                f.saving_template = false;
                                f.page = 5;
                                f.error = None;
                                cx.notify()
                            })),
                    )
                    .child(
                        btn("dismiss-save", tr("取消"))
                            .ghost()
                            .on_click(cx.listener(|f, _, w, cx| {
                                f.saving_template = false;
                                f.set(3, String::new(), w, cx);
                                cx.notify()
                            })),
                    )
            });
        let body = match self.page {
            0 => self.columns(p, cx),
            1 => self.sort_page(p, cx),
            2 => self.group_page(ws, p, cx),
            3 => self.mode_page(p, cx),
            4 => self.filters(p, cx),
            _ => self.rules(p, cx),
        };
        let scope = match self.rule.scope {
            ViewScope::Here => tr("仅当前目录"),
            ViewScope::Tree => tr("包含子目录"),
            ViewScope::Global => tr("全局默认"),
            ViewScope::Category(n) => PRESETS.get(n).map_or("-", |p| tr(p.0)),
        };
        let management_changed = !target::same_preferences(&self.prefs, &self.original);
        let management_only = management_changed && self.draft(cx) == self.baseline;
        let footer = if let Some(path) = &self.pending {
            self.confirm_switch(path, p, cx)
        } else {
            row()
                .flex_wrap()
                .px_3()
                .py_2()
                .bg(p.sidebar)
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.muted)
                        .child(format!(
                            "{}   /   {}",
                            scope,
                            Display::restored(&self.rule.view).item().1
                        )),
                )
                .when_some(self.error, |d, s| {
                    d.child(
                        div()
                            .text_color(if s == tr("已保存") {
                                p.accent
                            } else {
                                p.error
                            })
                            .child(s),
                    )
                })
                .child(
                    btn("cancel", tr("放弃更改"))
                        .ghost()
                        .on_click(cx.listener(|f, _, w, cx| f.reload(w, cx))),
                )
                .when(
                    self.page == 5 && management_changed && !management_only,
                    |d| {
                        d.child(
                            btn("save-rules", tr("仅保存管理更改"))
                                .outline()
                                .on_click(cx.listener(|f, _, w, cx| f.submit(false, w, cx))),
                        )
                    },
                )
                .child(
                    btn(
                        "ok",
                        tr(if management_only {
                            "保存设置"
                        } else {
                            "应用"
                        }),
                    )
                    .primary()
                    .on_click(cx.listener(|f, _, w, cx| f.submit(true, w, cx))),
                )
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_size(theme::SMALL_TEXT)
            .child(target)
            .child(tabs)
            .when(self.page == 0 || self.saving_template, |d| d.child(top))
            .child(if self.page == 0 {
                body
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id(("body", self.page))
                            .size_full()
                            .p_3()
                            .track_scroll(&self.scroll[2])
                            .overflow_y_scroll()
                            .child(body.text_size(theme::BODY_TEXT)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(gpui_component::scroll::Scrollbar::vertical(&self.scroll[2])),
                    )
            })
            .child(footer)
    }
}
