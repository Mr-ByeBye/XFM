use super::*;
use crate::operations::FileCommand;
use gpui_component::{
    checkbox::Checkbox,
    menu::{DropdownMenu, PopupMenuItem},
};
use inspect::attributes::{self, Edit, HIDDEN, Selection};
#[cfg(windows)]
use inspect::attributes::{ARCHIVE, READ_ONLY};
#[cfg(windows)]
use xfm_platform::FileDialog;

#[cfg(target_os = "macos")]
const FLAGS: [(u32, &str); 2] = [(attributes::LOCKED, "已锁定"), (HIDDEN, "隐藏标记")];
#[cfg(windows)]
const FLAGS: [(u32, &str); 3] = [(READ_ONLY, "只读"), (HIDDEN, "隐藏"), (ARCHIVE, "存档")];

#[derive(Default)]
pub(super) struct Editor {
    selected: Option<Arc<Selection>>,
    program: Option<String>,
    #[cfg(target_os = "macos")]
    applications: Arc<Vec<(String, PathBuf)>>,
    #[cfg(target_os = "macos")]
    finder_tags: Option<(Vec<String>, Option<u32>)>,
    loading: bool,
    writing: bool,
    native: bool,
    confirm: bool,
    stop: Arc<AtomicBool>,
    draft: Edit,
    notice: String,
    warning: bool,
}

impl Editor {
    pub(super) fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub(super) fn allocated(&self) -> Option<u64> {
        self.selected.as_ref()?.allocated
    }
    pub(super) fn unavailable(&self) -> bool {
        !self.loading && self.selected.is_none()
    }
    pub(super) fn visible(&self) -> bool {
        self.loading || self.selected.is_some() || !self.notice.is_empty()
    }
    pub(super) fn height(&self) -> f32 {
        let mut rows = usize::from(self.loading || self.selected.is_some());
        if let Some(s) = &self.selected {
            rows += usize::from(s.folders());
            #[cfg(windows)]
            {
                rows += usize::from(s.downloaded);
            }
            #[cfg(target_os = "macos")]
            {
                rows += usize::from(s.dot_hidden);
                rows += usize::from(self.finder_tags.is_some());
            }
        }
        rows += usize::from(self.program.is_some());
        rows += usize::from(!self.notice.is_empty() || self.mixed());
        rows as f32 * layout::ROW
    }
    fn mixed(&self) -> bool {
        // 多选的提示行按初始状态保留, 点击时复选框和应用按钮不会移动.
        self.selected
            .as_ref()
            .is_some_and(|s| FLAGS.iter().any(|(b, _)| s.state(*b).is_none()))
    }
    pub(super) fn locked(&self) -> bool {
        self.confirm || self.writing || self.native
    }
    pub(super) fn allow_actions(&self) -> bool {
        !self.locked() && self.draft.mask == 0
    }
    fn recurse(&mut self, checked: bool) {
        self.draft.recursive = checked;
        if !checked && let Some(s) = &self.selected {
            for (bit, _) in FLAGS {
                if s.state(bit) == Some(self.draft.value & bit != 0) {
                    self.draft.mask &= !bit;
                }
            }
        }
        self.reset_message();
    }
    pub(super) fn confirmation(&self, p: Palette) -> Option<Div> {
        if !self.confirm {
            return None;
        }
        let mut changes = div().px_1().pt_2().child(
            div()
                .text_color(p.error)
                .whitespace_normal()
                .child(tr("将修改所选项目及其子项, 取消不会还原已完成的修改")),
        );
        for (bit, label) in FLAGS {
            if self.draft.mask & bit != 0 {
                let value = if self.draft.value & bit != 0 {
                    "是"
                } else {
                    "否"
                };
                changes = changes.child(field(label, p).child(tr(value)));
            }
        }
        Some(changes)
    }
    fn state(&self, bit: u32) -> Option<bool> {
        if self.draft.mask & bit != 0 {
            Some(self.draft.value & bit != 0)
        } else {
            self.selected.as_ref()?.state(bit)
        }
    }
    fn reset_message(&mut self) {
        self.confirm = false;
        self.notice.clear();
        self.warning = false;
    }
    fn toggle(&mut self, bit: u32) {
        let Some(selected) = &self.selected else {
            return;
        };
        let current = self.state(bit);
        let original = selected.state(bit);
        let next = current != Some(true);
        // 混合状态在全选,全清,保持各自原值之间循环.
        if (original.is_none() && current == Some(false))
            || (!self.draft.recursive && original == Some(next))
        {
            self.draft.mask &= !bit;
        } else {
            self.draft.mask |= bit;
            if next {
                self.draft.value |= bit;
            } else {
                self.draft.value &= !bit;
            }
        }
        self.reset_message();
    }
}

