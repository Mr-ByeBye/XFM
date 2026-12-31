use super::*;
mod manager;
mod picker;
mod quick;
mod references;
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
    Dissolve(String),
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

// 组记录可独立于打开的标签长期保存. 快捷入口只列实际成员, 同名时优先本栏
fn count_open_groups(
    panes: [(PaneId, &[DirectoryTab]); 2],
) -> std::collections::HashMap<&str, (PaneId, usize)> {
    let mut open = std::collections::HashMap::new();
    for (pane, tabs) in panes {
        for tab in tabs.iter().filter(|t| !t.group.is_empty()) {
            open.entry(tab.group.as_str()).or_insert((pane, 0)).1 += 1;
        }
    }
    open
}

impl Workspace {
    fn open_groups(&self, id: PaneId) -> std::collections::HashMap<&str, (PaneId, usize)> {
        count_open_groups([
            (id, &self.pane(id).tabs),
            (id.other(), &self.pane(id.other()).tabs),
        ])
    }

    fn has_group_in(&self, id: PaneId, name: &str) -> bool {
        self.pane(id).tabs.iter().any(|t| t.group == name)
    }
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
        let main = entity.read(cx);
        let open = main.open_groups(id);
        let mut menu = menu
            .scrollable(true)
            .item(new_group_action(id, single, &owner));
        if !main.tab_groups.is_empty() {
            menu = menu.item(manager_action(id, &owner));
        }
        if open.is_empty() {
            return menu;
        }
        if open.values().any(|(pane, _)| *pane == id) {
            menu = line::commands(menu, id, None, main, &owner);
        }
        menu = menu.separator();
        for g in &main.tab_groups {
            let Some(&(pane, count)) = open.get(g.name.as_str()) else {
                continue;
            };
            let name = g.name.clone();
            let owner = owner.clone();
            menu = menu.item(
                PopupMenuItem::new(xfm_core::i18n::render(
                    "{name} ({count} 页)",
                    &[name.clone(), count.to_string()],
                ))
                .on_click(move |_, w, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        if this.has_group_in(pane, &name) {
                            this.open_tab_group(pane, &name, w, cx);
                        }
                    });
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
            let open = main.open_groups(id);
            if !open.is_empty() {
                menu = menu.separator();
            }
            for g in &main.tab_groups {
                let Some(&(pane, _)) = open.get(g.name.as_str()) else {
                    continue;
                };
                let weak = owner.clone();
                let name = g.name.clone();
                let tint = super::groups::color(main.palette, g.color);
                let label = if pane == id {
                    name.clone()
                } else {
                    format!("{name} ({})", pane.label(main.stacked))
                };
                menu = menu.item(
                    PopupMenuItem::new(label)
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
                                if !this.pane(id).tabs.iter().any(|t| t.id == key)
                                    || !this.has_group_in(pane, &name)
                                {
                                    return;
                                }
                                if pane != id {
                                    // 目标只在另一栏打开时沿用拖放, 避免把整组恢复到本栏
                                    if let Some(group) =
                                        this.tab_groups.iter().position(|g| g.name == name)
                                    {
                                        this.move_directory_tab(
                                            id,
                                            key,
                                            Insertion {
                                                pane,
                                                group: Some(group),
                                                before: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                    return;
                                }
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
        if !name.is_empty() && !self.tab_groups.iter().any(|g| g.name == name) {
            return;
        }
        let pane = &mut self.panes[id.index()];
        let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == key) else {
            return;
        };
        let old = tab.group.clone();
        groups::transfer(tab, &mut self.tab_groups, name);
        pane.collapsed_groups.remove(name);
        pane.forget_empty_group(&old);
        pane.line.invalidate();
    }

    pub(crate) fn prompt_dissolve_group(
        &self,
        id: PaneId,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt_tab(id, Edit::Dissolve(name.to_owned()), None, w, cx);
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
        if self.desktop.view.vertical_tabs {
            pane.collapsed_groups.remove(name);
        }
        if pane.tab().group == name {
            return Some(pane.current);
        }
        if let Some(last) = pane
            .line
            .preferred(&pane.tabs, name, self.desktop.view.tab_layout())
        {
            return Some(last);
        }
        pane.collapsed_groups.remove(name);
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
                pane.line.invalidate();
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
                        state.split_pair = None;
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
                for tab in &mut group.tabs {
                    tab.group = text.to_owned();
                }
                self.rename_group_members(old, text);
            }
            Edit::Dissolve(old) if self.group_shared(id, old) => {
                self.group_peek = None;
                let pane = &mut self.panes[id.index()];
                for t in &mut pane.tabs {
                    if t.group == *old {
                        t.group.clear();
                        t.group_member = None;
                    }
                }
                pane.forget_empty_group(old);
            }
            Edit::Remove(old) | Edit::Dissolve(old) => {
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
        let protected = match &edit {
            Edit::Rename(name)
            | Edit::Remove(name)
            | Edit::Replace(name)
            | Edit::Dissolve(name) => {
                let Some(group) = self.tab_groups.iter().find(|g| g.name == *name) else {
                    return;
                };
                Some(Rc::new((group.clone(), self.group_shared(id, name))))
            }
            _ => None,
        };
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
            Edit::Dissolve(old) if protected.as_ref().is_some_and(|v| v.1) => (
                xfm_core::tr("解散本栏分组"),
                None,
                xfm_core::i18n::render(
                    "解除本栏的组 \"{old}\"? 其他栏或工作区仍在使用, 将保留已保存的组和全部标签页",
                    std::slice::from_ref(old),
                ),
            ),
            Edit::Dissolve(old) => (
                xfm_core::tr("删除标签页组"),
                None,
                xfm_core::i18n::render(
                    "删除组 \"{old}\"? 标签页保持打开, 组不会保留在未打开列表中",
                    std::slice::from_ref(old),
                ),
            ),
            Edit::Remove(old) => (
                xfm_core::tr("删除标签页组"),
                None,
                xfm_core::i18n::render(
                    "删除组 \"{old}\" 并解除所有栏和工作区中的分组? 标签页和磁盘文件不受影响",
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
            let protected = protected.clone();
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
                    let save = |this: &mut Self, main: &mut Window, cx: &mut Context<Self>| {
                        if let Some(version) = protected.as_deref() {
                            let (expected, shared) = version;
                            if this.tab_groups.iter().find(|g| g.name == expected.name)
                                != Some(expected)
                                || (matches!(edit, Edit::Dissolve(_))
                                    && this.group_shared(id, &expected.name) != *shared)
                            {
                                return Err(xfm_core::tr("标签页组已变化, 请重新选择"));
                            }
                        }
                        let keys = picker.as_ref().map(|p| p.selected.borrow());
                        this.apply_tab_edit(id, &edit, &text, keys.as_deref())?;
                        if let Some(state) = &manager {
                            state.update(cx, |s, cx| {
                                if matches!(edit, Edit::Rename(_)) {
                                    s.name = text.trim().to_owned();
                                }
                                cx.notify();
                            });
                        }
                        this.remember(main);
                        cx.notify();
                        Ok::<_, &'static str>(())
                    };
                    // 独立管理窗口不应覆盖主窗口的位置和大小
                    let result = if let Some(state) = &manager {
                        crate::tool_window::with_main(state.read(cx).parent, &weak, cx, save)
                    } else {
                        weak.update(cx, |this, cx| save(this, w, cx)).ok()
                    };
                    if let Err(e) =
                        result.unwrap_or_else(|| Err(xfm_core::tr("标签页组已变化, 请重新选择")))
                    {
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
    fn open_group_counts_follow_live_members_and_prefer_the_invoking_pane() {
        let tab = |id, group: &str| {
            let mut t = DirectoryTab::new(id, "test".into());
            t.group = group.into();
            t
        };
        let mut left = [tab(1, "A"), tab(2, "A"), tab(3, "")];
        let right = [tab(1, "A"), tab(2, "B")];
        let groups = count_open_groups([(PaneId::Left, &left), (PaneId::Right, &right)]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups["A"], (PaneId::Left, 3));
        assert_eq!(groups["B"], (PaneId::Right, 1));
        left[0].group.clear();
        left[1].group.clear();
        let groups = count_open_groups([(PaneId::Left, &left), (PaneId::Right, &right)]);
        assert_eq!(groups["A"], (PaneId::Right, 1));
        assert!(count_open_groups([(PaneId::Left, &left), (PaneId::Right, &[])]).is_empty());
    }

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
