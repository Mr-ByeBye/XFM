use super::*;
mod manager;
mod picker;
mod quick;
use crate::operations::dialog_drag::DialogDrag;
use gpui::{Focusable, WeakEntity};
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputState, SelectAll},
    menu::PopupMenu,
};
pub(super) use quick::group_menu;
use xfm_core::TabGroup;

#[derive(Clone)]
enum Edit {
    Alias(usize),
    New(Option<usize>),
    Rename(String),
    Replace(String),
    Remove(String),
}

fn action(
    label: &'static str,
    id: PaneId,
    view: &WeakEntity<Workspace>,
    edit: Edit,
) -> PopupMenuItem {
    let owner = view.clone();
    PopupMenuItem::new(label).on_click(move |_, w, cx| {
        let _ = owner.update(cx, |main, cx| {
            main.prompt_tab(id, edit.clone(), None, w, cx)
        });
    })
}

pub(super) fn path_menu(
    mut menu: PopupMenu,
    id: PaneId,
    tab: &DirectoryTab,
    view: &WeakEntity<Workspace>,
) -> PopupMenu {
    let tab_id = tab.id;
    let item = |label: &'static str, path: Option<std::path::PathBuf>| {
        let owner = view.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = owner.update(cx, |main, cx| {
                if let Some(tab) = main.panes[id.index()]
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id)
                {
                    tab.locked_path = path.clone();
                    main.remember(window);
                    cx.notify();
                }
            });
        })
    };
    if !tab.virtual_location() && tab.locked_path.as_deref() != Some(tab.path()) {
        let label = if tab.locked_path.is_some() {
            xfm_core::tr("替换为当前路径并锁定")
        } else {
            xfm_core::tr("锁定路径")
        };
        menu = menu.item(item(label, Some(tab.path().to_owned())));
    }
    if tab.locked_path.is_some() {
        menu = menu.item(item(xfm_core::tr("解锁路径"), None));
    }
    menu
}

