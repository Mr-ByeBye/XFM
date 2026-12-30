use super::*;
use std::sync::Arc;
use xfm_core::menu_apps::{Catalog as Apps, Command, LIMIT, Scope};
use xfm_filesystem::menu_programs::{self, mac};

#[derive(Default)]
pub(super) struct State {
    draft: Option<Draft>,
    busy: bool,
    error: Option<&'static str>,
    pub(super) remove: Option<u64>,
}
impl State {
    pub(super) fn error(&self) -> Option<&'static str> {
        self.error
    }
}
struct Draft {
    inputs: [Entity<InputState>; 5],
    custom: bool,
    editing: Option<u64>,
    scope: Scope,
}

pub(super) enum Update {
    Delete,
    Enable(bool),
    Group(String),
}
pub(super) fn configured(ws: &Workspace) -> &[Command] {
    ws.menu_programs
        .as_ref()
        .ok()
        .and_then(|a| a.as_ref())
        .map_or(&[], |a| a.commands.as_slice())
}
pub(super) fn command<'a>(ws: &'a Workspace, key: &str) -> Option<&'a Command> {
    let id = layout::program_id(key)?;
    configured(ws).iter().find(|c| c.id == id)
}

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.))
}

impl Settings {
    pub(in crate::settings) fn mac_program_pending(&self) -> bool {
        self.catalog.programs.busy || self.catalog.programs.draft.is_some()
    }
    fn mac_begin(
        &mut self,
        custom: bool,
        existing: Option<Command>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mac_program_pending() {
            return;
        }
        let inputs = [
            "选择程序或输入完整路径",
            "菜单名称",
            "留空匹配所有扩展名",
            "{files}",
            "留空显示在主菜单",
        ]
        .map(|key| cx.new(|cx| InputState::new(w, cx).placeholder(tr(key))));
        let mut draft = Draft {
            inputs,
            custom,
            editing: None,
            scope: Scope::Files,
        };
        if let Some(c) = existing {
            draft.custom = c.command_group().is_some();
            draft.editing = Some(c.id);
            draft.scope = c.scope;
            let group = if c.pinned {
                ""
            } else {
                c.command_group().unwrap_or(&c.group)
            };
            for (field, text) in draft.inputs.iter().zip([
                c.program.to_string_lossy().into_owned(),
                c.title.clone(),
                c.extensions.clone(),
                c.args.join(" | "),
                group.to_owned(),
            ]) {
                field.update(cx, |s, cx| s.set_value(text, w, cx));
            }
        }
        self.catalog.programs = State {
            draft: Some(draft),
            ..Default::default()
        };
        cx.notify();
    }
    fn mac_select(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.catalog.programs.busy {
            return;
        }
        if self.catalog.programs.draft.is_none() {
            self.mac_begin(false, None, w, cx);
        }
        if let Some(d) = self.catalog.programs.draft.as_ref() {
            d.inputs[0].update(cx, |s, cx| {
                s.set_value(path.to_string_lossy().into_owned(), w, cx)
            });
            if d.inputs[1].read(cx).value().is_empty()
                && let Some(name) = path.file_stem()
            {
                d.inputs[1].update(cx, |s, cx| {
                    s.set_value(name.to_string_lossy().into_owned(), w, cx)
                });
            }
            self.catalog.programs.error = None;
            cx.notify();
        }
    }
    fn mac_pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.catalog.programs.busy = true;
        cx.spawn_in(w, async move |weak, cx| {
            let picked = dialog.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.catalog.programs.busy = false;
                if let Ok(Ok(Some(mut paths))) = picked
                    && let Some(path) = paths.pop()
                {
                    this.mac_select(path, w, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn program_update(&mut self, id: u64, op: Update, cx: &mut Context<Self>) {
        if self.mac_program_pending() {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut commands = configured(owner.read(cx)).to_vec();
        let Some(cmd) = commands.iter_mut().find(|c| c.id == id) else {
            return;
        };
        match op {
            Update::Delete => {
                if self.catalog.programs.remove != Some(id) {
                    self.catalog.programs.remove = Some(id);
                    cx.notify();
                    return;
                }
                commands.retain(|item| item.id != id);
            }
            Update::Enable(value) => cmd.enabled = value,
            Update::Group(name) => {
                cmd.pinned = name.is_empty();
                if cmd.command_group().is_some() {
                    cmd.set_command_group(&name)
                } else {
                    cmd.group = name
                }
            }
        }
        self.mac_commit(commands, None, cx);
    }
    fn mac_save(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let mut commands = configured(ws).to_vec();
        let Some(d) = &self.catalog.programs.draft else {
            return;
        };
        let text = |i: usize| d.inputs[i].read(cx).value().trim().to_owned();
        let path = PathBuf::from(text(0).trim_matches('"'));
        if !path.is_absolute() || !d.custom && !mac::bundle(&path) {
            self.catalog.programs.error = Some("请选择本机应用或可执行文件");
            cx.notify();
            return;
        }
        let mut c = Command::custom(path);
        c.id = d.editing.unwrap_or_else(|| {
            commands
                .iter()
                .map(|c| c.id)
                .chain(ws.menu_order.iter().filter_map(|s| layout::program_id(s)))
                .max()
                .unwrap_or(0)
                .saturating_add(1)
        });
        if !text(1).is_empty() {
            c.title = text(1);
        }
        c.scope = d.scope;
        c.extensions = text(2)
            .split([',', ' '])
            .map(|v| v.trim_start_matches(['*', '.']))
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let group = text(4);
        c.pinned = group.is_empty();
        if d.custom {
            c.set_command_group(&group);
            c.args = if text(3).is_empty() {
                vec!["{files}".into()]
            } else {
                text(3).split('|').map(|s| s.trim().to_owned()).collect()
            };
        } else {
            c.group = group;
            c.args = vec!["{files}".into()];
        }
        let id = c.id;
        if let Some(old) = commands.iter_mut().find(|x| x.id == id) {
            c.enabled = old.enabled;
            *old = c;
        } else {
            commands.push(c);
        }
        self.mac_commit(commands, Some(id), cx);
    }
    fn mac_commit(&mut self, commands: Vec<Command>, bind: Option<u64>, cx: &mut Context<Self>) {
        self.mac_commit_edit(commands, bind, None, cx)
    }
    pub(super) fn commit_group(
        &mut self,
        commands: Vec<Command>,
        edit: groups::EditGroup,
        cx: &mut Context<Self>,
    ) {
        self.mac_commit_edit(commands, None, Some(edit), cx)
    }
    fn mac_commit_edit(
        &mut self,
        commands: Vec<Command>,
        bind: Option<u64>,
        edit: Option<groups::EditGroup>,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        let state = &mut self.catalog.programs;
        let (Some(root), Ok(previous)) = (ws.zip_profile.clone(), ws.menu_programs.clone()) else {
            return;
        };
        if state.busy || ws.session_writer.is_none() {
            return;
        }
        if commands.len() > LIMIT {
            state.error = Some("最多添加 64 条命令");
            cx.notify();
            return;
        }
        state.busy = true;
        state.error = None;
        cx.notify();
        let task = cx.background_spawn(async move {
            let mut data = Apps {
                version: 1,
                revision: previous
                    .as_ref()
                    .map_or(1, |c| c.revision.saturating_add(1)),
                commands,
            };
            if let Some(id) = bind
                && let Some(c) = data.commands.iter_mut().find(|c| c.id == id)
            {
                c.digest =
                    mac::digest(&c.program).map_err(|_| "无法绑定所选应用, 请核对程序路径")?;
            }
            if !data.valid() {
                return Err("请检查名称, 扩展名和参数占位符");
            }
            menu_programs::save(&root, previous.as_deref(), &data)
                .map_err(|_| "保存失败, 请检查配置权限或重新启动 XFM")?;
            Ok(Arc::new(data))
        });
        let window = self.owner_window;
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            if let Ok(data) = &result {
                let _ = owner.update(cx, |ws, cx| {
                    prune_app_layout(
                        &mut ws.menu_order,
                        &mut ws.menu_groups,
                        &mut ws.menu_hides,
                        &data.commands,
                    );
                    if let Some(edit) = edit {
                        edit.apply(ws);
                    }
                    ws.menu_programs = Ok(Some(data.clone()));
                    cx.notify();
                });
                let _ = window.update(cx, |_, w, cx| owner.read(cx).remember(w));
            }
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.catalog.programs = Default::default();
                        this.catalog.reset_history();
                        this.catalog.search_changed();
                        if let Some(id) = bind {
                            this.catalog.mac_app_selected = Some(id);
                        }
                    }
                    Err(message) => {
                        this.catalog.programs.busy = false;
                        this.catalog.programs.error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn mac_form(&self, d: &Draft, busy: bool, p: Palette, cx: &Context<Self>) -> Div {
        let state = &self.catalog.programs;
        let field = |i: usize| {
            div()
                .flex_1()
                .min_w(px(116.))
                .child(Input::new(&d.inputs[i]).small().disabled(busy))
        };
        let mut outer = div()
            .flex()
            .flex_col()
            .gap(theme::INSET)
            .child(
                row().child(tr("程序路径")).child(field(0)).child(
                    Button::new("mac-picker")
                        .small()
                        .outline()
                        .disabled(busy)
                        .label(tr("选择程序"))
                        .on_click(cx.listener(|this, _, w, cx| this.mac_pick(w, cx))),
                ),
            )
            .child(row().child(tr("菜单名称")).child(field(1)))
            .child(row().child(tr("扩展名")).child(field(2)))
            .child(row().child(tr("分组")).child(field(4)));
        if d.custom {
            let scopes = [Scope::Files, Scope::Folders, Scope::Both, Scope::Background];
            outer=outer.child(row().child(tr("适用对象")).child(RadioGroup::horizontal("mac-scope")
                    .children(["文件","文件夹","文件和文件夹","空白处"].map(|k|Radio::new(k).small().label(tr(k))))
                    .selected_index(scopes.iter().position(|s|*s==d.scope))
                    .on_click(cx.listener(move |this,i,_,cx|{
                        if !this.catalog.programs.busy && let Some(d)=this.catalog.programs.draft.as_mut(){d.scope=scopes[*i];cx.notify();}
                    }))))
                    .child(row().child(tr("参数")).child(field(3)))
                    .child(div().text_size(theme::SMALL_TEXT).text_color(p.muted).child(tr("用 | 分隔参数, 占位符单独一项. {files} 多选, {file} 单选, {dir} 目录, {name} 文件名, {stem} 主文件名")));
        }
        let actions = row()
            .child(
                Button::new("mac-save")
                    .small()
                    .outline()
                    .disabled(busy)
                    .label(tr("保存"))
                    .on_click(cx.listener(|this, _, _, cx| this.mac_save(cx))),
            )
            .child(
                Button::new("mac-cancel")
                    .small()
                    .ghost()
                    .disabled(state.busy)
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.catalog.programs = State::default();
                        cx.notify();
                    })),
            );
        outer.child(actions)
    }

    fn mac_details(&self, cmd: &Command, busy: bool, p: Palette, cx: &Context<Self>) -> Div {
        let id = cmd.id;
        let field = |key: &'static str, text: String| {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(theme::GAP)
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .child(tr(key)),
                )
                .child(
                    div()
                        .border_1()
                        .border_color(p.border)
                        .rounded(theme::RADIUS)
                        .px(theme::INSET)
                        .py(theme::GAP)
                        .bg(p.chrome)
                        .truncate()
                        .child(text),
                )
        };
        let title = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(cmd.label().to_string()),
            )
            .child(
                Button::new("mac-edit-app")
                    .small()
                    .outline()
                    .label(tr("编辑"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(owner) = this.owner.upgrade()
                            && let Some(item) = configured(owner.read(cx))
                                .iter()
                                .find(|c| c.id == id)
                                .cloned()
                        {
                            this.mac_begin(false, Some(item), w, cx);
                        }
                    })),
            );
        let actions = row()
            .child(
                Switch::new("mac-enable-app")
                    .small()
                    .disabled(busy)
                    .checked(cmd.enabled)
                    .on_click(cx.listener(move |this, checked, _, cx| {
                        this.program_update(id, Update::Enable(*checked), cx)
                    })),
            )
            .child(tr("启用"))
            .child(div().flex_1())
            .child(
                Button::new("mac-locate-app")
                    .small()
                    .ghost()
                    .label(tr("在菜单中定位"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.studio_tab(0, cx);
                        this.locate_program(id, cx);
                    })),
            )
            .child(
                Button::new("mac-remove-app")
                    .small()
                    .ghost()
                    .text_color(p.error)
                    .disabled(busy)
                    .tooltip(tr("仅移除 XFM 中的命令, 不删除应用"))
                    .label(tr(if self.catalog.programs.remove == Some(id) {
                        "确认移除"
                    } else {
                        "移除"
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.program_update(id, Update::Delete, cx)
                    })),
            );
        div()
            .flex()
            .flex_col()
            .gap(theme::INSET)
            .child(title)
            .child(field(
                "程序路径",
                cmd.program.to_string_lossy().into_owned(),
            ))
            .child(field(
                "扩展名",
                if cmd.extensions.is_empty() {
                    tr("所有文件").to_owned()
                } else {
                    cmd.extensions.clone()
                },
            ))
            .child(field(
                "分组",
                if cmd.pinned || cmd.group.is_empty() {
                    tr("XFM 主菜单").to_owned()
                } else {
                    cmd.group_label().to_owned()
                },
            ))
            .when(cmd.command_group().is_some(), |d| {
                d.child(field("参数", cmd.args.join(" | ")))
            })
            .child(actions)
    }

    pub(super) fn program_controls(&self, ws: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let state = &self.catalog.programs;
        let busy = state.busy || ws.session_writer.is_none() || ws.menu_programs.is_err();
        let entries = configured(ws);
        let selected = entries
            .iter()
            .find(|item| Some(item.id) == self.catalog.mac_app_selected)
            .or_else(|| entries.first());
        let mut tools = row()
            .px(theme::INSET)
            .py(theme::GAP)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(tr("拖入 .app 或选择应用")),
            );
        for (i, key) in ["添加应用", "自定义命令"].into_iter().enumerate() {
            tools = tools.child(
                Button::new(("mac-new", i))
                    .small()
                    .outline()
                    .disabled(busy || state.draft.is_some())
                    .label(tr(key))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.mac_begin(i == 1, None, w, cx);
                        if i == 0 {
                            this.mac_pick(w, cx)
                        }
                    })),
            );
        }
        let mut list = div()
            .id("mac-menu-app-list")
            .absolute()
            .inset_0()
            .p(theme::GAP)
            .overflow_y_scroll();
        for (i, item) in entries.iter().enumerate() {
            let id = item.id;
            let active = selected.is_some_and(|v| v.id == id);
            let note = if !item.enabled {
                "已禁用"
            } else if item.command_group().is_some() {
                "自定义命令"
            } else {
                "打开方式"
            };
            list = list.child(
                div()
                    .id(("mac-app-row", i))
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .px(theme::GAP)
                    .h(px(45.))
                    .rounded(theme::RADIUS)
                    .when(active, |d| d.bg(p.selected))
                    .when(!active && !self.mac_program_pending(), |d| {
                        d.cursor_pointer().hover(move |d| d.bg(p.hover))
                    })
                    .when(!ws.desktop.view.hide_menu_icons, |d| {
                        d.child(
                            gpui::img(crate::icons::menu_image(
                                self.owner.clone(),
                                item.program.clone(),
                            ))
                            .size(px(20.)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().truncate().child(item.label().to_owned()))
                            .child(
                                div()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(p.muted)
                                    .child(tr(note)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.mac_program_pending() {
                            this.catalog.mac_app_selected = Some(id);
                            this.catalog.programs.remove = None;
                            cx.notify();
                        }
                    })),
            );
        }
        let details = if let Some(d) = &state.draft {
            self.mac_form(d, busy, p, cx)
        } else if let Some(item) = selected {
            self.mac_details(item, busy, p, cx)
        } else {
            div().text_color(p.muted).child(tr("尚未添加应用或命令"))
        };
        let error = if ws.menu_programs.is_err() {
            Some("应用配置无法读取, 已保留原文件")
        } else if ws.session_writer.is_none() {
            Some("当前会话只读, 请在主实例中设置系统集成")
        } else {
            state.error
        };
        let panels = div()
            .flex()
            .flex_grow()
            .flex_shrink_0()
            .min_h(px(300.))
            .child(
                div()
                    .relative()
                    .w(gpui::relative(0.30))
                    .min_w(px(180.))
                    .border_r_1()
                    .border_color(p.border)
                    .child(list),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .bg(p.canvas)
                    .p(theme::INSET)
                    .child(details),
            );
        div()
            .flex()
            .flex_col()
            .flex_grow()
            .flex_shrink_0()
            .child(tools)
            .when_some(error, |d, e| {
                d.child(div().px(theme::INSET).text_color(p.error).child(tr(e)))
            })
            .child(panels)
            .on_drop(
                cx.listener(move |this, files: &gpui::ExternalPaths, w, cx| {
                    if !busy && let [path] = files.paths() {
                        this.mac_select(path.clone(), w, cx);
                    }
                }),
            )
    }
}
