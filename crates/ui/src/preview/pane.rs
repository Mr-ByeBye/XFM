//! 固定窗格只借用内容视图. 标题,键盘焦点和窗口生命周期仍归 Workspace 所有.
use super::*;
use gpui::Entity;
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(super) struct Embedded {
    pub(super) show_hidden: bool,
    pub(super) placeholder: Option<Task<()>>,
    _blur: Option<Subscription>,
    area: Rc<Cell<Bounds<Pixels>>>,
}

impl Embedded {
    pub(super) fn measure(&self, cx: &Context<Preview>) -> impl IntoElement + use<> {
        let area = self.area.clone();
        let owner = cx.weak_entity();
        gpui::canvas(
            move |bounds, window, _| {
                if area.replace(bounds).size != bounds.size {
                    window.on_next_frame(move |win, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.upgrade_if_needed(win, cx);
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }
}

impl Workspace {
    pub(crate) fn new_pane_viewer(
        &self,
        entry: Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Preview> {
        let owner = cx.weak_entity();
        let origin = Origin::List(self.file_target(), self.pane(self.file_target()).tab().id);
        cx.new(|cx| {
            let mut viewer = Preview::new(
                owner,
                window.window_handle(),
                origin,
                entry,
                self.browser.platform.clone(),
                line_numbers(self),
                cx,
            );
            viewer.prefs = self.desktop.preview;
            let blur = cx.on_blur(&viewer.focus, window, |this: &mut Preview, _, cx| {
                if let Some(pdf) = &mut this.pdf {
                    pdf.cancel_input();
                    cx.notify();
                }
            });
            viewer.pane = Some(Embedded {
                _blur: Some(blur),
                ..Default::default()
            });
            viewer
        })
    }
}

impl Preview {
    pub(crate) fn zip_drop_hint(&self) -> String {
        let folder = self
            .archive
            .as_ref()
            .map(|a| a.anchor_folder())
            .unwrap_or_default();
        xfm_core::i18n::render("添加到 ZIP /{}, 保存后写入", &[folder])
    }
    pub(crate) fn zip_target(&self, w: &Window) -> Option<(u64, Bounds<Pixels>)> {
        self.zip_ready()
            .then(|| (self.serial, self.stage_bounds(w)))
    }
    pub(crate) fn stage_bounds(&self, window: &Window) -> Bounds<Pixels> {
        if let Some(pane) = &self.pane {
            return pane.area.get();
        }
        let mut area = window.viewport_size();
        area.height -= px(FOOTER_HEIGHT);
        if self.icon_sizes.len() > 1 {
            area.height -= px(super::picture::ICON_STRIP);
        }
        Bounds::new(Point::default(), area)
    }

    pub(super) fn return_to_list(&self, win: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(win) {
            let _ = self.owner.read_with(cx, |owner, _| {
                owner.pane(owner.file_target()).list_focus.focus(win)
            });
        }
    }

    // 收起会读取并释放当前预览实体, 等键盘事件结束后再操作, 防止关闭已切换的新内容
    pub(super) fn close_photo_pane(&self, win: &mut Window, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        let viewer = cx.weak_entity();
        let serial = self.serial;
        win.defer(cx, move |w, cx| {
            let _ = owner.update(cx, |ws, cx| {
                if ws.toolbar_settings.preview_pane.visible
                    && viewer.upgrade().is_some_and(|v| {
                        ws.pane_preview_item(cx).is_some_and(|current| {
                            std::ptr::eq(current, v.read(cx)) && current.serial == serial
                        })
                    })
                {
                    ws.toggle_preview_pane(w, cx);
                }
            });
        });
    }

    // 拖选正文或点击 PDF 后才接收键盘操作. 不在主窗绑定独立预览的关闭键.
    pub(super) fn pane_key(
        &mut self,
        event: &KeyDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.zip_key(event, win, cx) {
            return;
        }
        if event.keystroke.key == "i"
            && event.keystroke.modifiers == Default::default()
            && self.toggle_info(win, cx)
        {
            cx.stop_propagation();
            return;
        }

        if self.wall_key(event, win, cx) {
            return;
        }
        if self.table_key(event, win, cx)
            || self.text_key(event, win, cx)
            || self.pdf_key(event, cx)
            || self.folder_key(event, win, cx)
        {
            return;
        }

        if self.copy_key(event, win, cx) {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if mods == Default::default()
            && matches!(key, "left" | "right" | "up" | "down")
            && self.can_browse_photo(cx)
        {
            let delta = if matches!(key, "left" | "up") { -1 } else { 1 };
            self.browse(delta, true, win, cx);
        } else if key == "space" && mods == Default::default() && xfm_preview::is_image(&self.entry)
        {
            if !event.is_held {
                self.close_photo_pane(win, cx);
            }
        } else if key == "escape" && mods == Default::default() {
            self.return_to_list(win, cx);
        } else if key == "c"
            && (mods.control || (cfg!(target_os = "macos") && mods.platform))
            && let Some(reader) = &mut self.reader
        {
            reader.action("复制", cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    pub(crate) fn pane_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(crate) fn cancel_pane(&mut self, window: &mut Window) {
        self.opened_folder = None;
        self.gallery = Default::default();
        self.wheel = Default::default();
        self.resume = Bookmark::default();
        self.network.manual = false;
        self.icon_size = 0;
        self.reset(window);
        #[cfg(windows)]
        self.device.release(self.prefs.device.clear_close);
    }

    pub(crate) fn pane_origin(&self) -> &Origin {
        &self.origin
    }

    pub(crate) fn pane_file(&self) -> &Entry {
        self.opened_folder.as_ref().map_or(&self.entry, |f| &f.root)
    }

    pub(crate) fn pane_preferences(
        &mut self,
        owner: &Workspace,
        single: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        if self.device_presence(owner, window) {
            cx.notify();
        }
        let next = line_numbers(owner);
        if self.numbers != next || self.prefs != owner.desktop.preview {
            let previous = self.prefs.network;

            let last = self.prefs;
            self.prefs = owner.desktop.preview;
            if last.auto_media_info != self.prefs.auto_media_info {
                self.media_info.auto_changed();
            }
            if last.auto_exif != self.prefs.auto_exif {
                self.details.auto_changed();
            }
            self.numbers = next;
            let network = self.prefs.network;

            // 空白,多选和防抖等待时仍复用实体, 只同步偏好, 不重读已取消的条目.
            if !single {
                return;
            }
            self.album_preferences(last, window, cx);
            #[cfg(windows)]
            self.device_preferences(last, window, cx);
            #[cfg(target_os = "macos")]
            if last.mac_engine != self.prefs.mac_engine
                && !matches!(self.origin, Origin::Station(StationSource::Clipboard(_)))
                && xfm_preview::mac_renderer(&self.entry, last.mac_engine, false)
                    != xfm_preview::mac_renderer(&self.entry, self.prefs.mac_engine, false)
            {
                self.stop_prefetch();
                self.network.manual = false;
                self.load(false, window, cx);
                cx.notify();
                return;
            }
            if previous != network && self.entry.kind != xfm_core::Kind::Directory {
                self.stop_prefetch();
                let pending = self.task.is_some()
                    && self.source.is_none()
                    && self.table.is_none()
                    && self.reader.is_none()
                    && self.archive.is_none()
                    && self.reason == xfm_core::tr("正在加载");
                if !self.network.manual
                    && (self.network.remote || pending)
                    && (previous.mode != network.mode
                        || previous.limit_mib != network.limit_mib
                        || pending)
                {
                    // 访问策略变更后重试当前项, 不触碰本地已显示内容或延续旧请求.
                    self.load(false, window, cx);
                }
            }
            cx.notify();
        }
    }

    pub(crate) fn show_in_pane(
        &mut self,
        origin: Origin,
        entry: Entry,
        show_hidden: bool,
        position: Bookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.opened_folder = None;
        self.clear_wall(window);
        if let Some(pane) = &mut self.pane {
            pane.show_hidden = show_hidden;
            self.network.manual = position.manual;

            self.media_info.open |= position.media_info;
            if position.photo_info {
                self.details.open = true;
            }
            #[cfg(windows)]
            {
                self.device.release(false);
                self.device.source = position.device.clone();
            }
            self.resume = position;
            self.icon_size = self.resume.icon;
            self.entry = entry;
            self.origin = origin;
            self.load(false, window, cx);
            // 仅在选择稳定后仍未完成加载时显示占位提示
            if self.task.is_some()
                && let Some(pane) = &mut self.pane
            {
                let wait = cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(170));
                pane.placeholder = Some(cx.spawn(async move |weak, cx| {
                    wait.await;
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(pane) = &mut this.pane {
                            pane.placeholder = None;
                        }
                        cx.notify();
                    });
                }));
            }
        }
    }
}
