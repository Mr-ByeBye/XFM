mod selection;
use super::*;
use gpui_component::WindowExt;
use selection::Content;
pub(super) use selection::PaneState;
use xfm_core::{
    PreviewPaneSettings,
    ToolPosition::{self, Auto, Bottom, Left, Right},
    tr,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub side: ToolPosition,
    pub extent: f32,
    pub min: f32,
    pub max: f32,
}

impl Frame {
    // 预览位于文件区和工具面板外层, 即使搜索结果最大化也不会被同侧工具页顶替.
    // 只压缩本帧的尺寸, 加宽窗口后恢复用户偏好.
    pub(super) fn fit(
        opts: PreviewPaneSettings,
        center: f32,
        height: f32,
        wide: bool,
        stacked: bool,
        sidebar_right: bool,
        occupied: [bool; 3],
    ) -> Self {
        let side_budget = center - if wide { 620. } else { 350. };
        let bottom_budget =
            height - if stacked { 300. } else { 165. } - if occupied[2] { 108. } else { 0. };
        let free_side = match (occupied[0], occupied[1], sidebar_right) {
            (false, true, _) => Left,
            (true, false, _) => Right,
            (_, _, true) => Left,
            _ => Right,
        };
        // 上下双栏再叠加底部搜索时, 保证两栏各至少能显示一行文件.
        let side = match opts.position {
            Auto | Bottom if bottom_budget < 126. && center >= 450. => free_side,
            Auto if side_budget < 250. => Bottom,
            Auto => free_side,
            Left | Right if side_budget < 210. && bottom_budget >= 126. => Bottom,
            side => side,
        };
        let (value, min, max) = if side == Bottom {
            (opts.height, 144_f32, bottom_budget.max(102.))
        } else {
            (opts.width, 250_f32, side_budget.max(210.))
        };
        let min = min.min(max);
        Self {
            side,
            extent: f32::from(value).clamp(min, max),
            min,
            max,
        }
    }

    pub(super) fn remaining(self, width: f32, height: f32) -> (f32, f32) {
        let used = self.extent;
        if self.side == Bottom {
            (width, (height - used).max(0.))
        } else {
            ((width - used).max(0.), height)
        }
    }
}

impl Workspace {
    pub(crate) fn zip_pane_pending(&self, cx: &gpui::App) -> bool {
        self.preview_pane
            .viewer
            .as_ref()
            .is_some_and(|v| v.read(cx).zip_pending())
    }
    pub(crate) fn protect_zip_pane(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
        next: crate::preview::ZipLeave,
    ) -> bool {
        self.preview_pane.viewer.as_ref().is_some_and(|v| {
            v.read(cx).zip_pending()
                && (self.privacy.active() || v.update(cx, |v, cx| v.guard_leave(next, w, cx)))
        })
    }
    pub(crate) fn zip_drop_hint(
        &self,
        pos: gpui::Point<gpui::Pixels>,
        w: &Window,
        cx: &gpui::App,
    ) -> Option<String> {
        let v = self.preview_pane.viewer.as_ref()?.read(cx);
        v.zip_target(w)
            .filter(|(_, b)| b.contains(&pos))
            .map(|_| v.zip_drop_hint())
    }
    pub(crate) fn import_zip_pane(
        &self,
        pos: gpui::Point<gpui::Pixels>,
        serial: u64,
        paths: Vec<std::path::PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(v) = &self.preview_pane.viewer
            && v.read(cx)
                .zip_target(w)
                .is_some_and(|(s, b)| s == serial && b.contains(&pos))
        {
            v.update(cx, |v, cx| v.import_zip(paths, w, cx));
        }
    }
    pub(crate) fn toggle_preview_pane(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active()
            || self.protect_zip_pane(
                win,
                cx,
                crate::preview::ZipLeave::Owner(Box::new(|ws, w, cx| {
                    if ws.toolbar_settings.preview_pane.visible {
                        ws.toggle_preview_pane(w, cx)
                    }
                })),
            )
        {
            return;
        }
        if self.toolbar_settings.preview_pane.visible {
            self.hide_preview_pane(win, cx);
            self.preview_pane.release(win, cx);
        } else {
            self.toolbar_settings.preview_pane.visible = true;
        }
        self.remember(win);
        cx.notify();
    }

    fn hide_preview_pane(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.toolbar_settings.preview_pane.visible = false;
        if self
            .preview_pane
            .viewer
            .as_ref()
            .is_some_and(|v| v.read(cx).pane_focused(win, cx))
        {
            self.pane(self.file_target()).list_focus.focus(win);
        }
    }

