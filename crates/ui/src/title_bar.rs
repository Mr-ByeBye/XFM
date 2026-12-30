use std::{
    borrow::Cow,
    num::NonZeroIsize,
    path::Path,
    sync::{Arc, LazyLock},
};

use gpui::{
    Context, Div, Entity, Image, ImageFormat, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, Window, WindowControlArea, div, img, prelude::*, px,
};
use gpui_component::{WindowExt, menu::AppMenuBar};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use xfm_platform::{FileIconKind, MaximizedDrag, TaskbarIcon};

use crate::{icons::icon, theme, window::Workspace};

static XFM_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../../assets/icons/xfm-32.png").to_vec(),
    ))
});

#[derive(Default)]
pub(crate) struct CaptionState {
    maximize_pressed: bool,
    pinned: bool,
    pub drag_origin: Option<Point<Pixels>>,
    taskbar_title: String,
    taskbar_icon: Option<TaskbarIcon>,
    folder_icon: FolderIcon,
}

#[derive(Default, PartialEq, Eq)]
enum FolderIcon {
    #[default]
    Unloaded,
    Loading,
    Ready,
    Unavailable,
}

impl FolderIcon {
    fn begin_load(&mut self, enabled: bool, locked: bool) -> bool {
        if !enabled && *self == Self::Unavailable {
            *self = Self::Unloaded;
        }
        if enabled && !locked && *self == Self::Unloaded {
            *self = Self::Loading;
            return true;
        }
        false
    }
}

pub fn native_handle(window: &Window) -> Option<NonZeroIsize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd),
        _ => None,
    }
}

fn taskbar_icon(path: &Path, system_folder: bool, application: bool) -> TaskbarIcon {
    if application {
        TaskbarIcon::Application
    } else if system_folder {
        TaskbarIcon::SystemFolder
    } else if crate::tab::volume_root(path) {
        TaskbarIcon::XfmDisk
    } else {
        TaskbarIcon::XfmFolder
    }
}

fn taskbar_title(path: &Path, show_folder: bool) -> Cow<'_, str> {
    if show_folder && xfm_core::is_dashboard(path) {
        Cow::Borrowed(xfm_core::tr("首页"))
    } else if show_folder && xfm_core::is_network(path) {
        Cow::Borrowed(xfm_core::tr("网络位置"))
    } else if show_folder && xfm_core::is_bin(path) {
        Cow::Borrowed(xfm_core::tr("回收站"))
    } else if show_folder && xfm_core::is_computer(path) {
        Cow::Borrowed(xfm_core::tr("此电脑"))
    } else if show_folder {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
    } else {
        Cow::Borrowed("XFM")
    }
}

impl Workspace {
    pub(crate) fn sync_tray(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(handle) = native_handle(window)
            && !self
                .browser
                .platform
                .show_tray(handle, self.desktop.tray_icon)
        {
            window.activate_window();
            self.shell_menu_feedback(xfm_core::tr("托盘图标不可用, 关闭窗口时将退出 XFM"), cx);
        }
    }

