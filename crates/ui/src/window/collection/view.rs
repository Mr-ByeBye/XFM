use super::clipboard::DragLabel;
use super::*;
use crate::list_input::{Marquee, MarqueeArea};
use gpui::{canvas, uniform_list};
use gpui_component::{WindowExt, menu::ContextMenuExt, tooltip::Tooltip};

impl Item {
    fn status(&self) -> &'static str {
        match self.state {
            State::Pending => xfm_core::tr("核对中"),
            State::Ready if self.duplicate => xfm_core::tr("同名"),
            State::Ready => xfm_core::tr("待复制"),
            State::Done => xfm_core::tr("已复制"),
            State::Missing => xfm_core::tr("无法访问"),
            State::Changed => xfm_core::tr("已被替换"),
            State::Unsupported => xfm_core::tr("不支持"),
            State::Same => xfm_core::tr("目标重叠"),
            State::Nested => xfm_core::tr("已含在目录"),
            State::Skipped => xfm_core::tr("有跳过"),
            State::Failed => xfm_core::tr("未完成"),
        }
    }
}

fn track(target: Target) -> impl IntoElement {
    canvas(|_, _, _| (), move |b, _, _, _| target.set(Some(b)))
        .absolute()
        .inset_0()
}

impl Workspace {
    pub(in crate::window) fn collection_title(&self) -> String {
        xfm_core::i18n::render("文件驿站 {}", &[format!("{}", self.collection.items.len())])
    }

    #[cfg(target_os = "macos")]
    fn station_drop(
        &mut self,
        files: &gpui::ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active()
            || w.has_active_dialog(cx)
            || self.file_drag.is_some()
            || self.desktop.view.hide_collection
        {
            return;
        }
        cx.stop_propagation();
        self.collect_paths(files.paths().to_vec(), w, cx);
    }

