use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::Sender;
use futures_lite::future::race;
use gpui::{App, Bounds, Context, Window, WindowBounds, point, px, size};
use xfm_core::{PaneState, Session, WindowState};
use xfm_filesystem::{SessionLoad, SessionStore};

use crate::window::Workspace;

#[derive(Default)]
pub struct WindowSession {
    pub initial_read: Option<xfm_filesystem::StartupRead<crate::tab::Listing>>,
    #[cfg(windows)]
    pub computer: bool,
    pub navigation: Option<xfm_platform::ExternalTarget>,
    pub transfer: Option<Box<xfm_core::TabTransfer>>,
    #[cfg(windows)]
    pub profile: xfm_filesystem::profile::Profile,
    pub secondary: Option<xfm_filesystem::WindowSlot>,
    pub access: Option<xfm_filesystem::app_lock::AppLock>,
    pub load: SessionLoad,
    pub store: Option<SessionStore>,
}

impl WindowSession {
    pub fn prepare_read(
        &mut self,
        platform: Arc<dyn xfm_platform::Platform>,
        home: &std::path::Path,
        initial: Option<&std::path::Path>,
    ) {
        #[cfg(windows)]
        if self.computer {
            return;
        }
        if self.access.as_ref().is_none_or(|a| a.enabled()) {
            return;
        }
        let state = &self.load.session;
        let pane = &state.panes[usize::from(state.active == 1)];
        let current = pane.tabs.get(pane.current);
        let path = if state.panes.iter().all(|p| p.tabs.is_empty()) {
            initial
        } else {
            current.map(|tab| tab.path.as_path())
        }
        .unwrap_or_else(|| state.home_directory.as_deref().unwrap_or(home));
        if initial.is_none_or(|target| target.as_os_str() == path.as_os_str()) {
            let mut sort = current.map(|tab| tab.sort).unwrap_or_default();
            if let Some(view) = state.desktop.view.directory_view(path) {
                sort.key = view.key;
                sort.descending = view.descending;
            }
            self.initial_read = xfm_filesystem::StartupRead::begin(platform, path, move |dir| {
                crate::tab::Listing::new(dir, sort)
            });
        }
    }
}

type ScreenBounds = Bounds<gpui::Pixels>;

fn fit_window(mut window: ScreenBounds, screen: ScreenBounds, recenter: bool) -> ScreenBounds {
    if !recenter
        && window.size.width <= screen.size.width
        && window.size.height <= screen.size.height
    {
        return window;
    }
    // 屏幕或 DPI 变更时限制恢复大小. 留出任务栏空间, 小屏仍遵循主窗口的最小尺寸
    window.size.width = window
        .size
        .width
        .min((screen.size.width - px(32.)).max(px(900.)));
    window.size.height = window
        .size
        .height
        .min((screen.size.height - px(72.)).max(px(560.)));
    Bounds::centered_at(screen.center(), window.size)
}

pub fn window_bounds(saved: Option<WindowState>, cx: &App) -> WindowBounds {
    let primary = cx.primary_display().map(|d| d.bounds());
    let default = || {
        let b = Bounds::centered(None, size(px(1240.), px(760.)), cx);
        WindowBounds::Windowed(primary.map_or(b, |screen| fit_window(b, screen, true)))
    };
    let Some(saved) = saved.filter(|value| {
        [value.x, value.y, value.width, value.height]
            .into_iter()
            .all(f32::is_finite)
            && value.width >= 900.
            && value.height >= 560.
    }) else {
        return default();
    };
    let restored = Bounds::new(
        point(px(saved.x), px(saved.y)),
        size(px(saved.width), px(saved.height)),
    );
    // 至少保留一段可拖动的标题栏,外接显示器断开后回到主屏幕.
    let title = Bounds::new(restored.origin, size(px(180.), px(26.)));
    let original = cx
        .displays()
        .iter()
        .map(|d| d.bounds())
        .find(|b| b.contains(&title.center()));
    let Some(screen) = original.or(primary) else {
        return default();
    };
    let restored = fit_window(restored, screen, original.is_none());
    if saved.maximized {
        WindowBounds::Maximized(restored)
    } else {
        WindowBounds::Windowed(restored)
    }
}

