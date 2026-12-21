use super::*;
use crate::context_menu::windows::layout::{builtin, order, title};
use gpui_component::Selectable;
use xfm_core::tr;

#[derive(Default)]
pub(super) struct Editor {
    extensions: bool,
    at: Option<usize>,
    scroll: gpui::ScrollHandle,
}
struct Drag(usize);
struct Preview(String, Palette);
impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.selected)
            .rounded(theme::RADIUS)
            .px(theme::INSET)
            .py(theme::GAP)
            .text_color(self.1.text)
            .child(self.0.clone())
    }
}
#[derive(Clone, Copy)]
enum Edit {
    Move(usize, usize),
    Divider,
    Remove,
    Pin,
    Hide,
    Reset,
    Group,
    Ungroup,
}

impl Settings {
    fn edit_order(&mut self, op: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.owner.upgrade() else {
            return;
        };
        let mut list = order(&ws.read(cx).menu_order);
        let current = self.catalog.editor.at.filter(|&i| i < list.len());
        let at = match op {
            Edit::Move(a, b) if a < list.len() && b < list.len() => {
                let item = list.remove(a);
                list.insert(b, item);
                b
            }
            Edit::Divider if list.len() < 128 => {
                let i = current.map_or(list.len(), |i| i + 1);
                list.insert(i, "|".into());
                i
            }
            Edit::Remove
                if let Some(i) = current
                    && (list[i] == "|" || list[i].starts_with("ext:")) =>
            {
                list.remove(i);
                i.min(list.len() - 1)
            }
            Edit::Hide
                if let Some(i) = current
                    && list[i] != "|" =>
            {
                let label = title(&list[i]);
                let hidden = ws
                    .read(cx)
                    .hidden_native_menu_items
                    .iter()
                    .find(|s| key(s) == key(&label) || key(s) == key(&format!("XFM - {label}")))
                    .cloned();
                self.transfer(hidden.is_some(), hidden.unwrap_or(label), w, cx);
                return;
            }
            Edit::Pin
                if let Some((false, label)) = &self.catalog.selected
                    && list.len() < 128 =>
            {
                let i = list
                    .iter()
                    .position(|id| id == "more")
                    .unwrap_or(list.len());
                list.insert(i, format!("ext:{label}"));
                self.catalog.editor.extensions = false;
                self.catalog.selected = None;
                i
            }
            Edit::Group | Edit::Ungroup
                if let Some(i) = current
                    && list[i].starts_with("ext:") =>
            {
                let group = if matches!(op, Edit::Group) {
                    let value = self.menu_group_input.read(cx).value();
                    let Some(name) = crate::context_menu::windows::layout::group_name(&value)
                    else {
                        return;
                    };
                    name.to_owned()
                } else {
                    String::new()
                };
                self.apply(Change::MenuGroup(list[i].clone(), group), w, cx);
                return;
            }
            Edit::Reset => {
                list.clear();
                0
            }
            _ => return,
        };
        self.catalog.editor.at = Some(at);
        self.catalog.editor.scroll.scroll_to_item(at);
        self.apply(Change::MenuOrder(list), w, cx)
    }

