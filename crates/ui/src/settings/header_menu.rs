use super::*;
use crate::file_list::column_label;
use xfm_core::{HeaderMenu, SortKey, tr};

#[derive(Clone, Copy)]
enum Edit {
    Toggle,
    Move(bool),
}

impl Settings {
    fn edit_header_menu(&mut self, op: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.header_choice else {
            return;
        };
        let Ok(mut menu) = self
            .owner
            .read_with(cx, |ws, _| ws.desktop.header_menu.clone())
        else {
            return;
        };
        match op {
            Edit::Toggle => menu.toggle(key),
            Edit::Move(down) => menu.shift(key, down),
        }
        self.apply(Change::HeaderMenu(menu), w, cx);
    }

    pub(super) fn header_menu(&self, menu: &HeaderMenu, p: Palette, cx: &Context<Self>) -> Div {
        let shown = menu.shown();
        let hidden: Vec<_> = HeaderMenu::ALL
            .into_iter()
            .filter(|key| !shown.contains(key))
            .collect();
        let pos = shown
            .iter()
            .position(|key| Some(*key) == self.header_choice);
        let column = |caption: &'static str, keys: &[SortKey]| {
            div()
                .flex()
                .flex_col()
                .gap(theme::GAP)
                .flex_1()
                .min_w_0()
                .child(caption)
                .child(
                    div()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.canvas)
                        // 隐藏或恢复选项时保持两侧列表和中间箭头的位置稳定
                        .h(theme::ROW * HeaderMenu::ALL.len() as f32 + px(2.))
                        .when(keys.is_empty(), |d| {
                            d.child(div().p(theme::INSET).text_color(p.muted).child(
                                if shown.is_empty() {
                                    tr("未显示任何列选项")
                                } else {
                                    tr("暂无隐藏项")
                                },
                            ))
                        })
                        .children(keys.iter().copied().map(|key| {
                            let selected = Some(key) == self.header_choice;
                            div()
                                .id(("header-choice", key as usize))
                                .flex()
                                .items_center()
                                .px(theme::INSET)
                                .h(theme::ROW)
                                .cursor_pointer()
                                .when(selected, |d| d.bg(p.selected).text_color(p.accent))
                                .when(!selected, |d| d.hover(move |d| d.bg(p.hover)))
                                .child(column_label(key))
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, w, cx| {
                                        this.header_choice = Some(key);
                                        if event.click_count() == 2 {
                                            this.edit_header_menu(Edit::Toggle, w, cx);
                                        }
                                        cx.notify();
                                    },
                                ))
                        })),
                )
        };
        let actions = [
            ("forward", tr("隐藏选中项"), Edit::Toggle, pos.is_some()),
            (
                "back",
                tr("恢复选中项"),
                Edit::Toggle,
                self.header_choice.is_some() && pos.is_none(),
            ),
            (
                "up",
                tr("上移"),
                Edit::Move(false),
                pos.is_some_and(|i| i > 0),
            ),
            (
                "move-down",
                tr("下移"),
                Edit::Move(true),
                pos.is_some_and(|i| i + 1 < shown.len()),
            ),
        ];
        div()
            .flex()
            .flex_col()
            .p(theme::INSET)
            .gap(theme::GAP)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(div().flex_1().min_w_0().text_color(p.muted).child(tr(
                        "双击可隐藏或恢复表头菜单中的列选项, 不影响文件列表已显示的列",
                    )))
                    .child(
                        Button::new("reset-header-menu")
                            .small()
                            .outline()
                            .label(tr("恢复默认菜单"))
                            .disabled(shown == HeaderMenu::ALL)
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.header_choice = None;
                                this.apply(Change::HeaderMenu(HeaderMenu::default()), w, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::INSET)
                    .child(column(tr("已显示"), shown))
                    .child(
                        div().flex().flex_col().gap(theme::GAP).children(
                            actions.into_iter().enumerate().map(
                                |(i, (symbol, tip, edit, enabled))| {
                                    Button::new(("header-action", i))
                                        .small()
                                        .outline()
                                        .child(icon(symbol))
                                        .tooltip(tip)
                                        .disabled(!enabled)
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.edit_header_menu(edit, w, cx)
                                        }))
                                },
                            ),
                        ),
                    )
                    .child(column(tr("已隐藏"), &hidden)),
            )
    }
}
