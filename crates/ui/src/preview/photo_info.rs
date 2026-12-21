//! 图片显示后才按设置或手动请求读取 EXIF. 图片和目录切换时
//! 立即释放上一次请求的令牌, 高清替换同一张图时保留已经核验过的信息.
pub(super) mod layout;
use super::*;
use futures_lite::future;
use gpui_component::tooltip::Tooltip;
use layout::Dock;
use std::time::Duration;
use xfm_core::tr;
use xfm_preview::album::{PhotoInfo, read_photo_info};

#[derive(Default)]
pub(super) struct Details {
    // 手动展开的完整信息面板可随窗口交接, 自动面板只取决于当前图片.
    pub(super) open: bool,
    dismissed: bool,
    requested: bool,
    pending: Option<(Arc<()>, Task<()>)>,
    result: Option<Result<Option<PhotoInfo>, &'static str>>,
}

impl Details {
    fn exif(&self) -> Option<&PhotoInfo> {
        self.result.as_ref()?.as_ref().ok()?.as_ref()
    }

    fn wants_read(&self, auto: bool) -> bool {
        self.open || (auto && !self.dismissed)
    }

    fn visible(&self, auto: bool) -> bool {
        self.open || (self.wants_read(auto) && self.exif().is_some())
    }

    pub(super) fn auto_changed(&mut self) {
        self.dismissed = false;
        if !self.open {
            self.reset();
        }
    }

    fn close(&mut self) {
        self.open = false;
        self.dismissed = true;
        self.requested = false;
        self.pending = None;
        if matches!(self.result, Some(Err(_))) {
            self.result = None;
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }
}

fn orientation(value: u8) -> Option<&'static str> {
    Some(tr(match value {
        1 => "标准方向",
        2 => "水平镜像",
        3 => "旋转 180°",
        4 => "垂直镜像",
        5 => "顺时针 90° 后水平镜像",
        6 => "顺时针 90°",
        7 => "逆时针 90° 后水平镜像",
        8 => "逆时针 90°",
        _ => return None,
    }))
}

// 展示和复制严格使用同一组字段, 不把路径或文件时间混进复制的 EXIF.
fn fields(data: &PhotoInfo) -> impl Iterator<Item = (&'static str, &str)> {
    [
        ("拍摄时间", data.taken.as_deref()),
        ("相机", data.camera.as_deref()),
        ("镜头", data.lens.as_deref()),
        ("快门", data.exposure.as_deref()),
        ("光圈", data.aperture.as_deref()),
        ("ISO", data.iso.as_deref()),
        ("焦距", data.focal_length.as_deref()),
        ("EXIF 方向", data.orientation.and_then(orientation)),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|v| (label, v)))
}

fn clipboard_text(data: &PhotoInfo, key: Option<&str>) -> Option<String> {
    if let Some(key) = key {
        return fields(data)
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_owned());
    }
    let text = fields(data)
        .map(|(key, value)| format!("{}: {value}", tr(key)))
        .collect::<Vec<_>>()
        .join(if cfg!(windows) { "\r\n" } else { "\n" });
    (!text.is_empty()).then_some(text)
}

fn supports_exif(item: &Entry) -> bool {
    item.extension
        .as_deref()
        .and_then(|s| s.to_str())
        .is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "jpe" | "tif" | "tiff" | "png" | "webp"
            )
        })
}

impl Preview {
    fn photo_visible(&self) -> bool {
        self.source.is_some()
            && self.image.is_some()
            && self.pdf.is_none()
            && xfm_preview::is_image(self.displayed_entry())
    }

    pub(super) fn toggle_photo_info(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.photo_visible() {
            return false;
        }
        self.focus.focus(win);
        if self.details.open {
            self.details.close();
        } else {
            self.details.open = true;
            self.details.requested = true;
            if matches!(self.details.result, Some(Err(_))) {
                self.details.result = None;
            }
        }
        cx.notify();
        true
    }

    fn copy_exif(
        &mut self,
        serial: u64,
        key: Option<&str>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.serial != serial
            || !self.photo_visible()
            || self.dock_confirm
            || !self.details.visible(self.prefs.auto_exif)
            || win.has_active_dialog(cx)
        {
            return;
        }
        let Some(text) = self
            .details
            .exif()
            .and_then(|data| clipboard_text(data, key))
        else {
            return;
        };
        self.copy_metadata(text, win, cx);
    }

