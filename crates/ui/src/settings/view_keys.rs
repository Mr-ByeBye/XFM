//! 切换预设只修改显示方式的快捷键, 自定义方案仍沿用快捷键页的冲突检查.
use super::*;
use crate::commands::{shortcuts, views};
use xfm_core::{ViewKeys, tr};

impl Settings {
    pub(super) fn view_key_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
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
        let resolved = views::resolve(
            &shortcuts::catalog(),
            desktop,
            &main.workspaces,
            cx.keyboard_mapper().as_ref(),
        );
        div()
            .child(setting_row(
                tr("Ctrl+滚轮缩放图标"),
                tr("仅缩放鼠标所在栏的图标, 保持当前显示方式"),
                p,
                Switch::new("zoom-file-icons")
                    .small()
                    .checked(desktop.view_zoom_wheel)
                    .on_click(cx.listener(|this, enabled, w, cx| {
                        this.apply(Change::ZoomWheel(*enabled), w, cx);
                    })),
            ))
            .child(divider(p))
            .child(
                setting_group(tr("显示方式快捷键"))
                    .child(
                        RadioGroup::horizontal("view-key-scheme")
                            .w_full()
                            .flex_none()
                            .children(["Ctrl+Shift", "Ctrl+Alt", tr("不启用"), tr("自定义")])
                            .selected_index(modes.iter().position(|item| *item == mode))
                            .on_click(cx.listener(move |this, index, w, cx| {
                                if let Some(next) = modes.get(*index) {
                                    this.keys = Default::default();
                                    this.apply(Change::ViewKeys(*next), w, cx);
                                }
                            })),
                    )
                    .when(matches!(mode, ViewKeys::Shift | ViewKeys::Alt), |d| {
                        d.child(
                            div()
                                .whitespace_normal()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(p.muted)
                                .child(tr(
                                    "1-8 切换显示方式, 9 恢复当前视图的标准大小, 0 切换到照片流",
                                )),
                        )
                    })
                    .children(resolved.skipped.into_iter().map(|message| {
                        div()
                            .whitespace_normal()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.error)
                            .child(message)
                    })),
            )
            .when(mode == ViewKeys::Custom, |d| {
                d.child(self.key_rows(true, p, cx))
            })
    }
}
