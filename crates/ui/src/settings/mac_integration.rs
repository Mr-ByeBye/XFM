use super::*;
use xfm_platform::FolderHandler;
type FolderSwitch = (
    &'static str,
    &'static str,
    bool,
    fn(&mut xfm_core::ExternalFolders, bool),
);

#[derive(Default)]
pub(super) struct Editor {
    current: Option<FolderHandler>,
    xfm: bool,
    pub(super) busy: bool,
    error: Option<String>,
}

impl Settings {
    pub(super) fn sync_integration(&mut self, apply: bool, cx: &mut Context<Self>) {
        if self.integration.busy {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let platform = owner.read(cx).browser.platform.clone();
        let change = if apply {
            let Some(old) = self.integration.current.clone() else {
                return;
            };
            Some((old, self.integration.xfm))
        } else {
            None
        };
        self.integration.busy = true;
        self.integration.error = None;
        cx.notify();
        let job = cx.background_spawn(async move { platform.folder_handler(change) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |this, cx| {
                let edit = &mut this.integration;
                edit.busy = false;
                match result {
                    Ok(handler) => {
                        edit.xfm = handler.xfm();
                        edit.current = Some(handler);
                    }
                    Err(e) => {
                        edit.current = None;
                        edit.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn integration_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let main = owner.read(cx);
        div()
            .when(self.nav.shows(Group::System), |rows| {
                rows.child(self.folder_handler_controls(main, p, cx))
            })
            .when(self.nav.shows(Group::External), |rows| {
                rows.child(self.external_controls(main, p, cx))
            })
            .child(self.startup_controls(main, p, cx))
    }

    fn folder_handler_controls(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let edit = &self.integration;
        let current = edit.current.as_ref();
        let message = if edit.busy {
            xfm_core::tr("正在等待 macOS 响应...").to_owned()
        } else if let Some(actual) = current {
            if !actual.installed {
                xfm_core::tr("请先拖入应用程序, 再从 /Applications/XFM.app 启动").into()
            } else if actual.xfm() {
                xfm_core::tr("当前使用 XFM, 卸载前请恢复访达").into()
            } else if actual.finder() {
                xfm_core::tr("当前使用访达").into()
            } else {
                xfm_core::i18n::render(
                    "当前由其他应用处理, 已保留 {}",
                    &[format!("{}", actual.app.display())],
                )
            }
        } else {
            xfm_core::tr("未读取到系统设置").into()
        };
        let writable = !edit.busy
            && main.session_writer.is_some()
            && current.is_some_and(|s| s.installed && (s.finder() || s.xfm()));
        let changed = current.is_some_and(|s| s.xfm() != edit.xfm);
        div()
            .child(setting_row(
                xfm_core::tr("默认文件浏览器"),
                message,
                p,
                RadioGroup::horizontal("mac-folder-handler")
                    .children(
                        [xfm_core::tr("访达"), "XFM"]
                            .map(|label| Radio::new(label).label(label).small()),
                    )
                    .disabled(!writable)
                    .selected_index(
                        current
                            .filter(|s| s.finder() || s.xfm())
                            .map(|_| usize::from(edit.xfm)),
                    )
                    .on_click(cx.listener(|this, index, _, cx| {
                        this.integration.xfm = *index == 1;
                        cx.notify();
                    })),
            ))
            .child(setting_row(
                xfm_core::tr("应用到 macOS"),
                xfm_core::tr("仅对通过系统打开的普通文件夹生效, 桌面和打开/保存窗口保持不变"),
                p,
                div()
                    .flex()
                    .gap(theme::GAP)
                    .child(
                        Button::new("reload-handler")
                            .small()
                            .label(xfm_core::tr("刷新"))
                            .disabled(edit.busy)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.sync_integration(false, cx)),
                            ),
                    )
                    .child(
                        Button::new("apply-handler")
                            .small()
                            .primary()
                            .label(if edit.xfm {
                                xfm_core::tr("应用")
                            } else {
                                xfm_core::tr("恢复访达")
                            })
                            .disabled(!writable || !changed)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.sync_integration(true, cx)),
                            ),
                    ),
            ))
            .when_some(edit.error.as_ref(), |row, err| {
                row.child(div().p(theme::INSET).text_color(p.error).child(err.clone()))
            })
            .child(divider(p))
    }

    fn external_controls(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let mut rows = div();
        let opts = &main.desktop.view.external;
        let flags: [FolderSwitch; 3] = [
            (
                xfm_core::tr("外部目录在新标签页打开"),
                xfm_core::tr("关闭时使用当前页, 锁定页除外"),
                opts.new_tab,
                |o, v| o.new_tab = v,
            ),
            (
                xfm_core::tr("优先复用已打开的标签页"),
                xfm_core::tr("先检查首选面板, 再检查另一可见面板"),
                opts.reuse_tab,
                |o, v| o.reuse_tab = v,
            ),
            (
                xfm_core::tr("优先在当前活动面板打开"),
                xfm_core::tr("关闭时优先使用左侧或上方面板"),
                opts.active_pane,
                |o, v| o.active_pane = v,
            ),
        ];
        for (label, hint, checked, set) in flags {
            rows = rows.child(setting_row(
                label,
                hint,
                p,
                Switch::new(label)
                    .small()
                    .checked(checked)
                    .disabled(main.session_writer.is_none())
                    .on_click(cx.listener(move |this, value, w, cx| {
                        if let Some(main) = this.owner.upgrade() {
                            let mut opts = main.read(cx).desktop.view.external.clone();
                            set(&mut opts, *value);
                            this.apply(Change::External(opts), w, cx);
                        }
                    })),
            ));
        }
        rows
    }
}
