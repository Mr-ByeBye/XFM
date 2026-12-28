use super::*;
use crate::commands::{
    shortcuts::{self, Overrides, Shortcut, display},
    views,
};
use xfm_core::ViewKeys;

#[cfg(windows)]
const SUMMON: usize = usize::MAX;

#[derive(Default)]
pub(super) struct KeyEditor {
    recording: Option<(usize, Subscription)>,
    transfer: Option<Transfer>,
    error: Option<(usize, String)>,
}

impl KeyEditor {
    pub(super) fn capturing(&self) -> bool {
        self.recording.is_some()
    }
}

struct Transfer {
    index: usize,
    id: String,
    title: &'static str,
    value: String,
}
pub(super) fn key_matches(title: &str, raw: &str, display: &str, q: &str) -> bool {
    q.is_empty()
        || navigation::matches_text(title, q)
        || navigation::matches_text(raw, q)
        || navigation::matches_text(display, q)
        || (raw.ends_with("space")
            && navigation::matches_text(&display.replace("SPACE", xfm_core::tr("空格")), q))
}

impl Settings {
    pub(super) fn shortcuts(&self, entries: &[Shortcut], cx: &Context<Self>) -> Overrides {
        let Some(owner) = self.owner.upgrade() else {
            return Overrides::new();
        };
        let main = owner.read(cx);
        views::resolve(
            entries,
            &main.desktop,
            &main.workspaces,
            cx.keyboard_mapper().as_ref(),
        )
        .keys
    }

    fn save_key(
        &mut self,
        index: usize,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.assign_key(index, value, None, window, cx);
    }

    fn assign_key(
        &mut self,
        index: usize,
        value: String,
        authorized: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keys = KeyEditor::default();
        if let Some(owner) = self.owner.upgrade()
            && let Some(name) =
                shortcuts::workspace_conflict(&owner.read(cx).workspaces, None, &value)
        {
            self.keys = KeyEditor {
                recording: None,
                transfer: None,
                error: Some((
                    index,
                    xfm_core::i18n::render("已用于工作区 [{name}]", &[name.to_string()]),
                )),
            };
            cx.notify();
            return;
        }
        let entries = shortcuts::catalog();
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let main = owner.read(cx);
        let desktop = &main.desktop;
        #[cfg(windows)]
        let summon = index == SUMMON;
        #[cfg(not(windows))]
        let summon = false;
        #[cfg(windows)]
        if summon && value == "escape" {
            cx.notify();
            return;
        }
        #[cfg(windows)]
        if !summon && !value.is_empty() && desktop.view.external.summon == value {
            self.keys.error = Some((index, xfm_core::tr("已用于呼出 XFM").into()));
            cx.notify();
            return;
        }
        let Some(id) = entries
            .get(index)
            .map(|s| s.id.as_str())
            .or_else(|| summon.then_some("SummonWindow"))
        else {
            return;
        };
        let mut active = self.shortcuts(&entries, cx);
        let mut overrides = desktop.shortcuts.clone();
        let mut mode = desktop.view_keys;
        if let Some(other) = shortcuts::conflict(&entries, &active, id, &value) {
            if other.enabled(desktop.quick_preview, !desktop.view.hide_collection) {
                self.keys.error = Some((
                    index,
                    xfm_core::i18n::render(
                        "{} 已用于 [{}]",
                        &[display(&value), other.title.to_owned()],
                    ),
                ));
                cx.notify();
                return;
            }
            if authorized != Some(other.id.as_str()) {
                self.keys.transfer = Some(Transfer {
                    index,
                    id: other.id.clone(),
                    title: other.title,
                    value,
                });
                cx.notify();
                return;
            }
            // 显式清空原槽位,恢复功能时不会回退到默认组合并覆盖新绑定.
            overrides.insert(other.id.clone(), String::new());
            active.insert(other.id.clone(), String::new());
            if let Some(other) = shortcuts::conflict(&entries, &active, id, &value) {
                self.keys.error = Some((
                    index,
                    xfm_core::i18n::render("已用于 [{}]", &[other.title.to_string()]),
                ));
                cx.notify();
                return;
            }
        }
        #[cfg(windows)]
        if summon {
            let transferred = overrides != desktop.shortcuts;
            if let Err(err) = self.save_summon(value, cx) {
                self.keys.error = Some((index, err));
            } else if transferred {
                self.apply(Change::Shortcuts(overrides, mode), window, cx);
            }
            cx.notify();
            return;
        }
        let Some(spec) = entries.get(index) else {
            return;
        };

        if views::is_view(&spec.id) {
            if mode != ViewKeys::Custom {
                views::seed_custom(&mut overrides, &active);
            }
            mode = ViewKeys::Custom;
        }
        if value == spec.default {
            overrides.remove(&spec.id);
        } else {
            overrides.insert(spec.id.clone(), value);
        }
        self.keys = KeyEditor::default();
        self.apply(Change::Shortcuts(overrides, mode), window, cx);
    }

