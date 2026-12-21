use super::*;
use gpui_component::input::Input;
use xfm_platform::menu_label_key as key;

#[cfg(windows)]
mod editor;
#[derive(Default)]
pub(super) struct Catalog {
    labels: Vec<String>,
    selected: Option<(bool, String)>,
    loading: bool,
    #[cfg(windows)]
    pub(super) decision: Option<String>,
    #[cfg(windows)]
    pub(super) detail: Option<String>,
    failed: bool,
    #[cfg(windows)]
    sample: String,
    #[cfg(windows)]
    editor: editor::Editor,
}

impl Catalog {
    pub(super) fn reset_selection(&mut self) {
        self.selected = None;
    }
}
impl Settings {
    #[cfg(windows)]
    pub(super) fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if self.catalog.loading {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let main = owner.read(cx);
        let tab = main.pane(main.active).tab();
        let platform = main.browser.platform.clone();
        let mut paths = vec![if tab.virtual_location() {
            main.home().to_owned()
        } else {
            tab.path().to_owned()
        }];
        if let Some(path) = tab.selection.paths().next() {
            paths.push(path.to_owned());
        }
        if let Some(list) = tab.visible() {
            // 只取一个当前类型的文件样本,不遍历大目录.
            let first_file = list
                .directory
                .entries
                .iter()
                .take(128)
                .find(|e| e.kind == xfm_core::Kind::File);
            if let Some(entry) = first_file
                && !paths.contains(&entry.path)
            {
                paths.push(entry.path.clone());
            }
        }
        self.catalog.sample = paths
            .iter()
            .skip(1)
            .filter_map(|p| p.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(", ");
        if let Ok(exe) = std::env::current_exe() {
            paths.push(exe);
        }
        let blocked = main.menu_health.ids();
        let mut labels = platform.recent_shell_labels();
        use crate::context_menu::windows::layout;
        labels.extend(
            layout::order(&owner.read(cx).menu_order)
                .iter()
                .filter(|s| *s != "|")
                .map(|id| layout::title(id)),
        );
        // 静态命令先显示, 即使系统扩展读取失败也可以管理
        self.catalog.labels.clone_from(&labels);
        self.catalog.loading = true;
        self.catalog.selected = None;
        let (tx, rx) = async_channel::bounded(1);
        let launched = std::thread::Builder::new()
            .name("xfm-menu-catalog".into())
            .spawn(move || {
                let _ = tx.try_send(platform.shell_labels(paths, blocked));
            });
        if launched.is_err() {
            self.catalog.loading = false;
            self.catalog.failed = true;
            cx.notify();
            return;
        }
        cx.spawn(async move |weak, cx| {
            let result = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                this.catalog.loading = false;
                this.catalog.failed = true;
                if let Ok(Ok(names)) = result {
                    this.catalog.failed = names.is_empty();
                    labels.extend(names);
                }
                let mut seen = std::collections::HashSet::new();
                labels.retain(|text| seen.insert(key(text)));
                this.catalog.labels = labels;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    pub(super) fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade() {
            self.catalog.labels = owner.read(cx).mac_menu_labels();
            self.catalog.selected = None;
            cx.notify();
        }
    }

    fn transfer(
        &mut self,
        hidden: bool,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut saved = owner.read(cx).hidden_native_menu_items.clone();
        let name = key(&label);
        if name.is_empty() {
            return;
        }
        saved.retain(|item| key(item) != name);
        if !hidden {
            saved.push(label.clone());
        }
        if !self.catalog.labels.iter().any(|item| key(item) == name) {
            self.catalog.labels.push(label);
        }
        self.catalog.selected = None;
        self.apply(Change::HiddenNativeMenuItems(saved), window, cx);
    }

    fn menu_column(
        &self,
        hidden: bool,
        labels: Vec<String>,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let title = if hidden {
            xfm_core::tr("已隐藏")
        } else {
            xfm_core::tr("可用菜单项")
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(theme::GAP)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{title} ({})", labels.len())),
            )
            .child(
                div()
                    .id(("menu-list", usize::from(hidden)))
                    .h(px(260.))
                    .overflow_y_scroll()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .border_1()
                    .border_color(p.border)
                    .bg(p.canvas)
                    .rounded(theme::RADIUS)
                    .when(labels.is_empty(), |list| {
                        list.child(div().p(theme::INSET).text_color(p.muted).child(if hidden {
                            xfm_core::tr("尚未隐藏菜单项")
                        } else if self.catalog.loading {
                            xfm_core::tr("正在读取系统菜单")
                        } else {
                            xfm_core::tr("暂无可用项")
                        }))
                    })
                    .children(labels.into_iter().enumerate().map(|(i, label)| {
                        let selected = self
                            .catalog
                            .selected
                            .as_ref()
                            .is_some_and(|(side, name)| *side == hidden && *name == label);
                        div()
                            .id((
                                if hidden {
                                    "hidden-label"
                                } else {
                                    "visible-label"
                                },
                                i,
                            ))
                            .min_h(theme::ROW)
                            .py(px(3.))
                            .flex()
                            .items_center()
                            .px(px(7.))
                            .cursor_pointer()
                            .when(selected, |item| item.bg(p.selected).text_color(p.accent))
                            .when(!selected, |item| item.hover(|style| style.bg(p.hover)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .child(label.clone()),
                            )
                            .on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    if event.click_count() == 2 {
                                        this.transfer(hidden, label.clone(), window, cx);
                                    } else {
                                        this.catalog.selected = Some((hidden, label.clone()));
                                        cx.notify();
                                    }
                                },
                            ))
                    })),
            )
    }

    pub(super) fn menu_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        #[cfg(windows)]
        {
            self.edit_layout(p, cx)
        }
        #[cfg(not(windows))]
        {
            self.visibility(p, cx)
        }
    }
    fn visibility(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let hidden = owner.read(cx).hidden_native_menu_items.clone();
        let keys = hidden
            .iter()
            .map(|s| key(s))
            .collect::<std::collections::HashSet<_>>();
        let available = self
            .catalog
            .labels
            .iter()
            .filter(|s| !keys.contains(&key(s)))
            .filter(|s| {
                #[cfg(windows)]
                {
                    !s.starts_with("XFM - ") && !crate::context_menu::windows::layout::builtin(s)
                }
                #[cfg(not(windows))]
                {
                    let _ = s;
                    true
                }
            })
            .cloned()
            .collect();
        let buttons = div()
            .flex()
            .flex_col()
            .gap(theme::GAP)
            .children([false, true].map(|side| {
                Button::new(if side { "menu-restore" } else { "menu-hide" })
                    .small()
                    .outline()
                    .child(crate::icons::icon(if side { "back" } else { "forward" }))
                    .tooltip(if side {
                        xfm_core::tr("恢复选中项")
                    } else {
                        xfm_core::tr("隐藏选中项")
                    })
                    .disabled(self.catalog.selected.as_ref().is_none_or(|v| v.0 != side))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some((hidden, label)) = this.catalog.selected.clone()
                            && hidden == side
                        {
                            this.transfer(hidden, label, window, cx);
                        }
                    }))
            }));
        div()
            .flex()
            .flex_col()
            .p(theme::INSET)
            .gap(theme::INSET)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(p.muted)
                            .child(xfm_core::tr(
                                "点击箭头或双击移动菜单项, 右侧项目仅在 XFM 中隐藏, 修改立即保存",
                            )),
                    )
                    .child(
                        Button::new("sync-shell")
                            .small()
                            .flex_shrink_0()
                            .outline()
                            .label(xfm_core::tr("重新读取"))
                            .disabled(self.catalog.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx))),
                    ),
            )
            .map(|d| {
                #[cfg(windows)]
                let d = d.child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(p.muted)
                        .whitespace_normal()
                        .child(if self.catalog.sample.is_empty() {
                            xfm_core::tr("系统菜单采样包含当前目录和 XFM").to_owned()
                        } else {
                            format!(
                                "{} · {}",
                                xfm_core::tr("系统菜单采样包含当前目录和 XFM"),
                                self.catalog.sample
                            )
                        }),
                );
                d
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(self.menu_column(false, available, p, cx))
                    .child(buttons)
                    .child(self.menu_column(true, hidden, p, cx)),
            )
            .child(
                div()
                    .text_color(if self.catalog.failed {
                        p.error
                    } else {
                        p.muted
                    })
                    .text_size(theme::SMALL_TEXT)
                    .child(if self.catalog.failed {
                        xfm_core::tr("部分菜单读取失败, 请重新读取或按名称补充")
                    } else if cfg!(windows) {
                        xfm_core::tr("包含 XFM 命令和 Windows 菜单项, 可选中文件后重新读取系统菜单")
                    } else {
                        xfm_core::tr("包含 AppKit 菜单命令和最近打开的应用列表, 可按名称补充")
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::GAP)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.hidden_menu_input).small()),
                    )
                    .child(
                        Button::new("manual-hide")
                            .small()
                            .outline()
                            .label(xfm_core::tr("按名称隐藏"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let label =
                                    this.hidden_menu_input.read(cx).value().trim().to_owned();
                                this.transfer(false, label, window, cx);
                                this.hidden_menu_input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            })),
                    ),
            )
    }
}
