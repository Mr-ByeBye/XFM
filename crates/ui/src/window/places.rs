#[cfg(windows)]
use super::computer::{computer_mode, drive_grid, reveal};
use super::*;

use crate::display::Display;

impl Workspace {
    #[cfg(target_os = "macos")]
    pub(crate) fn open_place(&mut self, bin: bool, w: &mut Window, cx: &mut Context<Self>) {
        if bin {
            self.open_virtual_place(xfm_core::RECYCLE_BIN, w, cx);
        }
    }
    pub(crate) fn open_virtual_place(
        &mut self,
        location: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_place_mode(location, None, w, cx)
    }

    pub(crate) fn open_place_mode(
        &mut self,
        location: &'static str,
        exclusive: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        if location == xfm_core::DASHBOARD && !self.desktop.dashboard.enabled {
            self.new_tab_at(self.active, self.home().to_owned(), w, cx);
            return;
        }
        let active = self.active;
        for id in [active, active.other()] {
            if id != active && !self.dual {
                continue;
            }
            if let Some(index) = self.pane(id).tabs.iter().position(|t| {
                t.path() == Path::new(location)
                    && {
                        #[cfg(windows)]
                        {
                            t.device().is_none()
                        }
                        #[cfg(not(windows))]
                        {
                            true
                        }
                    }
                    && t.navigation.pending().is_none()
            }) {
                self.panes[id.index()].tabs[index].dashboard_exclusive = exclusive;
                let group = self.pane(id).tabs[index].group.clone();
                self.panes[id.index()].collapsed_groups.remove(&group);
                let same = self.pane(id).current == index;
                self.switch_tab(id, index, w, cx);
                if same {
                    self.request_directory(id, Intent::Refresh, w, cx);
                }
                self.pane(id).list_focus.focus(w);
                return;
            }
        }
        self.cancel_inline_rename(cx);
        self.activate_pane(active, w, cx);
        self.leave_locked_path(active);
        let pane = &mut self.panes[active.index()];
        let previous = pane.tab().split_pair;
        let mut tab = DirectoryTab::new(pane.next_id, location.into());
        tab.dashboard_exclusive = exclusive;
        tab.sort = pane.tab().sort;
        pane.next_id += 1;
        pane.tabs.push(tab);
        pane.current = pane.tabs.len() - 1;
        self.follow_tab_pair(active, previous, w, cx);
        self.request_directory(active, Intent::Refresh, w, cx);
        self.pane(active).list_focus.focus(w);
        self.remember(w);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn eject_item(
        owner: gpui::WeakEntity<Self>,
        path: PathBuf,
        token: String,
    ) -> gpui_component::menu::PopupMenuItem {
        gpui_component::menu::PopupMenuItem::new(xfm_core::tr(if cfg!(windows) {
            "安全弹出 USB 设备"
        } else {
            "安全弹出磁盘"
        }))
        .on_click(move |_, w, cx| {
            Self::confirm_eject(owner.clone(), path.clone(), token.clone(), w, cx)
        })
    }

    pub(crate) fn confirm_eject(
        owner: gpui::WeakEntity<Self>,
        path: PathBuf,
        token: String,
        w: &mut Window,
        cx: &mut gpui::App,
    ) {
        use gpui_component::WindowExt;
        let drag = crate::operations::dialog_drag::DialogDrag::named("usb-eject", true, cx);
        w.open_dialog(cx, move |d, win, _| {
            let token = token.clone();
            let path = path.clone();
            let owner = owner.clone();
            drag.standard(
                d,
                win,
                xfm_core::tr(if cfg!(windows) {
                    "安全弹出 USB 设备"
                } else {
                    "安全弹出磁盘"
                }),
                460.,
                222.,
            )
            .confirm()
            .child(format!(
                "{}  {}",
                path.display(),
                xfm_core::tr("将弹出此设备上的所有分区, 请先结束文件操作")
            ))
            .on_ok(move |_, _, cx| {
                let _ = owner.update(cx, |v, cx| {
                    if !v.operations.can_drag() {
                        v.shell_menu_feedback(xfm_core::tr("请等待当前文件操作结束"), cx);
                        return;
                    }
                    let api = v.browser.platform.clone();
                    let path = path.clone();
                    let token = token.clone();
                    let task = cx.background_spawn(async move { api.eject_usb(&path, &token) });
                    cx.spawn(async move |weak, cx| {
                        let result = task.await;
                        let _ = weak.update(cx, |v, cx| {
                            v.browser.volumes.mounts_changed();
                            #[cfg(windows)]
                            v.refresh_drives(cx);
                            v.refresh_space(cx);
                            if result.is_err() {
                                v.shell_menu_feedback(
                                    xfm_core::tr("设备正在使用或已变化, 未能安全弹出"),
                                    cx,
                                )
                            } else {
                                #[cfg(target_os = "macos")]
                                v.shell_menu_feedback(xfm_core::tr("磁盘已安全弹出"), cx);
                                cx.notify()
                            }
                        });
                    })
                    .detach()
                });
                true
            })
        });
    }

    pub(crate) fn enter_computer(
        &mut self,
        id: PaneId,
        request: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        let old = tab.path().to_owned();
        self.cancel_tab(id, tab.id);
        let pane = &mut self.panes[id.index()];
        let tab = pane.tab_mut();
        tab.navigation.complete(request, true);
        let changed = tab.path() != old;
        let bin = xfm_core::is_bin(tab.path());
        let network = xfm_core::is_network(tab.path());
        let station = xfm_core::is_station(tab.path());
        #[cfg(windows)]
        let dashboard = xfm_core::is_dashboard(tab.path());
        if !xfm_core::is_dashboard(tab.path()) {
            tab.dashboard_exclusive = None;
        }
        if changed {
            tab.network = Default::default();
        }
        if !bin {
            tab.bin = None;
        } else {
            tab.bin.get_or_insert_with(Default::default);
        }
        tab.leave_columns();
        #[cfg(windows)]
        if bin || changed {
            tab.selected_drive = None;
            tab.selected_portable = None;
            tab.portable = None;
        }
        tab.cancellation = None;
        tab.pending_cached = false;
        tab.selection.clear();
        tab.listing = None;
        tab.tree = Default::default();
        tab.preview = None;
        tab.watch_dirty = false;
        tab.watch_error = false;
        tab.error = None;
        tab.returned_from = None;
        #[cfg(windows)]
        let mode = if network {
            self.desktop
                .view
                .directory_view(tab.path())
                .map(Display::restored)
                .unwrap_or_default()
        } else {
            computer_mode(&self.desktop.view)
        };
        #[cfg(not(windows))]
        if changed {
            if network {
                tab.display = self
                    .desktop
                    .view
                    .directory_view(tab.path())
                    .map(Display::restored)
                    .unwrap_or_default();
            }
            tab.scroll = Default::default();
            tab.zoom_wheel = Default::default();
        }
        #[cfg(windows)]
        if changed || tab.display != mode {
            let width = tab.scroll.0.borrow().base_handle.bounds().size.width;
            tab.scroll = Default::default();
            tab.display = mode;
            tab.zoom_wheel = Default::default();
            // 从磁盘根目录返回时, 继续显示原盘符, 即使它在大图标视图的首屏之外.
            let drives = &self.browser.drives;
            if !network && let Some(index) = drives.selection(tab) {
                let layout = drives.layout(drive_grid(mode, width.into()).cols);
                reveal(&tab.scroll.0.borrow().base_handle, &layout, index);
            }
        }
        pane.sync_address(w, cx);
        pane.sync_filter(w, cx);
        self.list_bounds[id.index()].set(None);
        self.sync_watch(id, w, cx);
        if network {
            self.refresh_network(id, cx)
        } else if bin {
            self.read_bin(id, cx)
        }
        #[cfg(windows)]
        if !dashboard && !bin && !network && !station {
            self.refresh_drives(cx)
        }
        if station && !self.desktop.view.hide_collection && self.active == id {
            self.focus_station(w);
            if !self.station_pending() {
                self.check_collection(None, false, w, cx);
            }
        }
        if changed {
            self.remember(w);
        }
        cx.notify();
    }
}
