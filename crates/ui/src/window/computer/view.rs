use super::*;
use crate::file_list::format_size;
use gpui::{FontWeight, relative};
use gpui_component::{WindowExt, menu::ContextMenuExt};
use xfm_platform::VolumeSpace;

fn drive_type(info: Option<&DriveInfo>) -> &'static str {
    match info.map(|i| i.kind) {
        Some(DriveKind::Fixed) => xfm_core::tr("固定驱动器"),
        Some(DriveKind::Network) => xfm_core::tr("网络驱动器"),
        Some(DriveKind::Removable) => xfm_core::tr("可移动磁盘"),
        Some(DriveKind::Optical) => xfm_core::tr("光驱"),
        Some(DriveKind::Other) => xfm_core::tr("其他驱动器"),
        None => "...",
    }
}
fn volume_label(info: Option<&DriveInfo>) -> &str {
    match info {
        Some(i) if !i.label.trim().is_empty() => &i.label,
        Some(i) if i.kind == DriveKind::Fixed => xfm_core::tr("本地磁盘"),
        _ => drive_type(info),
    }
}

impl Workspace {
    pub(crate) fn drive_menu(
        mut menu: gpui_component::menu::PopupMenu,
        owner: gpui::WeakEntity<Self>,
        drive: PathBuf,
        usb: Option<String>,
        may_unlock: xfm_platform::UnlockHint,
    ) -> gpui_component::menu::PopupMenu {
        use crate::inspector::Tool;
        if may_unlock != xfm_platform::UnlockHint::None {
            let owner = owner.clone();
            let root = drive.clone();
            menu = menu.item(gpui_component::menu::PopupMenuItem::new(xfm_core::tr(if may_unlock==xfm_platform::UnlockHint::Locked{"使用 BitLocker 解锁..."}else{"尝试使用 BitLocker 解锁..."}))
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        if ws.privacy.active() { return; }
                        let platform = ws.browser.platform.clone();
                        let path = root.clone();
                        let task = cx.background_spawn(async move { platform.unlock_drive(&path) });
                        cx.spawn(async move |weak, cx| {
                            if task.await.is_err() {
                                let _ = weak.update(cx, |ws,cx| ws.shell_menu_feedback(xfm_core::tr("无法打开 Windows 解锁界面, 请检查驱动器和 BitLocker 支持"), cx));
                            }
                        }).detach();
                    });
                })).separator();
        }
        for (title, tool) in [
            ("空间分析", Tool::AnalyzeSpace),
            ("属性", Tool::FileDetails),
        ] {
            let owner = owner.clone();
            let path = drive.clone();
            menu = menu.item(
                gpui_component::menu::PopupMenuItem::new(xfm_core::tr(title)).on_click(
                    move |_, w, cx| {
                        let _ = owner.update(cx, |ws, cx| {
                            ws.show_inspector(tool, Some(vec![path.clone()]), w, cx)
                        });
                    },
                ),
            );
        }
        if let Some(token) = usb {
            menu = menu.separator().item(Self::eject_item(owner, drive, token));
        }
        menu
    }
    pub(in crate::window) fn drive_list(
        &self,
        id: PaneId,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let tab = self.pane(id).tab();
        let drives = &self.browser.drives;
        let rows = &drives.rows;
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        let mode = tab.display;
        let grid = drive_grid(mode, width);
        let mut list = div()
            .id(("computer-list", id.index()))
            .flex_1()
            .min_h_0()
            .key_context("XfmFileList")
            .track_focus(&self.pane(id).list_focus)
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .when(grid.cols > 1, |list| {
                list.on_action(cx.listener(move |this, _: &NavigateUp, w, cx| {
                    if w.modifiers().alt {
                        cx.propagate();
                    } else {
                        this.select_drive(id, DriveMotion::Previous, cx);
                    }
                }))
                .on_action(cx.listener(
                    move |this, _: &OpenDirectorySelection, _, cx| {
                        this.select_drive(id, DriveMotion::Next, cx);
                    },
                ))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                this.activate_pane(id, w, cx);
                this.pane(id).list_focus.focus(w);
                let current = this.panes[id.index()].tab_mut();
                current.selected_drive = None;
                current.selected_portable = None;
                cx.notify();
            }))
            .when(rows.is_empty() && self.browser.portable.is_empty(), |d| {
                d.child(
                    div()
                        .p(theme::INSET)
                        .text_color(p.muted)
                        .child(xfm_core::tr("未找到磁盘")),
                )
            });
        let single = mode.details() || mode.preset() == Display::List;
        let striped = single && !self.desktop.view.hide_stripes;
        let lines = single && !self.desktop.view.hide_lines;
        for row in drives.layout(grid.cols) {
            if let Some(count) = row.heading_count {
                let heading = category(rows[row.disks.start].1.as_ref());
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .px(theme::INSET)
                        .h(px(32.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent)
                        .child(format!("{heading} ({count})"))
                        .child(div().flex_1().h(px(1.)).bg(p.line)),
                );
            }
            let mut line = div().flex().h(grid.height);
            for index in row.disks {
                let (path, info) = &rows[index];
                let root = path.clone();
                let eject = info.as_ref().and_then(|i| i.usb.clone());
                let may_unlock = info
                    .as_ref()
                    .filter(|i| matches!(i.kind, DriveKind::Fixed | DriveKind::Removable))
                    .map(|i| i.unlock)
                    .unwrap_or_default();
                let owner = cx.weak_entity();
                let drive = path.clone();
                let selected = tab.selected_drive.as_ref() == Some(path);
                line = line.child(
                    div()
                        .id(gpui::SharedString::from(format!(
                            "volume-{}-{}",
                            id.index(),
                            path.display()
                        )))
                        .flex()
                        .items_center()
                        .h_full()
                        .w(if single { px(width) } else { grid.cell })
                        .when(lines, |d| d.border_b_1().border_color(p.line))
                        .when(striped && index % 2 == 1, |d| d.bg(p.alternate))
                        .when(selected, |d| {
                            d.bg(if self.active == id {
                                p.selected
                            } else {
                                p.inactive_selected
                            })
                        })
                        .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                        .child(drive_cell(mode, path, info.as_ref(), width, p))
                        .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                            cx.stop_propagation();
                            this.activate_pane(id, w, cx);
                            this.pane(id).list_focus.focus(w);
                            let current = this.panes[id.index()].tab_mut();
                            current.selected_drive = Some(root.clone());
                            current.selected_portable = None;
                            if event.click_count() == 2 {
                                this.navigate(id, root.clone(), w, cx);
                            }
                            cx.notify();
                        }))
                        .context_menu(move |m, _, _| {
                            Workspace::drive_menu(
                                m,
                                owner.clone(),
                                drive.clone(),
                                eject.clone(),
                                may_unlock,
                            )
                        }),
                );
            }
            list = list.child(line);
        }
        let devices = &self.browser.portable;
        if !devices.is_empty() {
            use std::hash::{DefaultHasher, Hash, Hasher};
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .px(theme::INSET)
                    .h(px(32.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.accent)
                    .child(format!("{} ({})", xfm_core::tr("便携设备"), devices.len()))
                    .child(div().flex_1().h(px(1.)).bg(p.line)),
            );
            for device in devices {
                let key = device.id.clone();
                let selected = tab.selected_portable.as_ref() == Some(&key);
                let mut hash = DefaultHasher::new();
                (id.index(), &key).hash(&mut hash);
                let label = crate::sidebar::portable_label(&device.name, &key);
                list = list.child(
                    div()
                        .id(("computer-portable", hash.finish()))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .px(theme::INSET)
                        .h(if single { grid.height } else { px(38.) })
                        .cursor_pointer()
                        .when(selected, |d| {
                            d.bg(if self.active == id {
                                p.selected
                            } else {
                                p.inactive_selected
                            })
                        })
                        .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                        .child(crate::icons::icon("tablet").size(px(17.)))
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child(xfm_core::tr("在 XFM 中浏览设备")),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                            cx.stop_propagation();
                            this.activate_pane(id, w, cx);
                            this.pane(id).list_focus.focus(w);
                            let current = this.panes[id.index()].tab_mut();
                            current.selected_drive = None;
                            current.selected_portable = Some(key.clone());
                            if event.click_count() == 2 {
                                this.open_portable_device(key.clone(), w, cx);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let wheel_view = cx.weak_entity();
        let body = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        window.on_mouse_event(
                            move |event: &gpui::ScrollWheelEvent, phase, window, cx| {
                                if !phase.capture()
                                    || !event.modifiers.control
                                    || !bounds.contains(&event.position)
                                    || window.has_active_dialog(cx)
                                {
                                    return;
                                }
                                if event.delta.pixel_delta(theme::ROW).y != px(0.) {
                                    let _ = wheel_view.update(cx, |this, cx| {
                                        this.zoom_display(id, event, window, cx);
                                    });
                                }
                            },
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(list)
            .when(self.file_scrollbar, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&scroll).scrollbar_show(ScrollbarShow::Always)),
                )
            })
            .context_menu(self.display_menu(id, cx));
        let panel_error = self.panel_error(id);
        let status = if let Some(error) = panel_error {
            error.clone()
        } else if tab.navigation.pending().is_some() {
            xfm_core::tr("正在打开磁盘...").into()
        } else if !devices.is_empty() {
            xfm_core::i18n::render(
                "{} 个驱动器, {} 台便携设备 | 双击或按 Enter 打开",
                &[rows.len().to_string(), devices.len().to_string()],
            )
        } else {
            xfm_core::i18n::render(
                "{} 个驱动器 | 双击或按 Enter 打开",
                &[format!("{}", rows.len())],
            )
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(mode.details(), |d| {
                d.child(details(
                    div().flex_1().child(xfm_core::tr("名称")),
                    None,
                    width,
                    p,
                ))
            })
            .child(body)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .h(theme::FOOTER)
                    .px(theme::INSET)
                    .bg(p.header)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(if panel_error.is_some() {
                        p.error
                    } else {
                        p.muted
                    })
                    .border_t_1()
                    .border_color(p.border)
                    .child(div().truncate().child(status)),
            )
    }
}

