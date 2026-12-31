//! 切换预设只修改显示方式的快捷键, 自定义方案仍沿用快捷键页的冲突检查.
use super::*;
use crate::commands::{shortcuts, views};
use xfm_core::{ViewKeys, tr};

impl Settings {
    pub(crate) fn view_key_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        let desktop = &main.desktop;
        let mode = desktop.view_keys;
        let modes = [
            ViewKeys::Shift,
            ViewKeys::Alt,
            ViewKeys::Off,
            ViewKeys::Custom,
        ];
        let zoom = div().child(setting_row(
            tr("Ctrl+滚轮缩放图标"),
            tr("仅缩放鼠标所在栏的图标, 保持当前显示方式"),
            p,
            Switch::new("zoom-file-icons")
                .small()
                .checked(desktop.view_zoom_wheel)
                .on_click(cx.listener(|this, enabled, w, cx| {
                    this.apply(Change::ZoomWheel(*enabled), w, cx);
                })),
        ));
        #[cfg(target_os = "macos")]
        let presets = ["Ctrl+Option", "Ctrl+Command"];
        #[cfg(windows)]
        let presets = ["Ctrl+Shift", "Ctrl+Alt"];
        let resolved = views::resolve(
            &shortcuts::catalog(),
            desktop,
            &main.workspaces,
            cx.keyboard_mapper().as_ref(),
        );
        zoom.child(divider(p))
            .child(radio_row(
                tr("显示方式快捷键"),
                if matches!(mode, ViewKeys::Shift | ViewKeys::Alt) {
                    tr("1-8 切换显示方式, 9 恢复当前视图的标准大小, 0 切换到照片流")
                } else {
                    ""
                },
                p,
                RadioGroup::horizontal("view-key-scheme")
                    .children([presets[0], presets[1], tr("不启用"), tr("自定义")])
                    .selected_index(modes.iter().position(|item| *item == mode))
                    .on_click(cx.listener(move |this, index, w, cx| {
                        if let Some(next) = modes.get(*index) {
                            this.keys = Default::default();
                            this.apply(Change::ViewKeys(*next), w, cx);
                        }
                    })),
            ))
            .children(resolved.skipped.into_iter().map(|message| {
                div()
                    .px(theme::INSET)
                    .pb(theme::INSET)
                    .whitespace_normal()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.error)
                    .child(message)
            }))
            .when(cfg!(target_os = "macos") || mode == ViewKeys::Custom, |d| {
                d.child(self.key_rows(true, p, cx))
            })
    }
}
