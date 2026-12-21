use super::*;

#[derive(Clone, Copy)]
enum Kind {
    Shared,
    Pane,
    Window,
    Disk,
}
impl Settings {
    pub(super) fn thumbnail_settings(
        &self,
        preview: PreviewSettings,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let cfg = preview.thumbnails.bounded();
        let store = self.owner.upgrade().map(|o| o.read(cx).thumbnails.clone());
        let error = store.as_ref().is_some_and(|store| store.disk_error());
        let memory = |kind: Kind| {
            let (id, choices, selected): (_, &'static [u32], _) = match kind {
                Kind::Shared => (
                    "shared-thumb-budget",
                    &[0, 8, 16, 32, 64, 128, 256],
                    cfg.memory_mib,
                ),
                Kind::Pane => (
                    "pane-thumb-budget",
                    &[16, 32, 64, 96, 128, 192, 256],
                    cfg.pane_mib,
                ),
                Kind::Window => (
                    "window-thumb-budget",
                    &[32, 64, 96, 128, 192, 256, 384, 512],
                    cfg.window_mib,
                ),
                Kind::Disk => (
                    "disk-thumb-budget",
                    &[64, 128, 256, 512, 1024, 2048, 4096],
                    cfg.disk_mib,
                ),
            };
            let owner = cx.weak_entity();
            let label = |v| {
                if v == 0 {
                    tr("关闭").to_owned()
                } else {
                    format!("{v} MiB")
                }
            };
            Button::new(id)
                .small()
                .label(label(selected))
                .dropdown_caret(true)
                .disabled(matches!(kind, Kind::Disk) && !cfg.disk)
                .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut m, _, _| {
                    for &v in choices {
                        let owner = owner.clone();
                        m = m.item(
                            PopupMenuItem::new(label(v))
                                .checked(v == selected)
                                .on_click(move |_, win, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        let mut next = preview;
                                        match kind {
                                            Kind::Shared => next.thumbnails.memory_mib = v,
                                            Kind::Pane => next.thumbnails.pane_mib = v,
                                            Kind::Window => next.thumbnails.window_mib = v,
                                            Kind::Disk => next.thumbnails.disk_mib = v,
                                        }
                                        this.thumbnail_notice = None;
                                        this.apply(Change::Preview(next), win, cx);
                                    });
                                }),
                        );
                    }
                    m
                })
        };
        let switch = |disk: bool| {
            let (id, on) = if disk {
                ("thumbnail-disk", cfg.disk)
            } else {
                ("thumbnail-network", cfg.network)
            };
            Switch::new(id).small().checked(on).on_click(cx.listener(
                move |this, checked, win, cx| {
                    let mut next = preview;
                    if disk {
                        next.thumbnails.disk = *checked;
                    } else {
                        next.thumbnails.network = *checked;
                    }
                    this.thumbnail_notice = None;
                    this.apply(Change::Preview(next), win, cx);
                },
            ))
        };
        let hint = if error {
            "磁盘缓存不可用, 请检查配置目录权限和剩余空间"
        } else {
            self.thumbnail_notice
                .unwrap_or("清除共享内存与磁盘缩略图, 不影响原文件和搜索索引")
        };
        let clear = Button::new("clear-thumbnails")
            .small()
            .label(tr("清理缩略图缓存"))
            .disabled(self.thumbnail_notice == Some("正在清理..."))
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(store) = store.clone() else { return };
                this.thumbnail_notice = Some("正在清理...");
                cx.notify();
                cx.spawn(async move |weak, cx| {
                    let ok = store.clear().await;
                    let _ = weak.update(cx, |this, cx| {
                        this.thumbnail_notice = Some(if ok {
                            "缩略图缓存已清理, 正在显示的图片保留至关闭"
                        } else {
                            "共享内存已清理, 磁盘缓存清理失败"
                        });
                        cx.notify();
                    });
                })
                .detach();
            }));
        div()
            .child(divider(p))
            .child(setting_row(
                tr("共享缩略图内存"),
                tr("文件列表和两种预览共用, 关闭后仍保留当前画面"),
                p,
                memory(Kind::Shared),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("固定窗格缩略图内存"),
                tr("每个窗格可保留的缩略图像素上限"),
                p,
                memory(Kind::Pane),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("独立窗口缩略图内存"),
                tr("每个独立窗口可保留的缩略图像素上限"),
                p,
                memory(Kind::Window),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("磁盘缩略图缓存"),
                tr("在配置目录的 thumbs-v1 中保存缩略图, 关闭后可手动清理"),
                p,
                switch(true),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("磁盘缓存上限"),
                tr("超出上限时自动清理较早写入的缩略图"),
                p,
                memory(Kind::Disk),
            ))
            .child(divider(p))
            .child(setting_row(
                tr("缓存网络图片缩略图"),
                tr("允许共享网络缩略图, 开启磁盘缓存时也会保存到本机"),
                p,
                switch(false),
            ))
            .child(divider(p))
            .child(setting_row(tr("缩略图缓存"), tr(hint), p, clear))
    }
}