fn drive_cell(mode: Display, path: &Path, info: Option<&DriveInfo>, width: f32, p: Palette) -> Div {
    let glyph = icon(if info.is_some_and(|i| i.kind == DriveKind::Optical) {
        "disk-image"
    } else {
        "disk"
    })
    .size(px(drive_icon_size(mode)));
    let name = div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(theme::GAP)
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(volume_label(info).to_owned()),
        )
        .child(div().flex_shrink_0().child(format!(
            "({})",
            path.display().to_string().trim_end_matches('\\')
        )));
    let space = info.and_then(|i| i.space);
    let caption = || {
        let text = match space {
            Some(s) => xfm_core::i18n::render(
                "可用 {} / {}",
                &[
                    format_size(s.available).to_string(),
                    format_size(s.total).to_string(),
                ],
            ),
            None if info.is_none() => xfm_core::tr("正在读取").into(),
            None => xfm_core::tr("容量不可用").into(),
        };
        div()
            .text_size(theme::SMALL_TEXT)
            .text_color(p.muted)
            .truncate()
            .child(text)
    };
    let cell = div()
        .flex()
        .items_center()
        .w_full()
        .min_w_0()
        .gap(theme::GAP);
    match mode.preset() {
        Display::Details | Display::Preview => {
            let title = cell.flex_1().pr(theme::GAP).child(glyph).child(name);
            details(title, Some(DriveData { info }), width, p)
        }
        Display::Thumbnails | Display::Large | Display::Medium => cell
            .flex_col()
            .gap(px(3.))
            .px(theme::GAP)
            .child(glyph)
            .child(name.w_full().justify_center())
            .when(mode.preset() == Display::Thumbnails, |d| {
                d.when_some(usage(space), |d, used| d.child(bar(used, p)))
                    .child(caption().w_full().text_center())
            }),
        Display::Tiles => cell.px(theme::INSET).child(glyph).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(name)
                .when_some(usage(space), |d, used| d.child(bar(used, p)))
                .child(caption()),
        ),
        _ => cell
            .px(theme::INSET)
            .child(glyph)
            .child(name.flex_1())
            .when(mode.preset() == Display::List, |d| {
                d.child(
                    caption()
                        .flex_shrink_0()
                        .max_w(px((width - mode.icon_size() - 98.).max(64.))),
                )
            }),
    }
}

