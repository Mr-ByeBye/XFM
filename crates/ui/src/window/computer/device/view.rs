use super::*;
use gpui_component::tooltip::Tooltip;
use gpui_component::{input::Input, menu::ContextMenuExt};
use xfm_core::{format_size, i18n::render};

impl Page {
    pub(crate) fn crumbs(
        &self,
        pane: PaneId,
        width: f32,
        p: Palette,
        cx: &Context<Workspace>,
    ) -> Div {
        let mut bar = div()
            .flex()
            .flex_1()
            .items_center()
            .min_w_0()
            .overflow_hidden();
        let titles = std::iter::once(tr("此电脑").to_owned())
            .chain(self.trail[..self.depth].iter().map(|l| l.name.clone()))
            .collect::<Vec<_>>();
        let mut budget = width - 90.;
        let mut start = self.depth;
        for (i, name) in titles.iter().enumerate().rev().take(self.depth) {
            budget -= 34.
                + name
                    .chars()
                    .map(|c| if c.is_ascii() { 7. } else { 13. })
                    .sum::<f32>();
            if budget < 0. {
                break;
            }
            start = i;
        }
        if start > 1 {
            let earlier = titles[..start].to_vec();
            let weak = cx.weak_entity();
            bar = bar.child(
                Button::new(("device-parents", pane.index()))
                    .ghost()
                    .xsmall()
                    .label("...")
                    .dropdown_menu(move |menu, _, _| {
                        earlier
                            .iter()
                            .enumerate()
                            .fold(menu, |menu, (depth, label)| {
                                let weak = weak.clone();
                                menu.item(PopupMenuItem::new(label.clone()).on_click(
                                    move |_, w, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.portable_jump(pane, depth, w, cx)
                                        });
                                    },
                                ))
                            })
                    }),
            );
        } else {
            start = 0;
        }
        for (depth, label) in titles.into_iter().enumerate().skip(start) {
            let symbol = match depth {
                0 => "desktop",
                1 => "tablet",
                _ => "folder",
            };
            let current = depth == self.depth;
            let tip = if current {
                self.breadcrumb()
            } else {
                label.clone()
            };
            bar = bar
                .when(depth > 0, |bar| {
                    bar.child(icon("chevron").size(px(11.)).text_color(p.muted))
                })
                .child(
                    div()
                        .id(("device-crumb", depth))
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .px(theme::GAP)
                        .h_full()
                        .min_w_0()
                        .cursor_pointer()
                        .when(current, |d| d.text_color(p.accent))
                        .hover(move |s| s.bg(p.hover))
                        .child(icon(symbol).size(px(14.)))
                        .child(div().truncate().child(label))
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.portable_jump(pane, depth, w, cx)
                        })),
                );
        }
        bar
    }
}

fn details(row: &PortableEntry) -> String {
    match (row.free, row.capacity) {
        (Some(free), Some(total)) if free <= total => {
            render("剩余 {}, 共 {}", &[format_size(free), format_size(total)])
        }
        (_, Some(total)) => format_size(total),
        _ if row.folder => String::new(),
        _ => row.bytes.map(format_size).unwrap_or_else(|| "-".to_owned()),
    }
}

