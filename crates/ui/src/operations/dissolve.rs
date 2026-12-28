use super::*;
use crate::icons::icon;
use gpui::{Render, UniformListScrollHandle, WeakEntity, relative, uniform_list};
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};
use std::{collections::HashSet, sync::Arc};
use xfm_core::tr;
use xfm_filesystem::DissolvePlan;

enum Line {
    Header(PathBuf, bool),
    Item(usize),
}
struct Review {
    lines: Vec<Line>,
    branches: std::collections::HashMap<PathBuf, Arc<Vec<PathBuf>>>,
    parent: gpui::AnyWindowHandle,
    owner: WeakEntity<Workspace>,
    pane: PaneId,
    root: PathBuf,
    selection: Vec<PathBuf>,
    depth: Option<usize>,
    retry: Option<(HashSet<PathBuf>, Option<usize>)>,
    token: Arc<()>,
    busy: bool,
    expanded: HashSet<PathBuf>,
    platform: Arc<dyn xfm_platform::Platform>,
    plan: Option<DissolvePlan>,
    message: String,
    conflicts: usize,
    skip: bool,
    scroll: UniformListScrollHandle,
}
impl Workspace {
    pub(crate) fn can_dissolve(&self, id: PaneId) -> bool {
        self.folder_eligible(id)
            && !self.privacy.active()
            && self.can_file_command(id, FileCommand::Delete(None), None)
    }
    pub(crate) fn dissolve_folders(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.file_target();
        if !self.can_dissolve(id) {
            return;
        }
        if self.protect_zip(true, w, cx, |ws, w, cx| ws.dissolve_folders(w, cx)) {
            return;
        }
        let tab = self.pane(id).tab();
        let root = tab.path().to_owned();
        let selection = tab
            .selection
            .paths()
            .map(Path::to_owned)
            .collect::<Vec<_>>();
        let owner = cx.weak_entity();
        let token = Arc::new(());
        let platform = self.browser.platform.clone();
        let parent = w.window_handle();
        crate::tool_window::open(
            "dissolve",
            "解散文件夹",
            [800., 580.],
            [660., 380.],
            w,
            cx,
            move |_, cx| {
                cx.new(|cx| {
                    let mut state = Review {
                        lines: vec![],
                        branches: Default::default(),
                        parent,
                        owner,
                        pane: id,
                        root: root.clone(),
                        selection: selection.clone(),
                        depth: Some(0),
                        retry: None,
                        token,
                        busy: false,
                        expanded: Default::default(),
                        platform,
                        plan: None,
                        message: tr("正在检查目录和名称冲突").into(),
                        conflicts: 0,
                        skip: false,
                        scroll: Default::default(),
                    };
                    state.request_plan(HashSet::new(), Some(0), cx);
                    state
                })
            },
        );
    }
}
fn toggle_branches(
    expanded: &HashSet<PathBuf>,
    paths: &[PathBuf],
    invert: bool,
) -> HashSet<PathBuf> {
    // 一次过滤所有被取消的分支, 避免每个子目录都扫描一次完整集合
    let mut selected = expanded.clone();
    if invert {
        let remove: HashSet<&Path> = paths
            .iter()
            .filter(|p| expanded.contains(*p))
            .map(PathBuf::as_path)
            .collect();
        if !remove.is_empty() {
            selected.retain(|p| !p.ancestors().any(|ancestor| remove.contains(ancestor)));
        }
    }
    selected.extend(paths.iter().filter(|p| !expanded.contains(*p)).cloned());
    selected
}

#[test]
fn invert_dissolve_branches_preserves_unrelated_selections() {
    let expanded = ["a/x", "a/x/keep", "b/x"]
        .map(PathBuf::from)
        .into_iter()
        .collect();
    let siblings = ["a/x", "a/y"].map(PathBuf::from);
    assert_eq!(
        toggle_branches(&expanded, &siblings, true),
        ["a/y", "b/x"].map(PathBuf::from).into_iter().collect()
    );
    assert_eq!(toggle_branches(&expanded, &siblings, false).len(), 4);
}

