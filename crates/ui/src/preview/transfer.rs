//! 两个预览目标各自持有加载任务. 允许交接同一网络文件已显示的静态图片, 重新读取仍需执行访问检查.
use super::*;
use xfm_core::tr;

#[derive(Default, Clone)]
pub(crate) struct Bookmark {
    pub(crate) waited: u32,
    #[cfg(windows)]
    pub(crate) device: Option<xfm_filesystem::virtual_file::DeviceFile>,

    pub(super) font_trial: Option<(String, usize)>,
    pub(super) photo_info: bool,
    pub(super) media_info: bool,

    pub(super) wall: Option<super::waterfall::Position>,
    pub(super) picture: Option<network::Picture>,
    pub(super) manual: bool,
    pub(super) pdf: pdf::Position,
    pub(super) zoom: Option<f32>,
    pub(super) offset: Point<Pixels>,
    pub(super) icon: u32,
    pub(super) text: document::Position,
    pub(super) table: table::Position,
    pub(super) opened: Option<Vec<usize>>,
}

pub(crate) enum DockResult {
    Done,
    Confirm,
    Unavailable,
}

impl Workspace {
    pub(crate) fn pop_preview(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || win.has_active_dialog(cx) || self.file_drag.is_some() {
            return;
        }
        let Some(item) = self.pane_preview_item(cx) else {
            return;
        };
        let (entry, origin, reading) = (
            item.entry.clone(),
            item.origin.clone(),
            item.transfer_bookmark(cx),
        );
        self.preview_entry(entry, origin, Some(reading), win, cx);
    }

    // 仅主动从窗格弹出时改变默认方式, 临时快捷键和普通关闭不参与
    pub(super) fn finish_pop_preview(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let changed = std::mem::take(&mut self.desktop.preview.prefer_pane);
        if self.toolbar_settings.preview_pane.visible && !self.keep_locked_preview() {
            self.toggle_preview_pane(win, cx);
        } else if changed {
            self.remember(win);
            cx.notify();
        }
    }
}

#[cfg(windows)]
impl Bookmark {
    pub(crate) fn for_device(source: xfm_filesystem::virtual_file::DeviceFile) -> Self {
        Self {
            device: Some(source),
            ..Default::default()
        }
    }
}

impl Preview {
    // 只在用户停靠或弹出预览时传递试字内容, 普通阅读位置不保留输入
    fn transfer_bookmark(&self, cx: &gpui::App) -> Bookmark {
        let mut state = self.bookmark();
        state.font_trial = self.font_trial(cx);
        state
    }
    pub(crate) fn bookmark(&self) -> Bookmark {
        let mut state = self.resume.clone();
        state.font_trial = None;
        state.photo_info = self.details.open;
        state.media_info = self.media_info.open && self.media_info_available();
        #[cfg(windows)]
        {
            state.device = self.device.source.clone();
        }

        if let Some(wall) = &self.wall {
            state.wall = Some(wall.bookmark());
        }
        state.icon = self.icon_size;
        state.picture = self.outgoing_picture();
        state.manual = !self.album_loaded()
            && self.network.remote
            && !self.network.offer
            && (self.source.is_some()
                || self.pdf.as_ref().is_some_and(Pdf::displayed)
                || self.table.is_some()
                || self.reader.is_some()
                || self.archive.is_some());
        if self.source.is_some() {
            state.zoom = self.zoom;
            state.offset = self.offset;
        }
        if let Some(pdf) = &self.pdf {
            state.pdf = pdf.position;
        }
        if let Some(t) = &self.table {
            state.table = t.position();
        }
        if let Some(r) = &self.reader {
            state.text = r.position();
        }
        if let Some(a) = &self.archive {
            state.opened = Some(a.opened());
        }
        state
    }

    // 从搜索结果返回时只恢复阅读位置, 不把图像缓存,网络读取许可或文件夹授权留给下一次加载.
    pub(crate) fn reading_position(&self) -> Bookmark {
        let mut state = self.bookmark();
        state.picture = None;
        state.manual = false;

        {
            state.wall = None;
        }
        state
    }

    pub(super) fn restore_picture(&mut self) {
        if let Some(k) = self.resume.zoom.take() {
            self.zoom = Some(k);
            self.offset = self.resume.offset;
        }
    }

    pub(super) fn dock(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.guard_leave(super::zip::Leave::Dock, win, cx) {
            return;
        }
        let origin = self.origin.clone();
        let owner = self.owner.clone();
        let entry = self.entry.clone();
        let position = self.transfer_bookmark(cx);
        let confirmed = self.dock_confirm;
        let result = self.parent.update(cx, |_, w, cx| {
            owner.update(cx, |this, cx| {
                this.accept_preview(origin, entry, Some(position), confirmed, w, cx)
            })
        });
        self.dock_confirm = false;
        match result {
            Ok(Ok(DockResult::Done)) => win.remove_window(),
            Ok(Ok(DockResult::Confirm)) => {
                self.dock_confirm = true;
                cx.notify();
            }
            _ => self.flash(tr("预览来源已变化"), cx),
        }
    }

    pub(super) fn dock_message(&self, p: theme::Palette, cx: &Context<Self>) -> gpui::Div {
        let button = |id: &'static str, name: &'static str, yes: bool| {
            div()
                .id(id)
                .rounded(theme::RADIUS)
                .px(theme::GAP)
                .py(px(4.))
                .cursor_pointer()
                .hover(move |d| d.bg(p.hover))
                .when(yes, |d| d.text_color(p.accent))
                .child(name)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if yes {
                        this.dock(w, cx);
                    } else {
                        this.dock_confirm = false;
                        cx.notify();
                    }
                }))
        };
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.canvas.opacity(0.85))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .max_w_full()
                    .px(theme::INSET)
                    .py(theme::GAP)
                    .gap(theme::GAP)
                    .bg(p.chrome)
                    .border_1()
                    .border_color(p.border)
                    .rounded(theme::RADIUS)
                    .child(
                        div()
                            .whitespace_normal()
                            .child(tr("预览窗格已锁定, 是否用当前文件替换?")),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(theme::INSET)
                            .child(button("cancel-dock", tr("取消"), false))
                            .child(button("replace-dock", tr("替换并锁定"), true)),
                    ),
            )
    }
}
