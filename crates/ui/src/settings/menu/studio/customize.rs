//! 只修改菜单配置. 预览项永远不执行示例文件上的操作
use super::*;
use gpui_component::menu::PopupMenu;

pub(super) fn single_type(value: &str) -> Option<String> {
    programs::open_with::normalize(value).filter(|v| !v.is_empty() && !v.contains(' '))
}

// 只取当前可见的单个本机文件的后缀, 不把路径带入新程序的参数或配置
pub(super) fn selected_extension(ws: &Workspace) -> Option<String> {
    let tab = ws.pane(ws.active).tab();
    if ws.privacy.active() || tab.virtual_location() || tab.selection.len() != 1 {
        return None;
    }
    let path = tab.selection.paths().next()?;
    let visible = tab.visible()?;
    if visible.entry(visible.row_for(path)?)?.kind != xfm_core::Kind::File {
        return None;
    }
    single_type(path.extension()?.to_str()?)
}

pub(super) struct TargetItem {
    pub id: String,
    pub label: String,
    pub ext: String,
    pub to_other: Option<bool>,
    pub system_visible: bool,
}

impl TargetItem {
    pub(super) fn menu(&self, mut menu: PopupMenu, view: WeakEntity<Settings>) -> PopupMenu {
        menu = menu.min_w(px(210.)).label(self.label.clone());
        if let Some(other) = self.to_other {
            let weak = view.clone();
            let id = self.id.clone();
            let label = if other {
                "移到其他 Windows 操作"
            } else {
                "移到 XFM 主菜单"
            };
            menu = menu
                .item(PopupMenuItem::new(tr(label)).on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |this, cx| this.move_menu(&id, other, None, w, cx));
                }))
                .separator();
        }
        for (id, name, system) in [
            (self.id.as_str(), self.label.as_str(), false),
            (filter::SYSTEM_CHOICES, tr("Windows 推荐项"), true),
        ] {
            if system {
                if !self.system_visible {
                    break;
                }
                menu = menu.separator().label(name.to_owned());
            }
            for all in [false, true] {
                let ext = if all {
                    filter::ALL_FILES.into()
                } else {
                    self.ext.clone()
                };
                let title = match (system, all) {
                    (false, true) => tr("对所有文件隐藏").to_owned(),
                    (false, false) => {
                        xfm_core::i18n::render("仅对 .{} 隐藏", std::slice::from_ref(&ext))
                    }
                    (true, true) => tr("对所有文件隐藏推荐项").to_owned(),
                    (true, false) => {
                        xfm_core::i18n::render("仅对 .{} 隐藏推荐项", std::slice::from_ref(&ext))
                    }
                };
                let weak = view.clone();
                let name = name.to_owned();
                let id = id.to_owned();
                menu = menu.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.set_preview_rule(&ext, &id, Some(&name), w, cx)
                    });
                }));
            }
        }
        menu
    }
}