    pub(crate) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.protect_tool_writes(cx) {
            return false;
        }
        if self.protect_zip(true, window, cx, |ws, w, cx| {
            if ws.request_close(w, cx) {
                w.remove_window();
            }
        }) {
            return false;
        }
        if self.desktop.tray_icon
            && self.desktop.close_to_tray
            && !self.protect_settings_drafts(window, cx)
            && let Some(handle) = native_handle(window)
            && self.browser.platform.hide_to_tray(handle)
        {
            self.release_menu_host();
            self.close_tools(cx);
            self.close_preview(cx);
            self.remember(window);
            self.close_settings(cx);
            return false;
        }
        let closing = self.should_close(window, cx);
        // 托盘的退出命令会先撤下图标以绕过关闭到托盘. 等待确认时必须恢复入口.
        if !closing && self.desktop.tray_icon {
            self.sync_tray(window, cx);
        }
        closing
    }

    fn toggle_maximized(&self, window: &Window) {
        if window.is_maximized() {
            if let Some(handle) = native_handle(window) {
                self.browser.platform.restore_window(handle);
            }
        } else {
            window.zoom_window();
        }
    }

    fn start_caption_drag(&mut self, event: &MouseDownEvent, window: &Window) {
        if event.click_count == 2 {
            self.caption.drag_origin = None;
            self.toggle_maximized(window);
        } else if event.click_count == 1 {
            if window.is_maximized() {
                // 最大化时必须区分单击与拖动,避免按下标题栏就恢复窗口.
                self.caption.drag_origin = Some(event.position);
            } else if let Some(handle) = native_handle(window) {
                self.browser.platform.drag_window(handle, None);
            }
        }
    }

    pub(crate) fn move_maximized_caption(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.caption.drag_origin = None;
            return;
        }
        let Some(origin) = self.caption.drag_origin else {
            return;
        };
        if (event.position.x - origin.x).abs() < px(4.)
            && (event.position.y - origin.y).abs() < px(4.)
        {
            return;
        }
        self.caption.drag_origin = None;
        let Some(handle) = native_handle(window) else {
            return;
        };
        let width = f32::from(window.viewport_size().width).max(1.);
        let restore = MaximizedDrag {
            horizontal_fraction: (f32::from(origin.x) / width).clamp(0., 1.),
            caption_y: f32::from(origin.y),
        };
        let platform = self.browser.platform.clone();
        // 还原和定位会同步派发窗口消息,在事件回调返回后执行.
        cx.foreground_executor()
            .spawn(async move {
                platform.drag_window(handle, Some(restore));
            })
            .detach();
    }

    fn sync_taskbar(&mut self, window: &Window, cx: &mut Context<Self>) {
        let locked = self.privacy.active();
        let enabled = self.windows_taskbar_folder_icon && !self.windows_taskbar_app_icon;
        if self.caption.folder_icon.begin_load(enabled, locked) {
            let platform = self.browser.platform.clone();
            let load = cx.background_spawn(async move { platform.prepare_taskbar_folder_icon() });
            cx.spawn_in(window, async move |weak, cx| {
                let ready = load.await;
                // 不保存 HWND 或直接套用旧选择. 下一帧重新检查锁定状态和当前开关
                let _ = weak.update_in(cx, |this, win, cx| {
                    this.caption.folder_icon = if ready {
                        FolderIcon::Ready
                    } else {
                        if this.windows_taskbar_folder_icon
                            && !this.windows_taskbar_app_icon
                            && !this.privacy.active()
                        {
                            win.push_notification(
                                xfm_core::tr("无法读取 Windows 文件夹图标, 暂用 XFM 图标"),
                                cx,
                            );
                        }
                        FolderIcon::Unavailable
                    };
                    cx.notify();
                });
            })
            .detach();
        }
        let path = self.pane(self.active).tab().path();
        let icon = taskbar_icon(
            path,
            enabled && self.caption.folder_icon == FolderIcon::Ready,
            locked || self.windows_taskbar_app_icon,
        );
        let title = taskbar_title(path, self.windows_taskbar_folder_name && !locked);
        let title = if self.caption.taskbar_title == title {
            None
        } else {
            let title = title.into_owned();
            self.caption.taskbar_title.clone_from(&title);
            Some(title)
        };
        let refresh_icon = self.caption.taskbar_icon != Some(icon);
        if title.is_none() && !refresh_icon {
            return;
        }
        self.caption.taskbar_icon = Some(icon);
        let platform = self.browser.platform.clone();
        // 设置原生窗口属性可能派发 Windows 消息,等当前绘制结束再提交.
        window.defer(cx, move |window, _| {
            if let Some(title) = title {
                window.set_window_title(&title);
            }
            if refresh_icon && let Some(handle) = native_handle(window) {
                platform.set_taskbar_icon(handle, icon);
            }
        });
    }
}