pub(super) fn tab_menu(
    menu: PopupMenu,
    id: PaneId,
    (tab_id, current): (usize, TabColor),
    view: &WeakEntity<Workspace>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    use TabColor::*;
    let owner = view.clone();
    menu.item(action(
        xfm_core::tr("重命名标签页..."),
        id,
        view,
        Edit::Alias(tab_id),
    ))
    .submenu(
        xfm_core::tr("设置标签页颜色"),
        w,
        cx,
        move |mut menu, _, cx| {
            let Some(entity) = owner.upgrade() else {
                return menu;
            };
            let palette = entity.read(cx).palette;
            for (color, label) in [
                (Default, xfm_core::tr("默认")),
                (Red, xfm_core::tr("红色")),
                (Orange, xfm_core::tr("橙色")),
                (Green, xfm_core::tr("绿色")),
                (Teal, xfm_core::tr("青色")),
                (Blue, xfm_core::tr("蓝色")),
                (Purple, xfm_core::tr("紫色")),
                (Pink, xfm_core::tr("粉色")),
            ] {
                let weak = owner.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(
                            crate::icons::line_icon(if current == color {
                                "check"
                            } else {
                                "folder"
                            })
                            .text_color(palette.tab_color(color)),
                        )
                        .checked(current == color)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if let Some(tab) = this.panes[id.index()]
                                    .tabs
                                    .iter_mut()
                                    .find(|t| t.id == tab_id)
                                {
                                    tab.color = color;
                                    this.remember(w);
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        },
    )
}

pub(super) fn manager_action(id: PaneId, view: &WeakEntity<Workspace>) -> PopupMenuItem {
    let owner = view.clone();
    PopupMenuItem::new(xfm_core::tr("管理标签页组...")).on_click(move |_, w, cx| {
        let _ = owner.update(cx, |this, cx| manager::open(this, id, None, w, cx));
    })
}

pub(super) fn new_group_action(
    id: PaneId,
    single: Option<usize>,
    owner: &WeakEntity<Workspace>,
) -> PopupMenuItem {
    action(
        xfm_core::tr("新建标签页组..."),
        id,
        owner,
        Edit::New(single),
    )
}

pub(super) fn groups(
    menu: PopupMenu,
    id: PaneId,
    single: Option<usize>,
    view: &WeakEntity<Workspace>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let owner = view.clone();
    menu.submenu(xfm_core::tr("标签页组"), w, cx, move |menu, _, cx| {
        let Some(entity) = owner.upgrade() else {
            return menu;
        };
        let groups = entity
            .read(cx)
            .tab_groups
            .iter()
            .map(|g| (g.name.clone(), g.tabs.len()))
            .collect::<Vec<_>>();
        let mut menu = menu
            .scrollable(true)
            .item(new_group_action(id, single, &owner));
        if !groups.is_empty() {
            menu = menu.item(manager_action(id, &owner)).separator();
        }
        for (name, count) in groups {
            let open = owner.clone();
            menu = menu.item(
                PopupMenuItem::new(xfm_core::i18n::render(
                    "{name} ({count} 页)",
                    &[name.to_string(), format!("{}", count)],
                ))
                .disabled(count == 0)
                .on_click(move |_, w, cx| {
                    let _ = open.update(cx, |this, cx| this.open_tab_group(id, &name, w, cx));
                }),
            );
        }
        menu
    })
}

pub(super) fn membership(
    menu: PopupMenu,
    id: PaneId,
    key: usize,
    owner: &WeakEntity<Workspace>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let owner = owner.clone();
    menu.submenu(
        xfm_core::tr("移入标签页组"),
        w,
        cx,
        move |menu, _, cx| {
            let Some(entity) = owner.upgrade() else {
                return menu;
            };
            let main = entity.read(cx);
            let Some(tab) = main.pane(id).tabs.iter().find(|t| t.id == key) else {
                return menu;
            };
            let mut menu = menu.scrollable(true).item(action(
                xfm_core::tr("新建组..."),
                id,
                &owner,
                Edit::New(Some(key)),
            ));
            if !main.tab_groups.is_empty() {
                menu = menu.separator();
            }
            for g in &main.tab_groups {
                let weak = owner.clone();
                let name = g.name.clone();
                let tint = super::groups::color(main.palette, g.color);
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .icon(
                            crate::icons::line_icon(if name == tab.group {
                                "check"
                            } else {
                                "folder"
                            })
                            .text_color(tint),
                        )
                        .disabled(name == tab.group)
                        .on_click(move |_, w, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.restore_group_if_closed(id, &name);
                                this.assign_group(id, key, &name);
                                this.remember(w);
                                cx.notify();
                            });
                        }),
                );
            }
            if !tab.group.is_empty() {
                let weak = owner.clone();
                menu =
                    menu.separator()
                        .item(PopupMenuItem::new(xfm_core::tr("移出当前组")).on_click(
                            move |_, w, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.assign_group(id, key, "");
                                    this.remember(w);
                                    cx.notify();
                                });
                            },
                        ));
            }
            menu
        },
    )
}

fn validate_name(
    text: &str,
    groups: &[TabGroup],
    previous: Option<&str>,
) -> Result<(), &'static str> {
    if text.is_empty() || text.chars().count() > 48 || text.chars().any(char::is_control) {
        return Err(xfm_core::tr("组名称应为 1 到 48 个字符"));
    }
    let key = text.to_lowercase();
    if groups
        .iter()
        .any(|g| Some(g.name.as_str()) != previous && g.name.to_lowercase() == key)
    {
        return Err(xfm_core::tr("标签页组名称已存在"));
    }
    Ok(())
}

