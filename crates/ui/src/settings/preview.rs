use super::*;
#[cfg(windows)]
mod device;

mod thumbnails;
use crate::commands::shortcuts::{display, preview_keys};
use xfm_core::{NetworkMode, PreviewSettings, tr};

impl Settings {
    pub(super) fn preview_settings(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let prefs = &owner.read(cx).desktop;
        let preview = prefs.preview;
        let mode_hint = match preview_keys(&prefs.shortcuts) {
            ["space", "shift-space"] => {
                tr("默认按空格预览, Shift+空格临时使用另一种方式").to_owned()
            }
            keys => xfm_core::i18n::render("默认方式 {} | 另一种方式 {}", &keys.map(display)),
        };
        let wheel_hint = if preview.wheel_zoom {
            tr("独立窗口和固定预览中, Ctrl+滚轮切换图片")
        } else {
            tr("独立窗口和固定预览中, Ctrl+滚轮缩放图片")
        };
        div()
            .child(self.section(Group::Images, p, cx, || {
                div()
                    .child(setting_row(
                        tr("启用快速预览"),
                        tr("关闭后释放两组预览快捷键, 仍可从工具栏打开预览窗格"),
                        p,
                        Switch::new("quick-preview")
                            .small()
                            .checked(prefs.quick_preview)
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.apply(Change::QuickPreview(*checked), window, cx)
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        tr("默认预览方式"),
                        mode_hint,
                        p,
                        RadioGroup::horizontal("preview-mode")
                            .children([tr("独立窗口"), tr("预览窗格")])
                            .selected_index(Some(usize::from(preview.prefer_pane)))
                            .on_click(cx.listener(move |this, index, window, cx| {
                                this.apply(
                                    Change::Preview(PreviewSettings {
                                        prefer_pane: *index == 1,
                                        ..preview
                                    }),
                                    window,
                                    cx,
                                )
                            })),
                    ))
                    .map(|rows| {
                        #[cfg(target_os = "macos")]
                        let rows = rows
                            .child(divider(p))
                            .child(self.mac_preview_engine(preview, p, cx));
                        rows
                    })
                    .child(divider(p))
                    .child(setting_row(
                        tr("图片滚轮操作"),
                        wheel_hint,
                        p,
                        RadioGroup::horizontal("preview-wheel")
                            .children([tr("切换图片"), tr("缩放图片")])
                            .selected_index(Some(usize::from(preview.wheel_zoom)))
                            .on_click(cx.listener(move |this, index, window, cx| {
                                this.apply(
                                    Change::Preview(PreviewSettings {
                                        wheel_zoom: *index == 1,
                                        ..preview
                                    }),
                                    window,
                                    cx,
                                )
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        tr("自动调整预览窗口大小"),
                        tr("首次按内容调整, 以后优先恢复上次的位置和大小"),
                        p,
                        Switch::new("preview-auto-size")
                            .small()
                            .checked(preview.auto_size)
                            .on_click(cx.listener(move |this, checked, window, cx| {
                                this.apply(
                                    Change::Preview(PreviewSettings {
                                        auto_size: *checked,
                                        ..preview
                                    }),
                                    window,
                                    cx,
                                )
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        tr("透明背景棋盘格"),
                        tr("在图片的透明区域显示棋盘格, 便于辨认边缘"),
                        p,
                        Switch::new("preview-checkerboard")
                            .small()
                            .checked(preview.checkerboard)
                            .on_click(cx.listener(move |this, checked, window, cx| {
                                this.apply(
                                    Change::Preview(PreviewSettings {
                                        checkerboard: *checked,
                                        ..preview
                                    }),
                                    window,
                                    cx,
                                )
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        tr("自动显示 EXIF 拍摄信息"),
                        tr("独立窗口和固定窗格中仅在单张图片有拍摄信息时显示, 点击字段可复制"),
                        p,
                        Switch::new("preview-auto-exif")
                            .small()
                            .checked(preview.auto_exif)
                            .on_click(cx.listener(move |this, checked, window, cx| {
                                this.apply(
                                    Change::Preview(PreviewSettings {
                                        auto_exif: *checked,
                                        ..preview
                                    }),
                                    window,
                                    cx,
                                )
                            })),
                    ))
                    .child(divider(p))
                    .child(setting_row(
                        tr("自动显示音视频 MediaInfo"),
                        tr("预览就绪后读取本地音视频参数, 按 I 查看详情"),
                        p,
                        Switch::new("preview-auto-mediainfo")
                            .small()
                            .checked(preview.auto_media_info)
                            .on_click(cx.listener(move |this, checked, window, cx| {
                                this.apply(
                                    Change::Preview(PreviewSettings {
                                        auto_media_info: *checked,
                                        ..preview
                                    }),
                                    window,
                                    cx,
                                )
                            })),
                    ))
            }))
            .child(self.section(Group::Pane, p, cx, || {
                self.position_row(
                    true,
                    owner.read(cx).toolbar_settings.preview_pane.position,
                    p,
                    cx,
                )
            }))
            .map(|d| {
                #[cfg(windows)]
                let d = d.child(self.section(Group::DevicePreview, p, cx, || {
                    self.device_settings(preview, p, cx)
                }));
                d.child(self.section(Group::Limits, p, cx, || {
                    self.network_preferences(preview, p, cx)
                }))
                .child(self.section(Group::Cache, p, cx, || {
                    self.thumbnail_settings(preview, p, cx)
                }))
            })
            .child(self.section(Group::Numbers, p, cx, || {
                div()
                    .child(self.view_switch(
                        tr("文档显示行号"),
                        tr("用于纯文本, 日志, Markdown 排版和 Office 提取的文本"),
                        visibility::OptionKey::DocumentNumbers,
                        prefs.view.document_line_numbers,
                        p,
                        cx,
                    ))
                    .child(divider(p))
                    .child(self.view_switch(
                        tr("代码显示行号"),
                        tr("用于源代码, 配置文件和 Markdown 源码"),
                        visibility::OptionKey::CodeNumbers,
                        prefs.view.code_line_numbers,
                        p,
                        cx,
                    ))
                    .child(divider(p))
                    .child(self.view_switch(
                        tr("十六进制显示行号"),
                        tr("在偏移地址左侧显示行号, 每行字节数随窗口宽度调整"),
                        visibility::OptionKey::HexNumbers,
                        prefs.view.hex_line_numbers,
                        p,
                        cx,
                    ))
            }))
    }
    #[cfg(target_os = "macos")]
    fn mac_preview_engine(&self, preview: PreviewSettings, p: Palette, cx: &Context<Self>) -> Div {
        use xfm_core::MacPreviewEngine::{Smart, System, Xfm};
        let (selected, hint) = match preview.mac_engine {
            Smart => (
                0,
                tr("图片和音视频使用 XFM, PDF 和 Office 优先使用 Quick Look"),
            ),
            System => (1, tr("独立窗口使用系统界面, 固定窗格内嵌 Quick Look")),
            Xfm => (2, tr("保留 XFM 工具栏和信息面板, 必要时内嵌 Quick Look")),
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::GAP)
            .p(theme::INSET)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("预览引擎")),
                    )
                    .child(
                        RadioGroup::horizontal("mac-preview-engine")
                            .children([tr("智能选择"), tr("系统 Quick Look"), tr("XFM 内置")])
                            .selected_index(Some(selected))
                            .on_click(cx.listener(move |this, index, window, cx| {
                                if let Some(&mac_engine) = [Smart, System, Xfm].get(*index)
                                    && mac_engine != preview.mac_engine
                                {
                                    this.apply(
                                        Change::Preview(PreviewSettings {
                                            mac_engine,
                                            ..preview
                                        }),
                                        window,
                                        cx,
                                    );
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(hint),
            )
    }

    fn network_preferences(&self, preview: PreviewSettings, p: Palette, cx: &Context<Self>) -> Div {
        let network = preview.network;
        let auto_files = network.mode != NetworkMode::Off;
        let owner = cx.weak_entity();
        let choices = [
            (NetworkMode::Off, tr("仅显示属性")),
            (NetworkMode::Common, tr("常用文件")),
            (NetworkMode::All, tr("全部支持的文件")),
        ];
        let mode = choices
            .iter()
            .find(|(m, _)| *m == network.mode)
            .map_or(choices[0].1, |c| c.1);
        let button = Button::new("preview-network-mode")
            .small()
            .label(mode)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                for (mode, label) in choices {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(network.mode == mode)
                            .on_click(move |_, win, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    let mut changed = preview;
                                    changed.network.mode = mode;
                                    this.apply(Change::Preview(changed), win, cx);
                                });
                            }),
                    );
                }
                menu
            });
        let value_menu = |limit: bool| {
            let owner = cx.weak_entity();
            let (id, unit, items, selected): (_, _, &'static [u32], _) = if limit {
                (
                    "preview-network-limit",
                    "MiB",
                    &[8, 16, 32, 64, 128],
                    network.limit_mib,
                )
            } else {
                (
                    "preview-network-delay",
                    "ms",
                    &[150, 300, 500, 800],
                    network.delay_ms,
                )
            };
            Button::new(id)
                .small()
                .label(format!("{selected} {unit}"))
                .dropdown_caret(true)
                .disabled(!auto_files && !preview.network_folders)
                .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                    for &value in items {
                        let owner = owner.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("{value} {unit}"))
                                .checked(value == selected)
                                .on_click(move |_, win, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        let mut changed = preview;
                                        if limit {
                                            changed.network.limit_mib = value;
                                        } else {
                                            changed.network.delay_ms = value;
                                        }
                                        this.apply(Change::Preview(changed), win, cx);
                                    });
                                }),
                        );
                    }
                    menu
                })
        };
        div()
            .child(setting_row(
                tr("网络文件预览"),
                tr("常用文件包括图片, 文本和 PDF, 全部还包括 Office 和压缩包目录"),
                p,
                button,
            ))
            .child(divider(p))
            .child(child_setting(
                tr("自动加载网络文件夹瀑布流"),
                tr("仅加载当前层的可见图片, 每张受下方大小上限限制, 关闭后可手动加载"),
                p,
                Switch::new("preview-network-folders")
                    .small()
                    .checked(preview.network_folders)
                    .on_click(cx.listener(move |this, checked, window, cx| {
                        let mut changed = preview;
                        changed.network_folders = *checked;
                        this.apply(Change::Preview(changed), window, cx)
                    })),
            ))
            .child(divider(p))
            .child(child_setting(
                tr("网络自动预览上限"),
                tr("超过上限可手动加载, 仍受各格式读取限制"),
                p,
                value_menu(true),
            ))
            .child(divider(p))
            .child(child_setting(
                tr("网络自动加载延迟"),
                tr("选中后稍等再加载, 快速浏览时跳过途中项目"),
                p,
                value_menu(false),
            ))
            .child(divider(p))
            .child(child_setting(
                tr("预读相邻网络图片"),
                tr("提前解码同目录的小型图片, 会增加网络流量"),
                p,
                Switch::new("preview-network-prefetch")
                    .small()
                    .disabled(!auto_files)
                    .checked(auto_files && network.prefetch)
                    .on_click(cx.listener(move |this, checked, window, cx| {
                        let mut changed = preview;
                        changed.network.prefetch = *checked;
                        this.apply(Change::Preview(changed), window, cx)
                    })),
            ))
    }
}