pub fn render(
    workspace: &mut Workspace,
    menu: Entity<AppMenuBar>,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> Div {
    workspace.sync_taskbar(window, cx);
    let p = workspace.palette;
    let masked = workspace.privacy.active();
    let folder = if !masked && workspace.windows_title_folder_icon {
        workspace.load_shell_icons(vec![FileIconKind::Folder], window, cx);
        workspace.shell_icons.get(&FileIconKind::Folder)
    } else {
        None
    };
    let path_left = !masked
        && workspace.windows_hide_menu
        && workspace.windows_title_path
        && workspace.windows_title_path_left;
    let show_path = !masked && workspace.windows_title_path;
    let title = if show_path {
        workspace.caption_path()
    } else {
        "XFM".into()
    };
    div()
        .h(theme::MENU)
        .flex_shrink_0()
        .flex()
        .items_center()
        .bg(p.chrome)
        .border_b_1()
        .border_color(p.border)
        .child(
            div()
                .id("title-icon")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event, window, _| this.start_caption_drag(event, window)),
                )
                .flex()
                .h_full()
                .items_center()
                .px(theme::INSET)
                .child(
                    match folder {
                        Some(folder) => img(folder),
                        None => img(XFM_ICON.clone()),
                    }
                    .size(px(16.)),
                ),
        )
        // AppMenuBar 默认占满父元素. 为较长的翻译留出空间, 同时保留标题栏拖动区
        .when(!masked && !workspace.windows_hide_menu, |row| {
            let units: usize = ["文件", "操作", "视图", "导航"]
                .into_iter()
                .flat_map(|key| xfm_core::tr(key).chars().take(30))
                .map(|ch| if ch.is_ascii() { 1 } else { 2 })
                .sum();
            let width = 238. + 8. * units.saturating_sub(16).min(20) as f32;
            row.child(div().w(px(width)).h_full().flex_none().child(menu))
        })
        .child(
            div()
                .id("title-drag")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event, window, _| this.start_caption_drag(event, window)),
                )
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .when(!path_left, |d| d.justify_center().px(theme::INSET))
                .when(path_left, |d| d.justify_start().pr(theme::INSET))
                .text_color(p.muted)
                .text_size(if show_path {
                    theme::SMALL_TEXT + px(1.)
                } else {
                    theme::SMALL_TEXT
                })
                .child(div().min_w_0().truncate().child(title)),
        )
        .child(
            div()
                .id("window-pin")
                .h_full()
                .w(px(37.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(workspace.caption.pinned, |button| {
                    button.bg(p.selected).text_color(p.accent)
                })
                .hover(move |style| style.bg(p.hover))
                .tooltip({
                    let pinned = workspace.caption.pinned;
                    move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(if pinned {
                            xfm_core::tr("取消置顶")
                        } else {
                            xfm_core::tr("窗口置顶")
                        })
                        .build(window, cx)
                    }
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    let pin = !this.caption.pinned;
                    if let Some(handle) = native_handle(window)
                        && this.browser.platform.pin_window(handle, pin)
                    {
                        this.caption.pinned = pin;
                        cx.notify();
                    } else {
                        this.shell_menu_feedback(xfm_core::tr("无法更改窗口置顶状态"), cx);
                    }
                    cx.stop_propagation();
                }))
                .child(
                    icon(crate::icons::pin_symbol(workspace.caption.pinned)).text_color(
                        if workspace.caption.pinned {
                            p.error
                        } else {
                            p.accent
                        },
                    ),
                ),
        )
        .children(
            [
                ("window-minimize", WindowControlArea::Min),
                (
                    if window.is_maximized() {
                        "window-restore"
                    } else {
                        "window-maximize"
                    },
                    WindowControlArea::Max,
                ),
                ("close", WindowControlArea::Close),
            ]
            .into_iter()
            .map(|(symbol, area)| {
                div()
                    .id(if area == WindowControlArea::Max {
                        "caption-max"
                    } else {
                        symbol
                    })
                    .when(area == WindowControlArea::Max, |button| {
                        // WM_NCMOUSEMOVE 不携带按键位, GPUI 的通用 click 状态会在松开前清空.
                        // 保留 Windows 贴靠命中区, 只在同一按钮按下并释放时执行一次.
                        button
                            .window_control_area(area)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|v, _, w, cx| {
                                    v.caption.drag_origin = None;
                                    v.caption.maximize_pressed = true;
                                    w.prevent_default();
                                    cx.stop_propagation()
                                }),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|v, _, _, _| v.caption.maximize_pressed = false),
                            )
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|v, _, w, cx| {
                                    if std::mem::take(&mut v.caption.maximize_pressed) {
                                        v.toggle_maximized(w)
                                    }
                                    cx.stop_propagation()
                                }),
                            )
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .w(px(43.))
                    .flex_shrink_0()
                    .hover(move |style| style.bg(if symbol == "close" { p.error } else { p.hover }))
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        match area {
                            WindowControlArea::Min => {
                                workspace.release_menu_host();
                                window.minimize_window();
                            }
                            WindowControlArea::Max => return,
                            WindowControlArea::Close => {
                                if workspace.request_close(window, cx) {
                                    window.remove_window();
                                }
                            }
                            WindowControlArea::Drag => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(icon(symbol).size(px(13.)))
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_folder_icon_load_is_coalesced_and_retries_only_when_reenabled() {
        let mut folder = FolderIcon::default();
        assert!(!folder.begin_load(false, false));
        assert!(!folder.begin_load(true, true));
        assert!(folder.begin_load(true, false));
        for enabled in [true, false, true] {
            assert!(!folder.begin_load(enabled, false));
        }
        folder = FolderIcon::Unavailable;
        assert!(!folder.begin_load(true, false));
        assert!(!folder.begin_load(false, false));
        assert!(folder.begin_load(true, false));
        folder = FolderIcon::Ready;
        assert!(!folder.begin_load(false, false));
        assert!(!folder.begin_load(true, false));
    }

    #[test]
    fn taskbar_follows_location_and_masks_locked_windows() {
        for root in [r"D:\", r"\\server\share\", r"\\?\D:\"] {
            let path = Path::new(root);
            assert_eq!(taskbar_icon(path, false, false), TaskbarIcon::XfmDisk);
            assert_eq!(
                taskbar_icon(&path.join("工作"), false, false),
                TaskbarIcon::XfmFolder
            );
            assert_eq!(taskbar_icon(path, true, false), TaskbarIcon::SystemFolder);
            for system in [true, false] {
                assert_eq!(taskbar_icon(path, system, true), TaskbarIcon::Application);
            }
        }
    }
}