pub(crate) fn child_bounds(
    owner: &Workspace,
    key: &str,
    default: gpui::Size<gpui::Pixels>,
    cx: &App,
) -> WindowBounds {
    if let Some(s) = owner.popup_windows.get(key) {
        let size = size(px(s.width), px(s.height));
        let b = Bounds::new(point(px(s.x), px(s.y)), size);
        if size.width >= px(400.)
            && size.height >= px(240.)
            && cx.displays().iter().any(|d| {
                let screen = d.bounds();
                screen.contains(&b.origin) && screen.contains(&b.bottom_right())
            })
        {
            return WindowBounds::Windowed(b);
        }
    }
    WindowBounds::centered(default, cx)
}

pub(crate) fn track_child<T: 'static>(
    key: &'static str,
    owner: gpui::WeakEntity<Workspace>,
    parent: gpui::AnyWindowHandle,
    w: &mut Window,
    cx: &mut Context<T>,
) -> gpui::Subscription {
    cx.observe_window_bounds(w, move |_, win, cx| {
        if win.is_maximized() || win.is_fullscreen() {
            return;
        }
        let b = win.window_bounds().get_bounds();
        if b.size.width < px(400.)
            || b.size.height < px(240.)
            || b.origin.x < px(-30000.)
            || b.origin.y < px(-30000.)
        {
            return;
        }
        let state = WindowState {
            x: b.origin.x.into(),
            y: b.origin.y.into(),
            width: b.size.width.into(),
            height: b.size.height.into(),
            maximized: false,
        };
        let _ = parent.update(cx, |_, main, cx| {
            let _ = owner.update(cx, |this, _| {
                if this.popup_windows.get(key) != Some(&state) {
                    this.popup_windows.insert(key.into(), state);
                    this.remember(main);
                }
            });
        });
    })
}

#[derive(Default)]
struct Pending {
    latest: Option<Session>,
    due: SaveDue,
}

#[derive(Default)]
enum SaveDue {
    #[default]
    Idle,
    Changed,
    RetryOnExit,
}

// 只有同一个后台任务调用. 写盘期间允许 UI 提交新快照, 旧请求失败不能覆盖新请求.
fn flush_session(
    pending: &Mutex<Pending>,
    exiting: bool,
    report: &Sender<bool>,
    save: impl FnOnce(&Session) -> std::io::Result<()>,
) {
    let session = {
        let Ok(mut state) = pending.lock() else {
            let _ = report.force_send(true);
            return;
        };
        match state.due {
            SaveDue::Idle => return,
            SaveDue::RetryOnExit if !exiting => return,
            _ => {}
        }
        state.due = SaveDue::Idle;
        state.latest.clone()
    };
    if let Some(session) = session {
        let failed = save(&session).is_err();
        if failed
            && !exiting
            && let Ok(mut state) = pending.lock()
            && matches!(state.due, SaveDue::Idle)
        {
            // 不唤醒自身. 重复通知和相同快照不会触发重试.
            state.due = SaveDue::RetryOnExit;
        }
        // 只保留最近一次写入结果, 避免待处理的成功消息盖过新错误.
        let _ = report.force_send(failed);
    }
}

mod backups;
pub(crate) use backups::BackupState;

pub struct SessionWriter {
    state: Arc<Mutex<Pending>>,
    wake: Sender<()>,
}