impl Workspace {
    pub(in crate::window) fn portable_list(
        &self,
        pane: PaneId,
        page: &Page,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let bounds = self.list_bounds[pane.index()].clone();
        let menu_owner = cx.weak_entity();
        let view = cx.entity();
        let tab_id = self.pane(pane).tab().id;
        let dates = width >= 522.;
        let sizes = width >= 272.;
        let root = page.depth == 1;
        let size_width = px(if root && width > 410. { 211. } else { 96. });
        let count = page.rows.len();
        let message = if let Some(error) = page.error {
            Some(tr(error))
        } else if page.pending.is_some() {
            Some(tr("正在读取"))
        } else if count == 0 {
            Some(if root {
                tr("未找到存储空间, 请解锁设备并开启文件传输")
            } else {
                tr("此文件夹为空")
            })
        } else {
            None
        };
        let list = gpui::uniform_list(("device-rows", tab_id), count, move |range, _, cx| {
            view.update(cx, |this, cx| {
                let tab = this.pane(pane).tab();
                let Some(page) = tab.device().filter(|_| tab.id == tab_id) else {
                    return Vec::new();
                };
                range
                    .filter_map(|index| {
                        let row = page.rows.get(index)?;
                        let selected = page.marked.contains(&index);
                        let id = row.id.clone();
                        let tip = if row.available {
                            row.name.clone()
                        } else {
                            tr(device_error(std::io::ErrorKind::Unsupported)).to_owned()
                        };
                        let glyph = if row.capacity.is_some() {
                            "disk"
                        } else if row.folder {
                            "folder"
                        } else {
                            "file"
                        };
                        Some(
                            div()
                                .id(("device-row", index))
                                .h(theme::ROW)
                                .px(theme::INSET)
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(theme::GAP)
                                .min_w_0()
                                .when(!this.desktop.view.hide_lines, |d| {
                                    d.border_b_1().border_color(p.line)
                                })
                                .when(!this.desktop.view.hide_stripes && index % 2 == 1, |d| {
                                    d.bg(p.alternate)
                                })
                                .when(selected, |d| {
                                    d.bg(if this.active == pane {
                                        p.selected
                                    } else {
                                        p.inactive_selected
                                    })
                                })
                                .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
                                .when(!row.available, |d| d.text_color(p.muted))
                                .child(icon(glyph).size(px(16.)))
                                .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
                                .when(sizes, |d| {
                                    d.child(
                                        div()
                                            .w(size_width)
                                            .truncate()
                                            .text_right()
                                            .child(details(row)),
                                    )
                                })
                                .when(dates && !root, |d| {
                                    d.child(
                                        div().w(px(148.)).truncate().text_right().child(
                                            row.modified
                                                .and_then(file_list::modified_text)
                                                .unwrap_or_else(|| "-".to_owned()),
                                        ),
                                    )
                                })
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .when(!root && row.available, |d| {
                                    let title =
                                        format!("{} {}", tr("Ctrl 复制, Shift 移动"), row.name);
                                    d.on_drag(
                                        DeviceDrag {
                                            owner: cx.entity_id(),
                                            pane,
                                            tab: tab_id,
                                            index,
                                            token: id.clone(),
                                        },
                                        move |_, _, _, cx| {
                                            cx.new(|_| export::DragLabel(title.clone(), p))
                                        },
                                    )
                                })
                                .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.activate_pane(pane, w, cx);
                                    this.pane(pane).list_focus.focus(w);
                                    let tab = this.panes[pane.index()].tab_mut();
                                    let Some(page) = tab.device_mut() else { return };
                                    if page.rows.get(index).is_some_and(|e| e.id == id) {
                                        let mods = event.modifiers();
                                        page.select(
                                            index,
                                            !root && mods.control,
                                            !root && mods.shift,
                                        );
                                        if event.click_count() == 2 {
                                            this.open_device_selection(pane, false, w, cx);
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        })
        .track_scroll(page.scroll.clone())
        .size_full();

        let can_save =
            page.selected().is_some_and(|r| !r.folder && r.available) && page.copying.is_none();
        let status = if page.copying.is_some() {
            tr("正在从设备复制...").to_owned()
        } else if page.marked.len() > 1 {
            render("{} 项", &[page.marked.len().to_string()])
        } else if page.selected().is_some_and(|e| !e.available) {
            tr(device_error(std::io::ErrorKind::Unsupported)).to_owned()
        } else if let Some(entry) = page.selected() {
            format!("{}  {}", entry.name, details(entry))
        } else {
            render("{} 项", &[count.to_string()])
        };
        let strip = || {
            div()
                .flex()
                .items_center()
                .gap(theme::GAP)
                .px(theme::INSET)
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .bg(p.header)
        };
        div()
            .on_drag_move(cx.listener(Self::drag_out))
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .child(
                strip()
                    .h(theme::ROW)
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().flex_1().child(tr("名称")))
                    .when(sizes, |d| {
                        d.child(div().w(size_width).text_right().child(if root {
                            tr("容量")
                        } else {
                            tr("大小")
                        }))
                    })
                    .when(dates && !root, |d| {
                        d.child(div().w(px(148.)).text_right().child(tr("修改时间")))
                    }),
            )
            .when_some(page.editor.as_ref(), |d, editor| {
                d.child(
                    strip()
                        .h(px(32.))
                        .child(tr(if editor.row.is_some() {
                            "重命名"
                        } else {
                            "新建文件夹"
                        }))
                        .child(
                            div()
                                .flex_1()
                                .key_context("XfmRename")
                                .on_action(cx.listener(
                                    move |this, _: &crate::commands::CancelInlineRename, w, cx| {
                                        if let Some(page) =
                                            this.panes[pane.index()].tab_mut().device_mut()
                                        {
                                            page.editor = None
                                        }
                                        this.pane(pane).list_focus.focus(w);
                                        cx.stop_propagation();
                                        cx.notify();
                                    },
                                ))
                                .child(Input::new(&editor.field).small()),
                        ),
                )
            })
            .child(
                div()
                    .id(("device-list", pane.index()))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        gpui::canvas(move |rect, _, _| bounds.set(Some(rect)), |_, (), _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .on_drop(cx.listener(move |this, drag: &DeviceDrag, w, cx| {
                        this.drop_device(drag, pane, w, cx)
                    }))
                    .key_context("XfmFileList")
                    .track_focus(&self.pane(pane).list_focus)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.activate_pane(pane, w, cx);
                        this.pane(pane).list_focus.focus(w);
                        if let Some(page) = this.panes[pane.index()].tab_mut().device_mut() {
                            page.clear_selection();
                        }
                        cx.notify();
                    }))
                    .map(|body| {
                        if let Some(message) = message {
                            body.child(
                                div()
                                    .size_full()
                                    .p(theme::INSET)
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(theme::GAP)
                                    .text_color(p.muted)
                                    .child(message)
                                    .when(page.pending.is_none(), |d| {
                                        d.child(
                                            Button::new("reload-device")
                                                .small()
                                                .label(tr("刷新"))
                                                .on_click(cx.listener(move |this, _, w, cx| {
                                                    this.refresh_directory(pane, w, cx)
                                                })),
                                        )
                                    }),
                            )
                        } else {
                            body.child(list).when(self.file_scrollbar, |d| {
                                d.child(
                                    div().absolute().inset_0().child(
                                        Scrollbar::vertical(&page.scroll)
                                            .scrollbar_show(ScrollbarShow::Always),
                                    ),
                                )
                            })
                        }
                    })
                    .context_menu(move |m, w, cx| {
                        Workspace::device_menu(menu_owner.clone(), pane, tab_id, m, w, cx)
                    }),
            )
            .child(
                strip()
                    .h(theme::FOOTER)
                    .border_t_1()
                    .border_color(p.border)
                    .child(div().flex_1().min_w_0().truncate().child(status))
                    .when(!root, |d| {
                        d.children(
                            [
                                ("device-copy", "复制", FileCommand::Copy),
                                ("device-paste", "粘贴", FileCommand::Paste),
                            ]
                            .into_iter()
                            .map(|(id, label, cmd)| {
                                Button::new((id, pane.index()))
                                    .xsmall()
                                    .ghost()
                                    .label(tr(label))
                                    .disabled(!self.can_file_command(pane, cmd, None))
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.file_command(pane, cmd, None, w, cx)
                                    }))
                            }),
                        )
                    })
                    .when(can_save, |d| {
                        d.child(
                            Button::new(("save-device", pane.index()))
                                .xsmall()
                                .ghost()
                                .label(tr("另存到电脑..."))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.open_device_selection(pane, false, w, cx)
                                })),
                        )
                    }),
            )
    }
}