    pub(in crate::window) fn collection_button(&self, cx: &Context<Self>) -> Div {
        let count = self.collection.items.len();
        let button = div()
            .flex()
            .relative()
            .flex_shrink_0()
            .child(
                Button::new("collection-toggle")
                    .ghost()
                    .xsmall()
                    .compact()
                    .selected(
                        self.collection_in_sidebar()
                            || (self.tools.visible && self.tools.collection()),
                    )
                    .child(icon("collection").size(px(16.)))
                    .tooltip(xfm_core::i18n::render(
                        "文件驿站 {count} | 拖到这里加入, 点击显示或隐藏",
                        &[format!("{}", count)],
                    ))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_collection(w, cx))),
            )
            .child(track(self.collection.button.clone()));
        #[cfg(target_os = "macos")]
        let button = button.on_drop(cx.listener(Self::station_drop));
        button
    }

    fn collection_row(
        &self,
        idx: usize,
        width: f32,
        height: gpui::Pixels,
        dense: bool,
        area: Option<&MarqueeArea>,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let item = self.collection.items.get(idx)?;
        let path = item.path.clone();
        let p = self.palette;
        let name = item
            .clip
            .as_ref()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let parent = item.path.parent()?;
        let kind = item.stamp.map(|s| s.kind);
        let glyph = match kind {
            Some(ObjectKind::Directory) => icon("folder").text_color(p.folder),
            Some(ObjectKind::Link(_)) => icon("link").text_color(p.accent),
            _ => crate::icons::file::named(&path, p),
        };
        let size = item.bytes().map(file_list::format_size).unwrap_or_default();
        let color = match item.state {
            State::Ready if item.duplicate => p.folder,
            State::Done => p.image,
            State::Ready | State::Pending => p.muted,
            _ => p.error,
        };
        let stacked = width < 510. && !dense;
        let narrow = width < 300. || dense;
        let selected = self.collection.selected.contains(&path);
        let selected = area.map_or(selected, |a| a.selected(idx, selected));
        let title = if selected && self.collection.selected.len() > 1 {
            xfm_core::i18n::render(
                "复制 {} 项",
                &[format!("{}", self.collection.selected.len())],
            )
        } else {
            xfm_core::i18n::render(
                "复制 {}",
                &[format!("{}", path.file_name()?.to_string_lossy())],
            )
        };
        let tooltip = if item.clip.is_some() {
            xfm_core::i18n::render("剪贴板 | 拖出保存 {}", &[format!("{}", path.display())])
        } else {
            xfm_core::i18n::render("双击定位 | {}", &[format!("{}", path.display())])
        };
        let tooltip = if dense && !size.is_empty() {
            format!("{size} | {tooltip}")
        } else {
            tooltip
        };
        let warning = narrow && (item.state != State::Ready || item.duplicate);
        let source_label = || {
            let dir = if item.from_clipboard {
                xfm_core::tr("剪贴板").into()
            } else if width < 740.
                && let Some(name) = parent.file_name()
            {
                name.to_string_lossy().into_owned()
            } else {
                parent.display().to_string()
            };
            let dir = if item.from_clipboard && width < 410. && !size.is_empty() {
                format!("{dir} | {size}")
            } else if width < 410. && !size.is_empty() {
                format!("{size} | {dir}")
            } else {
                dir
            };
            if warning && item.from_clipboard {
                xfm_core::i18n::render("剪贴板 | {}", &[item.status().to_string()])
            } else if warning {
                format!("{} | {dir}", item.status())
            } else {
                dir
            }
        };
        let source = div()
            .id(("source", idx))
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap(theme::GAP)
            .cursor_pointer()
            .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.focus_station(w);
                    cx.stop_propagation();
                }),
            )
            .on_drag(
                StationDrag {
                    owner: cx.entity_id(),
                    path: path.clone(),
                },
                move |_, _, _, cx| cx.new(|_| DragLabel(title.clone(), p)),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                if this.collection_busy() {
                    return;
                }
                let mods = e.modifiers();
                this.collection
                    .select(idx, mods.control || mods.platform, mods.shift);
                this.focus_station(w);
                cx.notify();
                if e.click_count() == 2
                    && path.is_absolute()
                    && let Some(parent) = path.parent()
                {
                    let id = this.active;
                    this.navigate(id, parent.to_owned(), w, cx);
                    this.panes[id.index()].tab_mut().reveal = Some(path.clone());
                    this.pane(id).list_focus.focus(w);
                }
            }))
            .child(glyph.size(px(16.)))
            .child(div().truncate().child(name));
        // 只从图标或名称拖出文件, 长名称也要留出框选起点
        let source = div()
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .when(stacked || dense, |d| d.flex_1().pr(px(16.)))
            .when(!stacked && !dense, |d| d.w(px((width * 0.28).min(350.))))
            .child(source)
            .when(stacked, |d| {
                d.child(
                    div()
                        .w_full()
                        .pl(px(16.) + theme::GAP)
                        .truncate()
                        .text_color(if warning { color } else { p.muted })
                        .child(source_label()),
                )
            });
        let remove = item.path.clone();
        let row = div()
            .flex()
            .items_center()
            .w_full()
            .h(height)
            .px(theme::GAP)
            .gap(theme::GAP)
            .bg(if selected {
                p.selected
            } else if idx.is_multiple_of(2) {
                p.canvas
            } else {
                p.alternate
            })
            .hover(move |d| d.bg(if selected { p.selected } else { p.hover }))
            .child(source)
            .when(!stacked && !dense, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.muted)
                        .child(source_label()),
                )
            })
            .when(dense && warning, |d| {
                d.child(div().flex_none().text_color(color).child(item.status()))
            })
            .when(width >= 410. && !dense, |d| {
                d.child(
                    div()
                        .w(px(82.))
                        .text_right()
                        .text_color(p.muted)
                        .child(size),
                )
            })
            .when(!narrow, |d| {
                d.child(
                    div()
                        .w(px(70.))
                        .text_right()
                        .text_color(color)
                        .child(item.status()),
                )
            })
            .child(
                tool(
                    ("remove-collection", idx),
                    "close",
                    Some(xfm_core::tr("从文件驿站移除, 保留原文件")),
                )
                .xsmall()
                .disabled(self.collection_busy() || self.collection.checking)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.collection_busy() && !this.collection.checking {
                        this.collection.items.retain(|i| i.path != remove);
                        this.collection.reset_selection();
                        this.collection.summarize(!cfg!(windows));
                        this.collection.note.clear();
                        cx.notify();
                    }
                })),
            );
        let owner = cx.weak_entity();
        let target = item.path.clone();
        let menu = row.context_menu(move |menu, w, cx| {
            let Ok(Some((panes, locked, count))) = owner.update(cx, |this, cx| {
                if this.privacy.active()
                    || w.has_active_dialog(cx)
                    || this.collection_busy()
                    || !this.collection.select_context(&target)
                {
                    return None;
                }
                this.focus_station(w);
                cx.notify();
                let panes = if this.dual {
                    [PaneId::Left, PaneId::Right]
                        .into_iter()
                        .map(|id| {
                            (
                                id,
                                xfm_core::i18n::render(
                                    "复制到{}",
                                    &[id.label(this.stacked).to_string()],
                                ),
                            )
                        })
                        .collect::<Vec<_>>()
                } else {
                    vec![(this.active, xfm_core::tr("复制到当前面板").to_owned())]
                };
                Some((
                    panes,
                    this.collection.checking,
                    this.collection.selected.len(),
                ))
            }) else {
                return menu;
            };
            let mut menu = menu;
            for (id, label) in panes {
                let view = owner.clone();
                let path = target.clone();
                menu = menu.item(PopupMenuItem::new(label).disabled(locked).on_click(
                    move |_, w, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.focus_station(w);
                            this.copy_station_to(&path, id, w, cx);
                        });
                    },
                ));
            }
            let view = owner.clone();
            let label = if count > 1 {
                xfm_core::i18n::render("从驿站移除 {count} 项", &[format!("{}", count)])
            } else {
                xfm_core::tr("从驿站移除").to_owned()
            };
            menu.separator()
                .item(
                    PopupMenuItem::new(label)
                        .disabled(locked)
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if this.privacy.active()
                                    || this.collection_busy()
                                    || this.collection.checking
                                {
                                    return;
                                }
                                this.collection.remove_selected();
                                this.focus_station(w);
                                cx.notify();
                            });
                        }),
                )
        });
        Some(div().id(("station-item", idx)).child(menu))
    }

    pub(crate) fn station_sidebar(
        &self,
        width: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let expanded = self.desktop.view.station_expanded();
        let count = self.collection.items.len();
        let p = self.palette;
        let bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(theme::ADDRESS)
            .px(theme::GAP)
            .gap(theme::GAP)
            .child(
                div()
                    .id("station-heading")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(4.))
                    .text_color(p.muted)
                    .text_size(theme::BODY_TEXT)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(move |d| d.text_color(p.accent))
                    .child(
                        crate::icons::icon(if expanded { "down" } else { "chevron" }).size(px(14.)),
                    )
                    .when(width >= 170., |d| d.child(icon("collection").size(px(15.))))
                    .child(div().truncate().child(xfm_core::i18n::render(
                        "文件驿站 {count}",
                        &[format!("{}", count)],
                    )))
                    .tooltip(|w, cx| {
                        Tooltip::new(xfm_core::tr(
                            "拖入或右键加入, 从空白处框选, 拖动名称复制, 关闭窗口后清空",
                        ))
                        .build(w, cx)
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_station_fold(w, cx))),
            )
            .child(self.tool_position_menu(tools::ToolPage::Collection, true, "stacked", cx));
        let station = div()
            .id("sidebar-station")
            .relative()
            .flex()
            .flex_col()
            .map(|d| match self.desktop.view.station_height {
                Some(height) => d
                    .h(px(height as f32))
                    .when(self.desktop.view.ui_scale > 100, |d| {
                        d.max_h(gpui::relative(0.55))
                    })
                    .min_h(sidebar::MIN_STATION)
                    .flex_shrink(),
                None => d.flex_1().min_h(sidebar::MIN_STATION),
            })
            .child(bar)
            .when(expanded, |d| d.child(self.collection_view(width, cx)))
            .child(track(self.collection.panel.clone()));
        #[cfg(target_os = "macos")]
        let station = station.on_drop(cx.listener(Self::station_drop));
        station
    }

    pub(in crate::window) fn collection_view(
        &self,
        width: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = &self.collection;
        let n = c.items.len();
        let locked = self.collection_busy() || c.checking;
        let p = self.palette;
        let slim = width < 320.;
        let manage = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .child(
                tool(
                    "station-paste",
                    "paste",
                    Some(xfm_core::tr("从剪贴板粘贴文件, 文字或图片")),
                )
                .xsmall()
                .disabled(self.collection_busy())
                .on_click(cx.listener(|this, _, w, cx| this.paste_station(w, cx))),
            )
            .child(
                tool(
                    "collection-refresh",
                    "refresh",
                    Some(xfm_core::tr("重新核对来源")),
                )
                .xsmall()
                .disabled(locked || n == 0)
                .on_click(cx.listener(|this, _, w, cx| this.check_collection(None, false, w, cx))),
            )
            .when(c.done > 0, |row| {
                row.child(
                    tool("collection-completed", "check", None)
                        .tooltip(xfm_core::i18n::render(
                            "移除已完成项 | 驿站累计完成 {} / {n} 项",
                            &[format!("{}", c.done), format!("{}", n)],
                        ))
                        .xsmall()
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.collection_busy() && !this.collection.checking {
                                this.collection.items.retain(|i| i.state != State::Done);
                                this.collection.reset_selection();
                                this.collection.summarize(!cfg!(windows));
                                this.collection.note.clear();
                                cx.notify();
                            }
                        })),
                )
            })
            .when(slim, |row| row.child(div().flex_1().min_w_0()))
            .child(
                tool(
                    "collection-clear",
                    "trash",
                    Some(xfm_core::tr("清空文件驿站, 保留所有原文件")),
                )
                .xsmall()
                .disabled(locked || n == 0)
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.collection_busy() && !this.collection.checking {
                        this.collection.items.clear();
                        this.collection.summarize(!cfg!(windows));
                        this.collection.note.clear();
                        cx.notify();
                    }
                })),
            );
        let owner = cx.weak_entity();
        let dense = self.collection_in_sidebar() && self.desktop.view.compact_station;
        let height = if dense {
            theme::ROW
        } else if width < 510. {
            px(44.)
        } else {
            px(27.)
        };
        let scroll = c.scroll_handle();
        let bounds = scroll.bounds();
        let area = self
            .marquee
            .as_ref()
            .and_then(|drag| drag.station_area(&scroll));
        let rectangle = area.as_ref().map(|a| a.rectangle);
        let list = uniform_list("collection-list", n, move |range, _, cx| {
            owner
                .update(cx, |this, cx| {
                    range
                        .filter_map(|i| {
                            this.collection_row(i, width, height, dense, area.as_ref(), cx)
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .track_scroll(c.scroll.clone())
        .size_full();
        let list = list.on_drag_move(cx.listener(Self::external_station));
        let status = if c.checking {
            xfm_core::tr("正在核对来源").into()
        } else if self.operations.collecting() && !self.operations.collection_failed() {
            xfm_core::tr("已加入传输队列").into()
        } else if !c.selection_summary.is_empty() && c.note.is_empty() {
            c.selection_summary.clone()
        } else {
            c.note.clone()
        };
        let body = div()
            .id("collection-panel")
            .key_context("XfmStation")
            .when_some(c.focus.as_ref(), |d, f| d.track_focus(f))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .text_size(theme::SMALL_TEXT)
            .text_color(p.text)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, _| this.focus_station(w)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .when(n > 0, |d| d.child(list))
                    .when(n > 0, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                                let scroll = this.collection.scroll_handle();
                                let bounds = scroll.bounds();
                                if !this.collection_busy()
                                    && bounds.contains(&e.position)
                                    && e.position.x < bounds.right() - px(30.)
                                {
                                    this.focus_station(w);
                                    this.marquee = Some(Marquee::station(e, &scroll, height));
                                    cx.notify();
                                }
                            }),
                        )
                    })
                    .when_some(rectangle, |d, r| {
                        d.child(
                            div()
                                .absolute()
                                .left(r.left() - bounds.left())
                                .top(r.top() - bounds.top())
                                .w(r.size.width.max(px(1.)))
                                .h(r.size.height.max(px(1.)))
                                .border_1()
                                .border_color(p.accent)
                                .bg(p.accent.opacity(0.16)),
                        )
                    })
                    .when(n > 0 && self.file_scrollbar, |d| {
                        d.child(div().absolute().inset_0().child(
                            Scrollbar::vertical(&c.scroll).scrollbar_show(ScrollbarShow::Scrolling),
                        ))
                    })
                    .overflow_hidden()
                    .when(n == 0, |d| {
                        d.flex_col()
                            .gap(theme::GAP)
                            .text_color(p.muted)
                            .child(if slim {
                                xfm_core::tr("拖入文件或粘贴内容")
                            } else {
                                xfm_core::tr("拖入文件或粘贴文字和图片")
                            })
                            .when(slim, |d| {
                                d.child(xfm_core::tr("仅在本窗口保留"))
                                    .child(xfm_core::tr("清空不会删除原文件"))
                            })
                            .when(!slim, |d| {
                                d.child(xfm_core::tr("仅在本窗口保留, 清空不会删除原文件"))
                            })
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .when(slim, |d| d.flex_col().items_start())
                    .min_h(theme::FOOTER)
                    .px(theme::GAP)
                    .py(px(3.))
                    .bg(p.header)
                    .when(!slim || !status.is_empty(), |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_color(p.muted)
                                .when(slim, |d| d.flex_none().w_full())
                                .child(status),
                        )
                    })
                    .child(manage.when(slim, |d| d.w_full())),
            )
            .when(!self.collection_in_sidebar(), |d| {
                d.child(track(c.panel.clone()))
            });
        #[cfg(target_os = "macos")]
        let body = body.on_drop(cx.listener(Self::station_drop));
        body
    }
}