    #[cfg(windows)]
    pub(super) fn summon_controls(&self, value: &str, p: Palette, cx: &Context<Self>) -> Div {
        let recording = self
            .keys
            .recording
            .as_ref()
            .is_some_and(|(id, _)| *id == SUMMON);
        let error = self.keys.error.as_ref().filter(|(id, _)| *id == SUMMON);
        div()
            .child(setting_row(
                xfm_core::tr("呼出 XFM"),
                xfm_core::tr("运行时全局有效, 例如 Ctrl + Alt + E, Esc 取消录入"),
                p,
                div()
                    .flex()
                    .gap(theme::GAP)
                    .child(
                        Button::new("record-summon")
                            .outline()
                            .small()
                            .label(if recording {
                                xfm_core::tr("请按键").to_owned()
                            } else {
                                display(value)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.record_key(SUMMON, window, cx)
                            })),
                    )
                    .child(
                        Button::new("clear-summon")
                            .small()
                            .ghost()
                            .label(xfm_core::tr("清除"))
                            .disabled(value.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_key(SUMMON, String::new(), window, cx)
                            })),
                    ),
            ))
            .child(self.transfer_prompt(SUMMON, p, cx))
            .when_some(error, |row, (_, err)| {
                row.child(
                    div()
                        .px(theme::INSET)
                        .text_color(p.error)
                        .child(err.clone()),
                )
            })
    }

    fn record_key(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let cancel = self
            .keys
            .recording
            .as_ref()
            .is_some_and(|(id, _)| *id == index);
        self.keys = KeyEditor::default();
        cx.notify();
        if cancel {
            return;
        }
        let owner = window.window_handle();
        let view = cx.weak_entity();
        // 仅在设置窗口录入期间拦截按键.切换页面或关闭窗口时订阅随编辑器释放.
        let capture = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != owner {
                return;
            }
            cx.stop_propagation();
            window.prevent_default();
            let stroke = &event.keystroke;
            if stroke.key.is_empty()
                || matches!(
                    stroke.key.as_str(),
                    "control" | "shift" | "alt" | "platform" | "function"
                )
            {
                return;
            }
            let value = shortcuts::recorded(stroke, cx.keyboard_mapper().as_ref());
            let _ = view.update(cx, |this, cx| this.save_key(index, value, window, cx));
        });
        self.keys.recording = Some((index, capture));
    }

    pub(super) fn reset_key_category(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let main = owner.read(cx);
        let entries = shortcuts::catalog();
        let mut raw = main.desktop.shortcuts.clone();
        let active = self.shortcuts(&entries, cx);
        let mut mode = main.desktop.view_keys;
        if self.native_keys {
            mode = Default::default()
        }
        #[cfg(windows)]
        let summon = main.desktop.view.external.summon.as_str();
        #[cfg(target_os = "macos")]
        let summon = "";
        for e in entries.iter().filter(|e| e.native() == self.native_keys) {
            raw.remove(&e.id);
            if entries.iter().any(|other| {
                other.native() != self.native_keys
                    && !e.default.is_empty()
                    && other.value(&active) == e.default
            }) || shortcuts::workspace_conflict(&main.workspaces, None, &e.default).is_some()
                || summon == e.default && !e.default.is_empty()
            {
                raw.insert(e.id.clone(), String::new());
            }
        }
        self.keys = Default::default();
        self.apply(Change::Shortcuts(raw, mode), w, cx);
    }
    pub(super) fn key_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let input = gpui_component::input::Input::new(&self.nav.keys)
            .cleanable(true)
            .small();
        let filter = div()
            .flex()
            .items_center()
            .gap(theme::INSET)
            .child(div().flex_1().min_w_0().child(input))
            .child(xfm_core::tr("仅看已修改"))
            .child(
                Switch::new("modified-keys")
                    .small()
                    .checked(self.nav.modified)
                    .on_click(cx.listener(|this, v, _, cx| {
                        this.keys = Default::default();
                        this.nav.modified = *v;
                        this.nav.scroll.set_offset(Default::default());
                        cx.notify();
                    })),
            );
        let categories = div()
            .flex()
            .items_center()
            .gap_2()
            .children(
                [
                    xfm_core::tr("XFM 快捷键"),
                    if cfg!(windows) {
                        xfm_core::tr("Windows 原生快捷键")
                    } else {
                        xfm_core::tr("macOS 原生快捷键")
                    },
                ]
                .into_iter()
                .enumerate()
                .map(|(i, label)| {
                    let native = i == 1;
                    Button::new(("shortcut-category", i))
                        .small()
                        .outline()
                        .when(self.native_keys == native, |b| b.primary())
                        .label(label)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.native_keys = native;
                            s.keys = Default::default();
                            s.confirm = None;
                            s.nav
                                .keys
                                .update(cx, |input, cx| input.set_value("", w, cx));
                            s.nav.scroll.set_offset(Default::default());
                            cx.notify()
                        }))
                }),
            )
            .when(!self.nav.key_query(cx).is_empty(), |d| {
                d.child(
                    div()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(xfm_core::tr("搜索全部分类")),
                )
            });
        div().child(div().flex().flex_col().gap(theme::GAP).p(theme::INSET).child(categories).child(filter)
            .child(div().whitespace_normal().text_color(p.muted).text_size(theme::SMALL_TEXT)
                .child(xfm_core::tr("点击快捷键后按下新组合即可生效, 再次点击可取消录入")))
            .child(div().whitespace_normal().text_color(p.muted).text_size(theme::SMALL_TEXT)
                .child(xfm_core::tr("列表快捷键只在列表中生效. 预览内 Ctrl+F 查找, Ctrl+G 跳行, 跳单元格或跳页"))))
            .child(self.key_rows(false,p,cx))
    }

    fn transfer_prompt(&self, index: usize, p: Palette, cx: &Context<Self>) -> Div {
        let Some(t) = self.keys.transfer.as_ref().filter(|t| t.index == index) else {
            return div();
        };
        let message = format!(
            "{} · {} · {}",
            t.title,
            display(&t.value),
            xfm_core::tr("转让会清除停用命令的原绑定, 重新启用后需另行分配")
        );
        let id = t.id.clone();
        let value = t.value.clone();
        div()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .p(theme::GAP)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(p.muted)
                    .child(message),
            )
            .child(
                Button::new("cancel-transfer")
                    .small()
                    .ghost()
                    .label(xfm_core::tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.keys = Default::default();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("transfer-binding")
                    .small()
                    .outline()
                    .label(xfm_core::tr("转让按键"))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.assign_key(index, value.clone(), Some(&id), w, cx)
                    })),
            )
    }
    pub(super) fn key_rows(&self, views_only: bool, p: Palette, cx: &Context<Self>) -> Div {
        let entries = shortcuts::catalog();
        let overrides = self.shortcuts(&entries, cx);
        let (quick, station, tags_disabled, summon) = self
            .owner
            .upgrade()
            .map(|o| {
                let d = &o.read(cx).desktop;
                #[cfg(windows)]
                let summon = d.view.external.summon.clone();
                #[cfg(not(windows))]
                let summon = String::new();
                (
                    d.quick_preview,
                    !d.view.hide_collection,
                    d.quick_tools.disable_tags,
                    summon,
                )
            })
            .unwrap_or_default();
        let query = self.nav.key_query(cx);
        let rows = entries
            .into_iter()
            .enumerate()
            .filter(|(_, spec)| !(tags_disabled && spec.id == "ManageFileTags"))
            .filter(|(_, spec)| {
                views_only || !query.is_empty() || spec.native() == self.native_keys
            })
            .filter(|(_, spec)| !views_only || views::is_view(&spec.id))
            .filter(|(_, spec)| {
                let value = spec.value(&overrides);
                views_only
                    || ((!self.nav.modified || value != spec.default)
                        && (key_matches(spec.title, value, &display(value), &query)
                            || (views::is_view(&spec.id)
                                && navigation::matches_text(xfm_core::tr("显示方式"), &query))))
            })
            .map(|(index, spec)| {
                let enabled = spec.enabled(quick, station);
                let recording = self
                    .keys
                    .recording
                    .as_ref()
                    .is_some_and(|(row, _)| *row == index);
                let error = self.keys.error.as_ref().filter(|(row, _)| *row == index);
                let value = spec.value(&overrides);
                let label = if recording {
                    xfm_core::tr("请按键").to_owned()
                } else {
                    display(value)
                };
                let clear = value.is_empty();
                let reset = value == spec.default;
                let title = if !views_only && views::is_view(&spec.id) {
                    xfm_core::i18n::render("显示方式 - {}", &[spec.title.to_owned()])
                } else {
                    spec.title.to_owned()
                };
                let title = if !summon.is_empty() && value.is_empty() && spec.default == summon {
                    format!("{} · {}", title, xfm_core::tr("已用于呼出 XFM"))
                } else if enabled {
                    title
                } else {
                    format!("{} · {}", title, xfm_core::tr("已停用"))
                };
                let default = spec.default;
                div()
                    .border_t_1()
                    .border_color(p.border)
                    .px(theme::INSET)
                    .py(theme::GAP)
                    .when(recording, |row| row.bg(p.selected))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::GAP)
                            .child(div().flex_1().min_w_0().whitespace_normal().child(title))
                            .child(
                                Button::new(("record-key", index))
                                    .small()
                                    .outline()
                                    .w(px(156.))
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.record_key(index, window, cx)
                                    })),
                            )
                            .child(
                                Button::new(("clear-key", index))
                                    .small()
                                    .ghost()
                                    .disabled(clear)
                                    .label(xfm_core::tr("清除"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_key(index, String::new(), window, cx)
                                    })),
                            )
                            .child(
                                Button::new(("reset-key", index))
                                    .small()
                                    .ghost()
                                    .disabled(reset)
                                    .label(xfm_core::tr("还原"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_key(index, default.clone(), window, cx)
                                    })),
                            ),
                    )
                    .child(self.transfer_prompt(index, p, cx))
                    .when_some(error, |row, (_, message)| {
                        row.child(
                            div()
                                .text_color(p.error)
                                .text_size(theme::SMALL_TEXT)
                                .child(message.clone()),
                        )
                    })
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return div()
                .p(theme::INSET)
                .text_color(p.muted)
                .child(xfm_core::tr("未找到匹配的设置"));
        }
        div().children(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcut_search_matches_labels_and_combinations() {
        assert!(key_matches(
            "文件列表",
            "ctrl-shift-1",
            "Ctrl + Shift + 1",
            "ctrl+shift+1"
        ));
        assert!(key_matches(
            "文件列表",
            "ctrl-shift-1",
            "Ctrl + Shift + 1",
            "列表"
        ));
        assert!(!key_matches(
            "文件列表",
            "ctrl-shift-1",
            "Ctrl + Shift + 1",
            "ctrl+2"
        ));
    }
    #[test]
    fn transferred_shortcut_stays_with_new_owner_on_reenable() {
        let catalog = shortcuts::catalog();
        let quick = catalog.iter().find(|s| s.id == "QuickPreview").unwrap();
        assert!(!quick.enabled(false, true));
        let mut saved = Overrides::new();
        saved.insert(quick.id.clone(), String::new());
        saved.insert("OpenSettings".to_owned(), "space".to_owned());
        assert!(quick.enabled(true, true));
        assert_eq!(quick.value(&saved), "");
        assert!(shortcuts::conflict(&catalog, &saved, "OpenSettings", "space").is_none());
    }
}
