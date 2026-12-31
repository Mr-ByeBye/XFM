use super::*;
#[cfg(windows)]
use xfm_platform::SummonKey;

#[cfg(windows)]
pub(crate) fn summon_key(value: &str) -> Result<Option<SummonKey>, &'static str> {
    if value.is_empty() {
        return Ok(None);
    }
    let stroke = gpui::Keystroke::parse(value).map_err(|_| xfm_core::tr("无效的快捷键"))?;
    let mods = stroke.modifiers;
    if mods.platform
        || mods.function
        || !(mods.control || mods.alt)
        || stroke.key.len() != 1
        || !stroke.key.as_bytes()[0].is_ascii_alphanumeric()
    {
        return Err(xfm_core::tr(
            "请使用 Ctrl 或 Alt 加字母或数字, 可同时按 Shift",
        ));
    }
    Ok(Some(SummonKey {
        control: mods.control,
        alt: mods.alt,
        shift: mods.shift,
        key: stroke.key.as_bytes()[0].to_ascii_uppercase(),
    }))
}

// 单栏可保留原来的右栏, 此时绝不在隐藏的左栏复用或新建
fn external_pane(dual: bool, prefer_active: bool, active: PaneId) -> PaneId {
    if !dual || prefer_active {
        active
    } else {
        PaneId::Left
    }
}

fn existing(tabs: &[crate::tab::DirectoryTab], path: &Path) -> Option<usize> {
    tabs.iter().position(|tab| {
        if tab.search.active() || tab.analysis.is_some() {
            return false;
        }
        let target = tab
            .navigation
            .pending()
            .map_or_else(|| tab.path(), |request| request.path.as_path());
        target == path
    })
}

