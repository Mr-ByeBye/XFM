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
mod git;
mod grouping;
mod headers;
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
mod schemes;
mod scope;
mod target;

impl Form {
    pub(crate) fn show_view(&mut self, cx: &mut Context<Self>) {
        self.page = 3;
        self.scroll[2].set_offset(Default::default());
        cx.notify();
    }

    fn global_view(&self, p: theme::Palette, cx: &mut Context<Self>) -> Div {
        let Some(settings) = self.settings.upgrade() else {
            return div();
        };
        let controls = settings.update(cx, |s, cx| s.view_key_controls(p, cx));
        section(p, "视图与缩放 (全局, 立即生效)").child(controls)
    }

    pub(crate) fn create(
        main: &Entity<Workspace>,
        owner_window: AnyWindowHandle,
        settings: WeakEntity<crate::settings::Settings>,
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
        let git = (ws.desktop.git_executable.clone(), ws.desktop.git_enabled());
        let platform = ws.browser.platform.clone();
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
                ("", "搜索所有分类"),
                (&rule.options.include, "显示筛选"),
                (&rule.options.exclude, "隐藏筛选"),
                ("", "方案名称"),
                (width.as_str(), "自动宽度"),
                (&rule.options.include_dirs, "显示筛选"),
                (rule.options.exclude_dirs(), "隐藏筛选"),
                ("", "组合名称"),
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
                                && f.page != 6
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
                git: git::Setup::new(git.0, git.1, platform, cx),
                owner,
                owner_window,
                settings,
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
                remove_header: false,
                chosen: Name,
                fields,
                _watch: watch,
                remove: None,
                error: None,
            }
        })
    }
}
pub(crate) struct Form {
    settings: WeakEntity<crate::settings::Settings>,
    git: git::Setup,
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
    scroll: [gpui::ScrollHandle; 4],
    group: usize,
    remove_header: bool,
    chosen: SortKey,
    fields: [Entity<InputState>; 8],
    _watch: Vec<Subscription>,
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
    fn management_changed(&self) -> bool {
        if self.git.path != self.git.original {
            return true;
        }
        !target::same_preferences(&self.prefs, &self.original)
    }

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
        self.page = 0;
        self.reset_picker(w, cx);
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
        let p = main.read(cx).palette;
        let global = (self.page == 3 || self.rule.view.path.as_os_str().is_empty())
            .then(|| self.global_view(p, cx));
        let ws = main.read(cx);
        let target = self.target_bar(ws, p, cx);
        if self.rule.view.path.as_os_str().is_empty() {
            let empty = div()
                .id("empty-header-settings")
                .size_full()
                .overflow_y_scroll()
                .child(target);
            let empty = empty.child(self.git_row(p, cx));
            return div().size_full().child(
                empty.children(global).child(
                    div()
                        .p_3()
                        .text_color(p.muted)
                        .child(tr("请先打开普通文件夹, 再设置文件夹视图")),
                ),
            );
        }
        let mut tabs = row()
            .gap_1()
            .flex_wrap()
            .border_b_1()
            .border_color(p.border)
            .px_3();
        for (i, title) in [
            "显示列",
            "排序",
            "分组",
            "视图",
            "筛选",
            "方案与规则",
            "表头菜单",
        ]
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
                    .on_click(cx.listener(move |f, _, w, cx| {
                        if f.page == i {
                            return;
                        }
                        let switch_editor = i == 6 || f.page == 6;
                        f.page = i;
                        if switch_editor {
                            f.reset_picker(w, cx);
                        }
                        f.remove = None;
                        f.remove_header = false;
                        f.scroll[2].set_offset(Default::default());
                        if f.error != Some(tr("请输入有效宽度")) {
                            f.error = None
                        }
                        cx.notify()
                    })),
            )
        }
        let body = match self.page {
            0 => self.columns(p, cx),
            6 => self.menu_page(p, cx),
            1 => self.sort_page(p, cx),
            2 => self.group_page(ws, p, cx),
            3 => self.mode_page(p, cx).children(global),
            4 => self.filters(p, cx),
            _ => self.rules(p, cx),
        };
        let management_changed = self.management_changed();
        let management_only =
            (management_changed || self.page == 6) && self.draft(cx) == self.baseline;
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
                .child(self.scope_footer(ws, p, cx))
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
                    .disabled(self.saving_template || (management_only && !management_changed))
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
            .when(self.page == 0 || self.saving_template, |d| {
                d.child(self.scheme_bar(p, cx))
            })
            .child(if matches!(self.page, 0 | 6) {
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
