use super::*;
use std::path::{Path, PathBuf};

pub(super) fn same_preferences(a: &FolderViews, b: &FolderViews) -> bool {
    a.rules == b.rules
        && a.templates == b.templates
        && a.auto == b.auto
        && a.recommend == b.recommend
        && a.threshold == b.threshold
}
fn target_rule(ws: &Workspace, path: &Path) -> FolderRule {
    if !path.as_os_str().is_empty() {
        for id in [PaneId::Left, PaneId::Right] {
            if ws.folder_eligible(id) && ws.pane(id).tab().path() == path {
                return ws.capture_folder(id);
            }
        }
    }
    let prefs = &ws.desktop.view;
    let old = prefs.folders.rule(path);
    let mut view = prefs
        .directory_view(path)
        .cloned()
        .unwrap_or_else(|| detected_view(path, 0));
    view.path = path.into();
    view.columns = crate::file_list::normalized_columns(&view.columns, false);
    let options = old.map(|r| r.options.clone()).unwrap_or_default();
    ws.sync_tag_column(path, options.tag_column, &mut view.columns);
    FolderRule {
        view,
        scope: ViewScope::Here,
        label: old.map(|r| r.label.clone()).unwrap_or_default(),
        options,
    }
}

impl Form {
    pub(super) fn initial(ws: &Workspace, id: PaneId) -> FolderRule {
        if ws.folder_eligible(id) {
            ws.capture_folder(id)
        } else {
            target_rule(ws, Path::new(""))
        }
    }
    fn switch(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let ws = main.read(cx);
        let draft = target_rule(ws, &path);
        self.baseline = draft.clone();
        self.prefs = ws.desktop.view.folders.clone();
        self.original = self.prefs.clone();
        self.pending = None;
        self.remove = None;
        self.error = None;
        self.saving_template = false;
        self.rule.view.path = path;
        self.rule.scope = ViewScope::Here;
        let page = self.page;
        self.load(draft, w, cx);
        self.page = page;
        self.set(3, String::new(), w, cx);
        for s in &self.scroll {
            s.set_offset(Default::default())
        }
        cx.notify();
    }
    pub(super) fn reload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.switch(self.rule.view.path.clone(), w, cx)
    }
    pub(super) fn request_target(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if path == self.rule.view.path || !path.is_absolute() {
            return;
        }
        if self.draft(cx) != self.baseline
            || !same_preferences(&self.prefs, &self.original)
            || !self.value(3, cx).is_empty()
        {
            self.pending = Some(path);
            cx.notify()
        } else {
            self.switch(path, w, cx)
        }
    }
    fn browse(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.choosing {
            return;
        }
        self.choosing = true;
        cx.notify();
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择文件夹").into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = prompt.await;
            let _ = weak.update_in(cx, |f, w, cx| {
                f.choosing = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            f.request_target(path, w, cx)
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => f.error = Some(tr("无法选择文件夹")),
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn target_bar(&self, ws: &Workspace, p: theme::Palette, cx: &Context<Self>) -> Div {
        let mut paths = vec![];
        for pane in ws.panes.iter().take(2) {
            for tab in &pane.tabs {
                let path = tab.path();
                if path.is_absolute()
                    && !tab.virtual_location()
                    && !tab.search.active()
                    && !paths.iter().any(|v: &PathBuf| v == path)
                {
                    paths.push(path.to_owned())
                }
            }
        }
        let current = self.rule.view.path.clone();
        let path = if current.as_os_str().is_empty() {
            tr("选择文件夹").to_owned()
        } else {
            current.display().to_string()
        };
        let leaf = current
            .file_name()
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let parent = current
            .parent()
            .map(|v| v.display().to_string())
            .unwrap_or_default();
        let weak = cx.weak_entity();
        row()
            .bg(p.sidebar)
            .border_b_1()
            .border_color(p.border)
            .px_3()
            .py_2()
            .child(crate::icons::icon("folder").size(px(17.)))
            .child(
                row()
                    .id("target-path")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .max_w(px(210.))
                            .truncate()
                            .text_color(p.text)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_size(theme::BODY_TEXT)
                            .child(leaf),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(p.muted)
                            .child(parent),
                    )
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(path.clone()).build(w, cx)
                    }),
            )
            .child(
                btn("opened-folders", tr("已打开的文件夹"))
                    .ghost()
                    .disabled(paths.is_empty())
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(gpui::Corner::TopRight, move |mut menu, _, _| {
                        for (index, path) in paths.iter().enumerate() {
                            let path = path.clone();
                            let weak = weak.clone();
                            let name = path
                                .file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy()
                                .into_owned();
                            let dir = path
                                .parent()
                                .map(|v| v.display().to_string())
                                .unwrap_or_default();
                            let tip = path.display().to_string();
                            menu = menu.item(
                                PopupMenuItem::element(move |_, _| {
                                    row()
                                        .id(("target", index))
                                        .w(px(390.))
                                        .overflow_hidden()
                                        .child(crate::icons::icon("folder").size(px(14.)))
                                        .child(div().w(px(125.)).truncate().child(name.clone()))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(p.muted)
                                                .text_size(theme::SMALL_TEXT)
                                                .child(dir.clone()),
                                        )
                                        .tooltip({
                                            let tip = tip.clone();
                                            move |w, cx| {
                                                gpui_component::tooltip::Tooltip::new(tip.clone())
                                                    .build(w, cx)
                                            }
                                        })
                                })
                                .checked(path == current)
                                .on_click(move |_, w, cx| {
                                    let _ = weak
                                        .update(cx, |f, cx| f.request_target(path.clone(), w, cx));
                                }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                btn("choose-folder", tr("选择文件夹"))
                    .outline()
                    .disabled(self.choosing)
                    .on_click(cx.listener(|f, _, w, cx| f.browse(w, cx))),
            )
    }
    pub(super) fn confirm_switch(&self, path: &Path, p: theme::Palette, cx: &Context<Self>) -> Div {
        stack()
            .p_3()
            .border_t_1()
            .border_color(p.border)
            .bg(p.sidebar)
            .child(div().truncate().child(format!(
                "{}  {}",
                tr("有未保存的更改, 即将切换到"),
                path.display()
            )))
            .child(
                row()
                    .justify_end()
                    .flex_wrap()
                    .child(
                        btn("stay", tr("取消"))
                            .ghost()
                            .on_click(cx.listener(|f, _, _, cx| {
                                f.pending = None;
                                cx.notify()
                            })),
                    )
                    .child(
                        btn("discard-switch", tr("放弃并切换"))
                            .outline()
                            .on_click(cx.listener(|f, _, w, cx| {
                                if let Some(path) = f.pending.take() {
                                    f.switch(path, w, cx)
                                }
                            })),
                    )
                    .child(
                        btn("save-switch", tr("应用并切换"))
                            .primary()
                            .on_click(cx.listener(|f, _, w, cx| f.submit(true, w, cx))),
                    ),
            )
    }
    pub(super) fn submit(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.error == Some(tr("请输入有效宽度")) {
            self.pending = None;
            cx.notify();
            return;
        }
        let r = self.draft(cx);
        // 单独编辑识别设置或移除规则时, 不要把当前显示又写成一条新规则
        let apply = apply && (r != self.baseline || same_preferences(&self.prefs, &self.original));
        if apply && !self.validate_filters(&r, w, cx) {
            return;
        }
        if !r.view.path.is_absolute() {
            return;
        }
        let mut prefs = self.prefs.clone();
        let result = self.owner_window.update(cx, |_, main_window, cx| {
            self.owner.update(cx, |main, cx| {
                if !same_preferences(&main.desktop.view.folders, &self.original) {
                    return false;
                }
                prefs
                    .detected
                    .clone_from(&main.desktop.view.folders.detected);
                if let Some(list) = main
                    .panes
                    .iter()
                    .take(2)
                    .flat_map(|p| &p.tabs)
                    .find(|t| t.path() == r.view.path && !t.search.active())
                    .and_then(|t| t.listing.as_ref())
                {
                    prefs.detect(&r.view.path, &list.directory.entries);
                }
                main.commit_folders(prefs, apply.then_some(r), main_window, cx);
                true
            })
        });
        if matches!(result, Ok(Ok(true))) {
            if let Some(next) = self.pending.take() {
                self.switch(next, w, cx);
                return;
            }
            self.reload(w, cx);
            self.error = Some(tr("已保存"));
            cx.spawn(async move |weak, cx| {
                gpui::Timer::after(std::time::Duration::from_millis(1500)).await;
                let _ = weak.update(cx, |f, cx| {
                    if f.error == Some(tr("已保存")) {
                        f.error = None;
                        cx.notify()
                    }
                });
            })
            .detach();
        } else {
            self.pending = None;
            self.error = Some(tr("设置已改变, 请重新加载"))
        }
        cx.notify()
    }
}
#[test]
fn conflict_check_ignores_detection_but_not_rule_changes() {
    let a = FolderViews::default();
    let mut b = a.clone();
    b.detected.insert(std::env::temp_dir(), 4);
    assert!(same_preferences(&a, &b));
    b.threshold = 90;
    assert!(!same_preferences(&a, &b));
}
