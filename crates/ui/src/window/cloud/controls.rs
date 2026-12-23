use super::*;
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputState},
    menu::PopupMenu,
};

fn action(
    owner: &gpui::WeakEntity<Workspace>,
    label: impl Into<gpui::SharedString>,
    f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> PopupMenuItem {
    let weak = owner.clone();
    PopupMenuItem::new(label).on_click(move |_, w, cx| {
        let _ = weak.update(cx, |ws, cx| {
            if !ws.privacy.active() {
                f(ws, w, cx);
            }
        });
    })
}

impl Workspace {
    pub(crate) fn cloud_menu(&self, id: PaneId, cx: &Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        Button::new(("local-clouds", id.index()))
            .small()
            .outline()
            .label(tr("管理"))
            .dropdown_menu(move |menu, _, cx| {
                let mut menu = menu
                    .item(action(&owner, tr("添加云盘..."), |ws, w, cx| {
                        ws.edit_cloud(None, w, cx)
                    }))
                    .item(action(&owner, tr("刷新云盘"), |ws, _, cx| {
                        ws.refresh_clouds(true, cx)
                    }));
                if let Some(data) = cx.try_global::<Catalog>()
                    && !data.links.hidden.is_empty()
                {
                    menu = menu.separator().item(action(
                        &owner,
                        tr("恢复已隐藏的云盘"),
                        |ws, w, cx| {
                            cx.global_mut::<Catalog>().links.hidden.clear();
                            ws.show_cloud_group(w, cx);
                        },
                    ));
                }
                menu
            })
    }

    pub(crate) fn cloud_actions(
        mut menu: PopupMenu,
        owner: &gpui::WeakEntity<Workspace>,
        row: Row,
    ) -> PopupMenu {
        let open = row.clone();
        let edit = row.clone();
        menu = menu
            .item(action(
                owner,
                tr(if row.offline {
                    "重试"
                } else {
                    if cfg!(target_os = "macos") {
                        "在 Finder 中打开"
                    } else {
                        "在资源管理器中打开"
                    }
                }),
                move |ws, w, cx| ws.open_cloud(open.clone(), !open.offline, w, cx),
            ))
            .item(action(
                owner,
                tr("编辑云盘入口..."),
                move |ws, w, cx| ws.edit_cloud(Some(edit.clone()), w, cx),
            ))
            .item(action(owner, tr("刷新云盘"), |ws, _, cx| {
                ws.refresh_clouds(true, cx)
            }))
            .separator();
        if let Some(saved) = row.bookmark {
            menu = menu.item(action(owner, tr("移除手动入口"), move |ws, w, cx| {
                cx.global_mut::<Catalog>()
                    .links
                    .saved
                    .retain(|b| b != &saved);
                ws.browser.clouds.failed.retain(|p| !same(p, &saved.path));
                ws.sync_clouds(w, cx);
                ws.show_file_message(tr("已移除手动入口, 文件和同步设置未更改").into(), cx);
            }));
        } else if let Some(id) = row.registration {
            menu = menu.item(action(owner, tr("隐藏此云盘"), move |ws, w, cx| {
                let links = &mut cx.global_mut::<Catalog>().links;
                if links.hidden.len() >= 128 {
                    ws.shell_menu_feedback(tr("请先恢复已隐藏的云盘"), cx);
                    return;
                }
                if !links.hidden.contains(&id) {
                    links.hidden.push(id.clone());
                }
                ws.sync_clouds(w, cx);
                ws.show_file_message(tr("可在网络位置的本机云盘菜单中恢复").into(), cx);
            }));
        }
        menu
    }

    fn show_cloud_group(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.desktop.view.hidden_sidebar.remove("cloud");
        self.desktop.view.collapsed_sidebar.remove("cloud");
        self.sidebar_visible = true;
        self.sync_clouds(w, cx);
        self.remember(w);
        cx.notify();
    }

    pub(crate) fn edit_cloud(&self, row: Option<Row>, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) || self.browser.clouds.busy {
            return;
        }
        let view = cx.weak_entity();
        let title = crate::operations::dialog_drag::DialogDrag::named("local-cloud", true, cx);
        let heading = tr(if row.is_some() {
            "编辑云盘入口"
        } else {
            "添加云盘"
        });
        let current = self.pane(self.active).tab().path();
        let folder = row.as_ref().map(|r| r.path.as_path()).unwrap_or(current);
        let initial = if folder.is_absolute() && !xfm_core::is_virtual_location(folder) {
            folder.to_str().unwrap_or_default()
        } else {
            ""
        };
        let address = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("选择已同步的文件夹或挂载盘"))
                .default_value(initial.to_owned())
        });
        let alias = row
            .as_ref()
            .and_then(|r| r.bookmark.as_ref())
            .map(|b| b.alias.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("显示名称 (可选)"))
                .default_value(alias)
        });
        let focus = address.clone();
        let p = self.palette;
        let invalid = std::rc::Rc::new(std::cell::Cell::new(false));
        w.open_dialog(cx, move |d, w, _| {
            let owner = view.clone();
            let path = address.clone();
            let label = name.clone();
            let old = row.clone();
            let pick = address.downgrade();
            let invalid = invalid.clone();
            let browse = Button::new("choose-cloud")
                .small()
                .outline()
                .label(tr("浏览..."))
                .on_click(move |_, w, cx| {
                    let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some(tr("选择云盘目录").into()),
                    });
                    let input = pick.clone();
                    w.spawn(cx, async move |cx| {
                        if let Ok(Ok(Some(paths))) = prompt.await
                            && let Some(s) = paths.first().and_then(|v|v.to_str())
                        {
                            let value = s.to_owned();
                            let _ = input.update_in(cx, |field, w, cx| field.set_value(value, w, cx));
                        }
                    }).detach();
                });
            let hint = if invalid.get() {
                tr("请选择本机绝对路径, 显示名称最多 64 个字符")
            } else {
                tr("使用已安装的同步客户端, 无需再次登录\n删除或覆盖文件可能同步到其他设备, 移除入口不影响文件")
            };
            let fields = div().flex().flex_col().gap_2()
                .child(div().flex().items_center().gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&address)))
                    .child(browse))
                .child(Input::new(&name))
                .child(div().text_size(theme::SMALL_TEXT)
                    .text_color(if invalid.get() { p.error } else { p.muted })
                    .whitespace_normal().child(hint));
            title.standard(d, w, heading, 520., 305.)
                .confirm()
                .button_props(DialogButtonProps::default()
                    .ok_text(tr("保存")).cancel_text(tr("取消")))
                .child(fields)
                .on_ok(move |_, w, cx| {
                    let raw = path.read(cx).value();
                    let raw = raw.trim().trim_matches('"');
                    #[cfg(windows)]
                    let path = PathBuf::from(raw.replace('/', "\\"));
                    #[cfg(not(windows))]
                    let path = PathBuf::from(raw);
                    let alias = label.read(cx).value().trim().to_string();
                    if !valid_fields(&path, &alias) {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    }
                    let _ = owner.update(cx, |ws, cx| ws.save_cloud(old.clone(), path, alias, w, cx));
                    true
                })
        });
        w.on_next_frame(move |w, cx| focus.update(cx, |s, cx| s.focus(w, cx)));
    }

    fn save_cloud(
        &mut self,
        old: Option<Row>,
        path: PathBuf,
        alias: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || self.browser.clouds.busy {
            return;
        }
        self.browser.clouds.busy = true;
        let api = self.browser.platform.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let (path, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = api.cloud_identity(&path);
                    (path, result)
                })
                .await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                ws.browser.clouds.busy = false;
                if ws.privacy.active() {
                    return;
                }
                let Ok(identity) = result else {
                    return ws.shell_menu_feedback(
                        tr("无法确认目录身份, 请选择可访问的本机文件夹或挂载盘"),
                        cx,
                    );
                };
                let data = cx.global_mut::<Catalog>();
                let registration = data
                    .roots
                    .iter()
                    .find(|r| same(&path, &r.path))
                    .map(|r| r.registration.clone());
                // 编辑别名不能在原路径上悄悄换绑另一个目录或账号.
                if let Some(prior) = &old
                    && same(&prior.path, &path)
                    && (prior
                        .bookmark
                        .as_ref()
                        .is_some_and(|b| b.identity != identity)
                        || prior.registration.is_some() && prior.registration != registration)
                {
                    return ws.show_file_error(tr("入口已更改, 请重试").into(), cx);
                }
                let saved_path = path.clone();
                let item = CloudBookmark {
                    alias,
                    path,
                    identity,
                    registration,
                };
                match data
                    .links
                    .save(old.as_ref().and_then(|r| r.bookmark.as_ref()), item)
                {
                    Ok(()) => {
                        ws.browser.clouds.failed.retain(|p| {
                            !same(p, &saved_path) && !old.as_ref().is_some_and(|r| same(p, &r.path))
                        });
                        ws.show_cloud_group(w, cx);
                        ws.show_file_message(tr("已保存到侧栏云盘").into(), cx);
                    }
                    Err(msg) => ws.shell_menu_feedback(tr(msg), cx),
                }
            });
        })
        .detach();
    }
}

impl Links {
    pub(super) fn save(
        &mut self,
        old: Option<&CloudBookmark>,
        item: CloudBookmark,
    ) -> Result<(), &'static str> {
        if self
            .saved
            .iter()
            .any(|b| Some(b) != old && (same(&b.path, &item.path) || b.identity == item.identity))
        {
            return Err("已添加此目录, 可右键编辑入口");
        }
        if let Some(old) = old {
            let Some(index) = self.saved.iter().position(|b| b == old) else {
                return Err("入口已更改, 请重试");
            };
            self.saved[index] = item;
        } else if self.saved.len() >= 64 {
            return Err("最多添加 64 个云盘目录");
        } else {
            self.saved.push(item);
        }
        Ok(())
    }
}

fn valid_fields(path: &Path, alias: &str) -> bool {
    use std::path::Component;
    path.is_absolute()
        && (!cfg!(windows)
            || matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))))
        && !path.components().any(|p| p == Component::ParentDir)
        && alias.chars().count() <= 64
        && !alias.chars().any(char::is_control)
}
