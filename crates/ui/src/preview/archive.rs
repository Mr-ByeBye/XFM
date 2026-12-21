use super::{
    Preview, format_size, icon,
    theme::{self, Palette},
};
use gpui::{ClipboardItem, Context, Div, SharedString, div, prelude::*, px, uniform_list};
use gpui_component::Sizable;
use std::ops::Range;
use xfm_preview::archive::Archive;

pub(super) trait ArchiveView {
    fn copy(&self, cx: &mut Context<Preview>);
    fn view(&self, p: Palette, compact: bool, preview: &Preview, cx: &Context<Preview>) -> Div;
}

fn column() -> Div {
    div().w(px(92.)).flex_shrink_0().text_right()
}

impl ArchiveView for Archive {
    fn copy(&self, cx: &mut Context<Preview>) {
        if !self.listing.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.listing.clone()));
        }
    }
    fn view(&self, p: Palette, compact: bool, preview: &Preview, cx: &Context<Preview>) -> Div {
        let toggle = self.can_expand();
        let label = self.summary().to_owned();
        let label = self.selected_label().unwrap_or(label);
        let status = preview.zip_editor.as_ref().filter(|z| !z.msg.is_empty());
        let detail = if let Some(status) = status {
            status.msg.clone()
        } else if preview.zip_editor.is_some() {
            format!(
                "{}\n{}",
                label,
                xfm_core::tr("修改暂存于本次预览, 保存后写入原包")
            )
        } else {
            label.clone()
        };
        let top = div()
            .h(if compact { theme::ROW } else { theme::TOOLBAR })
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(9.))
            .px(theme::INSET)
            .bg(p.chrome)
            .child(icon("archive").size(px(18.)).text_color(p.archive))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .id("archive-summary")
                    .child(status.map_or(label, |z| z.msg.clone()))
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(detail.clone()).build(w, cx)
                    }),
            )
            .when(toggle, |d| {
                d.child(
                    div()
                        .id("archive-toggle")
                        .cursor_pointer()
                        .text_color(p.accent)
                        .rounded(theme::RADIUS)
                        .px(theme::GAP)
                        .py(px(4.))
                        .hover(move |d| d.bg(p.hover))
                        .child(if self.expanded() {
                            xfm_core::tr("全部收起")
                        } else {
                            xfm_core::tr("全部展开")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.zip_locked() {
                                return;
                            }
                            if let Some(a) = &mut this.archive {
                                a.toggle_all();
                                cx.notify();
                            }
                        })),
                )
            });
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(theme::MENU)
            .px(theme::INSET)
            .bg(p.header)
            .text_color(p.muted)
            .text_size(px(12.))
            .border_b_1()
            .border_color(p.border)
            .child(div().flex_1().child(xfm_core::tr("名称")))
            .child(column().child(xfm_core::tr("原始大小")))
            .when(!compact, |d| {
                d.child(column().child(xfm_core::tr("压缩后")))
            });
        let mut view = div()
            .size_full()
            .flex()
            .flex_col()
            .child(top)
            .when(!compact, |d| d.child(header));
        let hit = std::rc::Rc::new(std::cell::Cell::new(None));
        if self.visible_len() == 0 {
            return view
                .child(
                    div().flex_1().min_h_0().child(Preview::archive_menu(
                        div()
                            .size_full()
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .text_color(p.muted)
                            .child(xfm_core::tr("空压缩包")),
                        hit,
                        cx,
                    )),
                )
                .children(preview.changes_bar(p, cx));
        }
        let row_hit = hit.clone();
        view = view.child(
            div().flex_1().min_h_0().child(Preview::archive_menu(
                div().size_full().child(
                    uniform_list(
                        "preview-archive",
                        self.visible_len(),
                        cx.processor(move |this, rows: Range<usize>, _, cx| {
                            let Some(a) = &this.archive else {
                                return Vec::new();
                            };
                            rows.filter_map(|row| {
                                let (i, n) = a.row(row)?;
                                let glyph = if n.folder {
                                    icon("folder").text_color(p.folder)
                                } else {
                                    crate::icons::file::named(
                                        std::path::Path::new(n.name.as_ref()),
                                        p,
                                    )
                                };
                                let name = SharedString::new(n.name.clone());
                                let rename = this
                                    .zip_editor
                                    .as_ref()
                                    .and_then(|z| z.rename.as_ref())
                                    .filter(|e| !n.folder && e.index == n.member)
                                    .map(|e| e.input.clone());
                                let hit = row_hit.clone();
                                let title = div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .pl(px(n.depth.min(5) as f32 * 15.))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(18.))
                                            .flex()
                                            .items_center()
                                            .when(n.has_children(), |d| {
                                                d.child(
                                                    icon(if n.open { "down" } else { "chevron" })
                                                        .size(px(13.))
                                                        .text_color(p.muted),
                                                )
                                            }),
                                    )
                                    .child(glyph)
                                    .when_some(rename.clone(), |d, field| {
                                        d.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .capture_action(cx.listener(
                                                |v, _: &gpui_component::input::Escape, w, cx| {
                                                    cx.stop_propagation();
                                                    v.zip_action(super::zip::Action::Cancel, w, cx)
                                                },
                                            ))
                                            .child(
                                                gpui_component::input::Input::new(&field).small(),
                                            ),
                                    )
                                    })
                                    .when(rename.is_none(), |d| {
                                        d.child(
                                            div()
                                                .ml(theme::GAP)
                                                .min_w_0()
                                                .truncate()
                                                .child(name.clone()),
                                        )
                                    });
                                let el = div()
                                    .id(("archive-row", i))
                                    .on_mouse_down(gpui::MouseButton::Right, move |_, _, _| {
                                        hit.set(Some(i))
                                    })
                                    .h(theme::MENU)
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .px(theme::INSET)
                                    .bg(if row % 2 == 0 { p.canvas } else { p.alternate })
                                    .hover(move |d| d.bg(p.hover))
                                    .map(|d| {
                                        d.when(a.chosen(i), |d| d.bg(p.selected))
                                            .cursor_pointer()
                                            .on_click(cx.listener(
                                                move |this, event: &gpui::ClickEvent, w, cx| {
                                                    if this.zip_locked() {
                                                        return;
                                                    }
                                                    this.focus.focus(w);
                                                    if let Some(a) = &mut this.archive {
                                                        let m = event.modifiers();
                                                        let toggle = m.control
                                                            || (cfg!(target_os = "macos")
                                                                && m.platform);
                                                        a.select(i, toggle, m.shift);
                                                        if !toggle && !m.shift {
                                                            a.toggle(i)
                                                        }
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                    })
                                    .when(!cfg!(windows), |d| {
                                        d.tooltip(move |window, cx| {
                                            gpui_component::tooltip::Tooltip::new(name.clone())
                                                .build(window, cx)
                                        })
                                    })
                                    .child(title)
                                    .child(column().child(format_size(n.size)))
                                    .when(!compact, |d| {
                                        d.child(
                                            column()
                                                .text_color(p.muted)
                                                .child(Self::packed_text(n)),
                                        )
                                    });
                                Some(Preview::draggable(el, super::export::Part::Member(i), cx))
                            })
                            .collect::<Vec<_>>()
                        }),
                    )
                    .size_full(),
                ),
                hit,
                cx,
            )),
        );
        view.children(preview.changes_bar(p, cx))
    }
}
