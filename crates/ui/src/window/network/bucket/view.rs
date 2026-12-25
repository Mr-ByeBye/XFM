use super::*;
use crate::operations::FileCommand;
use access::Action;
use gpui_component::menu::ContextMenuExt;
use navigation::Column;
impl Workspace {
    pub(in crate::window::network) fn bucket_view(
        &self,
        id: PaneId,
        panel: &Panel,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let index = id.index();
        let p = self.palette;
        let display = self.pane(id).tab().display;
        let preset = display.preset();
        let layout = display.grid(width);
        let grid = display.stacked();
        let detail = display.details();
        let tiles = preset == Display::Tiles;
        let profile = panel.display_profile(&self.desktop.bucket_profiles);
        let busy = panel.loading.is_some() || panel.opening.is_some();
        let count = panel.rows.len();
        let can_select = !panel.failed && !busy;
        let owner = cx.weak_entity();
        let footer_owner = owner.clone();
        // 大目录可能没有列表留白, 底栏右键始终按目录操作, 不复用上次点选的行.
        let bar = div()
            .id(("object-count", index))
            .flex()
            .items_center()
            .justify_end()
            .h(theme::FOOTER)
            .flex_shrink_0()
            .px(theme::INSET)
            .font(theme::numeric_font())
            .bg(p.header)
            .border_t_1()
            .border_color(p.border)
            .text_size(theme::SMALL_TEXT)
            .text_color(p.muted)
            .child(div().min_w_0().truncate().child(xfm_core::i18n::render(
                "{}{count} 项 | 已选 {} 项{}{hidden}{warning}{watch_warning}{recovery}",
                &[
                    String::new(),
                    count.to_string(),
                    panel.selected.len().to_string(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ],
            )))
            .context_menu(move |menu, _, cx| area_menu(menu, &footer_owner, id, false, cx));
        let notice = (busy || panel.failed).then(|| {
            div()
                .flex()
                .items_center()
                .flex_none()
                .gap(theme::GAP)
                .px(theme::INSET)
                .h(theme::ADDRESS)
                .bg(p.header)
                .text_size(theme::SMALL_TEXT)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if panel.failed { p.error } else { p.muted })
                        .child(if panel.opening.is_some() {
                            tr("正在准备本地副本...").to_string()
                        } else {
                            panel.message.clone()
                        }),
                )
                .when_some(
                    panel.loading.clone().or_else(|| panel.opening.clone()),
                    |bar, job| {
                        bar.child(
                            Button::new(("bucket-cancel", index))
                                .small()
                                .outline()
                                .label(tr("取消"))
                                .on_click(move |_, _, _| job.cancel()),
                        )
                    },
                )
                .when(panel.failed && !busy, |bar| {
                    let files = panel.connection.is_files();
                    let mut current = profile.clone();
                    if !self
                        .desktop
                        .bucket_profiles
                        .iter()
                        .any(|p| p.id == current.id)
                    {
                        current.id.clear();
                    }
                    bar.child(
                        Button::new(("bucket-login", index))
                            .small()
                            .outline()
                            .label(tr("重新连接"))
                            .on_click(cx.listener(move |ws, _, w, cx| {
                                if files {
                                    ws.remote_profile_form(
                                        id,
                                        if current.bucket == "SFTP" {
                                            "sftp://"
                                        } else if current.ftp.is_some() {
                                            "ftps://"
                                        } else {
                                            "https://"
                                        },
                                        Some(current.clone()),
                                        w,
                                        cx,
                                    )
                                } else {
                                    ws.bucket_dialog(id, current.clone(), w, cx)
                                }
                            })),
                    )
                })
        });
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .children(self.bucket_progress(id, cx))
            .children(notice);
        if count == 0 {
            return body
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .items_center()
                        .justify_center()
                        .text_color(if panel.failed { p.error } else { p.muted })
                        .child(icon("cloud").size(px(30.)))
                        .when(can_select, |d| {
                            d.child(div().whitespace_normal().child(panel.message.clone()))
                        })
                        .context_menu(move |menu, _, cx| area_menu(menu, &owner, id, true, cx)),
                )
                .child(bar);
        }
        let cols = layout.cols;
        let modes =
            detail && self.toolbar_settings.remote_mode_column && panel.connection.supports_modes();
        let permissions_width = if width >= 580. { 158. } else { 62. };
        let wide = width >= 495. + if modes { permissions_width } else { 0. };
        let header_owner = owner.clone();
        let title = |by: Column, label: &'static str| {
            let selected = panel.mode.by == by;
            div()
                .id(("object-col", by as usize))
                .h_full()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .hover(move |d| d.text_color(p.accent))
                .child(tr(label))
                .when(selected, |d| {
                    d.child(
                        icon(if panel.mode.reverse { "down" } else { "up" })
                            .size(px(12.))
                            .text_color(p.accent),
                    )
                })
                .on_click(cx.listener(move |ws, _, w, cx| ws.sort_bucket(id, by, w, cx)))
        };
        body = body.child(
            div()
                .flex_none()
                .h(theme::ROW)
                .items_center()
                .flex()
                .px(theme::INSET)
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .bg(p.alternate)
                .border_b_1()
                .border_color(p.line)
                .child(title(Column::Name, "名称").flex_1().min_w_0())
                .when(modes, |d| {
                    d.child(title(Column::Permissions, "权限").w(px(permissions_width)))
                })
                .when(wide, |d| {
                    d.child(title(Column::Modified, "修改时间").w(px(159.)))
                })
                .child(title(Column::Size, "大小").w(px(94.)).justify_end())
                .context_menu(move |menu, _, cx| column_menu(menu, &header_owner, id, cx)),
        );
        let scroll = panel.scroll.0.borrow().base_handle.clone();
        let bounds = scroll.bounds();
        let serial = self.pane(id).tab().id;
        let rectangle = self
            .marquee
            .as_ref()
            .and_then(|d| d.bucket_area(id, serial, layout, &scroll))
            .map(|a| a.rectangle);
        let list = uniform_list(
            ("bucket-rows", index),
            count.div_ceil(cols),
            cx.processor(move |ws, range: std::ops::Range<usize>, w, cx| {
                let visible = range.start * cols..(range.end * cols).min(count);
                ws.object_viewport(id, visible, cols, w, cx);
                let area = ws
                    .marquee
                    .as_ref()
                    .and_then(|d| d.bucket_area(id, serial, layout, &scroll));
                let current = ws.pane(id).tab().network.bucket.as_ref();
                range
                    .map(|line| {
                        let mut cells = div().flex().w(px(width)).h(layout.height);
                        let Some(b) = current else {
                            return cells;
                        };
                        for i in line * cols..((line + 1) * cols).min(b.rows.len()) {
                            let o = &b.rows[i];
                            let selected = b.selected.contains(&i);
                            let selected =
                                area.as_ref().map_or(selected, |a| a.selected(i, selected));
                            let invalid = !o.folder && !o.downloadable();
                            let serial = ws.pane(id).tab().id;
                            let count = if selected { b.selected.len() } else { 1 };
                            let size = if o.folder || !(detail || tiles) {
                                String::new()
                            } else {
                                xfm_core::format_size(o.size)
                            };
                            let modified = if detail && wide {
                                o.modified
                                    .and_then(file_list::modified_text)
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            let hint = if invalid {
                                tr("名称或版本不支持安全下载").into()
                            } else {
                                o.name.clone()
                            };
                            let label = div().min_w_0().truncate().child(o.name.clone());
                            let key = ws.object_icon(b, i, display);
                            let photo =
                                matches!(key, Some(xfm_platform::FileIconKind::Preview { .. }));
                            let native = key.and_then(|key| ws.shell_icons.get(&key));
                            let edge = if native.is_some() && !photo {
                                display.icon_size().min(32.)
                            } else {
                                display.icon_size()
                            };
                            let glyph = if let Some(image) = native {
                                gpui::img(image)
                                    .size(px(edge))
                                    .object_fit(gpui::ObjectFit::Contain)
                                    .flex_none()
                                    .into_any_element()
                            } else {
                                if o.folder {
                                    icon("folder").text_color(p.folder)
                                } else {
                                    crate::icons::file::named(Path::new(&o.name), p)
                                }
                                .size(px(edge))
                                .into_any_element()
                            };
                            let cell = div()
                                .id(("bucket-item", i))
                                .h_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .px(theme::INSET)
                                .when(selected, |d| d.bg(p.selected))
                                .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
                                .when(!can_select, |d| d.opacity(0.65));
                            let hit = div()
                                .id(("object-hit", i))
                                .min_w_0()
                                .max_w_full()
                                .flex()
                                .items_center();
                            let hit = if grid {
                                hit.flex_col()
                                    .child(
                                        div()
                                            .h(px(display.icon_size() + 4.))
                                            .flex()
                                            .items_center()
                                            .child(glyph),
                                    )
                                    .child(label.max_w_full())
                            } else if tiles {
                                hit.gap_2().child(glyph).child(
                                    div().flex().flex_col().min_w_0().child(label).child(
                                        div()
                                            .text_size(theme::SMALL_TEXT)
                                            .text_color(p.muted)
                                            .truncate()
                                            .child(size.clone()),
                                    ),
                                )
                            } else {
                                hit.child(glyph).child(label.ml_2())
                            }
                            .when(
                                can_select && !b.connection.is_bucket_list() && o.actionable(),
                                |cell| {
                                    let title = format!("{} ({count})  {}", tr("下载"), o.name);
                                    let view = cx.weak_entity();
                                    cell.on_drag(
                                        ObjectDrag {
                                            owner: cx.entity_id(),
                                            pane: id,
                                            tab: serial,
                                            index: i,
                                            item: o.clone(),
                                        },
                                        move |_, _, _, cx| {
                                            let _ = view.update(cx, |ws, _| ws.marquee = None);
                                            cx.new(|_| drag::Badge(title.clone(), p))
                                        },
                                    )
                                },
                            );
                            let cell = if grid || tiles {
                                cell.w(layout.cell)
                                    .when(grid, |d| d.flex_col().justify_center().rounded(px(4.)))
                                    .child(hit)
                            } else {
                                cell.w(layout.cell)
                                    .child(div().flex().min_w_0().flex_1().child(hit))
                                    .when(modes, |d| {
                                        let text = match o.rights.mode {
                                            Some(m) if permissions_width > 100. => {
                                                format!("{m:04o}  {}", object::mode_text(m))
                                            }
                                            Some(m) => format!("{m:04o}"),
                                            None => "-".into(),
                                        };
                                        d.child(
                                            div()
                                                .font(theme::numeric_font())
                                                .w(px(permissions_width))
                                                .text_color(p.muted)
                                                .child(text),
                                        )
                                    })
                                    .when(detail && wide, |d| {
                                        d.child(
                                            div().w(px(159.)).text_color(p.muted).child(modified),
                                        )
                                    })
                                    .when(detail, |d| {
                                        d.child(
                                            div()
                                                .w(px(94.))
                                                .text_right()
                                                .text_color(p.muted)
                                                .child(size),
                                        )
                                    })
                            };
                            let cell = cell.when(can_select, |d| {
                                d.on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |ws, _, w, cx| {
                                        ws.activate_pane(id, w, cx);
                                        ws.pane(id).list_focus.focus(w);
                                        if let Some(b) = ws.bucket_mut(id).filter(|b| b.ready()) {
                                            b.menu_row = Some((i, Arc::new(())));
                                            if !b.selected.contains(&i) {
                                                b.select(i, false, false);
                                            }
                                            cx.notify();
                                        }
                                    }),
                                )
                            });
                            cells = cells.child(
                                cell.when(
                                    invalid || o.name.len() > if grid { 14 } else { 42 },
                                    |d| {
                                        d.tooltip(move |w, cx| {
                                            Tooltip::new(hint.clone()).build(w, cx)
                                        })
                                    },
                                )
                                .when(can_select, |cell| {
                                    cell.cursor_pointer().on_click(cx.listener(
                                        move |ws, e: &ClickEvent, w, cx| {
                                            if ws.privacy.active() {
                                                return;
                                            }
                                            ws.activate_pane(id, w, cx);
                                            ws.pane(id).list_focus.focus(w);
                                            let Some(b) = ws.bucket_mut(id).filter(|b| b.ready())
                                            else {
                                                return;
                                            };
                                            let keys = e.modifiers();
                                            let additive = crate::list_input::additive(keys);
                                            b.select(i, additive, keys.shift);
                                            cx.notify();
                                            if e.click_count() == 2 && !additive && !keys.shift {
                                                ws.enter_bucket(id, false, w, cx);
                                            }
                                        },
                                    ))
                                }),
                            );
                        }
                        cells
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(panel.scroll.clone())
        .flex_1()
        .min_h_0();
        body.child(
            div()
                .id(("object-browser", index))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .relative()
                .overflow_hidden()
                .capture_any_mouse_down(cx.listener(move |ws, e: &gpui::MouseDownEvent, _, _| {
                    if e.button == MouseButton::Right
                        && let Some(b) = ws.bucket_mut(id)
                    {
                        b.menu_row = None;
                    }
                }))
                .when(can_select, |d| {
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ws, event: &gpui::MouseDownEvent, w, cx| {
                            if ws.privacy.active() {
                                return;
                            }
                            if let Some(scroll) = ws.bucket_scroll(id) {
                                ws.activate_pane(id, w, cx);
                                ws.pane(id).list_focus.focus(w);
                                ws.marquee = Some(crate::list_input::Marquee::bucket(
                                    id, serial, event, &scroll,
                                ));
                            }
                        }),
                    )
                })
                .child(list)
                .when_some(rectangle, |d, r| {
                    d.child(
                        div()
                            .absolute()
                            .left(r.origin.x - bounds.left())
                            .top(r.origin.y - bounds.top())
                            .w(r.size.width)
                            .h(r.size.height)
                            .border_1()
                            .border_color(p.accent)
                            .bg(p.accent.opacity(0.16)),
                    )
                })
                .context_menu(move |menu, _, cx| area_menu(menu, &owner, id, true, cx)),
        )
        .child(bar)
    }
    pub(crate) fn bucket_scroll(&self, id: PaneId) -> Option<gpui::ScrollHandle> {
        let b = self.pane(id).tab().network.bucket.as_ref()?;
        b.ready().then(|| b.scroll.0.borrow().base_handle.clone())
    }
    pub(crate) fn finish_bucket_marquee(
        &mut self,
        id: PaneId,
        serial: usize,
        drag: &crate::list_input::Marquee,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        if self.privacy.active() || tab.id != serial {
            return;
        }
        let Some(scroll) = self.bucket_scroll(id) else {
            return;
        };
        let layout = tab.display.grid(scroll.bounds().size.width.into());
        let Some(area) = drag.bucket_area(id, serial, layout, &scroll) else {
            return;
        };
        if let Some(b) = self.bucket_mut(id) {
            b.selected = (0..b.rows.len())
                .filter(|i| area.selected(*i, b.selected.contains(i)))
                .collect();
            b.anchor = b.selected.first().copied();
            b.cursor = b.selected.last().copied();
        }
        cx.notify()
    }
    pub(crate) fn prepare_object_display(
        &mut self,
        id: PaneId,
        mode: Display,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.pane(id).tab().display;
        let Some(b) = self.bucket_mut(id) else { return };
        if old != mode {
            b.tiles.reset(w);
            let width = b.scroll.0.borrow().base_handle.bounds().size.width.into();
            b.scroll = Default::default();
            b.cols = mode.grid(width).cols;
            if let Some(i) = b.cursor {
                b.scroll
                    .scroll_to_item(i / b.cols, gpui::ScrollStrategy::Top);
            }
            cx.notify();
        }
    }
}
use gpui_component::menu::PopupMenu;
#[derive(Clone, Copy)]
enum MenuAction {
    Open,
    With,
    Preview,
    Download,
    SaveAs,
    Permissions,
    Command(FileCommand),
}

