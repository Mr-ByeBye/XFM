use super::*;
use xfm_core::{CloudSection, NetworkLayout};

#[derive(Clone, Copy)]
pub(in crate::window::network) struct Layout {
    display: Display,
    width: f32,
    pub(super) stacked: bool,
    pub(in crate::window::network) detailed: bool,
}

impl Layout {
    pub(in crate::window::network) fn new(display: Display, width: f32) -> Self {
        let width = (width - 2. * inset(width) - 2.).max(1.);
        let stacked = display.stacked();
        let detailed = display.details() || display.preset() == Display::Tiles;
        let minimum = match display.preset() {
            Display::Small => 206.,
            Display::Tiles => 295.,
            _ if stacked => (display.icon_size() + 79.).max(123.),
            _ => width,
        };
        let cols = (width / minimum).floor().max(1.);
        Self {
            display,
            width: (width / cols).floor(),
            stacked,
            detailed,
        }
    }
    pub(super) fn size(self) -> f32 {
        if self.display.preset() == Display::Details {
            self.display.icon_size().max(21.)
        } else {
            self.display.icon_size()
        }
    }
    pub(in crate::window::network) fn line(self, p: Palette) -> Div {
        let size = self.size();
        let h = if self.stacked {
            size + 53.
        } else if self.detailed {
            (size + 16.).max(46.)
        } else {
            (size + 10.).max(29.)
        };
        div()
            .relative()
            .group("storage-entry")
            .flex()
            .flex_none()
            .items_center()
            .w(px(self.width))
            .h(px(h))
            .gap_1()
            .px_1()
            .rounded(px(4.))
            .hover(move |d| d.bg(p.hover))
    }

    pub(in crate::window::network) fn actions(self) -> Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .when(self.stacked, |d| {
                d.absolute().top_0().right_0().block_mouse_except_scroll()
            })
    }

    pub(in crate::window::network) fn controls(self) -> Div {
        self.actions().when(
            self.stacked || matches!(self.display.preset(), Display::Small | Display::Tiles),
            |d| {
                // 叠放时操作区会挡住下方图标的鼠标命中, 直接悬停在操作区也要保持可见.
                d.opacity(0.)
                    .group_hover("storage-entry", |d| d.opacity(1.))
                    .hover(|d| d.opacity(1.))
            },
        )
    }

    pub(in crate::window::network) fn tile(
        self,
        key: impl Into<ElementId>,
        p: Palette,
        mark: (&'static str, gpui::Hsla),
        name: String,
        detail: String,
    ) -> Stateful<Div> {
        let size = self.size();
        let glyph = icon(mark.0)
            .monochrome(mark.0 != "disk")
            .size(px(size))
            .text_color(mark.1);
        self.tile_with_icon(key, p, mark.1, glyph, name, detail)
    }
    pub(super) fn tile_with_icon(
        self,
        key: impl Into<ElementId>,
        p: Palette,
        tint: gpui::Hsla,
        glyph: impl IntoElement,
        name: String,
        detail: String,
    ) -> Stateful<Div> {
        let size = self.size();
        let label = div().min_w_0().max_w_full().truncate().child(name);
        let base = div()
            .id(key)
            .h_full()
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .cursor_pointer();
        if self.stacked {
            return base
                .flex_col()
                .justify_center()
                .gap_1()
                .child(glyph)
                .child(label);
        }
        let glyph = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size + if self.detailed { 10. } else { 2. }))
            .when(self.detailed, |d| d.rounded(px(5.)).bg(tint.opacity(0.10)))
            .child(glyph);
        base.gap_2().child(glyph).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(label)
                .when(self.detailed && !detail.is_empty(), |d| {
                    d.child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(detail),
                    )
                }),
        )
    }
}

pub(super) fn inset(width: f32) -> f32 {
    if width < 400. { 9. } else { 16. }
}

pub(super) fn show_clouds(layout: NetworkLayout, count: usize) -> bool {
    match layout.clouds {
        CloudSection::Auto => count > 0,
        CloudSection::Hide => false,
        CloudSection::Show => true,
    }
}

