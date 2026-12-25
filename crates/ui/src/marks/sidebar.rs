use super::tags::{DOT_SIZE, MARKER_GAP, has, hue, marker, visible_markers};
use super::*;
use crate::sidebar::layout;
use gpui::{Div, MouseButton, Pixels, Point, Render, WeakEntity};
use gpui_component::tooltip::Tooltip;
use xfm_core::{TagDisplay, tr};

#[derive(Clone)]
pub(crate) struct TagDrag(pub String);
struct Ghost(String, u8, theme::Palette, TagDisplay);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .p_1()
            .gap_1()
            .bg(self.2.canvas)
            .text_color(self.2.text)
            .child(marker(self.1, self.3, 10.))
            .child(self.0.clone())
    }
}

impl Marks {
    pub fn highlight(&self, path: &Path, folder: bool, tags: &[String]) -> Option<(bool, usize)> {
        let name = self.hover.as_deref()?;
        let inside = if folder {
            self.items
                .range::<Path, _>((std::ops::Bound::Excluded(path), std::ops::Bound::Unbounded))
                .take_while(|(p, _)| p.starts_with(path))
                .filter(|(_, m)| has(&m.tags, name))
                .count()
        } else {
            0
        };
        Some((has(tags, name), inside))
    }
}
impl Workspace {
    pub(crate) fn tag_at(&self, pos: Point<Pixels>) -> Option<String> {
        if !self.sidebar_visible
            || self.desktop.quick_tools.disable_tags
            || self.desktop.view.hidden_sidebar.contains("tags")
            || self.desktop.quick_tools.fold_tags
        {
            return None;
        }
        self.marks
            .targets
            .borrow()
            .iter()
            .find(|(b, _)| b.contains(&pos))
            .map(|(_, n)| n.clone())
    }
    pub(crate) fn tag_brush(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.marks.brush = (self.marks.brush.as_deref() != Some(name)).then(|| name.to_owned());
        self.pane(self.active).list_focus.focus(w);
        cx.notify()
    }
    pub(crate) fn paint_tag(
        &mut self,
        path: &Path,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(name) = self.marks.brush.clone() else {
            return false;
        };
        let add = !has(&self.marks.get(path).tags, &name);
        self.mark_paths(&[path.to_owned()], &[name], add, w, cx);
        true
    }
    pub(crate) fn tag_sidebar(&self, columns: usize, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let style = self.desktop.view.sidebar_layout;
        let cloud = style.tags == xfm_core::SidebarMode::Cloud;
        if self.desktop.quick_tools.disable_tags
            || self.desktop.view.hidden_sidebar.contains("tags")
        {
            return div();
        }
        let tags = self.catalog_tags();
        if tags.is_empty() {
            return div();
        }
        let collapsed = self.desktop.quick_tools.fold_tags;
        let root = div().pb(px(10.)).child(
            div()
                .flex()
                .items_center()
                .h(theme::ROW)
                .px(theme::GAP)
                .text_color(p.muted)
                .child(layout::heading(
                    div()
                        .id("tags-heading")
                        .flex()
                        .flex_1()
                        .gap_1()
                        .items_center()
                        .cursor_pointer()
                        .child(icon(if collapsed { "chevron" } else { "down" }).size(px(14.)))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(tr("文件标签")),
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.desktop.quick_tools.fold_tags = !collapsed;
                            this.marks.hover = None;
                            this.remember(w);
                            cx.notify();
                        })),
                    "tags",
                    self,
                    cx,
                ))
                .child(
                    div()
                        .id("tags-manage")
                        .p_1()
                        .cursor_default()
                        .rounded(theme::RADIUS)
                        .hover(move |d| d.bg(p.hover))
                        .child(icon("settings").size(px(15.)))
                        .tooltip(|w, cx| Tooltip::new(tr("管理文件标签")).build(w, cx))
                        .on_click(
                            cx.listener(|this, _, w, cx| this.edit_tags(Arc::default(), w, cx)),
                        ),
                ),
        );
        if collapsed {
            return root;
        }
        let mut rows = if cloud {
            div().flex().flex_wrap().px(px(6.)).gap(px(4.)).pt(px(2.))
        } else {
            layout::grid(columns)
        };
        let display = self.desktop.quick_tools.display();
        let active_tags = self.pane(self.search_target()).tab().search.active_tags();
        for (i, (name, color, uses)) in tags.into_iter().enumerate() {
            let edit = name.clone();
            let hover = name.clone();
            let click = name.clone();
            let ghost = name.clone();
            let target = name.clone();
            let dragged = name.clone();
            let bounds = self.marks.targets.clone();
            let tip = format!(
                "{name} ({uses})\n{}",
                tr("单击查找, 双击连续标记, 右键编辑, 拖动调整顺序")
            );
            let active = self.marks.brush.as_ref() == Some(&name)
                || (!active_tags.is_empty() && has(active_tags, &name));
            let tint = hue(color);
            let item = div()
                .id(("tag-nav", i))
                .relative()
                .flex()
                .items_center()
                .gap(px(5.))
                .min_w_0()
                .max_w_full()
                .h(if cloud {
                    px(23.)
                } else if style.colors {
                    px(24.)
                } else {
                    theme::ROW
                })
                .px(px(if cloud { 7. } else { 6. }))
                .when(cloud, |d| d.flex_none().bg(p.border.opacity(0.4)))
                .when(!cloud, |d| d.mx(px(3.)))
                .cursor_pointer()
                .rounded(theme::RADIUS)
                .when(style.colors, |d| d.bg(tint.opacity(0.13)))
                .when(active, |d| {
                    d.bg(if style.colors {
                        tint.opacity(0.32)
                    } else {
                        p.selected
                    })
                    .border_1()
                    .border_color(tint)
                })
                .hover(move |s| {
                    s.bg(if style.colors {
                        tint.opacity(0.24)
                    } else {
                        p.hover
                    })
                })
                .child(marker(color, display, 10.))
                .child(
                    div()
                        .min_w_0()
                        .when(!cloud, |d| d.flex_1())
                        .truncate()
                        .child(name.clone()),
                )
                .when(style.counts, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(uses.to_string()),
                    )
                })
                .child(
                    gpui::canvas(
                        move |b, w, _| {
                            let clipped = b.intersect(&w.content_mask().bounds);
                            bounds.borrow_mut().push((clipped, target));
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.marks.pending = None;
                        this.marks.hover = None;
                        this.tag_editor(Arc::default(), Some((edit.clone(), color)), w, cx);
                    }),
                )
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.marks.hover = Some(hover.clone());
                    } else if this.marks.hover.as_ref() == Some(&hover) {
                        this.marks.hover = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, w, cx| {
                    this.marks.hover = None;
                    if e.click_count() >= 2 {
                        this.marks.pending = None;
                        this.tag_brush(&click, w, cx);
                    } else {
                        let name = click.clone();
                        this.marks.pending = Some(cx.spawn_in(w, async move |weak, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(275))
                                .await;
                            let _ = weak.update_in(cx, |ws, w, cx| {
                                if !ws.privacy.active() && !w.has_active_dialog(cx) {
                                    ws.marks.brush = None;
                                    ws.search_tag(&name, w, cx);
                                }
                            });
                        }));
                    }
                }))
                .on_drag(TagDrag(name), move |_, _, _, cx| {
                    cx.new(|_| Ghost(ghost.clone(), color, p, display))
                })
                .drag_over::<TagDrag>(move |s, _, _, _| s.border_t_2().border_color(p.accent))
                .on_drop(cx.listener(move |this, tag: &TagDrag, w, cx| {
                    let mut tags: Vec<_> = this
                        .catalog_tags()
                        .into_iter()
                        .map(|(n, c, _)| (n, c))
                        .collect();
                    if let (Some(a), Some(b)) = (
                        tags.iter().position(|(n, _)| n == &tag.0),
                        tags.iter().position(|(n, _)| n == &dragged),
                    ) {
                        let item = tags.remove(a);
                        tags.insert(b, item);
                        this.desktop.quick_tools.tags = tags;
                        this.remember(w);
                        this.marks.hover = None;
                        cx.notify();
                    }
                }));
            rows = if cloud {
                rows.child(item)
            } else {
                rows.child(layout::cell(columns, item).when(style.colors, |d| d.pb(px(2.))))
            };
        }
        root.child(rows)
    }
    pub(crate) fn tag_badges(
        &self,
        path: &Path,
        tags: &Arc<[String]>,
        markers: bool,
        owner: WeakEntity<Self>,
    ) -> impl IntoElement {
        let path = path.to_owned();
        let tags = tags.clone();
        let tip = tags.join(", ");
        let display = self.desktop.quick_tools.display();
        let limit = if markers {
            visible_markers(display, tags.len())
        } else {
            2
        };
        let mut row = div()
            .id("file-tags")
            .flex()
            .items_center()
            .gap(px(MARKER_GAP))
            .min_w_0()
            .overflow_hidden()
            .cursor_pointer()
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                let _ = owner.update(cx, |ws, cx| {
                    if !ws.paint_tag(&path, w, cx) {
                        ws.edit_tags(Arc::new(vec![path.clone()]), w, cx);
                    }
                });
            });
        for name in tags.iter().take(limit) {
            let color = self.tag_color(name);
            let tint = hue(color);
            row = row.child(if markers {
                marker(color, display, DOT_SIZE)
            } else {
                div()
                    .max_w(px(86.))
                    .truncate()
                    .rounded(theme::RADIUS)
                    .px_1()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .bg(tint.opacity(0.13))
                    .text_color(self.palette.text)
                    .text_size(px(11.))
                    .child(marker(color, display, 6.))
                    .child(div().min_w_0().truncate().child(name.clone()))
            });
        }
        if tags.len() > limit {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .child(format!("+{}", tags.len() - limit)),
            );
        }
        row
    }
}