fn commands(
    mut menu: PopupMenu,
    owner: &gpui::WeakEntity<Workspace>,
    id: PaneId,
    i: usize,
    identity: &Object,
    cx: &gpui::App,
) -> PopupMenu {
    let Some(view) = owner.upgrade() else {
        return menu;
    };
    let ws = view.read(cx);
    let Some(b) = &ws.pane(id).tab().network.bucket else {
        return menu;
    };
    if !b.ready() || b.rows.get(i) != Some(identity) {
        return menu;
    }
    let Some((_, ticket)) = &b.menu_row else {
        return menu;
    };
    let serial = ws.pane(id).tab().id;
    // 菜单绑定这一次右击和选择集合. 刷新或排序使旧行号失效, 菜单各命令共享同一份索引
    let selection: Arc<[usize]> = b.selected.iter().copied().collect();
    let single = b.selected_item().is_some();
    let open = single
        && !identity.requires_mapping()
        && access::allowed(Path::new(&identity.name))
        && identity.downloadable();
    let editable = b.actionable_selection();
    for (name, show, cmd) in [
        ("打开", single && identity.folder || open, MenuAction::Open),
        ("打开方式...", open, MenuAction::With),
        ("复制", editable, MenuAction::Command(FileCommand::Copy)),
        (
            "快速预览",
            open && ws.desktop.quick_preview,
            MenuAction::Preview,
        ),
        ("下载", editable, MenuAction::Download),
        (
            "另存为...",
            single && identity.downloadable(),
            MenuAction::SaveAs,
        ),
        (
            if single {
                "重命名"
            } else {
                "批量重命名"
            },
            editable,
            MenuAction::Command(FileCommand::Rename),
        ),
        (
            "设置权限...",
            b.connection.supports_modes() && editable,
            MenuAction::Permissions,
        ),
        (
            "删除远端文件",
            editable,
            MenuAction::Command(FileCommand::Delete(None)),
        ),
    ] {
        if !show {
            continue;
        }
        let ticket = ticket.clone();
        let selection = selection.clone();
        let weak = owner.clone();
        let disabled =
            matches!(cmd,MenuAction::Command(c) if ws.bucket_command_enabled(id,c)!=Some(true));
        menu = menu.item(PopupMenuItem::new(tr(name)).disabled(disabled).on_click(
            move |_, w, cx| {
                let _ = weak.update(cx, |ws, cx| {
                    let Some(b) = &ws.pane(id).tab().network.bucket else {
                        return;
                    };
                    if ws.privacy.active()
                        || ws.pane(id).tab().id != serial
                        || !b.ready()
                        || !b.menu_row.as_ref().is_some_and(|(row, current)| {
                            *row == i && Arc::ptr_eq(current, &ticket)
                        })
                        || !b.selected.contains(&i)
                        || !b.selected.iter().eq(selection.iter())
                    {
                        return;
                    }
                    match cmd {
                        MenuAction::Open => {
                            ws.enter_bucket(id, false, w, cx);
                        }
                        MenuAction::With => ws.access_object(id, Action::With, w, cx),
                        MenuAction::Preview => ws.access_object(id, Action::Preview, w, cx),
                        MenuAction::Download => ws.choose_download(id, cx),
                        MenuAction::SaveAs => {
                            ws.save_object_as(id, cx);
                        }
                        MenuAction::Permissions => ws.edit_remote_modes(id, w, cx),
                        MenuAction::Command(cmd) => ws.bucket_command(id, cmd, w, cx),
                    }
                });
            },
        ));
    }
    column_menu(menu, owner, id, cx)
}