impl Workspace {
    #[cfg(windows)]
    pub(crate) fn register_summon(&self, value: &str, window: &Window) -> Result<(), &'static str> {
        let key = summon_key(value)?;
        let hwnd = crate::native_handle(window).ok_or(xfm_core::tr("找不到主窗口"))?;
        self.browser
            .platform
            .summon_key(hwnd, key)
            .map_err(|_| xfm_core::tr("快捷键已被占用或无法注册, 请换一个组合"))
    }
    #[cfg(windows)]
    pub(super) fn listen_external(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(hwnd) = crate::native_handle(window) else {
            return;
        };
        let (tx, rx) = async_channel::bounded(32);
        let blocked = self.privacy.external_blocked.clone();
        if self
            .browser
            .platform
            .receive_folders(
                hwnd,
                Box::new(move |path| {
                    !(blocked.get() && path.explicit_path()) && tx.try_send(path).is_ok()
                }),
            )
            .is_err()
        {
            self.shell_menu_feedback(xfm_core::tr("无法接收外部目录和全局快捷键"), cx);
            return;
        }
        if self.session_writer.is_some()
            && !self.desktop.view.external.summon.is_empty()
            && let Err(err) = self.register_summon(&self.desktop.view.external.summon, window)
        {
            self.shell_menu_feedback(err, cx);
        }
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(path) = rx.recv().await {
                if weak
                    .update_in(cx, |this, w, cx| {
                        w.activate_window();
                        if this.privacy.active() {
                            if !path.explicit_path() {
                                this.privacy.queue(path);
                            }
                        } else {
                            this.open_target(path, w, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    pub(super) fn open_target(
        &mut self,
        target: xfm_platform::ExternalTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            xfm_platform::ExternalTarget::Folder(path) => self.open_external(path, w, cx),
            xfm_platform::ExternalTarget::Navigate(path) => self.open_external(path, w, cx),
            xfm_platform::ExternalTarget::Tab(path) => self.new_tab_at(self.active, path, w, cx),
            xfm_platform::ExternalTarget::Home => {
                self.open_virtual_place(xfm_core::DASHBOARD, w, cx)
            }
            #[cfg(windows)]
            xfm_platform::ExternalTarget::Drives => self.open_place(false, w, cx),
            xfm_platform::ExternalTarget::Trash => self.open_place(true, w, cx),
            xfm_platform::ExternalTarget::Reveal(file) => {
                if self.operations.rename_recognizes_click() {
                    let delayed = file.clone();
                    if self.leave_rename_before(w, cx, move |ws, w, cx| {
                        ws.open_target(xfm_platform::ExternalTarget::Reveal(delayed), w, cx)
                    }) {
                        return;
                    }
                }
                let Some(parent) = file.parent() else { return };
                self.open_external(parent.to_owned(), w, cx);
                let pane = self.active;
                if self.pane(pane).tab().navigation.pending().is_none() {
                    self.request_directory(pane, Intent::Refresh, w, cx);
                }
                let tab = self.panes[pane.index()].tab_mut();
                // 只在目标标签当前的读取请求中消费定位, 导航替换时一同撤销.
                tab.selection.clear();
                if tab.navigation.pending().is_some_and(|r| r.path == parent) {
                    tab.reveal = Some(file);
                } else {
                    tab.show_error(
                        pane,
                        xfm_core::tr("未找到目标文件或文件已被筛选").into(),
                        cx,
                    );
                }
                cx.notify();
            }
            #[cfg(windows)]
            xfm_platform::ExternalTarget::Computer | xfm_platform::ExternalTarget::WinE => {
                use gpui_component::WindowExt;
                use xfm_core::OpenLocation;
                // 首次启动时 Root 尚未挂到窗口, 此时没有需要避让的弹窗
                if self.privacy.active()
                    || (w.root::<Root>().flatten().is_some() && w.has_active_dialog(cx))
                {
                    return;
                }
                let source = matches!(target, xfm_platform::ExternalTarget::WinE);
                let choice = self.desktop.view.external.entry(source);
                match choice {
                    OpenLocation::Computer => self.open_place(false, w, cx),
                    OpenLocation::Dashboard if self.desktop.dashboard.enabled => {
                        self.open_virtual_place(xfm_core::DASHBOARD, w, cx)
                    }
                    _ => {
                        if let Some(path) = choice.path(self.home(), self.desktop.dashboard.enabled)
                        {
                            let id = self.active;
                            if let Some(index) = existing(&self.pane(id).tabs, path) {
                                let group = self.pane(id).tabs[index].group.clone();
                                self.panes[id.index()].collapsed_groups.remove(&group);
                                self.switch_tab(id, index, w, cx);
                            } else {
                                self.new_tab_at(id, path.to_owned(), w, cx)
                            }
                        }
                    }
                }
            }
        }
    }
    pub(super) fn open_external(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opts = &self.desktop.view.external;
        let pane = external_pane(self.dual, opts.active_pane, self.active);
        let found = opts
            .reuse_tab
            .then(|| {
                [pane, pane.other()]
                    .into_iter()
                    .filter(|&id| id == pane || self.dual)
                    .find_map(|id| existing(&self.pane(id).tabs, &path).map(|i| (id, i)))
            })
            .flatten();
        if let Some((id, i)) = found {
            let group = self.pane(id).tabs[i].group.clone();
            self.panes[id.index()].collapsed_groups.remove(&group);
            self.switch_tab(id, i, window, cx);
        } else if opts.new_tab || self.pane(pane).tab().locked {
            self.new_tab_at(pane, path, window, cx);
        } else {
            self.activate_pane(pane, window, cx);
            self.request_directory(pane, Intent::Open(path), window, cx);
        }
        self.pane(self.active).list_focus.focus(window);
    }
}

// 在运行事件循环前注册, 等主窗口建立后再消费冷启动时收到的打开请求
#[cfg(target_os = "macos")]
pub fn register_open_urls(
    app: &gpui::Application,
    platform: Arc<dyn Platform>,
) -> impl FnOnce(&mut App) + use<> {
    let (tx, rx) = async_channel::bounded::<String>(32);
    app.on_open_urls(move |urls| {
        for url in urls {
            if tx.try_send(url).is_err() {
                eprintln!("外部打开请求过多, 已忽略其余项目");
                break;
            }
        }
    });
    move |cx| {
        cx.spawn(async move |cx| {
            while let Ok(url) = rx.recv().await {
                let service = platform.clone();
                let target = cx
                    .background_executor()
                    .spawn(async move { service.external_target(&url) })
                    .await;
                let _ = cx.update(|cx| {
                    let Some(handle) = main_window(cx) else {
                        return;
                    };
                    let _ = handle.update(cx, |root, w, cx| {
                        let Ok(view) = root.view().clone().downcast::<Workspace>() else {
                            return;
                        };
                        bring_to_front(w, cx);
                        view.update(cx, |this, cx| match target {
                            Ok(target) if this.privacy.active() => this.privacy.queue(target),
                            Ok(target) => this.open_target(target, w, cx),
                            Err(_) if !this.privacy.active() => this.shell_menu_feedback(
                                xfm_core::tr("无法打开外部路径, 请检查位置和访问权限"),
                                cx,
                            ),
                            Err(_) => {}
                        });
                    });
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn key_avoids_system_combinations_and_typing() {
        assert!(summon_key("win-e").is_err());
        assert!(summon_key("e").is_err());
        assert!(summon_key("shift-e").is_err());
        assert!(summon_key("").unwrap().is_none());
        let key = summon_key("ctrl-alt-e").unwrap().unwrap();
        assert!(key.control && key.alt && key.key == b'E');
    }
    #[test]
    fn external_request_stays_in_the_visible_single_pane() {
        for prefer in [false, true] {
            for pane in [PaneId::Left, PaneId::Right] {
                assert_eq!(external_pane(false, prefer, pane), pane);
            }
        }
        assert_eq!(external_pane(true, true, PaneId::Right), PaneId::Right);
        assert_eq!(external_pane(true, false, PaneId::Right), PaneId::Left);
    }

    #[test]
    fn reuse_honors_pending_destination() {
        let mut tabs = [crate::tab::DirectoryTab::new(0, r"C:\a".into())];
        tabs[0].navigation.begin(Intent::Open(r"C:\b".into()));
        assert_eq!(existing(&tabs, Path::new(r"C:\b")), Some(0));
        assert_eq!(existing(&tabs, Path::new(r"C:\a")), None);
    }
}
