use super::*;
use std::path::Path;
use xfm_core::tr;

pub(super) fn terminal_directory<'a>(entry: Option<&'a Entry>, current: &'a Path) -> &'a Path {
    match entry {
        Some(e) if e.kind == Kind::Directory => &e.path,
        Some(e) => e.path.parent().unwrap_or(current),
        None => current,
    }
}

pub(super) fn action(
    id: &str,
    entry: Option<&Entry>,
    count: usize,
    terminal: bool,
    local: bool,
) -> Option<Command> {
    if !local {
        return None;
    }
    let single = count == 1 && entry.is_some();
    match id {
        "mac-share" if count != 0 => Some(Command::Share),
        "mac-finder" => Some(Command::System(SystemCommand::Reveal)),
        "terminal" if terminal && count <= 1 => Some(Command::System(SystemCommand::Terminal)),
        "mac-look"
            if single
                && entry.is_some_and(|e| {
                    xfm_preview::mac_renderer(e, xfm_core::MacPreviewEngine::System, true)
                        == xfm_preview::MacRenderer::External
                }) =>
        {
            Some(Command::Look)
        }
        "mac-alias"
            if single
                && entry.is_some_and(|e| {
                    !e.symlink
                        && matches!(e.kind, Kind::Directory | Kind::File | Kind::Application)
                        && e.details.attributes.is_none_or(|a| !a.offline && !a.link)
                }) =>
        {
            Some(Command::System(SystemCommand::Alias))
        }
        "mac-services" if count > 0 => Some(Command::Services),
        "mac-shortcuts" if count > 0 => Some(Command::Shortcuts),
        _ => None,
    }
}

impl Workspace {
    pub(super) fn pinned_service(
        &mut self,
        pane: PaneId,
        id: String,
        paths: Vec<PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let platform = self.browser.platform.clone();
        let tab = self.pane(pane).tab();
        let serial = tab.id;
        let directory = tab.path().to_owned();
        let selection = tab.selection.snapshot();
        let entries = paths
            .iter()
            .map(|p| {
                let list = tab.visible()?;
                list.entry(list.row_for(p)?).cloned()
            })
            .collect::<Option<Vec<_>>>();
        let Some(entries) = entries else {
            return;
        };
        cx.spawn_in(window, async move |view, cx| {
            let api = platform.clone();
            let key = id.clone();
            let files = paths.clone();
            let valid = cx
                .background_spawn(async move {
                    api.mac_file_services().iter().any(|(id, _)| id == &key)
                        && files
                            .iter()
                            .all(|p| p.is_absolute() && std::fs::symlink_metadata(p).is_ok())
                })
                .await;
            let ready = view.update_in(cx, |ws, _, cx| {
                let tab = ws.pane(pane).tab();
                if ws.privacy.active()
                    || ws.active != pane
                    || tab.id != serial
                    || tab.path() != directory
                    || tab.selection.snapshot() != selection
                    || !entries.iter().all(|entry| {
                        same_entry(
                            entry,
                            tab.visible()
                                .and_then(|l| l.row_for(&entry.path).and_then(|i| l.entry(i))),
                        )
                    })
                {
                    return false;
                }
                if !valid {
                    ws.shell_menu_feedback(tr("服务不可用, 请检查系统服务设置"), cx);
                }
                valid
            });
            // NSPerformService 可能打开系统窗口, 仅在主线程释放 GPUI 借用后调用
            if matches!(ready, Ok(true))
                && let Err(e) = platform.mac_perform_service(&id, &paths)
            {
                let _ = view.update_in(cx, |ws, _, cx| ws.shell_menu_feedback(&e.to_string(), cx));
            }
        })
        .detach();
    }
    pub(super) fn menu_services(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = paths.to_vec();
        let platform = self.browser.platform.clone();
        cx.spawn_in(window, async move |view, cx| {
            let Ok(Some(handle)) = view.update_in(cx, |ws, w, _| {
                (!ws.privacy.active()).then(|| appkit_view(w)).flatten()
            }) else {
                return;
            };
            // 在主线程同步显示服务, AppKit 跟踪期间不借用 GPUI
            if let Err(err) = unsafe { platform.mac_services(handle, &paths) } {
                let _ =
                    view.update_in(cx, |ws, _, cx| ws.shell_menu_feedback(&err.to_string(), cx));
            }
        })
        .detach();
    }