    pub(super) fn dismiss_preview_on_tab_change(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.toolbar_settings.preview_pane.visible {
            if self.zip_pane_pending(cx) {
                return;
            }
            let tabs = [PaneId::Left, PaneId::Right].map(|id| self.pane(id).tab().id);
            if self.preview_pane.dismiss_on_tab_change(tabs) {
                self.hide_preview_pane(win, cx);
            }
        }
    }

    fn preview_position_menu(
        &self,
        side: ToolPosition,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        let saved = self.toolbar_settings.preview_pane.position;
        let icon = match side {
            Bottom => "stacked",
            Left => "sidebar",
            _ => "sidebar-right",
        };
        ToolbarMenuTrigger(
            tool("preview-position", icon, None).xsmall(),
            tr("预览窗格位置"),
        )
        .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
            menu = menu.min_w(px(132.)).check_side(Side::Right);
            for (position, label) in [
                (Auto, tr("自动")),
                (Right, tr("停靠右侧")),
                (Left, tr("停靠左侧")),
                (Bottom, tr("停靠底部")),
            ] {
                let owner = owner.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(saved == position)
                        .on_click(move |_, win, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.toolbar_settings.preview_pane.position = position;
                                this.remember(win);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
    }

    fn preview_header(&self, side: ToolPosition, cx: &Context<Self>) -> Div {
        let state = &self.preview_pane;
        let p = self.palette;
        let locked = state.locked;
        let album_switch = self.pane_preview_item(cx).and_then(|v| v.album_switch());
        let source = match state.origin() {
            _ if self
                .pane_preview_item(cx)
                .is_some_and(|v| matches!(v.pane_origin(), crate::preview::Origin::Station(_))) =>
            {
                Some(tr("文件驿站"))
            }
            Some(PaneId::Results) => Some(tr("搜索结果")),
            Some(PaneId::Left) if self.dual => Some(if self.stacked {
                tr("上栏")
            } else {
                tr("左栏")
            }),
            Some(PaneId::Right) if self.dual => Some(if self.stacked {
                tr("下栏")
            } else {
                tr("右栏")
            }),
            _ => None,
        };
        let title = match &state.content {
            Content::Many(stats) => {
                xfm_core::i18n::render("已选 {} 项", &[(stats.files + stats.folders).to_string()])
            }
            _ => state
                .current(cx)
                .map(|entry| entry.name().to_string_lossy().into_owned())
                .unwrap_or_else(|| tr("预览窗格").to_owned()),
        };
        div()
            .flex()
            .items_center()
            .h(theme::ADDRESS)
            .flex_none()
            .px(theme::GAP)
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.border)
            .when_some(source, |d, label| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .mr(theme::GAP)
                        .child(label),
                )
            })
            .when(locked, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.accent)
                        .mr(theme::GAP)
                        .child(tr("已锁定")),
                )
            })
            .child(
                div()
                    .id("preview-name")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title)
                    .when_some(state.current(cx), |d, file| {
                        let path = file.path.to_string_lossy().into_owned();
                        d.tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(path.clone()).build(w, cx)
                        })
                    }),
            )
            .when_some(album_switch, |d, (tip, glyph)| {
                d.child(
                    tool("preview-album-view", glyph, Some(tr(tip)))
                        .xsmall()
                        .on_click(cx.listener(|this, _, win, cx| {
                            if let Some(viewer) = &this.preview_pane.viewer {
                                viewer.update(cx, |v, cx| v.toggle_album_view(win, cx));
                            }
                        })),
                )
            })
            .child(
                tool(
                    "preview-lock",
                    if locked { "lock" } else { "unlock" },
                    Some(if locked {
                        tr("解锁预览")
                    } else {
                        tr("锁定预览")
                    }),
                )
                .xsmall()
                .selected(locked)
                .disabled(state.origin().is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.preview_pane.origin().is_some() {
                        this.preview_pane.locked = !this.preview_pane.locked;
                        cx.notify();
                    }
                })),
            )
            .child(self.preview_position_menu(side, cx))
            .child(
                tool("preview-pop", "window-restore", Some(tr("在独立窗口预览")))
                    .xsmall()
                    .disabled(state.current(cx).is_none())
                    .on_click(cx.listener(|this, _, w, cx| this.pop_preview(w, cx))),
            )
            .child(
                tool("preview-close", "close", Some(tr("关闭")))
                    .xsmall()
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_preview_pane(w, cx))),
            )
    }

    fn preview_body(&self) -> Div {
        let p = self.palette;
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(p.canvas);
        match &self.preview_pane.content {
            Content::Single => body.children(self.preview_pane.viewer.clone()),
            Content::Empty => body
                .items_center()
                .justify_center()
                .gap(theme::INSET)
                .text_color(p.muted)
                .text_size(px(12.))
                .child(icon("preview-pane").size(px(28.)))
                .px(theme::GAP)
                .text_center()
                .whitespace_normal()
                .child(tr("选择文件或文件夹以预览")),
            Content::Waiting => body,
            Content::Many(stats) => {
                let row = |name: &'static str, value: String| {
                    div()
                        .flex()
                        .h(theme::ROW)
                        .items_center()
                        .justify_between()
                        .gap(theme::INSET)
                        .child(div().text_color(p.muted).child(name))
                        .child(value)
                };
                body.items_center().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(330.))
                        .px(theme::INSET)
                        .child(row(tr("文件夹"), stats.folders.to_string()))
                        .child(row(tr("文件"), stats.files.to_string()))
                        .child(row(
                            tr("已知大小"),
                            stats
                                .bytes
                                .map(file_list::format_size)
                                .unwrap_or_else(|| "-".into()),
                        )),
                )
            }
        }
    }

    pub(super) fn wrap_preview(&self, content: Div, frame: Frame, cx: &Context<Self>) -> Div {
        let bottom = frame.side == Bottom;
        let handle = self.resize_handle(
            ResizeDrag::Preview {
                side: frame.side,
                extent: frame.extent,
                min: frame.min,
                max: frame.max,
            },
            "preview-divider",
            self.palette.border,
            cx,
        );
        let preview = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when(bottom, |d| d.h(px(frame.extent)).w_full())
            .when(!bottom, |d| d.w(px(frame.extent)).h_full())
            .on_mouse_down(MouseButton::Left, |_, win, _| win.prevent_default())
            .child(self.preview_header(frame.side, cx))
            .child(self.preview_body());
        let wrap = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when(bottom, |d| d.flex_col());
        let body = if frame.side == Left {
            wrap.child(preview).child(content)
        } else {
            wrap.child(content).child(preview)
        };
        body.relative()
            .child(split::dock(handle, frame.side, frame.extent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_preserves_lists_and_remembers_original_width() {
        let prefs = PreviewPaneSettings {
            width: 525,
            ..Default::default()
        };
        let fit = |center| Frame::fit(prefs, center, 690., true, false, false, [false; 3]);
        let narrow = fit(760.);
        assert_eq!(narrow.side, Bottom);
        assert_eq!(narrow.remaining(760., 690.), (760., 450.));
        let medium = fit(980.);
        assert_eq!(medium.side, Right);
        assert_eq!(medium.remaining(980., 690.).0, 620.);
        assert_eq!(fit(1320.).extent, 525.);
    }

    #[test]
    fn avoid_occupied_sides_and_stacked_panels_with_no_visible_rows() {
        let mut prefs = PreviewPaneSettings::default();
        let right_tool = Frame::fit(prefs, 1050., 690., false, true, false, [false, true, false]);
        assert_eq!(right_tool.side, Left);
        let sidebar_right = Frame::fit(prefs, 1000., 660., false, false, true, [false; 3]);
        assert_eq!(sidebar_right.side, Left);
        prefs.position = Bottom;
        let with_search = |height| {
            Frame::fit(
                prefs,
                696.,
                height,
                false,
                true,
                false,
                [false, false, true],
            )
        };
        let short = with_search(450.);
        assert_eq!(short.side, Right);
        assert!(short.remaining(696., 450.).0 >= 350.);
        let tall = with_search(740.);
        assert_eq!(tall.side, Bottom);
        assert_eq!(tall.extent, 240.);
    }

    #[test]
    fn malformed_extents_never_expand_past_available_space() {
        for position in [Auto, Left, Right, Bottom] {
            let prefs = PreviewPaneSettings {
                width: u16::MAX,
                height: u16::MAX,
                position,
                visible: true,
            };
            for center in [320., 500., 800., 1024., 1600.] {
                for height in [340., 540., 860.] {
                    let frame = Frame::fit(
                        prefs,
                        center,
                        height,
                        true,
                        false,
                        false,
                        [false, false, true],
                    );
                    let (w, h) = frame.remaining(center, height);
                    assert!(w > 0. && h > 0.);
                    assert!((frame.min..=frame.max).contains(&frame.extent));
                }
            }
        }
    }
}