    pub(super) fn copy_metadata(&mut self, text: String, win: &mut Window, cx: &mut Context<Self>) {
        let Ok(Some(_platform)) = self.owner.read_with(cx, |o, _| {
            (!o.privacy.active() && o.file_drag.is_none()).then(|| o.browser.platform.clone())
        }) else {
            return;
        };
        #[cfg(windows)]
        {
            let Some(hwnd) = crate::title_bar::native_handle(win) else {
                return self.flash(tr("无法获取窗口"), cx);
            };
            if let Err(e) =
                _platform.set_clipboard_text(hwnd, &text, _platform.clipboard_sequence())
            {
                return self.flash(
                    tr(if e.kind() == std::io::ErrorKind::Interrupted {
                        "剪贴板已变化, 未覆盖"
                    } else {
                        "无法写入系统剪贴板"
                    }),
                    cx,
                );
            }
        }
        #[cfg(not(windows))]
        {
            // GPUI 直接写入系统剪贴板, 无需 Windows 的窗口句柄.
            let _ = win;
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        self.flash(tr("已复制"), cx);
    }

    pub(super) fn photo_button(
        &self,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.photo_visible() {
            return None;
        }
        Some(
            div()
                .id("preview-photo-info")
                .flex_none()
                .cursor_pointer()
                .rounded(theme::RADIUS)
                .p(px(4.))
                .when(self.details.open, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |d| d.bg(p.hover))
                .tooltip(|win, cx| Tooltip::new(tr("图片信息 (I)")).build(win, cx))
                .child(icon("info").size(px(15.)))
                .on_click(cx.listener(|this, _, win, cx| {
                    this.toggle_photo_info(win, cx);
                }))
                .into_any_element(),
        )
    }

    fn load_photo_info(&mut self, cx: &mut Context<Self>) {
        if self.details.pending.is_some()
            || self.details.result.is_some()
            || !supports_exif(self.displayed_entry())
        {
            return;
        }
        let Some(source) = self.photo_source(None) else {
            return;
        };
        // 从另一个窗口交接的网络静态画面不含重新读取许可.
        if source.remote && self.network.held && !self.details.requested {
            return;
        }
        let token = Arc::new(());
        let check = Arc::downgrade(&token);
        let owner = self.owner.clone();
        let wait = cx
            .background_executor()
            .timer(Duration::from_millis(if source.remote { 180 } else { 65 }));
        let pending = cx.spawn(async move |weak, cx| {
            wait.await;
            if check.strong_count() == 0 {
                return;
            }
            let Ok(Some(platform)) = owner.read_with(cx, |owner, _| {
                (!owner.privacy.active()).then(|| owner.browser.platform.clone())
            }) else {
                let _ = weak.update(cx, |this, cx| {
                    this.details.reset();
                    this.details.open = false;
                    cx.notify();
                });
                return;
            };
            let reading = check.clone();
            let work = cx.background_spawn(async move {
                let cancel = || reading.strong_count() == 0;
                source.read(platform.as_ref(), cancel, |file, _, _| {
                    read_photo_info(file, cancel)
                })
            });
            let deadline = cx.background_executor().timer(Duration::from_secs(12));
            let result = future::or(work, async {
                deadline.await;
                Err("预览超时, 请检查文件或网络连接后重试")
            })
            .await;
            if check.strong_count() == 0 {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.details.pending = None;
                this.details.result = Some(result);
                cx.notify();
            });
        });
        self.details.pending = Some((token, pending));
    }

    fn photo_dock(&self, win: &Window) -> Option<Dock> {
        if !self.details.visible(self.prefs.auto_exif) || !self.photo_visible() {
            return None;
        }
        layout::choose(
            self.stage_bounds(win).size,
            self.source?,
            win.scale_factor(),
            self.details.open,
            self.details.exif(),
        )
    }

    pub(super) fn picture_bounds(&self, win: &Window) -> Bounds<Pixels> {
        let mut area = self.stage_bounds(win);
        if let Some(dock) = self.photo_dock(win) {
            area.size = dock.picture(area.size);
        }
        area
    }

    fn caption(
        &self,
        data: &PhotoInfo,
        width: Pixels,
        p: theme::Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let serial = self.serial;
        let mut list = div()
            .id(("photo-caption", serial as usize))
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll();
        for line in 0..3 {
            let mut row = div()
                .flex()
                .items_center()
                .w_full()
                .h(layout::LINE)
                .gap(theme::GAP);
            let mut populated = false;
            for (i, (key, value)) in fields(data)
                .enumerate()
                .filter(|(_, (key, _))| layout::line(key, width) == line)
            {
                if populated {
                    row = row.child(div().flex_none().w(px(1.)).h(px(10.)).bg(p.border));
                }
                populated = true;
                let text = if key == "ISO" {
                    format!("ISO {value}")
                } else {
                    value.to_owned()
                };
                let tip = format!("{}: {value}\n{}", tr(key), tr("点击复制此项"));
                row = row.child(
                    div()
                        .id(("exif-field", i))
                        .min_w_0()
                        .truncate()
                        .cursor_pointer()
                        .px(px(2.))
                        .rounded(theme::RADIUS)
                        .when(key == "相机", |d| {
                            d.font_weight(gpui::FontWeight::SEMIBOLD)
                        })
                        .when(matches!(key, "拍摄时间" | "EXIF 方向"), |d| {
                            d.text_color(p.muted)
                        })
                        .hover(move |d| d.bg(p.hover).text_color(p.accent))
                        .child(text)
                        .tooltip(move |win, cx| Tooltip::new(tip.clone()).build(win, cx))
                        .on_click(cx.listener(move |this, _, win, cx| {
                            this.copy_exif(serial, Some(key), win, cx);
                        })),
                );
            }
            if populated {
                list = list.child(row);
            }
        }
        list
    }