#[derive(Clone, Copy)]
enum OptionItem {
    Order(bool),
    Visibility(CloudSection),
}
impl OptionItem {
    fn apply(self, layout: &mut NetworkLayout) {
        match self {
            Self::Order(first) => layout.storage_first = first,
            Self::Visibility(mode) => {
                layout.clouds = mode;
                if mode == CloudSection::Show {
                    layout.clouds_collapsed = false;
                }
            }
        }
    }
}
impl Workspace {
    pub(super) fn storage_layout_menu(
        &self,
        id: PaneId,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = self.desktop.network_layout;
        let owner = cx.weak_entity();
        crate::window::tool(("network-layout", id.index()), "settings", Some(tr("布局")))
            .dropdown_menu(move |mut menu, _, _| {
                for (label, choice, checked) in [
                    (
                        "网络存储优先",
                        OptionItem::Order(true),
                        layout.storage_first,
                    ),
                    (
                        "本机云盘优先",
                        OptionItem::Order(false),
                        !layout.storage_first,
                    ),
                    (
                        "有云盘时显示",
                        OptionItem::Visibility(CloudSection::Auto),
                        layout.clouds == CloudSection::Auto,
                    ),
                    (
                        "始终显示本机云盘",
                        OptionItem::Visibility(CloudSection::Show),
                        layout.clouds == CloudSection::Show,
                    ),
                    (
                        "隐藏本机云盘",
                        OptionItem::Visibility(CloudSection::Hide),
                        layout.clouds == CloudSection::Hide,
                    ),
                ] {
                    if matches!(choice, OptionItem::Visibility(CloudSection::Auto)) {
                        menu = menu.separator();
                    }
                    let owner = owner.clone();
                    menu = menu.item(PopupMenuItem::new(tr(label)).checked(checked).on_click(
                        move |_, w, cx| {
                            let _ = owner.update(cx, |ws, cx| {
                                if ws.privacy.active() {
                                    return;
                                }
                                ws.activate_pane(id, w, cx);
                                ws.pane(id).list_focus.focus(w);
                                choice.apply(&mut ws.desktop.network_layout);
                                ws.remember(w);
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
    }

    pub(super) fn storage_heading(
        &self,
        id: PaneId,
        clouds: bool,
        count: usize,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        let layout = self.desktop.network_layout;
        let collapsed = if clouds {
            layout.clouds_collapsed
        } else {
            layout.storage_collapsed
        };
        let title = if clouds {
            "本机云盘"
        } else {
            "网络存储"
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .mt_2()
            .mb_1()
            .child(
                div()
                    .id(("storage-heading", id.index() * 2 + usize::from(clouds)))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .h(theme::ADDRESS)
                    .cursor_pointer()
                    .hover(move |d| d.text_color(p.accent))
                    .child(icon(if collapsed { "chevron" } else { "down" }).size(px(13.)))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tr(title)),
                    )
                    .child(
                        div()
                            .ml_1()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .child(count.to_string()),
                    )
                    .child(div().ml_1().flex_1().h(px(1.)).bg(p.line))
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        ws.pane(id).list_focus.focus(w);
                        let l = &mut ws.desktop.network_layout;
                        let flag = if clouds {
                            &mut l.clouds_collapsed
                        } else {
                            &mut l.storage_collapsed
                        };
                        *flag = !*flag;
                        ws.remember(w);
                        cx.notify();
                    })),
            )
            .when(clouds, |d| d.child(self.cloud_menu(id, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visibility_is_independent_of_order_and_collapse() {
        let mut layout = NetworkLayout::default();
        assert!(!show_clouds(layout, 0));
        assert!(show_clouds(layout, 1));
        layout.clouds_collapsed = true;
        OptionItem::Visibility(CloudSection::Show).apply(&mut layout);
        assert!(show_clouds(layout, 0) && !layout.clouds_collapsed);
        OptionItem::Visibility(CloudSection::Hide).apply(&mut layout);
        OptionItem::Order(true).apply(&mut layout);
        assert!(layout.storage_first && !show_clouds(layout, 5));
    }
    #[test]
    fn presets_use_the_available_width_in_either_pane() {
        for mode in Display::MODES {
            for width in [285., 360., 486., 1100.] {
                let layout = Layout::new(mode, width);
                assert!(layout.width <= width - 2. * inset(width) && layout.width > 90.);
                assert_eq!(layout.stacked, mode.stacked());
                if width > 1000. && !mode.details() && mode != Display::List {
                    assert!(layout.width < 400.);
                }
            }
        }
    }
}