// 未完成查询的驱动器仍有一行, 不能把缺少卷信息当成容量为零.
struct DriveData<'a> {
    info: Option<&'a DriveInfo>,
}

fn details(name: Div, drive: Option<DriveData<'_>>, width: f32, p: Palette) -> Div {
    let fs = width >= 565.;
    let bar = width >= 460.;
    let show_type = width >= 740.;
    let room = (width - 740.).clamp(0., 540.);
    let size_width = 84. + room * 0.15;
    let type_width = 120. + room * 0.16;
    let meter_width = 116. + room * 0.21;
    let fs_width = 76. + room * 0.08;
    let cell = |text: String, width: f32| div().w(px(width)).flex_shrink_0().truncate().child(text);

    let row = div()
        .flex()
        .items_center()
        .px(theme::INSET)
        .w_full()
        .child(name);
    let Some(DriveData { info }) = drive else {
        return row
            .h(theme::ROW)
            .flex_none()
            .bg(p.header)
            .text_color(p.muted)
            .border_b_1()
            .border_color(p.border)
            .when(show_type, |d| {
                d.child(cell(xfm_core::tr("类型").into(), type_width))
            })
            .child(cell(xfm_core::tr("总容量").into(), size_width))
            .child(cell(xfm_core::tr("可用空间").into(), size_width))
            .when(bar, |d| {
                d.child(cell(xfm_core::tr("已用比例").into(), meter_width))
            })
            .when(fs, |d| {
                d.child(cell(xfm_core::tr("文件系统").into(), fs_width))
            });
    };
    let space = info.and_then(|i| i.space);
    let size = |v: Option<u64>| {
        v.map(format_size).unwrap_or_else(|| {
            if info.is_some() {
                "-".into()
            } else {
                "...".into()
            }
        })
    };
    row.when(show_type, |d| {
        d.child(cell(drive_type(info).into(), type_width))
    })
    .child(cell(size(space.map(|s| s.total)), size_width))
    .child(cell(size(space.map(|s| s.available)), size_width))
    .when(bar, |d| d.child(meter(space, p, meter_width)))
    .when(fs, |d| {
        d.child(cell(
            info.map(|i| i.file_system.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("-")
                .to_string(),
            fs_width,
        ))
    })
}

fn usage(space: Option<VolumeSpace>) -> Option<f32> {
    let space = space.filter(|s| s.total > 0)?;
    Some(space.total.saturating_sub(space.available) as f32 / space.total as f32)
}

fn bar(used: f32, p: Palette) -> Div {
    div()
        .w_full()
        .h(px(6.))
        .rounded(px(3.))
        .overflow_hidden()
        .bg(p.border)
        .child(
            div()
                .w(relative(used))
                .h_full()
                .bg(if used >= 0.9 { p.error } else { p.accent }),
        )
}

fn meter(space: Option<VolumeSpace>, p: Palette, width: f32) -> Div {
    let cell = div()
        .flex()
        .items_center()
        .gap(theme::GAP)
        .w(px(width))
        .flex_shrink_0();
    let Some(used) = usage(space) else {
        return cell.child("-");
    };
    cell.child(bar(used, p).w(px(width - 56.))).child(
        div()
            .text_size(theme::SMALL_TEXT)
            .child(format!("{:.0}%", used * 100.)),
    )
}