impl Workspace {
    pub(super) fn assign_group(&mut self, id: PaneId, key: usize, name: &str) {
        let pane = &mut self.panes[id.index()];
        let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == key) else {
            return;
        };
        let old = tab.group.clone();
        groups::transfer(tab, &mut self.tab_groups, name);
        pane.collapsed_groups.remove(name);
        pane.forget_empty_group(&old);
    }

    fn rename_group_members(&mut self, old: &str, new: &str) {
        for pane in &mut self.panes {
            if pane.collapsed_groups.remove(old) && !new.is_empty() {
                pane.collapsed_groups.insert(new.to_owned());
            }
            for tab in &mut pane.tabs {
                if tab.group == old {
                    tab.group = new.to_owned();
                    if new.is_empty() {
                        tab.group_member = None;
                    }
                }
            }
        }
    }
    pub(super) fn open_tab_group(
        &mut self,
        id: PaneId,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.restore_group_if_closed(id, name) {
            self.switch_tab(id, index, w, cx);
        }
    }
    pub(super) fn restore_group_if_closed(&mut self, id: PaneId, name: &str) -> Option<usize> {
        let group = self.tab_groups.iter().find(|g| g.name == name)?;
        if group.tabs.is_empty() {
            return None;
        }
        let home = self.home().to_path_buf();
        let pane = &mut self.panes[id.index()];
        pane.collapsed_groups.remove(name);
        if let Some(first) = pane.tabs.iter().position(|t| t.group == name) {
            return Some(if pane.tab().group == name {
                pane.current
            } else {
                first
            });
        }
        let index = pane.tabs.len() + group.current.min(group.tabs.len() - 1);
        // 仅激活的标签读取目录, 其余标签切换时按需加载
        for mut state in group.tabs.iter().cloned() {
            state.split_pair = None;
            state.group = name.to_owned();
            if !state.path.is_absolute() && !xfm_core::is_virtual_location(&state.path) {
                state.path = home.clone();
            }
            pane.tabs
                .push(DirectoryTab::restored(pane.next_id, state, &home));
            pane.next_id += 1;
        }
        Some(index)
    }

    fn apply_tab_edit(
        &mut self,
        id: PaneId,
        edit: &Edit,
        text: &str,
        selected: Option<&std::collections::BTreeSet<usize>>,
    ) -> Result<(), &'static str> {
        let text = text.trim();
        match edit {
            Edit::Alias(key) => {
                if text.chars().any(char::is_control) || text.chars().count() > 128 {
                    return Err(xfm_core::tr("标签名称最多 128 个字符, 请勿换行"));
                }
                let index = self.panes[id.index()]
                    .tabs
                    .iter()
                    .position(|t| t.id == *key)
                    .ok_or(xfm_core::tr("标签页已关闭"))?;
                // 原样确认动态标题时不要把当前目录名固化为别名
                if self.tab_title(&self.panes[id.index()].tabs[index]) != text {
                    self.panes[id.index()].tabs[index].alias = text.to_owned();
                }
            }
            Edit::New(_) => {
                validate_name(text, &self.tab_groups, None)?;
                let pane = &mut self.panes[id.index()];
                groups::create(
                    &mut pane.tabs,
                    pane.current,
                    &mut pane.collapsed_groups,
                    &mut self.tab_groups,
                    text,
                    selected.ok_or(xfm_core::tr("请至少选择一个标签页"))?,
                )?;
                self.tab_targets[id.index()].borrow_mut().active_tab = None;
            }
            Edit::Replace(old) => {
                let pane = self.pane(id);
                let keys = selected
                    .filter(|keys| !keys.is_empty())
                    .ok_or(xfm_core::tr("请至少选择一个标签页"))?;
                let current = pane
                    .tabs
                    .iter()
                    .filter(|t| keys.contains(&t.id))
                    .position(|t| t.id == pane.tabs[pane.current].id)
                    .unwrap_or(0);
                let tabs: Vec<_> = pane
                    .tabs
                    .iter()
                    .filter(|t| keys.contains(&t.id))
                    .map(|tab| {
                        let mut state = tab.snapshot();
                        if state.group != *old {
                            state.group_member = None;
                        }
                        state.group = old.clone();
                        state
                    })
                    .collect();
                if tabs.len() != keys.len() {
                    return Err(xfm_core::tr("部分标签页已关闭, 请重新选择"));
                }
                let saved = self
                    .tab_groups
                    .iter_mut()
                    .find(|g| g.name == *old)
                    .ok_or(xfm_core::tr("标签页组已不存在"))?;
                saved.tabs = tabs;
                saved.current = current;
            }
            Edit::Rename(old) => {
                validate_name(text, &self.tab_groups, Some(old))?;
                let group = self
                    .tab_groups
                    .iter_mut()
                    .find(|g| g.name == *old)
                    .ok_or(xfm_core::tr("标签页组已不存在"))?;
                group.name = text.to_owned();
                self.rename_group_members(old, text);
            }
            Edit::Remove(old) => {
                self.tab_groups.retain(|g| g.name != *old);
                self.rename_group_members(old, "");
            }
        }
        Ok(())
    }

    fn prompt_tab(
        &self,
        id: PaneId,
        edit: Edit,
        manager: Option<gpui::Entity<manager::State>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, initial, hint) = match &edit {
            Edit::Alias(key) => {
                let Some(tab) = self.pane(id).tabs.iter().find(|t| t.id == *key) else {
                    return;
                };
                (
                    xfm_core::tr("重命名标签页"),
                    Some(self.tab_title(tab)),
                    xfm_core::tr("仅更改标签名称, 留空恢复目录名称").to_string(),
                )
            }
            Edit::New(_) => (
                xfm_core::tr("新建标签页组"),
                Some(String::new()),
                String::new(),
            ),
            Edit::Rename(old) => (
                xfm_core::tr("重命名标签页组"),
                Some(old.clone()),
                xfm_core::tr("输入新的组名称").to_string(),
            ),
            Edit::Replace(old) => (
                xfm_core::tr("更新标签页组"),
                None,
                xfm_core::i18n::render(
                    "用勾选的标签页替换组 \"{old}\" 的已保存内容",
                    std::slice::from_ref(old),
                ),
            ),
            Edit::Remove(old) => (
                xfm_core::tr("删除标签页组"),
                None,
                xfm_core::i18n::render(
                    "删除组 \"{old}\"? 已打开的标签页和磁盘文件不受影响",
                    std::slice::from_ref(old),
                ),
            ),
        };
        let placeholder = if matches!(edit, Edit::New(_)) {
            xfm_core::tr("输入组名称")
        } else {
            ""
        };
        let input = initial.map(|value| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        });
        let picker = match &edit {
            Edit::New(single) => Some(picker::Picker::new(self, id, *single, None)),
            Edit::Replace(name) => Some(picker::Picker::new(self, id, None, Some(name))),
            _ => None,
        };
        let focus = input.clone();
        let weak = cx.weak_entity();
        let error = cx.new(|_| None::<&'static str>);
        let self_error_color = self.palette.error;
        let drag = DialogDrag::named("tab-edit", true, cx);
        w.open_dialog(cx, move |d, w, cx| {
            let weak = weak.clone();
            let error = error.clone();
            let edit = edit.clone();
            let manager = manager.clone();
            let input = input.clone();
            let header = div().id("tab-dialog-title").child(title);
            let picker = picker.clone();
            let (width, height) = if let Some(list) = &picker {
                (
                    px(520.).min(w.viewport_size().width - px(32.)),
                    px(236.) + list.height(w),
                )
            } else {
                (px(440.), px(if input.is_some() { 204. } else { 154. }))
            };
            drag.place(d, w, header, width, height)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(xfm_core::tr("确定"))
                        .cancel_text(xfm_core::tr("取消")),
                )
                .when(picker.is_none() || matches!(edit, Edit::Replace(_)), |d| {
                    d.child(hint.clone())
                })
                .when_some(input.as_ref(), |d, input| d.child(Input::new(input)))
                .when_some(picker.as_ref(), |d, list| d.child(list.render(w)))
                .when_some(*error.read(cx), |d, message| {
                    d.child(
                        div()
                            .text_color(self_error_color)
                            .text_size(theme::SMALL_TEXT)
                            .child(message),
                    )
                })
                .on_ok(move |_, w, cx| {
                    let text = input
                        .as_ref()
                        .map(|i| i.read(cx).value().to_string())
                        .unwrap_or_default();
                    let result = weak.update(cx, |this, cx| {
                        let keys = picker.as_ref().map(|p| p.selected.borrow());
                        this.apply_tab_edit(id, &edit, &text, keys.as_deref())?;
                        if let Some(state) = &manager {
                            state.update(cx, |s, cx| {
                                s.groups = this.tab_groups.clone();
                                s.index = s.index.min(s.groups.len().saturating_sub(1));
                                cx.notify();
                            });
                        }
                        this.remember(w);
                        cx.notify();
                        Ok::<_, &'static str>(())
                    });
                    if let Ok(Err(e)) = result {
                        error.update(cx, |a, _| *a = Some(e));
                        w.refresh();
                        return false;
                    }
                    true
                })
        });
        if let Some(focus) = focus {
            w.on_next_frame(move |w, cx| {
                focus.update(cx, |s, cx| s.focus(w, cx));
                w.on_next_frame(move |w, cx| {
                    if focus.read(cx).focus_handle(cx).is_focused(w) {
                        w.dispatch_action(Box::new(SelectAll), cx);
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_names_are_unique_except_for_own_case_changes() {
        let groups = [TabGroup {
            name: "XFM".into(),
            ..Default::default()
        }];
        assert!(validate_name("xfm", &groups, None).is_err());
        assert!(validate_name("xfm", &groups, Some("XFM")).is_ok());
        assert!(validate_name("", &groups, None).is_err());
        assert!(validate_name("项目", &groups, None).is_ok());
    }
}