impl Review {
    fn plan_for(&mut self, expanded: HashSet<PathBuf>, cx: &mut Context<Self>) {
        self.request_plan(expanded, None, cx);
    }
    fn request_plan(
        &mut self,
        expanded: HashSet<PathBuf>,
        depth: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.retry = Some((expanded.clone(), depth));
        self.token = Arc::new(());
        let check = Arc::downgrade(&self.token);
        let pending = check.clone();
        let (platform, root, selection) = (
            self.platform.clone(),
            self.root.clone(),
            self.selection.clone(),
        );
        self.busy = true;
        self.message = tr("正在检查目录和名称冲突").into();
        let job = cx.background_spawn(async move {
            let cancel = || check.strong_count() == 0;
            let plan = if let Some(level) = depth {
                DissolvePlan::prepare_depth(platform.as_ref(), &root, selection, level, cancel)?
            } else {
                DissolvePlan::prepare_selected(
                    platform.as_ref(),
                    &root,
                    selection,
                    expanded,
                    cancel,
                )?
            };
            let expanded = plan
                .folders()
                .filter(|(p, _)| plan.relative(p).components().count() > 1)
                .map(|(p, _)| p.to_owned())
                .collect::<HashSet<_>>();
            let mut lines: Vec<(&Path, Line)> = Vec::new();
            let mut branches = std::collections::HashMap::<PathBuf, Vec<PathBuf>>::new();
            let mut conflicts = 0;
            let mut retained = HashSet::new();
            for (i, row) in plan.rows().iter().enumerate() {
                if row.conflict {
                    conflicts += 1;
                    retained.extend(
                        row.source
                            .ancestors()
                            .skip(1)
                            .take_while(|p| !plan.relative(p).as_os_str().is_empty()),
                    );
                }
                lines.push((&row.source, Line::Item(i)));
            }
            for (path, _) in plan.folders() {
                lines.push((path, Line::Header(path.to_owned(), retained.contains(path))));
            }
            lines.sort_by(|a, b| a.0.cmp(b.0));
            for (path, line) in &lines {
                if (matches!(line, Line::Header(..))
                    || matches!(line,Line::Item(i) if plan.rows()[*i].folder()))
                    && let Some(parent) = path.parent()
                {
                    branches
                        .entry(parent.to_owned())
                        .or_default()
                        .push(path.to_path_buf());
                }
            }
            let branches = branches
                .into_iter()
                .map(|(k, v)| (k, Arc::new(v)))
                .collect();
            let lines = lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>();
            Ok::<_, OperationError>((plan, lines, expanded, conflicts, branches))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |v, cx| {
                if pending.strong_count() == 0 {
                    return;
                }
                v.busy = false;
                match result {
                    Ok((plan, lines, expanded, conflicts, branches)) => {
                        v.depth = if expanded.is_empty() && depth.is_none() {
                            Some(0)
                        } else {
                            depth
                        };
                        v.retry = None;
                        if depth.is_some() {
                            v.scroll = Default::default();
                        }
                        v.branches = branches;
                        v.expanded = expanded;
                        v.plan = Some(plan);
                        v.lines = lines;
                        v.conflicts = conflicts;
                        v.message.clear();
                    }
                    Err(e) => v.message = brief_error(&e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn toggle(&mut self, paths: &[PathBuf], invert: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let selected = toggle_branches(&self.expanded, paths, invert);
        if selected != self.expanded {
            self.plan_for(selected, cx);
        }
    }
    fn commit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.message.is_empty() {
            return;
        }
        let Some(plan) = self.plan.take() else {
            return;
        };
        let pane = self.pane;
        let _ = self.parent.update(cx, |_, window, cx| {
            let _ = self.owner.update(cx, |ws, cx| {
                let tab = ws.pane(pane).tab();
                let valid = !window.has_active_dialog(cx)
                    && ws.file_target() == pane
                    && tab.path() == self.root
                    && ws.can_dissolve(pane)
                    && tab.selection_count() == self.selection.len()
                    && self.selection.iter().all(|p| tab.selection.contains(p));
                w.remove_window();
                if valid {
                    ws.start_file_task(
                        Operation::Dissolve(plan.with_skip(self.skip)),
                        tr("解散文件夹").into(),
                        window,
                        cx,
                    );
                } else {
                    ws.show_file_error(tr("选择或目录已改变, 请重新预览").into(), cx);
                }
            });
        });
    }
    fn row(&self, i: usize, p: theme::Palette, cx: &Context<Self>) -> Div {
        let Some(plan) = self.plan.as_ref() else {
            return div();
        };
        let (src, folder, header, conflict, target) = match &self.lines[i] {
            Line::Header(path, conflict) => (path, true, true, *conflict, String::new()),
            Line::Item(index) => {
                let item = &plan.rows()[*index];
                (
                    &item.source,
                    item.folder(),
                    false,
                    item.conflict,
                    item.target
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        };
        let relative_path = plan.relative(src);
        let depth = relative_path.components().count().saturating_sub(1);
        let source = src
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let skip = conflict && self.skip;
        let action = match (header, skip, conflict, folder) {
            (true, true, ..) => "保留目录",
            (true, false, ..) => "回收空目录",
            (_, true, ..) => "跳过",
            (_, _, true, _) => "自动改名",
            (_, _, _, true) => "整夹移动",
            _ => "移动",
        };
        let tip = format!(
            "{}  /  {}",
            relative_path.display(),
            if header || skip { tr(action) } else { &target }
        );
        let path = src.clone();
        let mut left = div()
            .id(("from", i))
            .flex()
            .gap(px(6.))
            .items_center()
            .w(relative(0.46))
            .min_w_0()
            .pl(px((depth.min(5) * 15) as f32))
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
        if depth > 0 {
            left = left.border_l_1().border_color(p.line);
            left = if folder {
                left.child(
                    Checkbox::new(("branch", i))
                        .checked(header)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.toggle(std::slice::from_ref(&path), true, cx)
                        })),
                )
            } else {
                left.child(div().w(px(16.)))
            };
        }
        left = left
            .child(
                icon(if folder { "folder" } else { "file" })
                    .size(px(15.))
                    .text_color(p.muted),
            )
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .when(header, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(source),
            );
        let mut row = div()
            .flex()
            .items_center()
            .h(px(32.))
            .w_full()
            .px(px(10.))
            .gap(px(8.))
            .child(left)
            .when(header, |d| {
                d.bg(if depth == 0 { p.header } else { p.alternate })
                    .border_b_1()
                    .border_color(p.line)
            })
            .when(!header, |d| d.hover(move |d| d.bg(p.hover)));
        let mut middle = div().flex().items_center().flex_1().min_w_0().gap(px(5.));
        if header {
            let children = self.branches.get(src).cloned().unwrap_or_default();
            if !children.is_empty() {
                for (id, label, invert) in [("all", "全选", false), ("invert", "反选", true)] {
                    let children = children.clone();
                    middle = middle.child(
                        Button::new((id, i))
                            .small()
                            .compact()
                            .ghost()
                            .disabled(self.busy)
                            .label(tr(label))
                            .on_click(
                                cx.listener(move |v, _, _, cx| v.toggle(&children, invert, cx)),
                            ),
                    );
                }
            }
        } else if !skip {
            middle = middle.child(
                div()
                    .truncate()
                    .when(conflict, |d| d.text_color(p.accent))
                    .child(target),
            );
        }
        row = row.child(middle).child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(if conflict || header {
                    p.accent
                } else {
                    p.muted
                })
                .when(header || conflict, |d| {
                    d.bg(p.accent.opacity(0.09)).rounded(theme::RADIUS)
                })
                .px(px(6.))
                .py(px(2.))
                .child(tr(action)),
        );
        row
    }
}
impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
        let count = self.plan.as_ref().map(|v| v.rows().len()).unwrap_or(0);
        let mut list = div()
            .w_full()
            .flex_1()
            .min_h(px(76.))
            .relative()
            .bg(p.canvas)
            .border_1()
            .border_color(p.border)
            .overflow_hidden();
        let message_in_list = self.lines.is_empty() && self.plan.is_none();
        if self.lines.is_empty() {
            list = list
                .when(message_in_list && !self.busy, |d| d.text_color(p.error))
                .flex()
                .items_center()
                .justify_center()
                .child(if self.plan.is_some() {
                    tr("所选文件夹为空, 仅回收空目录").to_owned()
                } else {
                    self.message.clone()
                });
        } else {
            list = list
                .child(
                    uniform_list(
                        "dissolve-rows",
                        self.lines.len(),
                        cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                            range.map(|i| v.row(i, p, cx)).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(self.scroll.clone())
                    .size_full()
                    .pr(px(10.)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&self.scroll)),
                );
        }
        let option = |id: &'static str, label: &'static str, skip: bool| {
            div()
                .id(id)
                .flex_none()
                .px(px(8.))
                .py(px(4.))
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .when(self.skip == skip, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |s| s.bg(p.hover))
                .child(tr(label))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.skip = skip;
                    cx.notify();
                }))
        };
        let mut levels = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(div().text_color(p.muted).mr(px(5.)).child(tr("解散范围")));
        for (i, (level, label)) in [
            (0, "仅所选文件夹"),
            (1, "到一级"),
            (2, "到二级"),
            (3, "到三级"),
            (usize::MAX, "全部子文件夹"),
        ]
        .into_iter()
        .enumerate()
        {
            levels = levels.child(
                div()
                    .id(("dissolve-level", i))
                    .flex_none()
                    .px(px(9.))
                    .py(px(4.))
                    .cursor_pointer()
                    .rounded(theme::RADIUS)
                    .hover(move |d| d.bg(p.hover))
                    .when(self.depth == Some(level), |d| {
                        d.bg(p.selected).text_color(p.accent)
                    })
                    .child(tr(label))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.request_plan(HashSet::new(), Some(level), cx)
                    })),
            );
        }
        if self.depth.is_none() {
            levels = levels.child(div().text_color(p.muted).child(tr("自定义")));
        }
        let summary = format!(
            "{} {}    {} {}    {} {}",
            self.selection.len() + self.expanded.len(),
            tr("个文件夹"),
            count,
            tr("个项目"),
            self.conflicts,
            tr("重名")
        );
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(8.))
            .text_size(theme::BODY_TEXT)
            .text_color(p.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(icon("folder").size(px(17.)))
                    .child(
                        div()
                            .flex_1()
                            .ml(px(4.))
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(summary),
                    )
                    .when(self.conflicts > 0, |d| {
                        d.child(option("rename", "自动改名", false)).child(option(
                            "skip",
                            "跳过重名",
                            true,
                        ))
                    }),
            )
            .child(levels)
            .child(
                div()
                    .bg(p.header)
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(theme::RADIUS)
                    .text_color(p.muted)
                    .truncate()
                    .child(format!("{}  {}", tr("移到上级目录"), self.root.display())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(24.))
                    .px(px(9.))
                    .bg(p.chrome)
                    .child(div().w(relative(0.47)).child(tr("原位置")))
                    .child(div().flex_1().child(tr("目标名称 / 子目录选择")))
                    .child(tr("操作")),
            )
            .child(list)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if self.message.is_empty() || message_in_list || self.busy {
                        p.muted
                    } else {
                        p.error
                    })
                    .child(if self.message.is_empty() || message_in_list {
                        tr("勾选子目录一并解散, 未勾选则整夹移动. 仅回收空目录, 不覆盖已有项目")
                            .to_owned()
                    } else {
                        self.message.clone()
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .flex_none()
                    .when(!self.message.is_empty() && !self.busy, |d| {
                        d.child(Button::new("retry").small().label(tr("重新检查")).on_click(
                            cx.listener(|v, _, _, cx| {
                                if let Some((expanded, depth)) = v.retry.take() {
                                    v.request_plan(expanded, depth, cx)
                                }
                            }),
                        ))
                    })
                    .gap(px(8.))
                    .child(
                        Button::new("cancel")
                            .small()
                            .label(tr("取消"))
                            .on_click(|_, w, _| w.remove_window()),
                    )
                    .child(
                        Button::new("commit")
                            .small()
                            .primary()
                            .label(tr("确认解散"))
                            .disabled(self.busy || self.plan.is_none() || !self.message.is_empty())
                            .on_click(cx.listener(|v, _, w, cx| v.commit(w, cx))),
                    ),
            )
    }
}