impl Settings {
    pub(super) fn set_preview_rule(
        &mut self,
        ext: &str,
        id: &str,
        name: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if ws.windows_native_menu || ws.session_writer.is_none() {
            return;
        }
        let mut rules = ws.menu_hides.clone();
        if let Some(name) = name {
            rules
                .entry(ext.to_owned())
                .or_default()
                .insert(id.to_owned(), name.to_owned());
        } else if let Some(scope) = rules.get_mut(ext) {
            scope.remove(id);
            if scope.is_empty() {
                rules.remove(ext);
            }
        }
        self.apply(Change::MenuHides(rules), w, cx);
        cx.notify()
    }
    // 全部视图没有唯一的文件类型, 进入文件样例编辑同一个打开方式, 不改变菜单位置
    pub(in crate::settings::menu) fn edit_open_with_sample(&mut self, cx: &mut Context<Self>) {
        if self.catalog.loading || self.menu_busy() {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let selected = selected_extension(owner.read(cx));
        self.switch_scope(Scope::File, cx);
        let s = &mut self.catalog.studio;
        if let Some(ext) = selected {
            s.preview_type(&ext);
        }
        s.reveal_choices = true;
    }
    pub(super) fn use_preview_type(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.catalog.studio;
        if let Some(input) = &state.type_input
            && let Some(ext) = single_type(&input.read(cx).value())
        {
            state.preview_type(&ext);
            state.select("");
            cx.notify()
        }
    }

    pub(in crate::settings::menu) fn sample_detail(
        &self,
        header: Div,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let state = &self.catalog.studio;
        let scene = state.scene();
        if scene != Scope::File {
            return header.child(small(p).truncate().child(tr(match scene {
                Scope::Drive => "仅预览 XFM 磁盘命令",
                Scope::Folder => "示例文件夹",
                _ => "当前目录",
            })));
        }
        let ext = state.extension();
        if state.editing_type
            && let Some(input) = &state.type_input
        {
            return header
                .child(div().w(px(110.)).child(Input::new(input).small()))
                .child(
                    Button::new("preview-go")
                        .small()
                        .outline()
                        .label(tr("预览"))
                        .disabled(single_type(&input.read(cx).value()).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.use_preview_type(cx))),
                )
                .child(
                    Button::new("preview-cancel")
                        .small()
                        .ghost()
                        .compact()
                        .w_6()
                        .child(icon("close").size(px(13.)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.catalog.studio.editing_type = false;
                            cx.notify()
                        })),
                );
        }
        let view = cx.weak_entity();
        let selected = ext.to_owned();
        // 当前选区只提供扩展名, 仍用同类型临时样例, 不把用户路径交给扩展
        let current = self
            .owner
            .upgrade()
            .and_then(|owner| selected_extension(owner.read(cx)));
        header.child(
            Button::new("example-kind")
                .small()
                .outline()
                .child(
                    button_label(
                        if ext == "zip" { "archive" } else { "file" },
                        sample_name(ext),
                    )
                    .max_w(px(145.))
                    .overflow_hidden(),
                )
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                    if let Some(extension) = current.clone() {
                        let weak = view.clone();
                        menu = menu
                            .item(
                                PopupMenuItem::new(format!("{} (.{})", tr("当前选区"), extension))
                                    .checked(extension == selected)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.catalog.studio.preview_type(&extension);
                                            this.catalog.studio.select("");
                                            cx.notify();
                                        });
                                    }),
                            )
                            .separator();
                    }
                    for t in EXTS {
                        let weak = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(sample_name(t))
                                .checked(t == selected)
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.catalog.studio.preview_type(t);
                                        this.catalog.studio.select("");
                                        cx.notify()
                                    });
                                }),
                        )
                    }
                    let weak = view.clone();
                    menu.separator()
                        .item(PopupMenuItem::new(tr("其他...")).on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.catalog.studio.editing_type = true;
                                cx.notify()
                            });
                        }))
                }),
        )
    }
    pub(super) fn rule_panel(&self, ws: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let mut items = stack().id("preview-rules").min_h_0().overflow_y_scroll();
        let mut n = 0usize;
        for (scope, rules) in &ws.menu_hides {
            for (id, text) in rules {
                let title = if scope == filter::ONLY {
                    name(ws, id)
                } else if id.starts_with("choice:") || id.starts_with("opener:") {
                    format!("{} / {text}", tr("打开方式"))
                } else {
                    text.clone()
                };
                let group = if scope == filter::ONLY {
                    xfm_core::i18n::render("仅对 .{} 显示", std::slice::from_ref(text))
                } else if scope == filter::ALL_FILES {
                    tr("所有文件").to_owned()
                } else {
                    format!(".{scope}")
                };
                let (s, k) = (scope.clone(), id.clone());
                items = items.child(Self::restore_row(
                    title,
                    group,
                    p,
                    Button::new(("show-rule", n)).on_click(cx.listener(move |this, _, w, cx| {
                        this.set_preview_rule(&s, &k, None, w, cx)
                    })),
                ));
                n += 1;
            }
        }
        for text in &ws.hidden_native_menu_items {
            let name = text.clone();
            items = items.child(Self::restore_row(
                name.clone(),
                tr("按名称隐藏").to_owned(),
                p,
                Button::new(("show-rule", n)).on_click(cx.listener(move |this, _, w, cx| {
                    this.transfer(true, name.clone(), w, cx);
                    cx.notify()
                })),
            ));
            n += 1;
        }
        stack()
            .min_h_0()
            .gap(theme::GAP)
            .child(
                heading("已隐藏的菜单项").child(
                    Button::new("return-to-preview")
                        .small()
                        .outline()
                        .label(tr("返回预览"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.catalog.studio.review_hidden = false;
                            cx.notify()
                        })),
                ),
            )
            .child(
                card(p)
                    .flex_shrink()
                    .min_h_0()
                    .child(items)
                    .when(n == 0, |d| {
                        d.child(small(p).p(theme::INSET).child(tr("没有隐藏的菜单项")))
                    }),
            )
    }
    fn restore_row(title: String, scope: String, p: Palette, button: Button) -> Div {
        row()
            .h(px(34.))
            .flex_shrink_0()
            .px(px(8.))
            .border_b_1()
            .border_color(p.line)
            .child(div().flex_1().truncate().child(title))
            .child(small(p).max_w(px(94.)).truncate().child(scope))
            .child(button.small().ghost().label(tr("恢复显示")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn example_uses_one_safe_suffix() {
        assert_eq!(single_type("*.ZIP").as_deref(), Some("zip"));
        for bad in ["", "zip txt", "../a", "a:b", "zip,exe", r"a\..\test", "."] {
            assert!(single_type(bad).is_none());
        }
    }
}