fn column_menu(
    menu: PopupMenu,
    owner: &gpui::WeakEntity<Workspace>,
    id: PaneId,
    cx: &gpui::App,
) -> PopupMenu {
    let Some(view) = owner.upgrade() else {
        return menu;
    };
    let ws = view.read(cx);
    let tab = ws.pane(id).tab();
    if ws.privacy.active()
        || !tab.display.details()
        || !tab
            .network
            .bucket
            .as_ref()
            .is_some_and(|p| p.connection.supports_modes())
    {
        return menu;
    }
    let serial = tab.id;
    let weak = owner.clone();
    let on = ws.toolbar_settings.remote_mode_column;
    menu.item(
        PopupMenuItem::new(tr("显示权限列"))
            .checked(on)
            .on_click(move |_, w, cx| {
                let _ = weak.update(cx, |ws, cx| {
                    if ws.privacy.active() || ws.pane(id).tab().id != serial {
                        return;
                    }
                    ws.toolbar_settings.remote_mode_column = !on;
                    ws.remember(w);
                    if !on {
                        ws.refresh_matching_buckets(
                            |b| {
                                b.connection.profile().ftp.is_some()
                                    && (b.loading.is_some()
                                        || b.rows.iter().any(|o| o.rights.mode.is_none()))
                            },
                            cx,
                        );
                    }
                    cx.notify()
                });
            }),
    )
}
#[derive(Clone, Copy)]
enum AreaAction {
    New,
    Batch,
    Upload(bool),
    Pending,
    Paste,
    Check,
    Disconnect,
    Refresh,
}

