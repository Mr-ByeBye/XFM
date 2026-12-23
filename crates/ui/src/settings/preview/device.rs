use super::*;
impl Settings {
    pub(super) fn device_settings(
        &self,
        prefs: PreviewSettings,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let current = prefs.device;
        let owner = cx.weak_entity();
        let modes = [
            (NetworkMode::Off, tr("仅显示属性")),
            (NetworkMode::Common, tr("常用文件")),
            (NetworkMode::All, tr("全部支持的文件")),
        ];
        let label = modes
            .iter()
            .find(|(m, _)| *m == current.mode)
            .map_or(modes[0].1, |v| v.1);
        let mode = Button::new("device-mode")
            .small()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                for (mode, label) in modes {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(current.mode == mode)
                            .on_click(move |_, w, cx| {
                                let _ = owner.update(cx, |v, cx| {
                                    let mut next = prefs;
                                    next.device.mode = mode;
                                    v.apply(Change::Preview(next), w, cx);
                                });
                            }),
                    );
                }
                menu
            });
        let mut view = div().child(setting_row(
            tr("自动预览设备文件"),
            tr("适用于固定窗格, 独立窗口按需读取, 预览可能暂存到电脑"),
            p,
            mode,
        ));
        for (id, label, note, value) in [
            (
                "device-folders",
                "设备图片文件夹",
                "自动预览当前层图片, 关闭自动预览后仅手动加载",
                current.folders,
            ),
            (
                "device-thumbs",
                "优先使用设备缩略图",
                "没有缩略图时按自动暂存上限读取原图",
                current.thumbnails,
            ),
            (
                "device-detach",
                "断开时清理缓存",
                "移除离线设备的预览副本",
                current.clear_disconnect,
            ),
            (
                "device-close",
                "切换时清理缓存",
                "切换预览项目时释放缓存, 关闭窗口后始终清理",
                current.clear_close,
            ),
        ] {
            view = view.child(divider(p)).child(child_setting(
                tr(label),
                tr(note),
                p,
                Switch::new(id).small().checked(value).on_click(cx.listener(
                    move |this, value, w, cx| {
                        let mut next = prefs;
                        match id {
                            "device-folders" => next.device.folders = *value,
                            "device-thumbs" => next.device.thumbnails = *value,
                            "device-detach" => next.device.clear_disconnect = *value,
                            _ => next.device.clear_close = *value,
                        }
                        this.apply(Change::Preview(next), w, cx)
                    },
                )),
            ));
        }
        for (id, label, note, n, unit, choices) in [
            (
                "device-limit",
                "自动暂存上限",
                "超过上限时点击加载, 不限制复制",
                current.limit_mib,
                "MiB",
                &[8, 32, 64, 128, 256, 512, 1024][..],
            ),
            (
                "device-delay",
                "设备预览延迟",
                "停止切换后再读取",
                current.delay_ms,
                "ms",
                &[0, 100, 200, 400, 800],
            ),
            (
                "device-cache",
                "设备预览缓存",
                "每个窗口可复用的临时文件, 0 为不缓存, 当前预览另计",
                current.cache_mib,
                "MiB",
                &[0, 64, 128, 256, 512, 1024, 2048, 4096],
            ),
        ] {
            let owner = cx.weak_entity();
            let button = Button::new(id)
                .small()
                .label(format!("{n} {unit}"))
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                    for &value in choices {
                        let owner = owner.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("{value} {unit}"))
                                .checked(n == value)
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |v, cx| {
                                        let mut next = prefs;
                                        match id {
                                            "device-limit" => next.device.limit_mib = value,
                                            "device-delay" => next.device.delay_ms = value,
                                            _ => next.device.cache_mib = value,
                                        }
                                        v.apply(Change::Preview(next), w, cx);
                                    });
                                }),
                        );
                    }
                    menu
                });
            view = view
                .child(divider(p))
                .child(child_setting(tr(label), tr(note), p, button));
        }
        view
    }
}