    pub(super) fn edit_layout(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(ws) = self.owner.upgrade() else {
            return div();
        };
        let main = ws.read(cx);
        let list = order(&main.menu_order);
        let hidden = |id: &str| {
            main.hidden_native_menu_items.iter().any(|s| {
                key(s) == key(&title(id)) || key(s) == key(&format!("XFM - {}", title(id)))
            })
        };
        let editor = &self.catalog.editor;
        let at = editor.at.filter(|&i| i < list.len());
        let ext = editor.extensions;
        let header = div()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .px(theme::INSET)
            .pt(theme::INSET)
            .children(
                [tr("主菜单布局"), tr("扩展与隐藏")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, name)| {
                        Button::new(("menu-page", i))
                            .small()
                            .outline()
                            .label(name)
                            .selected(ext == (i == 1))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.catalog.editor.extensions = i == 1;
                                cx.notify()
                            }))
                    }),
            )
            .child(div().flex_1());
        let root = div().flex().flex_col();
        if ext {
            let enabled = self.catalog.selected.as_ref().is_some_and(|(side, s)| {
                !*side
                    && !s.starts_with("XFM - ")
                    && !builtin(s)
                    && ![tr("在此处打开 CMD"), tr("在此处打开 PowerShell")].contains(&s.as_str())
                    && !list.iter().any(|id| key(&title(id)) == key(s))
            }) && list.len() < 128;
            return root
                .child(
                    header.child(
                        Button::new("pin-ext")
                            .small()
                            .outline()
                            .label(tr("固定到主菜单"))
                            .disabled(!enabled)
                            .on_click(
                                cx.listener(|this, _, w, cx| this.edit_order(Edit::Pin, w, cx)),
                            ),
                    ),
                )
                .child(self.visibility(p, cx));
        }
        let i = at.unwrap_or_default();
        let divider = list[i] == "|";
        let pinned = at.is_some() && list[i].starts_with("ext:");
        let group = main.menu_groups.get(&list[i]);
        let can_group = crate::context_menu::windows::layout::group_name(
            &self.menu_group_input.read(cx).value(),
        )
        .is_some();
        let controls = [
            (
                tr("上移"),
                Edit::Move(i, i.saturating_sub(1)),
                at.is_some() && i > 0,
            ),
            (
                tr("下移"),
                Edit::Move(i, i + 1),
                at.is_some() && i + 1 < list.len(),
            ),
            (
                if hidden(&list[i]) {
                    tr("显示")
                } else {
                    tr("隐藏")
                },
                Edit::Hide,
                at.is_some() && !divider,
            ),
            (tr("插入分隔线"), Edit::Divider, list.len() < 128),
            (
                if divider {
                    tr("移除分隔线")
                } else {
                    tr("取消固定")
                },
                Edit::Remove,
                at.is_some() && (divider || list[i].starts_with("ext:")),
            ),
        ];
        root.child(
            header.child(
                Button::new("menu-default")
                    .small()
                    .outline()
                    .label(tr("恢复默认顺序"))
                    .disabled(main.menu_order.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.edit_order(Edit::Reset, w, cx))),
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .p(theme::INSET)
                .gap(theme::GAP)
                .child(
                    div()
                        .text_color(p.muted)
                        .whitespace_normal()
                        .child(tr("拖动调整顺序, 同名分组合并到首个成员的位置")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::GAP)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.menu_group_input).small()),
                        )
                        .child(
                            Button::new("menu-group")
                                .small()
                                .outline()
                                .label(tr("加入分组"))
                                .disabled(!pinned || !can_group)
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.edit_order(Edit::Group, w, cx)
                                })),
                        )
                        .child(
                            Button::new("menu-ungroup")
                                .small()
                                .outline()
                                .label(tr("移出分组"))
                                .disabled(!pinned || group.is_none())
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.edit_order(Edit::Ungroup, w, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(theme::INSET)
                        .child(
                            div()
                                .id("menu-order")
                                .flex_1()
                                .h(px(276.))
                                .overflow_y_scroll()
                                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                                .track_scroll(&editor.scroll)
                                .bg(p.canvas)
                                .rounded(theme::RADIUS)
                                .border_1()
                                .border_color(p.border)
                                .children(list.iter().enumerate().map(|(j, id)| {
                                    let label = title(id);
                                    let ghost = label.clone();
                                    let off = hidden(id);
                                    div()
                                        .id(("menu-order-line", j))
                                        .flex()
                                        .items_center()
                                        .h(theme::ROW)
                                        .gap(px(9.))
                                        .px(px(9.))
                                        .cursor_pointer()
                                        .when(at == Some(j), |d| {
                                            d.bg(p.selected).text_color(p.accent)
                                        })
                                        .when(at != Some(j), |d| d.hover(|s| s.bg(p.hover)))
                                        .child(
                                            crate::icons::icon("list")
                                                .monochrome(true)
                                                .size(px(13.))
                                                .text_color(p.muted),
                                        )
                                        .when(id == "|", |d| {
                                            d.child(div().flex_1().h(px(1.)).bg(p.border))
                                        })
                                        .when(id != "|", |d| {
                                            d.child(
                                                div()
                                                    .flex_1()
                                                    .truncate()
                                                    .when(off, |d| d.text_color(p.muted))
                                                    .child(label),
                                            )
                                        })
                                        .when_some(main.menu_groups.get(id), |d, name| {
                                            d.child(
                                                div()
                                                    .max_w(px(144.))
                                                    .truncate()
                                                    .text_color(p.accent)
                                                    .child(name.clone()),
                                            )
                                        })
                                        .when(off || id.starts_with("ext:"), |d| {
                                            d.child(div().text_color(p.muted).child(if off {
                                                tr("已隐藏")
                                            } else {
                                                tr("已固定")
                                            }))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.catalog.editor.at = Some(j);
                                            cx.notify()
                                        }))
                                        .on_drag(Drag(j), move |_, _, _, cx| {
                                            cx.new(|_| Preview(ghost.clone(), p))
                                        })
                                        .drag_over::<Drag>(move |s, _, _, _| {
                                            s.border_t_2().border_color(p.accent)
                                        })
                                        .on_drop(cx.listener(move |this, from: &Drag, w, cx| {
                                            this.edit_order(Edit::Move(from.0, j), w, cx)
                                        }))
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(theme::GAP)
                                .w(px(112.))
                                .children(controls.into_iter().enumerate().map(
                                    |(k, (label, op, on))| {
                                        Button::new(("menu-edit", k))
                                            .small()
                                            .outline()
                                            .label(label)
                                            .disabled(!on)
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.edit_order(op, w, cx)
                                            }))
                                    },
                                )),
                        ),
                ),
        )
    }
}