fn area_menu(
    mut menu: PopupMenu,
    owner: &gpui::WeakEntity<Workspace>,
    id: PaneId,
    use_row: bool,
    cx: &gpui::App,
) -> PopupMenu {
    let Some(view) = owner.upgrade() else {
        return menu;
    };
    let ws = view.read(cx);
    let tab = ws.pane(id).tab();
    let Some(b) = tab
        .network
        .bucket
        .as_ref()
        .filter(|b| b.ready() && !ws.privacy.active())
    else {
        return menu;
    };
    if use_row
        && let Some(&(i, _)) = b.menu_row.as_ref()
        && let Some(row) = b.rows.get(i)
    {
        return commands(menu, owner, id, i, row, cx);
    }
    let serial = tab.id;
    let writable = b.writable();
    let create = b.ready() && b.connection.access(&b.prefix).can_create();
    for (label, action, enabled) in [
        ("新建文件夹", AreaAction::New, create),
        ("批量新建文件夹", AreaAction::Batch, create),
        ("上传文件", AreaAction::Upload(false), writable),
        ("上传文件夹", AreaAction::Upload(true), writable),
        ("未完成上传", AreaAction::Pending, true),
        ("粘贴", AreaAction::Paste, writable),
        (
            "验证权限",
            AreaAction::Check,
            !b.connection.profile().read_only,
        ),
        ("刷新", AreaAction::Refresh, true),
        ("断开连接", AreaAction::Disconnect, true),
    ] {
        if b.connection.is_bucket_list()
            && !matches!(action, AreaAction::Refresh | AreaAction::Disconnect)
        {
            continue;
        }
        if matches!(action, AreaAction::Pending | AreaAction::Check) && b.connection.is_files() {
            continue;
        }
        if matches!(action, AreaAction::Upload(false) | AreaAction::Check) {
            menu = menu.separator();
        }
        let weak = owner.clone();
        let prefix = b.prefix.clone();
        let profile = b.connection.profile().id.clone();
        menu = menu.item(PopupMenuItem::new(tr(label)).disabled(!enabled).on_click(
            move |_, w, cx| {
                let _ = weak.update(cx, |ws, cx| {
                    let tab = ws.pane(id).tab();
                    if !enabled
                        || ws.privacy.active()
                        || tab.id != serial
                        || !tab.network.bucket.as_ref().is_some_and(|b| {
                            b.ready() && b.prefix == prefix && b.connection.profile().id == profile
                        })
                    {
                        return;
                    }
                    ws.activate_pane(id, w, cx);
                    match action {
                        AreaAction::New => ws.bucket_command(id, FileCommand::Create(true), w, cx),
                        AreaAction::Batch => ws.batch_folders(id, w, cx),
                        AreaAction::Upload(folders) => ws.pick_upload(id, folders, w, cx),
                        AreaAction::Pending => ws.pending_uploads(id, w, cx),
                        AreaAction::Paste => ws.bucket_command(id, FileCommand::Paste, w, cx),
                        AreaAction::Check => ws.verify_bucket_dialog(id, w, cx),
                        AreaAction::Refresh => ws.refresh_network(id, cx),
                        AreaAction::Disconnect => {
                            if let Some(b) = &ws.pane(id).tab().network.bucket {
                                let p = b.display_profile(&ws.desktop.bucket_profiles).clone();
                                ws.disconnect_dialog(p, None, w, cx)
                            }
                        }
                    }
                });
            },
        ));
    }
    menu
}