impl SessionWriter {
    pub fn start(store: SessionStore, window: &Window, cx: &mut Context<Workspace>) -> Self {
        Self::start_with(move |s| store.save(s), || {}, window, cx)
    }
    pub(crate) fn secondary(
        slot: xfm_filesystem::WindowSlot,
        window: &Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let slot = Arc::new(slot);
        let other = slot.clone();
        Self::start_with(
            move |s| slot.save(s),
            move || {
                if let Err(e) = other.finish() {
                    eprintln!("XFM secondary window: {e}")
                }
            },
            window,
            cx,
        )
    }
    fn start_with(
        save: impl Fn(&Session) -> std::io::Result<()> + Send + 'static,
        finish: impl FnOnce() + Send + 'static,
        window: &Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let state = Arc::new(Mutex::new(Pending::default()));
        let pending = state.clone();
        let (wake, updates) = async_channel::bounded(1);
        let (closing, closed) = async_channel::bounded::<()>(1);
        let (report, status) = async_channel::bounded(1);
        let executor = cx.background_executor().clone();
        let timer = executor.clone();
        let worker = executor.spawn(async move {
            while updates.recv().await.is_ok() {
                race(timer.timer(Duration::from_millis(180)), async {
                    let _ = closed.recv().await;
                })
                .await;
                while updates.try_recv().is_ok() {}
                flush_session(&pending, false, &report, &save);
            }
            // 关闭通道后再检查一次, 即使上次失败后没有任何新操作也能补写.
            flush_session(&pending, true, &report, &save);
            finish();
        });
        let mut join = Some(worker);
        let final_wake = wake.clone();
        App::on_app_quit(cx, move |_| {
            closing.close();
            final_wake.close();
            let join = join.take();
            async move {
                if let Some(worker) = join {
                    worker.await;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(failed) = status.recv().await {
                let _ = weak.update_in(cx, |this, _, cx| {
                    if this.session_save_failed != failed {
                        this.session_save_failed = failed;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        Self { state, wake }
    }

    fn submit(&self, value: Session) {
        if let Ok(mut state) = self.state.lock()
            && state.latest.as_ref() != Some(&value)
        {
            state.latest = Some(value);
            state.due = SaveDue::Changed;
            let _ = self.wake.try_send(());
        }
    }
}

impl Workspace {
    pub(crate) fn panel_snapshot(&self) -> [PaneState; 2] {
        [&self.panes[0], &self.panes[1]].map(|pane| PaneState {
            tree_default: pane.tree_default,
            tabs: pane.tabs.iter().map(|tab| tab.snapshot()).collect(),
            current: pane.current,
            collapsed_groups: pane.collapsed_groups.clone(),
            columns: pane.column_weights,
        })
    }

    pub fn remember(&self, window: &Window) {
        if self.privacy.starting() {
            return;
        }
        let Some(writer) = self
            .session_writer
            .as_ref()
            .or(self.secondary_writer.as_ref())
        else {
            return;
        };
        writer.submit(self.session_snapshot(window));
    }

    pub(super) fn session_snapshot(&self, window: &Window) -> Session {
        let placement = window.window_bounds();
        let bounds = placement.get_bounds();
        Session {
            preview_window: self.preview_window,
            popup_windows: self.popup_windows.clone(),
            dialog_offsets: self.dialog_offsets.borrow().clone(),
            media_windows: self.media_windows,
            window: Some(WindowState {
                x: bounds.origin.x.into(),
                y: bounds.origin.y.into(),
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
                maximized: if cfg!(windows) {
                    matches!(placement, WindowBounds::Maximized(_))
                } else {
                    window.is_maximized()
                },
            }),
            dual: self.dual,
            sidebar_visible: self.sidebar_visible,
            sidebar_width: self.sidebar_width,
            desktop: self.desktop.clone(),
            split: self.split,
            stacked: self.stacked,
            stacked_split: self.stacked_split,
            file_scrollbar: self.file_scrollbar,
            panes: self.panel_snapshot(),
            workspaces: self.workspaces.clone(),
            active: self.active.index(),
            tab_groups: self.tab_groups.clone(),
            file_marks: self.marks.saved(),
            recent_files: self.marks.recent.clone(),
            theme: self.appearance,
            rename_policy: self.rename_policy,
            rename_presets: self.rename_presets.clone(),
            favorites: self.favorites.clone(),
            home_directory: self.home_directory.clone(),
            windows_title_path: self.windows_title_path,
            windows_hide_menu: self.windows_hide_menu,
            windows_title_path_left: self.windows_title_path_left,
            windows_title_folder_icon: self.windows_title_folder_icon,
            windows_file_icons: self.windows_file_icons,
            windows_taskbar_folder_name: self.windows_taskbar_folder_name,
            windows_taskbar_folder_icon: self.windows_taskbar_folder_icon,
            windows_taskbar_app_icon: self.windows_taskbar_app_icon,
            local_search_hint_seen: self.local_search_hint_seen,
            #[cfg(windows)]
            search_storage_hint_seen: self.search_storage_hint_seen,
            toolbar: xfm_core::ToolbarSettings {
                results_visible: self.tools.visible && self.tools.results(),
                ..self.toolbar_settings.clone()
            },
            hidden_common_places: self.hidden_common_places.clone(),
            windows_shell_menu_follows_theme: self.windows_shell_menu_follows_theme,
            windows_shell_terminals: self.windows_shell_terminals,
            hidden_native_menu_items: self.hidden_native_menu_items.clone(),
            #[cfg(windows)]
            menu_order: self.menu_order.clone(),
            #[cfg(windows)]
            menu_groups: self.menu_groups.clone(),
            #[cfg(windows)]
            menu_blocked: self.menu_health.blocked.clone(),
            #[cfg(windows)]
            menu_checked: self.menu_health.checked,
            windows_native_menu: self.windows_native_menu,
            macos: self.macos_settings,
            ..Session::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn restore_respects_a_smaller_screen_and_preserves_valid_positions() {
        let screen = Bounds::new(point(px(0.), px(0.)), size(px(1024.), px(768.)));
        let normal = Bounds::new(point(px(25.), px(33.)), size(px(920.), px(600.)));
        assert_eq!(fit_window(normal, screen, false), normal);
        let lost = Bounds::new(point(px(-1920.), px(30.)), normal.size);
        let back = fit_window(lost, screen, true);
        assert_eq!(back.size, normal.size);
        assert_eq!(back.center(), screen.center());
        let oversized = Bounds::new(normal.origin, size(px(1460.), px(1050.)));
        let resized = fit_window(oversized, screen, false);
        assert!(screen.contains(&resized.origin) && screen.contains(&resized.bottom_right()));
    }

    #[cfg(windows)]
    #[test]
    fn initial_read_obeys_lock_and_active_tab() {
        use xfm_filesystem::app_lock::AppLock;
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let target = home.join("可见目录");
        std::fs::create_dir(&target).unwrap();
        let mut session = WindowSession::default();
        let platform = Arc::new(xfm_platform_windows::Windows);
        session.prepare_read(platform.clone(), home, None);
        assert!(session.initial_read.is_none());
        let lock = home.join("app-lock.dat");
        std::fs::write(&lock, b"invalid").unwrap();
        session.access = Some(AppLock::primary_profile(home));
        session.prepare_read(platform.clone(), home, None);
        assert!(session.initial_read.is_none());
        std::fs::remove_file(lock).unwrap();
        session.access = Some(AppLock::primary_profile(home));
        session.computer = true;
        session.prepare_read(platform.clone(), home, None);
        assert!(session.initial_read.is_none());
        session.computer = false;
        session.load.session.active = 1;
        session.load.session.panes[1].tabs.push(xfm_core::TabState {
            path: target.clone(),
            ..Default::default()
        });
        session.prepare_read(platform.clone(), home, Some(home));
        assert!(session.initial_read.is_none());
        session.prepare_read(platform, home, None);
        assert!(session.initial_read.unwrap().matches(&target));
    }

    #[test]
    fn failed_snapshot_gets_one_exit_attempt_even_without_another_change() {
        let (wake, updates) = async_channel::bounded(1);
        let (report, status) = async_channel::bounded(1);
        let writer = SessionWriter {
            state: Default::default(),
            wake,
        };
        writer.submit(Session::default());
        updates.try_recv().unwrap();
        report.try_send(false).unwrap();
        flush_session(&writer.state, false, &report, |_| {
            Err(io::ErrorKind::WouldBlock.into())
        });
        assert_eq!(status.try_recv(), Ok(true));
        writer.submit(Session::default());
        assert!(updates.is_empty());
        flush_session(&writer.state, false, &report, |_| panic!("提前重试"));
        flush_session(&writer.state, true, &report, |_| {
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(status.try_recv(), Ok(true));
        flush_session(&writer.state, true, &report, |_| panic!("重复补写"));
    }

    #[test]
    fn new_submission_during_failed_save_supersedes_old_snapshot() {
        let (wake, _updates) = async_channel::bounded(1);
        let (report, status) = async_channel::bounded(1);
        let writer = SessionWriter {
            state: Default::default(),
            wake,
        };
        writer.submit(Session::default());
        flush_session(&writer.state, false, &report, |old| {
            let mut new = old.clone();
            new.dual = !old.dual;
            writer.submit(new);
            Err(io::ErrorKind::WouldBlock.into())
        });
        assert_eq!(status.try_recv(), Ok(true));
        flush_session(&writer.state, false, &report, |new| {
            assert_ne!(new.dual, Session::default().dual);
            Ok(())
        });
        assert_eq!(status.try_recv(), Ok(false));
        flush_session(&writer.state, true, &report, |_| panic!("旧快照回写"));
    }
}
