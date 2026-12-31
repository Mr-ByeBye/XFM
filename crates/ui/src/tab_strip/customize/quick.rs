use super::*;
use crate::marks::COLORS;
use gpui::{App, DismissEvent, Entity};
use gpui_component::{
    button::{Button, ButtonVariants},
    input::{Enter, Escape},
};
use std::cell::Cell;

// 菜单打开时固定目标组名, 避免改到当前浏览的组或顺序变化后的其他组
struct Editor {
    id: PaneId,
    name: String,
    owner: WeakEntity<Workspace>,
    popup: WeakEntity<PopupMenu>,
    input: Entity<InputState>,
    tint: Cell<TabColor>,
    error: Cell<Option<&'static str>>,
}

impl Editor {
    fn dismiss(&self, w: &mut Window, cx: &mut App) {
        let _ = self.popup.update(cx, |_, cx| cx.emit(DismissEvent));
        if let Some(owner) = self.owner.upgrade() {
            owner.read(cx).pane(self.id).list_focus.focus(w);
        }
    }
    fn save(&self, w: &mut Window, cx: &mut App) {
        let value = self.input.read(cx).value();
        let result = self.owner.update(cx, |main, cx| {
            main.apply_tab_edit(self.id, &Edit::Rename(self.name.clone()), &value, None)?;
            main.remember(w);
            cx.notify();
            Ok::<_, &'static str>(())
        });
        if let Ok(Err(message)) = result {
            self.error.set(Some(message));
            self.input.update(cx, |s, cx| s.focus(w, cx));
            let _ = self.popup.update(cx, |_, cx| cx.notify());
        } else {
            self.dismiss(w, cx);
        }
    }

    fn render(self: &Rc<Self>, p: theme::Palette) -> gpui::Stateful<gpui::Div> {
        let mut colors = div().flex().items_center().justify_between().w_full();
        for (i, (color, label)) in COLORS.into_iter().enumerate() {
            let label = xfm_core::tr(label);
            let editor = self.clone();
            let current = self.tint.get();
            let checked = current == color || (current == TabColor::Default && i == 0);
            let tint = p.tab_color(color);
            colors = colors.child(
                div()
                    .id(("group-color", i))
                    .size(px(26.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if checked {
                        tint
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(move |b| b.border_color(tint))
                    .child(
                        div()
                            .size(px(18.))
                            .rounded_full()
                            .bg(tint)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(checked, |b| {
                                b.child(icon("check").size(px(13.)).text_color(p.canvas))
                            }),
                    )
                    .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(label).build(w, cx))
                    .on_click(move |_, w, cx| {
                        cx.stop_propagation();
                        let _ = editor.owner.update(cx, |main, cx| {
                            if let Some(group) =
                                main.tab_groups.iter_mut().find(|g| g.name == editor.name)
                            {
                                group.color = color;
                                editor.tint.set(color);
                                main.remember(w);
                                cx.notify();
                            }
                        });
                        editor.input.update(cx, |s, cx| s.focus(w, cx));
                        let _ = editor.popup.update(cx, |_, cx| cx.notify());
                    }),
            );
        }
        let enter = self.clone();
        let cancel = self.clone();
        let submit = self.clone();
        div()
            .id("edit-tab-group")
            .w(px(226.))
            .py(px(7.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(colors)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .capture_action(move |_: &Enter, w, cx| {
                                cx.stop_propagation();
                                enter.save(w, cx);
                            })
                            .capture_action(move |_: &Escape, w, cx| {
                                cx.stop_propagation();
                                cancel.dismiss(w, cx);
                            })
                            .child(Input::new(&self.input).small().w_full()),
                    )
                    .child(
                        Button::new("rename-group")
                            .small()
                            .primary()
                            .label(xfm_core::tr("重命名"))
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                submit.save(w, cx);
                            }),
                    ),
            )
            .when_some(self.error.get(), |b, msg| {
                b.child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.error)
                        .child(msg),
                )
            })
    }
}

pub(in crate::tab_strip) fn group_menu(
    menu: PopupMenu,
    id: PaneId,
    index: usize,
    view: &WeakEntity<Workspace>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(owner) = view.upgrade() else {
        return menu;
    };
    let main = owner.read(cx);
    let Some(group) = main.tab_groups.get(index) else {
        return menu;
    };
    let name = group.name.clone();
    let tint = group.color;
    let p = main.palette;
    let levels = main.desktop.view.level_tabs;
    let line = main.desktop.view.tab_layout() == xfm_core::TabLayout::Line;
    let folded = if line {
        main.pane(id).line.folded(&name)
    } else {
        main.pane(id).collapsed_groups.contains(&name)
    };
    let menu = if !levels {
        line::commands(menu, id, Some(&name), main, view)
    } else {
        menu
    };
    let global_delete =
        main.group_shared(id, &name) || !main.pane(id).tabs.iter().any(|t| t.group == name);
    let menu = crate::window::batch::actions(menu, id, Some(&name), main, view);
    let input = cx.new(|cx| InputState::new(w, cx).default_value(name.clone()));
    let editor = Rc::new(Editor {
        id,
        name: name.clone(),
        owner: view.clone(),
        popup: cx.weak_entity(),
        input,
        tint: Cell::new(tint),
        error: Cell::new(None),
    });
    let first_render = Cell::new(true);
    let toggle = view.clone();
    let manage = view.clone();
    let toggle_name = name.clone();
    let selected = name.clone();
    menu.min_w(px(254.))
        .item(PopupMenuItem::element(move |w, _| {
            // 先让右键菜单挂载焦点树, 再把焦点交给组名输入框
            if first_render.replace(false) {
                let input = editor.input.downgrade();
                w.on_next_frame(move |w, cx| {
                    let _ = input.update(cx, |s, cx| s.focus(w, cx));
                    w.on_next_frame(move |w, cx| {
                        if input
                            .upgrade()
                            .is_some_and(|s| s.read(cx).focus_handle(cx).is_focused(w))
                        {
                            w.dispatch_action(Box::new(SelectAll), cx);
                        }
                    });
                });
            }
            editor.render(p)
        }))
        .separator()
        .item(
            PopupMenuItem::new(if levels {
                xfm_core::tr("切换到此组")
            } else if folded {
                xfm_core::tr("展开组")
            } else {
                xfm_core::tr("折叠组")
            })
            .on_click(move |_, w, cx| {
                let _ = toggle.update(cx, |main, cx| {
                    super::super::groups::toggle(main, id, &toggle_name, w, cx)
                });
            }),
        )
        .item(
            PopupMenuItem::new(xfm_core::tr("管理标签页组...")).on_click(move |_, w, cx| {
                let _ = manage.update(cx, |main, cx| {
                    manager::open(main, id, Some(&selected), w, cx)
                });
            }),
        )
        .when(global_delete, |m| {
            m.separator().item(action(
                xfm_core::tr("删除组..."),
                id,
                view,
                Edit::Remove(name),
            ))
        })
}
