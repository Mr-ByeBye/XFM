use super::*;
use programs::open_with::normalize;

impl Settings {
    fn change_default(&mut self, ext: &str, id: Option<u64>, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if self.catalog.programs.busy() || ws.session_writer.is_none() {
            return;
        }
        let mut items = programs::configured(ws).to_vec();
        if id.is_some_and(|id| {
            !items
                .iter()
                .any(|c| c.enabled && c.id == id && c.opener() && c.handles(ext))
        }) {
            return;
        }
        for c in &mut items {
            c.set_default(ext, Some(c.id) == id)
        }
        self.program_commit(items, cx);
    }
    fn edit_type(&mut self, id: u64, remove: Option<&str>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if self.catalog.programs.busy() || ws.session_writer.is_none() {
            return;
        }
        let mut commands = programs::configured(ws).to_vec();
        let Some(c) = commands.iter_mut().find(|c| c.id == id && c.opener()) else {
            return;
        };
        let Some(input) = &self.catalog.studio.input else {
            return;
        };
        if let Some(ext) = remove {
            let prev = normalize(&c.extensions).unwrap_or_default();
            let remaining = prev
                .split_whitespace()
                .filter(|e| *e != ext)
                .collect::<Vec<_>>()
                .join(" ");
            // 删除最后一个类型不能意外扩大到所有文件
            if remaining.is_empty() {
                return;
            }
            c.extensions = remaining;
            c.set_default(ext, false);
        } else {
            let Some(new) = normalize(&input.read(cx).value()).filter(|s| !s.is_empty()) else {
                return;
            };
            let Some(merged) = normalize(&format!("{} {new}", c.extensions)) else {
                return;
            };
            c.extensions = merged;
            let defaults = c.default_for.clone();
            for ext in defaults.split_ascii_whitespace() {
                if !c.handles(ext) {
                    c.set_default(ext, false)
                }
            }
            input.update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.program_commit(commands, cx)
    }
    fn selected_program(&self, ws: &Workspace, m: &Model) -> String {
        let state = &self.catalog.studio;
        let list = programs::configured(ws);
        if layout::source_handler(&state.active).is_some() {
            return state.active.clone();
        }
        if let Some(c) = list
            .iter()
            .find(|c| Some(c.id) == state.application)
            .or_else(|| list.iter().find(|c| c.opener()))
            .or_else(|| list.first())
        {
            return format!("app:{}", c.id);
        }
        m.all
            .iter()
            .chain(&m.other)
            .find(|id| layout::source_handler(id).is_some())
            .cloned()
            .unwrap_or_default()
    }
    fn library_entry(
        &self,
        ws: &Workspace,
        id: String,
        subtitle: String,
        selected: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = programs::command(ws, &id).map_or_else(
            || name(ws, &id),
            |c| {
                if c.opener() {
                    c.app_name().into()
                } else {
                    c.label().into()
                }
            },
        );
        row()
            .id(SharedString::from(format!("library-{id}")))
            .h(px(50.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(4.))
            .border_l_2()
            .border_color(gpui::transparent_black())
            .flex_shrink_0()
            .cursor_pointer()
            .when(selected, |d| d.bg(p.selected).border_color(p.accent))
            .when(!selected, |d| d.hover(move |d| d.bg(p.hover)))
            .child(symbol_size(ws, &id, p, 22.))
            .child(
                stack()
                    .flex_1()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(small(p).truncate().child(subtitle)),
            )
            .when(selected, |d| {
                d.child(icon("chevron").size(px(12.)).text_color(p.accent))
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                this.catalog.programs.remove = None;
                let s = &mut this.catalog.studio;
                if let Some(input) = &s.input {
                    input.update(cx, |input, cx| input.set_value("", w, cx));
                }
                s.select(&id);
                cx.notify()
            }))
    }
    pub(super) fn app_library(
        &self,
        ws: &Workspace,
        m: &Model,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let disabled = ws.session_writer.is_none()
            || ws.menu_programs.is_err()
            || self.catalog.programs.busy();
        let selected = self.selected_program(ws, m);
        let header = row()
            .h(px(45.))
            .flex_shrink_0()
            .child(self.add_opener(ws, cx))
            .child(div().flex_1())
            .child(
                Button::new("detect-programs")
                    .ghost()
                    .small()
                    .disabled(disabled)
                    .text_color(p.accent)
                    .child(button_label("search", tr("自动识别")))
                    .on_click(cx.listener(|this, _, w, cx| this.program_begin(false, None, w, cx))),
            );
        let mut list = stack()
            .id("library-apps")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let section = |title| {
            small(p)
                .px(px(7.))
                .py(px(6.))
                .flex_shrink_0()
                .child(tr(title))
        };
        for open in [true, false] {
            let commands = programs::configured(ws)
                .iter()
                .filter(|c| c.opener() == open);
            if commands.clone().next().is_some() {
                list = list.child(section(if open {
                    "打开方式"
                } else {
                    "自定义命令"
                }));
                for cmd in commands {
                    let id = format!("app:{}", cmd.id);
                    let sub = if !cmd.enabled {
                        tr("已禁用").to_string()
                    } else if !open {
                        cmd.app_name().to_string()
                    } else if cmd.extensions.is_empty() {
                        tr("所有文件").to_owned()
                    } else {
                        let types = normalize(&cmd.extensions).unwrap_or_default();
                        types
                            .split_whitespace()
                            .take(8)
                            .map(|s| format!(".{s}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let active = selected == id;
                    list = list.child(self.library_entry(ws, id, sub, active, p, cx));
                }
            }
            if open {
                list = list.child(section("原生扩展"));
                let mut count = 0;
                for &(id, _, handler) in layout::SOURCES {
                    let found = self.catalog.studio.found.contains(&handler);
                    if !found && !m.all.iter().chain(&m.other).any(|s| s == id) {
                        continue;
                    }
                    count += 1;
                    let sub = if !found && !self.catalog.studio.loading() {
                        "未检测到扩展"
                    } else {
                        "Windows 子菜单"
                    };
                    list = list.child(self.library_entry(
                        ws,
                        id.into(),
                        tr(sub).to_string(),
                        selected == id,
                        p,
                        cx,
                    ))
                }
                if count == 0 {
                    list = list.child(small(p).p(theme::GAP).child(tr(
                        if self.catalog.studio.loading() {
                            "正在读取..."
                        } else {
                            "未检测到支持的原生扩展"
                        },
                    )))
                }
            }
        }
        stack()
            .px(px(10.))
            .py(px(4.))
            .child(header)
            .child(list)
            .child(
                row()
                    .h(px(42.))
                    .border_t_1()
                    .border_color(p.line)
                    .flex_shrink_0()
                    .child(
                        Button::new("new-command")
                            .ghost()
                            .small()
                            .disabled(disabled)
                            .child(button_label("terminal", tr("自定义命令")))
                            .on_click(
                                cx.listener(|this, _, w, cx| this.program_begin(true, None, w, cx)),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("native-list")
                            .ghost()
                            .small()
                            .disabled(disabled)
                            .label(tr("原生扩展"))
                            .on_click(cx.listener(|this, _, _, cx| this.begin_native(cx))),
                    ),
            )
    }
    fn show_in_menu(&mut self, id: &str, cx: &mut Context<Self>) {
        use xfm_core::menu_apps::Scope as TargetScope;
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let s = &mut self.catalog.studio;
        s.select(id);
        s.reveal.set(true);
        s.scope = Scope::File;
        if let Some(app) = programs::command(ws, id) {
            match app.scope {
                TargetScope::Folders => s.scope = Scope::Folder,
                TargetScope::Background => s.scope = Scope::Blank,
                _ if !app.handles(s.extension()) => {
                    if let Some(first) = normalize(&app.extensions)
                        .unwrap_or_default()
                        .split_whitespace()
                        .next()
                    {
                        s.preview_type(first);
                    }
                }
                _ => {}
            }
        } else if layout::source_handler(id).is_some() {
            s.preview_type("zip")
        }
        self.studio_tab(0, cx)
    }
    fn edit_app(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade()
            && let Some(cmd) = programs::configured(owner.read(cx))
                .iter()
                .find(|c| c.id == id)
                .cloned()
        {
            self.program_begin(true, Some(&cmd), w, cx)
        }
    }
    pub(super) fn app_editor(
        &self,
        ws: &Workspace,
        m: &Model,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        use super::inspector::{identity, part};
        let id = self.selected_program(ws, m);
        let cmd = programs::command(ws, &id);
        let disabled = self.catalog.programs.busy()
            || ws.session_writer.is_none()
            || ws.menu_programs.is_err();
        let panel = stack().px(px(19.)).py(px(5.));
        if id.is_empty() {
            return panel
                .child(heading("添加应用"))
                .child(small(p).child(tr("从系统推荐中选择, 或添加绿色软件")));
        }
        let title = cmd.map_or_else(|| name(ws, &id), |c| c.app_name().to_owned());
        let kind = cmd.map_or("Windows 原生扩展", |c| {
            if c.opener() {
                "打开方式"
            } else {
                "自定义命令"
            }
        });
        let key = id.clone();
        let panel = panel.child(
            row()
                .flex_shrink_0()
                .child(identity(ws, &id, title, kind, p).flex_1())
                .child(
                    Button::new("locate-entry")
                        .small()
                        .outline()
                        .child(button_label("link", tr("在菜单中定位")))
                        .on_click(cx.listener(move |this, _, _, cx| this.show_in_menu(&key, cx))),
                ),
        );
        let Some(cmd) = cmd else {
            let mut sub = stack()
                .id("native-preview")
                .max_h(px(235.))
                .min_h_0()
                .overflow_y_scroll();
            if let Some(items) = self.catalog.studio.sample.children.get(&id) {
                for item in items {
                    sub = sub.child(
                        row()
                            .h(px(29.))
                            .flex_shrink_0()
                            .child(symbol(ws, "system", p))
                            .child(div().truncate().child(item.label.clone())),
                    );
                }
            } else {
                sub = sub.child(small(p).child(tr(if self.catalog.studio.loading() {
                    "正在读取..."
                } else {
                    "没有可用的扩展命令"
                })))
            }
            return panel
                .child(part(p, "显示位置").child(self.placement(ws, &id, p, cx)))
                .child(
                    part(p, "原生子菜单")
                        .child(self.sample_detail(
                            row().flex_wrap().child(self.scope_buttons(cx)),
                            p,
                            cx,
                        ))
                        .child(
                            small(p).child(tr("子菜单由软件和 Windows 提供, 相同的命令只显示一次")),
                        ),
                )
                .child(sub);
        };
        let app = cmd.id;
        let field = |name, text: String| {
            stack()
                .gap(px(5.))
                .flex_1()
                .child(small(p).child(tr(name)))
                .child(
                    div()
                        .bg(p.chrome)
                        .border_1()
                        .border_color(p.border)
                        .rounded(px(4.))
                        .px(px(8.))
                        .py(px(6.))
                        .truncate()
                        .child(text),
                )
        };
        let mut panel = panel.child(
            row()
                .flex_shrink_0()
                .items_end()
                .pb(px(13.))
                .child(field("菜单名称", cmd.label().to_string()))
                .child(field(
                    "程序路径",
                    cmd.program.to_string_lossy().into_owned(),
                ))
                .child(
                    Button::new("edit-app")
                        .small()
                        .ghost()
                        .disabled(disabled)
                        .child(button_label("rename", tr("编辑")))
                        .on_click(cx.listener(move |this, _, w, cx| this.edit_app(app, w, cx))),
                ),
        );
        if cmd.opener() {
            panel = panel.child(
                self.app_types(ws, cmd, p, cx)
                    .min_h_0()
                    .flex_shrink()
                    .gap(px(9.)),
            );
        } else {
            panel = panel.child(part(p, "显示位置").child(self.placement(ws, &id, p, cx)));
        }
        let enabled = cmd.enabled;
        panel
            .child(
                row()
                    .mt(px(12.))
                    .border_t_1()
                    .border_color(p.line)
                    .h(px(40.))
                    .flex_shrink_0()
                    .child(
                        Button::new("advanced-parameters")
                            .small()
                            .ghost()
                            .disabled(disabled)
                            .child(button_label("chevron", tr("高级启动参数")))
                            .on_click(cx.listener(move |this, _, w, cx| this.edit_app(app, w, cx))),
                    )
                    .child(div().flex_1())
                    .child(small(p).child(tr("启用")))
                    .child(
                        Switch::new("app-enabled")
                            .small()
                            .disabled(disabled)
                            .checked(enabled)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.program_update(app, programs::Update::Enable(*on), cx)
                            })),
                    ),
            )
            .child(
                row()
                    .h(px(42.))
                    .border_t_1()
                    .border_color(p.line)
                    .flex_shrink_0()
                    .child(small(p).child(tr("快捷入口位置")))
                    .child(
                        Button::new("placement-link")
                            .ghost()
                            .small()
                            .text_color(p.accent)
                            .label(tr(
                                if cmd.opener()
                                    && ws
                                        .menu_hides
                                        .get(filter::ALL_FILES)
                                        .is_some_and(|r| r.contains_key(&id))
                                {
                                    "打开方式"
                                } else if secondary(ws, &id) {
                                    "其他 Windows 操作"
                                } else {
                                    "XFM 主菜单"
                                },
                            ))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.show_in_menu(&id, cx)),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("delete-program")
                            .small()
                            .ghost()
                            .disabled(disabled)
                            .text_color(p.error)
                            .child(button_label(
                                "trash",
                                tr(if self.catalog.programs.remove == Some(app) {
                                    "确认移除"
                                } else {
                                    "移除"
                                }),
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.program_update(app, programs::Update::Delete, cx)
                            })),
                    ),
            )
    }
    fn app_types(&self, ws: &Workspace, cmd: &Command, p: Palette, cx: &Context<Self>) -> Div {
        let app = cmd.id;
        let state = &self.catalog.studio;
        let disabled = self.catalog.programs.busy() || ws.session_writer.is_none();
        let apps = programs::configured(ws)
            .iter()
            .filter(|c| c.opener())
            .collect::<Vec<_>>();
        let mut panel = stack();
        let types = normalize(&cmd.extensions).unwrap_or_default();
        let mut exts = types.split_whitespace().collect::<Vec<_>>();
        if exts.is_empty() {
            exts.extend(EXTS);
            for ext in cmd.default_for.split_ascii_whitespace() {
                if !exts.contains(&ext) {
                    exts.push(ext)
                }
            }
        }
        let cannot_remove = disabled || types.is_empty() || exts.len() == 1;
        let mut chips = row().flex_shrink_0().h(px(29.));
        if !types.is_empty() {
            for (i, ext) in exts.iter().take(4).enumerate() {
                let remove = ext.to_string();
                chips = chips.child(
                    row()
                        .h(px(26.))
                        .rounded(px(4.))
                        .bg(p.chrome)
                        .border_1()
                        .border_color(p.border)
                        .pl(px(7.))
                        .pr(px(2.))
                        .gap(px(2.))
                        .child(div().text_size(px(12.)).truncate().child(format!(".{ext}")))
                        .child(
                            Button::new(("chip-delete", i))
                                .ghost()
                                .xsmall()
                                .disabled(cannot_remove)
                                .w_5()
                                .child(
                                    icon("close")
                                        .size(px(10.))
                                        .when(cannot_remove, |i| i.opacity(0.4)),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.edit_type(app, Some(&remove), w, cx)
                                })),
                        ),
                );
            }
            if exts.len() > 4 {
                chips = chips.child(small(p).child(format!("+{}", exts.len() - 4)))
            }
        }
        let mut list = stack()
            .id(("studio-types", app as usize))
            .min_h_0()
            .overflow_y_scroll();
        for (index, &ext) in exts.iter().enumerate() {
            let user_ext = ext.to_owned();
            let remove = user_ext.clone();
            let current = preferred(ws, ext);
            let default = current.map(|c| c.id);
            let options = std::iter::once((None, tr("跟随 Windows").to_owned()))
                .chain(
                    apps.iter()
                        .filter(|c| c.enabled && c.handles(ext))
                        .map(|c| (Some(c.id), c.app_name().to_owned())),
                )
                .collect::<Vec<_>>();
            let owner = cx.weak_entity();
            let dropdown = Button::new(("default-app", index))
                .small()
                .outline()
                .disabled(disabled)
                .w_full()
                .text_size(theme::BODY_TEXT)
                .dropdown_caret(true)
                .label(current.map_or_else(
                    || tr("跟随 Windows").to_owned(),
                    |c| c.app_name().to_owned(),
                ))
                .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                    for (value, name) in &options {
                        let selected = *value;
                        let settings = owner.clone();
                        let ext = user_ext.clone();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(selected == default)
                                .on_click(move |_, _, cx| {
                                    let _ = settings.update(cx, |this, cx| {
                                        this.change_default(&ext, selected, cx)
                                    });
                                }),
                        )
                    }
                    menu
                });
            let example = ext.to_owned();
            list = list.child(
                row()
                    .id(("extension-row", index))
                    .h(px(34.))
                    .border_b_1()
                    .border_color(p.line)
                    .px(px(8.))
                    .flex_shrink_0()
                    .when(state.extension() == ext, |d| d.bg(p.inactive_selected))
                    .child(icon("file").size(px(14.)).text_color(p.accent))
                    .child(div().flex_1().truncate().child(format!(".{ext}")))
                    .child(div().w(gpui::relative(0.55)).min_w_0().child(dropdown))
                    .child(
                        Button::new(("remove-type", index))
                            .ghost()
                            .xsmall()
                            .disabled(cannot_remove)
                            .w_5()
                            .child(
                                icon("close")
                                    .size(px(12.))
                                    .when(cannot_remove, |i| i.opacity(0.4)),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.edit_type(app, Some(&remove), w, cx)
                            })),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.catalog.studio.preview_type(&example);
                        cx.notify()
                    })),
            );
        }
        let types_card = card(p)
            .flex_shrink()
            .min_h(px(112.))
            .child(
                label(p)
                    .child(div().w(gpui::relative(0.36)).child(tr("文件类型")))
                    .child(tr("XFM 默认应用")),
            )
            .child(list);
        if let Some(input) = &state.input {
            panel = panel
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("适用扩展名")),
                )
                .child(
                    chips
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(62.))
                                .child(Input::new(input).small()),
                        )
                        .child(
                            Button::new("add-type")
                                .outline()
                                .small()
                                .disabled(disabled)
                                .label(tr("添加"))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.edit_type(app, None, w, cx)
                                })),
                        ),
                );
        }
        panel
            .child(types_card)
            .when(types.is_empty(), |d| {
                d.child(small(p).child(tr("当前匹配所有扩展名, 添加后仅匹配列表中的类型")))
            })
            .child(small(p).child(tr(
                "默认应用只影响 XFM 中的打开, 双击和回车, 不修改 Windows 文件关联",
            )))
    }
}