impl Properties {
    pub(in crate::inspector) fn applying(&self) -> bool {
        self.editor.writing
    }

    pub(super) fn read_attributes(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let api = self.api.clone();
        let stop = self.editor.stop.clone();
        self.editor.loading = true;
        let job = cx.background_spawn(async move {
            let selected = attributes::load(&paths, &stop)?;
            #[cfg(target_os = "macos")]
            let is_file = !selected.package() && !selected.folders();
            #[cfg(windows)]
            let is_file = !selected.folders() && paths[0].extension().is_some();
            let program = if paths.len() == 1 && is_file {
                Some(
                    api.default_program(&paths[0])
                        .unwrap_or_else(|| tr("未知").to_owned()),
                )
            } else {
                None
            };
            #[cfg(target_os = "macos")]
            let applications = if program.is_some() && !stop.load(Ordering::Relaxed) {
                api.mac_open_with_apps(&paths[0])
            } else {
                Vec::new()
            };
            #[cfg(target_os = "macos")]
            let program = (
                program,
                applications,
                if paths.len() == 1 && !stop.load(Ordering::Relaxed) {
                    api.mac_finder_tags(&paths[0])
                } else {
                    None
                },
            );
            Ok::<_, io::Error>((selected, program))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |v, cx| {
                v.editor.loading = false;
                match result {
                    Ok((s, program)) => {
                        if let Some(info) = &mut v.info {
                            info.attributes = Some(s.first());
                            #[cfg(windows)]
                            {
                                info.readonly = s.first() & READ_ONLY != 0;
                                info.hidden = s.first() & HIDDEN != 0;
                            }
                            #[cfg(target_os = "macos")]
                            {
                                info.hidden = s.dot_hidden || s.first() & HIDDEN != 0;
                            }
                        }
                        v.editor.selected = Some(Arc::new(s));
                        #[cfg(target_os = "macos")]
                        let program = {
                            v.editor.applications = Arc::new(program.1);
                            v.editor.finder_tags = program.2;
                            program.0
                        };
                        v.editor.program = program;
                    }
                    Err(e) => {
                        v.editor.selected = None;
                        v.editor.program = None;
                        v.editor.warning = true;
                        v.editor.notice = format!("{} - {e}", tr("无法编辑文件属性"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_parents(&self, _child: &mut Window, cx: &mut Context<Self>) {
        let _ = self.main.update(cx, |_, w, cx| {
            let _ = self.owner.update(cx, |ws, cx| {
                for id in [PaneId::Left, PaneId::Right] {
                    let tab = ws.pane(id).tab();
                    if !tab.virtual_location()
                        && !tab.search.active()
                        && tab.navigation.pending().is_none()
                        && self.paths.iter().any(|p| p.parent() == Some(tab.path()))
                    {
                        ws.request_directory(id, xfm_core::Intent::Refresh, w, cx);
                    }
                }
            });
        });
    }

    fn apply_attributes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        if e.writing || e.native || e.loading || e.draft.mask == 0 {
            return;
        }
        let Some(selected) = e.selected.clone() else {
            return;
        };
        let draft = e.draft;
        if draft.recursive && !e.confirm {
            e.confirm = true;
            self.scroll.set_offset(Point::default());
            cx.notify();
            return;
        }
        e.reset_message();
        e.writing = true;
        e.stop = Arc::default();
        let stop = e.stop.clone();
        let paths = self.paths.clone();
        let job =
            cx.background_spawn(async move { attributes::apply(&paths, &selected, draft, &stop) });
        cx.spawn_in(w, async move |weak, cx| {
            let report = job.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                let editor = &mut v.editor;
                editor.writing = false;
                editor.draft = Edit::default();
                editor.stop = Arc::default();
                editor.warning = report.failed != 0 || report.cancelled;
                editor.notice = format!(
                    "{} {}   {} {}",
                    tr("已修改"),
                    report.changed,
                    tr("失败"),
                    report.failed
                );
                if report.cancelled {
                    editor.notice.push_str(&format!("   {}", tr("已取消")));
                }
                if let Some(err) = report.first_error {
                    editor.notice.push_str(&format!("   {err}"));
                }
                v.refresh_parents(w, cx);
                v.read_attributes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(target_os = "macos")]
    fn open_mac_app(&mut self, application: PathBuf, cx: &mut Context<Self>) {
        if !self.editor.allow_actions() || self.paths.len() != 1 {
            return;
        }
        self.editor.native = true;
        self.editor.reset_message();
        let api = self.api.clone();
        let path = self.paths[0].clone();
        let job = cx.background_spawn(async move { api.mac_open_with(&path, &application) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |v, cx| {
                v.editor.native = false;
                if let Err(e) = result {
                    v.editor.warning = true;
                    v.editor.notice = e.to_string();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(windows)]
    fn system_dialog(&mut self, dialog: FileDialog, w: &mut Window, cx: &mut Context<Self>) {
        if self.editor.native
            || self.applying()
            || self.editor.loading
            || self.editor.draft.mask != 0
            || self.paths.len() != 1
        {
            return;
        }
        let Some(hwnd) = crate::title_bar::native_handle(w) else {
            return;
        };
        self.editor.native = true;
        self.editor.reset_message();
        let path = self.paths[0].clone();
        let api = self.api.clone();
        let job = cx.background_spawn(async move { api.file_dialog(hwnd, &path, dialog) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |v, w, cx| {
                v.editor.native = false;
                if let Err(err) = result {
                    v.editor.warning = true;
                    v.editor.notice = err.to_string();
                } else {
                    v.refresh_parents(w, cx);
                    if !crate::tab::volume_root(&v.paths[0]) {
                        v.read_attributes(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
fn field(label: &'static str, p: Palette) -> Div {
    div()
        .min_h(px(layout::ROW))
        .px(px(5.))
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(80.))
                .flex_none()
                .text_color(p.muted)
                .child(tr(label)),
        )
}

impl Properties {
    pub(super) fn edit_rows(&self, p: Palette, cx: &Context<Self>) -> Div {
        let e = &self.editor;
        let mut rows = div();
        if let Some(s) = &e.selected {
            let disabled = e.writing || e.native || e.loading || e.confirm;
            let shell_disabled = disabled || e.draft.mask != 0;
            #[cfg(target_os = "macos")]
            if let Some((tags, color)) = &e.finder_tags {
                rows = rows.child(
                    field("Finder 标签", p)
                        .when_some(*color, |row, rgb| {
                            row.child(div().size(px(10.)).rounded_full().bg(gpui::rgb(rgb)))
                        })
                        .child(div().min_w_0().truncate().child(tags.join(", "))),
                );
            }
            if let Some(program) = &e.program {
                #[cfg(target_os = "macos")]
                {
                    let choices = e.applications.clone();
                    let weak = cx.weak_entity();
                    rows = rows.child(
                        field("打开方式", p)
                            .child(div().flex_1().min_w_0().truncate().child(program.clone()))
                            .child(
                                button("mac-open-with", "打开方式...")
                                    .ghost()
                                    .disabled(shell_disabled || choices.is_empty())
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for (name, app) in choices.iter() {
                                            let view = weak.clone();
                                            let path = app.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(name.clone()).on_click(
                                                    move |_, _, cx| {
                                                        let _ = view.update(cx, |v, cx| {
                                                            v.open_mac_app(path.clone(), cx)
                                                        });
                                                    },
                                                ),
                                            );
                                        }
                                        menu
                                    }),
                            ),
                    );
                }
                #[cfg(windows)]
                {
                    rows = rows.child(
                        field("打开方式", p)
                            .child(div().flex_1().min_w_0().truncate().child(program.clone()))
                            .child(
                                button("change-program", "更改...")
                                    .ghost()
                                    .disabled(shell_disabled)
                                    .tooltip(tr("在系统属性的打开方式中更改默认应用"))
                                    .on_click(cx.listener(|v, _, w, cx| {
                                        v.system_dialog(FileDialog::Properties, w, cx)
                                    })),
                            ),
                    );
                }
            }
            let mut line = field("文件属性", p);
            for (bit, key) in FLAGS {
                let state = e.state(bit);
                let check = Checkbox::new(("file-attribute", bit as usize))
                    .small()
                    .checked(state == Some(true))
                    .label(tr(key))
                    .disabled(disabled)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.editor.toggle(bit);
                        cx.notify();
                    }));
                // 当前组件只有二态. 横杠叠在小号复选框内, 保留它的焦点及键鼠处理.
                line = line.child(div().relative().child(check).when(state.is_none(), |v| {
                    v.child(
                        div()
                            .absolute()
                            .top(gpui::rems(0.375))
                            .left(gpui::rems(0.1875))
                            .w(gpui::rems(0.5))
                            .h(gpui::rems(0.125))
                            .bg(p.accent),
                    )
                }));
            }
            rows = rows.child(line);
            if s.folders() {
                rows = rows.child(
                    field("", p).child(
                        Checkbox::new("attribute-children")
                            .small()
                            .label(tr("包括子文件夹和文件"))
                            .checked(e.draft.recursive)
                            .disabled(disabled)
                            .on_click(cx.listener(|v, checked, _, cx| {
                                v.editor.recurse(*checked);
                                cx.notify();
                            })),
                    ),
                );
            }
            #[cfg(target_os = "macos")]
            if s.dot_hidden {
                rows = rows.child(
                    div()
                        .px(px(5.))
                        .py_1()
                        .text_color(p.muted)
                        .whitespace_normal()
                        .child(tr("以 . 开头的名称仍会隐藏, 清除标记不会改名")),
                );
            }
            #[cfg(windows)]
            if s.downloaded {
                rows = rows.child(
                    field("安全", p)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(tr("此文件带有下载来源标记")),
                        )
                        .child(
                            button("zone-info", "查看并解除锁定...")
                                .ghost()
                                .disabled(shell_disabled)
                                .on_click(cx.listener(|v, _, w, cx| {
                                    v.system_dialog(FileDialog::Properties, w, cx)
                                })),
                        ),
                );
            }
        } else if e.loading {
            rows = rows.child(field("文件属性", p).child(tr("正在读取...")));
        }
        if !e.notice.is_empty() {
            let message = e.notice.clone();
            rows = rows.child(
                div()
                    .id("attribute-report")
                    .px(px(5.))
                    .py_1()
                    .text_color(if e.warning { p.error } else { p.muted })
                    .whitespace_normal()
                    .child(message),
            );
        } else if e.mixed() {
            rows = rows.child(
                div()
                    .px(px(5.))
                    .py_1()
                    .text_color(p.muted)
                    .child(tr("(-) 表示部分选中, 未更改的属性保持原值")),
            );
        }
        rows
    }

    pub(super) fn edit_footer(&self, mut footer: Div, cx: &Context<Self>) -> Div {
        let e = &self.editor;
        #[cfg(windows)]
        if self.paths.len() == 1 && !e.confirm && !e.writing {
            footer = footer.child(
                button("win-properties", "系统属性")
                    .disabled(e.native || e.loading || e.draft.mask != 0)
                    .on_click(
                        cx.listener(|v, _, w, cx| v.system_dialog(FileDialog::Properties, w, cx)),
                    ),
            );
        }
        if e.writing {
            return footer.child(tr("正在处理...")).child(div().flex_1()).child(
                button("stop-attributes", "停止")
                    .disabled(e.stop.load(Ordering::Relaxed))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.editor.cancel();
                        cx.notify();
                    })),
            );
        }
        if e.confirm {
            // 与原来的应用按钮错开, 避免双击直接确认递归操作.
            return footer
                .child(
                    button("confirm-recursion", "确认应用到子项")
                        .primary()
                        .on_click(cx.listener(|v, _, w, cx| v.apply_attributes(w, cx))),
                )
                .child(div().flex_1())
                .child(
                    button("cancel-recursion", "取消").on_click(cx.listener(|v, _, _, cx| {
                        v.editor.confirm = false;
                        cx.notify();
                    })),
                );
        }
        footer = footer.child(div().flex_1());
        if self.section == Section::General && e.selected.is_some() {
            if e.draft.mask != 0 {
                footer = footer.child(button("reset-attributes", "重置").ghost().on_click(
                    cx.listener(|v, _, _, cx| {
                        v.editor.draft = Edit::default();
                        v.editor.reset_message();
                        cx.notify();
                    }),
                ));
            }
            footer = footer.child(
                button("save-attributes", "应用")
                    .primary()
                    .disabled(e.draft.mask == 0 || e.native || e.loading)
                    .on_click(cx.listener(|v, _, w, cx| v.apply_attributes(w, cx))),
            );
        }
        footer.child(close_button().when(e.draft.mask != 0, |b| b.ghost()))
    }
}
#[derive(Clone, Copy)]
enum Quick {
    Open,
    #[cfg(windows)]
    OpenWith,
    Reveal,
    Favorite(bool),
    Copy,
    Rename,
}

fn can_rename(ws: &Workspace, path: &Path) -> bool {
    let id = ws.file_target();
    let tab = ws.pane(id).tab();
    let Some(list) = &tab.listing else {
        return false;
    };
    let Some(entry) = list.row_for(path).and_then(|row| list.entry(row)) else {
        return false;
    };
    tab.selection_count() <= 1
        && tab.navigation.pending().is_none()
        && ws.can_file_command(id, FileCommand::Rename, Some(entry))
}

impl Properties {
    pub(super) fn header_actions(&self, header: Div, cx: &Context<Self>) -> Div {
        if self.paths.len() != 1 {
            return header;
        }
        let path = &self.paths[0];
        let Some(owner) = self.owner.upgrade() else {
            return header;
        };
        let ws = owner.read(cx);
        let folder = self.info.as_ref().is_some_and(|s| s.folder);
        #[cfg(target_os = "macos")]
        let package = self.editor.selected.as_ref().is_some_and(|s| s.package());
        #[cfg(not(target_os = "macos"))]
        let package = false;
        let folder = folder && !package;
        let regular = package || self.info.as_ref().is_some_and(|s| s.bytes.is_some());
        let pinned = ws.favorites.items().iter().any(|f| f.path == *path);
        let rename = can_rename(ws, path);
        let has_parent = self.parent.is_some();
        let view = cx.weak_entity();
        header.child(
            button("prop-more", "更多操作")
                .ghost()
                .dropdown_caret(true)
                .disabled(!self.editor.allow_actions() || self.editor.loading)
                .dropdown_menu(move |mut menu, _, _| {
                    for (key, action, active) in [
                        (
                            if folder {
                                "在新标签页中打开"
                            } else {
                                "打开"
                            },
                            Quick::Open,
                            folder || regular,
                        ),
                        #[cfg(windows)]
                        ("打开方式...", Quick::OpenWith, regular),
                        ("重命名", Quick::Rename, rename),
                        ("打开所在位置", Quick::Reveal, has_parent),
                        ("复制完整路径", Quick::Copy, true),
                        (
                            if pinned {
                                "取消收藏"
                            } else {
                                "添加到收藏夹"
                            },
                            Quick::Favorite(!pinned),
                            folder,
                        ),
                    ] {
                        if active {
                            let weak = view.clone();
                            menu =
                                menu.item(PopupMenuItem::new(tr(key)).on_click(move |_, w, cx| {
                                    let _ = weak.update(cx, |v, cx| v.quick(action, w, cx));
                                }));
                        }
                    }
                    menu
                }),
        )
    }

    fn quick(&mut self, action: Quick, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.allow_actions() || self.editor.loading {
            return;
        }
        let path = self.paths[0].clone();
        if matches!(action, Quick::Copy) {
            copy(path.display().to_string(), cx);
            return;
        }
        #[cfg(windows)]
        if matches!(action, Quick::OpenWith) {
            self.system_dialog(FileDialog::OpenWith, w, cx);
            return;
        }
        let folder = self.info.as_ref().is_some_and(|s| s.folder);
        #[cfg(target_os = "macos")]
        let folder = folder && !self.editor.selected.as_ref().is_some_and(|s| s.package());
        let child = w;
        let _ = self.main.update(cx, |_, w, cx| {
            if w.has_active_dialog(cx) {
                return;
            }
            let _ = self.owner.update(cx, |ws, cx| {
                if ws.privacy.active() {
                    return;
                }
                let pane = ws.file_target();
                match action {
                    Quick::Rename if can_rename(ws, &path) => {
                        let Some(list) = &ws.pane(pane).tab().listing else {
                            return;
                        };
                        let Some(entry) =
                            list.row_for(&path).and_then(|row| list.entry(row)).cloned()
                        else {
                            return;
                        };
                        child.remove_window();
                        w.activate_window();
                        ws.file_command(pane, FileCommand::Rename, Some(entry), w, cx);
                    }
                    Quick::Reveal => {
                        let hidden = self.info.as_ref().is_some_and(|info| info.hidden);
                        child.remove_window();
                        w.activate_window();
                        reveal_in_tab(ws, path, hidden, w, cx);
                    }
                    Quick::Open => {
                        child.remove_window();
                        w.activate_window();
                        if folder {
                            ws.new_tab_at(ws.active, path, w, cx);
                        } else {
                            ws.open_entry(pane, path, w, cx);
                        }
                    }
                    Quick::Favorite(add) => {
                        if add {
                            ws.add_favorite(path, w, cx);
                        } else if ws.favorites.remove(&path) {
                            ws.remember(w);
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            });
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Edit, Editor, HIDDEN, attributes};
    const FIRST_FLAG: u32 = super::FLAGS[0].0;

    #[test]
    fn mixed_flag_cycles_back_to_unchanged_without_shifting_other_controls() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("a"), dir.path().join("b")];
        for path in &paths {
            std::fs::write(path, b"test").unwrap();
        }
        let mut e = Editor::default();
        let single = attributes::load(&paths[..1], &e.stop).unwrap();
        let hide = Edit {
            mask: HIDDEN,
            value: HIDDEN,
            recursive: false,
        };
        assert_eq!(
            attributes::apply(&paths[..1], &single, hide, &e.stop).changed,
            1
        );
        e.selected = Some(Arc::new(attributes::load(&paths, &e.stop).unwrap()));
        let height = e.height();
        assert_eq!(e.state(HIDDEN), None);
        for state in [Some(true), Some(false), None] {
            e.toggle(HIDDEN);
            assert_eq!(e.state(HIDDEN), state);
            assert_eq!(e.height(), height);
        }
        assert!(e.allow_actions());
    }

    #[test]
    fn disabling_recursion_discards_only_flags_matching_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Editor::default();
        let paths = [dir.path().to_owned()];
        e.selected = Some(Arc::new(attributes::load(&paths, &e.stop).unwrap()));
        e.recurse(true);
        e.toggle(FIRST_FLAG);
        e.toggle(FIRST_FLAG);
        e.toggle(HIDDEN);
        assert_eq!(e.draft.mask, FIRST_FLAG | HIDDEN);
        e.recurse(false);
        assert_eq!(e.draft.mask, HIDDEN);
        assert!(!e.allow_actions());
    }
}
