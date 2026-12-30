use super::*;

pub(super) fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.))
}
pub(super) fn text(name: &'static str, p: Palette) -> Div {
    div()
        .text_color(p.muted)
        .text_size(theme::SMALL_TEXT)
        .child(tr(name))
}

pub(super) fn native_icon(ws: &Workspace, path: &std::path::Path) -> Option<gpui::Img> {
    if ws.desktop.view.hide_menu_icons {
        return None;
    }
    ws.shell_icons
        .get(&crate::icons::program_key(path))
        .map(|image| gpui::img(image).size(px(16.)).flex_shrink_0())
}

impl Settings {
    fn installed_programs(&self, ws: &Workspace, d: &Draft, p: Palette, cx: &Context<Self>) -> Div {
        let Some(paths) = &d.installed else {
            return row().child(text("正在识别已安装的应用...", p));
        };
        if paths.is_empty() {
            return row().child(text("未找到已安装的应用, 可手动选择程序", p));
        }
        let mut found = row().child(text("已安装", p));
        let busy = self.catalog.programs.busy;
        let mut more = Vec::new();
        for (i, program) in paths.iter().enumerate() {
            let Some(name) = known(program) else {
                more.push(program.clone());
                continue;
            };
            let program = program.clone();
            found = found.child(
                Button::new(("program-found", i))
                    .small()
                    .outline()
                    .disabled(busy)
                    .tooltip(program.to_string_lossy().into_owned())
                    .children(native_icon(ws, &program))
                    .child(name)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.program_probe(program.clone(), w, cx)
                    })),
            );
        }
        if !more.is_empty() {
            let owner = cx.weak_entity();
            found = found.child(
                Button::new("program-extra")
                    .small()
                    .outline()
                    .disabled(busy)
                    .label(tr("其他应用"))
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                        for program in &more {
                            let owner = owner.clone();
                            let program = program.clone();
                            let label = program
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            menu =
                                menu.item(PopupMenuItem::new(label).on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.program_probe(program.clone(), w, cx)
                                    });
                                }));
                        }
                        menu.scrollable(true).max_h(px(280.))
                    }),
            );
        }
        found
    }

    pub(in crate::settings::menu) fn program_controls(
        &self,
        ws: &Workspace,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let state = &self.catalog.programs;
        let header = row()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("第三方应用")),
            )
            .child(text("本机程序和绿色软件", p))
            .child(div().flex_1());
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(theme::INSET)
            .py(px(7.))
            .child(header);
        let notice = if ws.menu_programs.is_err() {
            Some("应用配置无法读取, 已保留原文件")
        } else if ws.session_writer.is_none() {
            Some("当前会话只读, 请在主实例中设置系统集成")
        } else if ws.windows_native_menu {
            Some("第三方命令仅在 XFM 自绘菜单中显示")
        } else {
            None
        };
        if let Some(s) = notice {
            panel = panel.child(text(s, p).text_color(p.error))
        }
        if let Some(native) = &state.native {
            panel = panel.child(self.native_panel(ws, native, p, cx));
        } else if let Some(picker) = &state.picker {
            panel = panel.child(self.open_with_panel(ws, picker, p, cx));
        } else if let Some(d) = state.draft.as_ref() {
            panel = panel.child(self.program_form(ws, d, p, cx))
        }
        if let Some(err) = state.error {
            panel = panel.child(text(err, p).text_color(p.error))
        }
        panel
    }
    fn program_form(&self, ws: &Workspace, d: &Draft, p: Palette, cx: &Context<Self>) -> Div {
        let busy = self.catalog.programs.busy;
        let mut path = row()
            .children(
                d.binding
                    .as_ref()
                    .and_then(|(path, _)| native_icon(ws, path)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(185.))
                    .child(Input::new(&d.inputs[0]).small().disabled(busy)),
            );
        for (i, label) in ["选择 EXE", "选择目录"].into_iter().enumerate() {
            path = path.child(
                Button::new(("program-browse", i))
                    .small()
                    .outline()
                    .disabled(busy)
                    .label(tr(label))
                    .on_click(cx.listener(move |this, _, w, cx| this.program_pick(i == 1, w, cx))),
            );
        }
        path = path.child(
            Button::new("app-probe")
                .small()
                .outline()
                .disabled(busy)
                .label(tr("识别"))
                .on_click(cx.listener(|this, _, w, cx| {
                    if let Some(d) = this.catalog.programs.draft.as_ref() {
                        this.program_probe(d.path(cx), w, cx)
                    }
                })),
        );
        let mut view = div().flex().flex_col().gap(px(6.)).child(path);
        if !d.choices.is_empty() {
            let mut entries = row().gap_x(px(12.));
            for (i, c) in d.choices.iter().enumerate() {
                entries = entries.child(
                    Checkbox::new(("archive-item", i))
                        .checked(c.enabled)
                        .disabled(busy)
                        .label(c.label().to_owned())
                        .on_click(cx.listener(move |this, on, _, cx| {
                            if let Some(c) = this
                                .catalog
                                .programs
                                .draft
                                .as_mut()
                                .and_then(|d| d.choices.get_mut(i))
                            {
                                c.enabled = *on;
                                cx.notify()
                            }
                        })),
                )
            }
            view = view
                .child(text("勾选要添加的命令, 已有命令保留原来的顺序", p))
                .child(entries)
        } else if d.binding.is_some() {
            let field = |i: usize, name: &'static str| {
                row().flex_1().min_w(px(162.)).child(tr(name)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&d.inputs[i]).small().disabled(busy)),
                )
            };
            let scopes = [Scope::Files, Scope::Folders, Scope::Both, Scope::Background];
            let hint = tr(
                "用 | 分隔参数, 占位符单独一项. {files} 多选, {file} 单选, {dir} 目录, {name} 文件名, {stem} 主文件名",
            );
            let radio = RadioGroup::horizontal("command-scope")
                .children(
                    ["文件", "文件夹", "文件和文件夹", "空白处"]
                        .map(|k| Radio::new(k).small().label(tr(k))),
                )
                .selected_index(scopes.iter().position(|s| *s == d.scope))
                .on_click(cx.listener(move |this, i, _, cx| {
                    if let Some(d) = this.catalog.programs.draft.as_mut() {
                        d.scope = scopes[*i];
                        cx.notify()
                    }
                }));
            view = view
                .child(row().child(field(1, "菜单名称")).child(field(4, "分组")))
                .child(row().child(tr("适用对象")).child(radio))
                .child(row().child(field(2, "扩展名")))
                .child(
                    row()
                        .child(field(3, "参数"))
                        .child(self.argument_menu(busy, cx)),
                )
                .child(
                    div()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(hint),
                )
                .child(
                    row()
                        .gap_x(px(14.))
                        .child(
                            Checkbox::new("app-single")
                                .label(tr("仅单选"))
                                .checked(d.single)
                                .disabled(busy)
                                .on_click(cx.listener(|this, on, _, cx| {
                                    if let Some(d) = this.catalog.programs.draft.as_mut() {
                                        d.single = *on;
                                        cx.notify()
                                    }
                                })),
                        )
                        .child(
                            Checkbox::new("app-pin")
                                .label(tr("固定到主菜单"))
                                .checked(d.pinned)
                                .disabled(busy)
                                .on_click(cx.listener(|this, on, _, cx| {
                                    if let Some(d) = this.catalog.programs.draft.as_mut() {
                                        d.pinned = *on;
                                        cx.notify()
                                    }
                                })),
                        ),
                );
        } else {
            view = if d.custom {
                view.child(text("选择可信程序, 识别后可编辑命令和参数", p))
            } else {
                view.child(self.installed_programs(ws, d, p, cx))
                    .child(text(
                        "支持 Bandizip, 7-Zip, WinRAR, PeaZip, Notepad++ 和 Notepad3",
                        p,
                    ))
            }
        }
        view.child(
            row()
                .justify_end()
                .child(
                    Button::new("program-cancel")
                        .small()
                        .ghost()
                        .disabled(busy)
                        .label(tr("取消"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.catalog.programs = State::default();
                            cx.notify()
                        })),
                )
                .child(
                    Button::new("program-apply")
                        .small()
                        .primary()
                        .label(tr("应用"))
                        .disabled(
                            busy || d.binding.is_none()
                                || !d.choices.is_empty() && !d.choices.iter().any(|c| c.enabled),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.program_save(cx))),
                ),
        )
    }
}
