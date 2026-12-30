use super::view::{row, text};
use super::*;
use xfm_platform::{FileIconKind, PinnedHandler};

#[derive(Default)]
pub(super) struct Picker {
    pub(super) found: Vec<PinnedHandler>,
    loading: Option<gpui::Task<()>>,
}

pub(in crate::settings::menu) fn icon(ws: &Workspace, handler: PinnedHandler) -> Option<gpui::Img> {
    if ws.desktop.view.hide_menu_icons {
        return None;
    }
    ws.shell_icons
        .get(&FileIconKind::MenuExtension(handler))
        .map(|image| gpui::img(image).size(px(16.)))
}

fn toggle(order: &[String], source: &str) -> Option<Vec<String>> {
    layout::source_handler(source)?;
    let mut ids = layout::order(order);
    if let Some(i) = ids.iter().position(|id| id == source) {
        ids.remove(i);
    } else {
        let index = ids
            .iter()
            .position(|s| layout::extension_name(s).and_then(layout::provider) == Some(source))
            .or_else(|| {
                ids.iter()
                    .position(|s| matches!(s.as_str(), "more" | "win:inline"))
            })
            .unwrap_or(ids.len());
        ids.insert(index, source.to_owned());
        ids = layout::order(&ids);
    }
    (ids.len() <= layout::LIMIT).then_some(ids)
}

impl Settings {
    pub(in crate::settings::menu) fn begin_native(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let platform = owner.read(cx).browser.platform.clone();
        let job = cx.background_spawn(async move { platform.registered_menu_extensions() });
        // 切换到其他编辑器或关闭设置时丢弃旧结果, 无常驻探测
        let task = cx.spawn(async move |weak, cx| {
            let found = job.await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(native) = &mut this.catalog.programs.native {
                    native.found = found;
                    native.loading = None;
                    cx.notify();
                }
            });
        });
        self.catalog.programs = State {
            native: Some(Box::new(Picker {
                found: Vec::new(),
                loading: Some(task),
            })),
            ..State::default()
        };
        cx.notify();
    }

    fn toggle_native(&mut self, source: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let ws = owner.read(cx);
        if ws.session_writer.is_none() || ws.windows_native_menu {
            return;
        }
        let Some(order) = toggle(&ws.menu_order, source) else {
            self.catalog.editor.limit = true;
            cx.notify();
            return;
        };
        self.catalog.editor.limit = false;
        self.catalog.editor.revision = self.catalog.editor.revision.wrapping_add(1);
        self.catalog.editor.at = None;
        self.apply(Change::MenuOrder(order), w, cx);
        self.locate_native(source, cx);
        cx.notify();
    }

    pub(super) fn native_panel(
        &self,
        ws: &Workspace,
        d: &Picker,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let mut panel = div().flex().flex_col().gap(px(6.));
        if d.loading.is_some() {
            panel = panel.child(text("正在识别已安装的应用...", p));
        } else {
            let mut entries = row();
            let mut count = 0;
            for &(source, name, handler) in layout::SOURCES {
                let pinned = ws.menu_order.iter().any(|s| s == source);
                if !pinned && !d.found.contains(&handler) {
                    continue;
                }
                count += 1;
                entries = entries.child(
                    row()
                        .child(
                            Checkbox::new(source)
                                .checked(pinned)
                                .disabled(ws.session_writer.is_none() || ws.windows_native_menu)
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.toggle_native(source, w, cx)
                                })),
                        )
                        .children(icon(ws, handler))
                        .child(name)
                        .when(!d.found.contains(&handler), |r| {
                            r.child(text("未检测到扩展", p))
                        })
                        .pr(px(14.)),
                );
            }
            panel = panel.child(if count == 0 {
                text("未检测到支持的原生扩展", p)
            } else {
                entries
            });
        }
        panel
            .child(text(
                "勾选后固定到主菜单, 子菜单由软件提供. 取消后恢复原有应用命令",
                p,
            ))
            .child(
                row()
                    .child(text("其他子菜单可从下方 Windows 列表添加", p))
                    .child(div().flex_1())
                    .child(
                        Button::new("legacy-apps")
                            .small()
                            .ghost()
                            .label(tr("应用命令"))
                            .on_click(
                                cx.listener(|this, _, w, cx| {
                                    this.program_begin(false, None, w, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("done-native")
                            .small()
                            .primary()
                            .label(tr("完成"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.catalog.programs = State::default();
                                cx.notify()
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_native_entry_keeps_order_inline_and_old_commands() {
        let old = ["open", "app:1", "branch:Bandizip", "win:inline", "app:2"].map(str::to_owned);
        let first = toggle(&old, "source:bandizip").unwrap();
        assert_eq!(
            &first[..5],
            ["open", "app:1", "source:bandizip", "win:inline", "app:2"]
        );
        let second = toggle(&first, "source:bandizip").unwrap();
        assert_eq!(&second[..4], ["open", "app:1", "win:inline", "app:2"]);
        assert!(toggle(&old, "source:unknown").is_none());
    }

    #[test]
    fn only_matching_default_group_yields_to_native() {
        let mut c = Command::presets(std::path::Path::new("Bandizip.exe"), "a").remove(0);
        let order = ["source:bandizip".to_owned()];
        assert!(!layout::replaced_preset(&c, &[]));
        assert!(layout::replaced_preset(&c, &order));
        c.pinned = true;
        assert!(!layout::replaced_preset(&c, &order));
        c.pinned = false;
        c.group = "Custom".into();
        assert!(!layout::replaced_preset(&c, &order));
    }
}
