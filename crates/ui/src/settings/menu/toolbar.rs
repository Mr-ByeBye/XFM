//! 两端共用范围, 搜索和布局操作. 切换视图不改写菜单配置
use super::*;
use gpui_component::Selectable;
use plan::Origin;
impl Settings {
    fn column_heading(title: &'static str, p: Palette) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(40.))
            .px(px(10.))
            .flex_shrink_0()
            .child(icon("list").size(px(15.)).text_color(p.accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(title)),
            )
    }

    pub(super) fn target_heading(
        &self,
        ws: &Workspace,
        id: &str,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        Self::column_heading("XFM 主菜单", p).when(
            ws.session_writer.is_some()
                && !self.menu_busy()
                && !(cfg!(windows) && ws.windows_native_menu),
            |d| d.child(self.group_controls_bar(ws, id, cx)),
        )
    }

    pub(super) fn source_heading(
        &self,
        origins: Vec<Origin>,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let busy = self.catalog.loading;
        #[cfg(windows)]
        let busy = busy
            || !self.catalog.uses_catalog()
                && (self.catalog.studio.loading() || self.catalog.scope() == Scope::Drive);
        Self::column_heading("可用命令", p)
            .child(self.origin_selector(origins, cx))
            .child(
                Button::new("menu-reload")
                    .small()
                    .ghost()
                    .compact()
                    .w_6()
                    .child(icon("refresh").size(px(14.)))
                    .tooltip(tr("重新读取"))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        #[cfg(windows)]
                        if !this.catalog.uses_catalog() {
                            this.close_menu_sample();
                            cx.notify();
                            return;
                        }
                        this.load_catalog(cx)
                    })),
            )
    }

    fn origin_selector(
        &self,
        origins: Vec<Origin>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let current = self.catalog.editor.origin;
        let owner = cx.weak_entity();
        Button::new("menu-origin")
            .xsmall()
            .ghost()
            .label(current.title())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                for &origin in &origins {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(origin.title())
                            .checked(origin == current)
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.catalog.editor.origin = origin;
                                    this.catalog.search_changed();
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            })
    }
    pub(super) fn switch_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.catalog.scope() == scope || self.menu_busy() {
            return;
        }
        self.catalog.group_edit = None;
        self.catalog.programs.remove = None;
        self.catalog.set_scope(scope);
        self.catalog.opened.clear();
        self.catalog.reset_selection();
        self.catalog.search_changed();
        self.catalog
            .editor
            .scroll
            .scroll_to_item(0, gpui::ScrollStrategy::Top);
        #[cfg(windows)]
        {
            self.close_menu_sample();
            self.catalog.studio.clear_tools();
        }
        if self.catalog.uses_catalog() {
            self.load_catalog(cx);
        }
        cx.notify()
    }
    pub(super) fn scope_buttons(&self, cx: &Context<Self>) -> Div {
        let scope = self.catalog.scope();
        let apps = self.catalog.apps_tab;
        div().flex().flex_wrap().items_center().children(
            Scope::VALUES
                .into_iter()
                .enumerate()
                .filter(move |(_, s)| !apps || !matches!(s, Scope::All | Scope::Current))
                .map(|(i, choice)| {
                    Button::new(("menu-scope", i))
                        .small()
                        .ghost()
                        .selected(
                            scope == choice
                                || apps
                                    && matches!(scope, Scope::All | Scope::Current)
                                    && choice == Scope::File,
                        )
                        .disabled(self.catalog.loading || self.menu_busy())
                        .label(choice.label())
                        .on_click(cx.listener(move |this, _, _, cx| this.switch_scope(choice, cx)))
                }),
        )
    }
    pub(super) fn layout_toolbar(
        &self,
        ws: &Workspace,
        narrow: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let catalog = self.catalog.uses_catalog();
        let line = || {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(9.))
                .min_h(px(35.))
                .flex_shrink_0()
        };
        let tabs = line()
            .flex_wrap()
            .child(self.scope_buttons(cx))
            .child(div().flex_1())
            .child(
                Button::new("menu-enabled-first")
                    .small()
                    .ghost()
                    .label(tr("启用优先"))
                    .selected(!self.catalog.editor.original_order)
                    .tooltip(tr("只改变设置列表的显示顺序"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.catalog.editor.original_order = !this.catalog.editor.original_order;
                        this.catalog.search_changed();
                        this.catalog
                            .editor
                            .scroll
                            .scroll_to_item(0, gpui::ScrollStrategy::Top);
                        cx.notify()
                    })),
            )
            .child(self.history_controls(ws, narrow, p, cx));
        let mut details = line().flex_wrap().child(
            div()
                .w(px(if narrow { 174. } else { 215. }))
                .child(Input::new(&self.hidden_menu_input).small().cleanable(true)),
        );
        if !self.hidden_menu_input.read(cx).value().trim().is_empty() {
            details = details.child(
                Button::new("manual-hide")
                    .small()
                    .ghost()
                    .label(tr("按名称隐藏"))
                    .on_click(cx.listener(|this, _, w, cx| {
                        let name = this.hidden_menu_input.read(cx).value().trim().to_owned();
                        if !name.is_empty() {
                            this.transfer(false, name, w, cx)
                        }
                        this.hidden_menu_input
                            .update(cx, |s, cx| s.set_value("", w, cx));
                    })),
            );
        }
        if catalog {
            let title = if cfg!(windows) && ws.windows_native_menu {
                tr("已启用原生菜单, 关闭后使用 XFM 布局").to_owned()
            } else if self.catalog.editor.limit {
                tr("菜单项过多或名称过长, 本次排序未保存").to_owned()
            } else if self.catalog.loading {
                tr("正在读取...").to_owned()
            } else if self.catalog.failed {
                tr("读取扩展失败, 请重新读取").to_owned()
            } else {
                format!(
                    "{}  /  {}",
                    self.catalog.editor.kind.label(),
                    self.catalog.sample
                )
            };
            details = details.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(
                        if self.catalog.failed
                            || self.catalog.editor.limit
                            || cfg!(windows) && ws.windows_native_menu
                        {
                            p.error
                        } else {
                            p.muted
                        },
                    )
                    .child(title),
            );
        }
        #[cfg(windows)]
        if !catalog {
            details = self.sample_detail(details.child(div().flex_1()), p, cx);
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(p.sidebar)
            .child(tabs)
            .child(details)
            .child(divider(p))
    }
}