    pub(super) fn menu_shortcuts(
        &mut self,
        pane: PaneId,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let platform = self.browser.platform.clone();
        let tab = self.pane(pane).tab();
        let tab_id = tab.id;
        let selection = tab.selection.snapshot();
        let directory = tab.path().to_owned();
        let current = move |ws: &Workspace| {
            let tab = ws.pane(pane).tab();
            ws.active == pane
                && tab.id == tab_id
                && tab.path() == directory
                && tab.selection.snapshot() == selection
                && !ws.privacy.active()
        };
        let mouse = window.mouse_position() * window.content_zoom(cx);
        let point = (f64::from(f32::from(mouse.x)), f64::from(f32::from(mouse.y)));
        self.shell_menu_open = true;
        cx.spawn_in(window, async move |view, cx| {
            let api = platform.clone();
            let list = cx
                .background_spawn(async move { api.mac_shortcuts() })
                .await;
            let prepared = view.update_in(cx, |ws, w, cx| {
                ws.shell_menu_open = false;
                if !current(ws) {
                    return None;
                }
                let rows = match list {
                    Ok(rows) if !rows.is_empty() => rows,
                    Ok(_) => {
                        ws.shell_menu_feedback(tr("暂无可用项"), cx);
                        return None;
                    }
                    Err(e) => {
                        ws.shell_menu_feedback(&e.to_string(), cx);
                        return None;
                    }
                };
                let handle = appkit_view(w)?;
                ws.shell_menu_open = true;
                Some((handle, rows))
            });
            let Ok(Some((handle, rows))) = prepared else {
                return;
            };
            let choices = rows
                .iter()
                .enumerate()
                .map(|(id, (name, _))| MacMenuItem::Command {
                    system: true,
                    id,
                    title: name.clone(),
                    enabled: true,
                })
                .collect::<Vec<_>>();
            // 菜单返回的索引只允许查找本批快捷指令 UUID, 标题不作为命令
            let result = unsafe {
                platform.mac_context_menu(handle, point, &choices, None, std::rc::Rc::new(|_| None))
            };
            let selected = view.update_in(cx, |ws, _, cx| {
                ws.shell_menu_open = false;
                if !current(ws) {
                    return None;
                }
                match result {
                    Ok(Some(i)) => rows.get(i).map(|(_, id)| id.clone()),
                    Ok(None) => None,
                    Err(e) => {
                        ws.shell_menu_feedback(&e.to_string(), cx);
                        None
                    }
                }
            });
            if let Ok(Some(id)) = selected
                && let Err(e) = cx
                    .background_spawn(async move { platform.mac_run_shortcut(&id, &paths) })
                    .await
            {
                let _ = view.update_in(cx, |ws, _, cx| ws.shell_menu_feedback(&e.to_string(), cx));
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn availability_and_parent_follow_current_selection() {
        let base = Path::new("/listing");
        let mut e = Entry {
            path: "/results/folder/item.txt".into(),
            name: "item.txt".into(),
            extension: Some("txt".into()),
            kind: Kind::File,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        };
        assert_eq!(
            terminal_directory(Some(&e), base),
            Path::new("/results/folder")
        );
        assert_eq!(terminal_directory(None, base), base);
        assert!(action("terminal", None, 0, true, true).is_some());
        assert!(action("terminal", Some(&e), 1, false, true).is_none());
        assert!(action("terminal", Some(&e), 2, true, true).is_none());
        assert!(action("mac-alias", Some(&e), 1, true, true).is_some());
        assert!(action("mac-look", Some(&e), 2, true, true).is_none());
        assert!(action("mac-services", None, 0, true, true).is_none());
        for id in [
            "mac-look",
            "terminal",
            "mac-services",
            "mac-share",
            "mac-alias",
            "mac-shortcuts",
            "mac-finder",
        ] {
            assert!(action(id, Some(&e), 1, true, false).is_none());
        }
        e.kind = Kind::Directory;
        assert_eq!(terminal_directory(Some(&e), base), e.path);
        e.symlink = true;
        assert!(action("mac-alias", Some(&e), 1, true, true).is_none());
    }

    #[test]
    fn pin_moves_only_selected_action_and_can_be_restored() {
        let mut groups = std::collections::BTreeMap::new();
        assert!(layout::secondary("terminal", &groups));
        assert!(!layout::secondary("mac-share", &groups));
        groups.insert("terminal".into(), "@mac:main".into());
        groups.insert("mac-share".into(), "@mac:more".into());
        assert!(!layout::secondary("terminal", &groups));
        assert!(layout::secondary("mac-share", &groups));
        assert!(!layout::secondary("more", &groups));
        assert!(!layout::secondary("ext:Viewer", &groups));
        assert!(layout::secondary("mac-look", &groups));
    }
}