    pub(super) fn photo_stage(
        &mut self,
        stage: gpui::Div,
        p: theme::Palette,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.details.wants_read(self.prefs.auto_exif) && self.photo_visible() {
            self.load_photo_info(cx);
        }
        let Some(dock) = self.photo_dock(win) else {
            return self.picture_stage(stage, p, win, cx);
        };
        // 固定预览测量的仍是整个容器.画面和信息栏是同级元素, 防止重复扣减可用空间.
        let right = dock == Dock::Right;
        let view = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when_else(right, |d| d.h_full(), |d| d.w_full());
        let stage = stage
            .when(!right, |d| d.flex_col())
            .child(self.picture_stage(view, p, win, cx));
        let panel = div().flex_none().flex().min_h_0().overflow_hidden();
        let panel = match dock {
            Dock::Right => panel.w(layout::SIDE_WIDTH).h_full().border_l_1(),
            Dock::Bottom(height) => panel.w_full().h(height).border_t_1(),
        }
        .occlude()
        .cursor_default()
        .bg(p.chrome)
        .text_color(p.text)
        .text_size(px(12.))
        .border_color(p.line)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, win, cx| {
                this.grab = None;
                this.focus.focus(win);
                cx.stop_propagation();
            }),
        )
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let full = self.details.open;
        let serial = self.serial;
        let controls = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .when(self.details.exif().is_some(), |row| {
                row.child(
                    div()
                        .id("photo-info-copy")
                        .cursor_pointer()
                        .p(px(3.))
                        .rounded(theme::RADIUS)
                        .hover(move |d| d.bg(p.hover).text_color(p.accent))
                        .child(icon("copy").size(px(14.)))
                        .tooltip(|win, cx| Tooltip::new(tr("复制 EXIF")).build(win, cx))
                        .on_click(cx.listener(move |this, _, win, cx| {
                            this.copy_exif(serial, None, win, cx);
                        })),
                )
            })
            .child(
                div()
                    .id("photo-info-collapse")
                    .cursor_pointer()
                    .p(px(3.))
                    .rounded(theme::RADIUS)
                    .hover(move |d| d.bg(p.hover))
                    .child(icon("close").size(px(14.)))
                    .tooltip(|win, cx| Tooltip::new(tr("关闭")).build(win, cx))
                    .on_click(cx.listener(|this, _, win, cx| {
                        this.focus.focus(win);
                        this.details.close();
                        cx.notify();
                    })),
            );
        if !full
            && !right
            && let Some(data) = self.details.exif()
        {
            let width = self.stage_bounds(win).size.width;
            return stage.child(
                panel
                    .items_start()
                    .px(theme::GAP)
                    .py(layout::PAD)
                    .gap(theme::GAP)
                    .child(self.caption(data, width, p, cx))
                    .child(controls),
            );
        }

        let item = self.displayed_entry();
        let name = if full {
            item.name.to_string_lossy().into_owned()
        } else {
            "EXIF".to_owned()
        };
        let heading = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .h(theme::ROW)
            .px(theme::GAP)
            .border_b_1()
            .border_color(p.line)
            .child(icon("info").size(px(14.)).text_color(p.accent))
            .child(
                div()
                    .id("photo-info-file")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(name.clone())
                    .tooltip(move |win, cx| Tooltip::new(name.clone()).build(win, cx)),
            )
            .child(controls);
        let note = |text: &'static str| {
            div()
                .py(px(3.))
                .whitespace_normal()
                .text_color(p.muted)
                .child(tr(text))
        };
        let mut body = div()
            .id(("photo-info-rows", self.serial as usize))
            .overflow_y_scroll()
            .px(theme::GAP)
            .py(px(3.))
            .min_h_0()
            .flex_1();
        let mut rows = Vec::with_capacity(12);
        if full {
            if let Some((w, h)) = self.source {
                rows.push(("像素尺寸", format!("{w} × {h}")));
            }
            if let Some(bytes) = item.size {
                rows.push(("大小", format_size(bytes)));
            }
        }
        let start = rows.len();
        if let Some(data) = self.details.exif() {
            rows.extend(fields(data).map(|(label, value)| (label, value.to_owned())));
        }
        let exif_range = start..rows.len();
        if full {
            if let Some(created) = item.details.created.and_then(modified_text) {
                rows.push(("创建时间", created));
            }
            if let Some(modified) = item.modified.and_then(modified_text) {
                rows.push(("修改时间", modified));
            }
            if !matches!(self.origin, Origin::Station(StationSource::Clipboard(_)))
                && let Some(path) = item.path.parent()
                && !path.as_os_str().is_empty()
            {
                rows.push(("位置", path.to_string_lossy().into_owned()));
            }
        }
        for (i, (label, value)) in rows.into_iter().enumerate() {
            let wrap = matches!(label, "相机" | "镜头" | "拍摄时间" | "EXIF 方向");
            let tip = label == "位置" || (wrap && value.chars().count() > 28);
            let key = label;
            let label = tr(label);
            body = body.child(
                div()
                    .id(("photo-info-row", i))
                    .flex()
                    .w_full()
                    .min_h(px(21.))
                    .line_height(px(18.))
                    .gap(theme::GAP)
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .w(px(78.))
                            .text_color(p.muted)
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when_else(
                                wrap,
                                |d| d.whitespace_normal().line_clamp(2).text_ellipsis(),
                                |d| d.truncate(),
                            )
                            .child(value.clone()),
                    )
                    .when(exif_range.contains(&i), |row| {
                        let tooltip = if tip {
                            format!("{}\n{}", value, tr("点击复制此项"))
                        } else {
                            tr("点击复制此项").to_owned()
                        };
                        row.cursor_pointer()
                            .rounded(theme::RADIUS)
                            .hover(move |row| row.bg(p.hover))
                            .tooltip(move |win, cx| Tooltip::new(tooltip.clone()).build(win, cx))
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.copy_exif(serial, Some(key), win, cx);
                            }))
                    })
                    .when(tip && !exif_range.contains(&i), |row| {
                        row.tooltip(move |win, cx| Tooltip::new(value.clone()).build(win, cx))
                    }),
            );
        }
        if self.details.pending.is_some() {
            body = body.child(note("正在读取..."));
        } else if let Some(Err(reason)) = self.details.result {
            body = body.child(note(reason));
        } else if self.network.held
            && !self.details.requested
            && self.details.result.is_none()
            && supports_exif(item)
        {
            body = body.child(
                div()
                    .id("photo-info-load")
                    .cursor_pointer()
                    .py(px(3.))
                    .text_color(p.accent)
                    .child(tr("读取拍摄信息"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details.requested = true;
                        cx.notify();
                    })),
            );
        }
        stage.child(panel.flex_col().child(heading).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PhotoInfo {
        PhotoInfo {
            iso: Some("400".into()),
            lens: Some("35 mm prime".into()),
            ..Default::default()
        }
    }

    #[test]
    fn automatic_panel_needs_permission_and_data_for_the_current_picture() {
        let mut details = Details::default();
        assert!(!details.wants_read(false));
        assert!(details.wants_read(true));
        assert!(!details.visible(true));
        details.result = Some(Ok(None));
        assert!(!details.visible(true));
        details.result = Some(Err("unavailable"));
        assert!(!details.visible(true));
        details.result = Some(Ok(Some(sample())));
        assert!(details.visible(true));
        assert!(!details.visible(false));
        details.close();
        assert!(!details.wants_read(true) && !details.visible(true));
        details.reset();
        assert!(details.wants_read(true) && !details.visible(true));
        details.result = Some(Ok(Some(sample())));
        details.auto_changed();
        assert!(!details.visible(true) && details.exif().is_none());
        details.open = true;
        assert!(details.visible(false));
    }

    #[test]
    fn copy_exif_uses_only_present_photo_fields_in_display_order() {
        let photo = sample();
        let all = clipboard_text(&photo, None).unwrap();
        let lines = all.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(": 35 mm prime"));
        assert!(lines[1].ends_with(": 400"));
        assert_eq!(clipboard_text(&photo, Some("ISO")).as_deref(), Some("400"));
        assert!(clipboard_text(&photo, Some("位置")).is_none());
        assert!(clipboard_text(&PhotoInfo::default(), None).is_none());
    }

    #[test]
    fn changing_photo_keeps_panel_open_and_forgets_the_previous_result() {
        let mut details = Details {
            open: true,
            requested: true,
            result: Some(Ok(Some(PhotoInfo {
                iso: Some("400".into()),
                ..Default::default()
            }))),
            ..Default::default()
        };
        details.reset();
        assert!(details.open);
        assert!(details.result.is_none() && details.pending.is_none() && !details.requested);
    }
}
