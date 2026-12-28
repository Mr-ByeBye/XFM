//! 回收站仅按系统回收项身份操作. 原路径只用于显示和定位, 不作为删除目标.
use super::*;
use gpui::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use gpui_component::{WindowExt, dialog::DialogButtonProps, menu::ContextMenuExt};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use xfm_core::{format_size, tr};
use xfm_platform::BinItem;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Field {
    Name,
    Origin,
    #[default]
    Deleted,
    Size,
    Type,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Restore,
    Delete,
    Empty,
    Locate,
    Details,
    Open,
}
impl Task {
    fn title(self) -> &'static str {
        tr(match self {
            Self::Restore => "还原",
            Self::Delete => "永久删除",
            Self::Empty => "清空回收站",
            Self::Locate => "打开原位置",
            Self::Details => "属性",
            Self::Open => {
                if cfg!(target_os = "macos") {
                    "在 Finder 中打开废纸篓"
                } else {
                    "打开 Windows 回收站"
                }
            }
        })
    }
}
struct Row {
    item: BinItem,
    name: String,
    origin: String,
    kind: String,
    date: String,
    search: String,
}
impl From<BinItem> for Row {
    fn from(item: BinItem) -> Self {
        let name = item
            .original
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let origin = item
            .original
            .parent()
            .unwrap_or(Path::new(""))
            .display()
            .to_string();
        let kind = if item.folder {
            tr("文件夹").to_owned()
        } else {
            item.original.extension().map_or_else(
                || tr("文件").to_owned(),
                |s| s.to_string_lossy().to_uppercase(),
            )
        };
        let date = item
            .deleted
            .checked_sub(116444736000000000)
            .and_then(|v| {
                std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(v / 10000000))
            })
            .and_then(file_list::modified_text)
            .unwrap_or_else(|| "-".into());
        let search = item.original.to_string_lossy().to_lowercase();
        Self {
            item,
            name,
            origin,
            kind,
            date,
            search,
        }
    }
}

pub(crate) struct Bin {
    pub(crate) query: String,
    rows: Vec<Row>,
    visible: Vec<usize>,
    selected: BTreeSet<usize>,
    cursor: Option<usize>,
    anchor: Option<usize>,
    sort: Field,
    desc: bool,
    busy: bool,
    restore_stop: Option<Arc<AtomicBool>>,
    error: Option<String>,
    ticket: Arc<()>,
    #[cfg(windows)]
    empty_prompt: Option<gpui::AnyWindowHandle>,
    scroll: UniformListScrollHandle,
}
impl Default for Bin {
    fn default() -> Self {
        Self {
            query: String::new(),
            rows: vec![],
            visible: vec![],
            selected: Default::default(),
            cursor: None,
            anchor: None,
            sort: Field::Deleted,
            desc: true,
            busy: false,
            restore_stop: None,
            error: None,
            ticket: Arc::default(),
            #[cfg(windows)]
            empty_prompt: None,
            scroll: Default::default(),
        }
    }
}
impl Drop for Bin {
    fn drop(&mut self) {
        if let Some(stop) = &self.restore_stop {
            stop.store(true, Ordering::Relaxed);
        }
    }
}
impl Bin {
    pub(crate) fn has_items(&self) -> bool {
        !self.busy && !self.visible.is_empty()
    }
    pub(crate) fn selected(&self) -> usize {
        self.selected.len()
    }
    fn ready(&self, task: Task) -> bool {
        #[cfg(target_os = "macos")]
        if matches!(task, Task::Empty | Task::Delete) {
            return false;
        }
        #[cfg(target_os = "macos")]
        if matches!(task, Task::Locate | Task::Restore)
            && self
                .selected
                .iter()
                .any(|i| !self.rows[*i].item.original.is_absolute())
        {
            return false;
        }
        !self.busy
            && match task {
                Task::Open => true,
                Task::Empty => !self.rows.is_empty() && self.query.is_empty(),
                Task::Locate | Task::Details => self.selected.len() == 1,
                _ => !self.selected.is_empty(),
            }
    }
    pub(crate) fn filter(&mut self, text: &str) {
        if text != self.query {
            self.query = text.into();
            self.rebuild();
        }
    }
    fn rebuild(&mut self) {
        let query = self.query.to_lowercase();
        self.visible = (0..self.rows.len())
            .filter(|i| self.rows[*i].search.contains(&query))
            .collect();
        let rows = &self.rows;
        self.visible.sort_by(|a, b| {
            let (a, b) = (&rows[*a], &rows[*b]);
            let order = match self.sort {
                Field::Name => xfm_core::compare_names_naturally(a.name.as_ref(), b.name.as_ref()),
                Field::Origin => a.origin.cmp(&b.origin),
                Field::Deleted => a.item.deleted.cmp(&b.item.deleted),
                Field::Size => a.item.bytes.cmp(&b.item.bytes),
                Field::Type => a.kind.cmp(&b.kind),
            };
            if self.desc { order.reverse() } else { order }
        });
        self.selected
            .retain(|i| rows.get(*i).is_some_and(|r| r.search.contains(&query)));
        self.cursor = None;
        self.anchor = None;
        self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
    }
    fn choose(&mut self, pos: usize, extend: bool, add: bool) {
        let Some(&i) = self.visible.get(pos) else {
            return;
        };
        if !add {
            self.selected.clear()
        }
        if extend {
            let anchor = self.anchor.unwrap_or(pos);
            self.selected
                .extend(&self.visible[anchor.min(pos)..=anchor.max(pos)]);
        } else {
            self.anchor = Some(pos);
            if !self.selected.insert(i) {
                self.selected.remove(&i);
            }
        }
        self.cursor = Some(pos);
    }
    fn change_sort(&mut self, f: Field) {
        self.desc = if self.sort == f {
            !self.desc
        } else {
            matches!(f, Field::Size | Field::Deleted)
        };
        self.sort = f;
        self.rebuild()
    }
}
impl Workspace {
    fn bin_mut(&mut self, id: PaneId) -> Option<&mut Bin> {
        self.panes[id.index()].tab_mut().bin.as_mut()
    }
    pub(super) fn read_bin(&mut self, id: PaneId, cx: &mut Context<Self>) {
        self.bin_request(id, None, cx)
    }
    fn bin_request(
        &mut self,
        id: PaneId,
        job: Option<(Task, Vec<BinItem>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(bin) = self.bin_mut(id) else { return };
        if bin.busy {
            return;
        }
        bin.busy = true;
        #[cfg(windows)]
        {
            bin.empty_prompt = None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        bin.restore_stop = matches!(job, Some((Task::Restore, _))).then(|| stop.clone());
        bin.error = None;
        bin.ticket = Arc::default();
        let ticket = bin.ticket.clone();
        let api = self.browser.platform.clone();
        let task = cx.background_spawn(async move {
            let result = match job {
                Some((Task::Restore, items)) => {
                    let (count, outcome) = api.restore_bin(&items, &stop);
                    outcome.map_err(|e| {
                        let cause = match e.kind() {
                            std::io::ErrorKind::Interrupted => tr("已取消").to_owned(),
                            std::io::ErrorKind::AlreadyExists => {
                                tr("原位置已存在同名项目或回收项已变化, 已停止还原").to_owned()
                            }
                            _ => e.to_string(),
                        };
                        std::io::Error::other(format!(
                            "{} {count}/{} | {cause}",
                            tr("还原"),
                            items.len()
                        ))
                    })
                }
                Some((Task::Empty | Task::Delete, items)) => api.erase_bin(&items),
                _ => Ok(()),
            };
            (
                result,
                api.bin_items()
                    .map(|items| items.into_iter().map(Row::from).collect::<Vec<_>>()),
            )
        });
        cx.spawn(async move |weak, cx| {
            let (result, listing) = task.await;
            let _ = weak.update(cx, |ws, cx| {
                let view = ws
                    .panes
                    .iter_mut()
                    .flat_map(|p| p.tabs.iter_mut())
                    .filter_map(|t| t.bin.as_mut())
                    .find(|b| Arc::ptr_eq(&b.ticket, &ticket));
                if let Some(bin) = view {
                    bin.busy = false;
                    bin.restore_stop = None;
                    if let Ok(rows) = listing {
                        bin.rows = rows;
                        bin.selected.clear();
                        bin.rebuild();
                    } else if let Err(e) = listing {
                        bin.error = Some(e.to_string())
                    }
                    if let Err(e) = result {
                        bin.error = Some(if e.kind() == std::io::ErrorKind::AlreadyExists {
                            tr("原位置已存在同名项目或回收项已变化, 已停止还原").into()
                        } else {
                            e.to_string()
                        });
                    }
                    #[cfg(windows)]
                    if let Some(handle) = bin.empty_prompt.take()
                        && bin.error.is_none()
                        && bin.ready(Task::Empty)
                    {
                        let owner = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ =
                                handle.update(cx, |_, w, cx| {
                                    let _ =
                                        owner.update(cx, |ws, cx| {
                                            if ws.active == id
                                                && ws.pane(id).tab().bin.as_ref().is_some_and(|b| {
                                                    Arc::ptr_eq(&ticket, &b.ticket)
                                                })
                                            {
                                                ws.bin_action(id, Task::Empty, w, cx);
                                            }
                                        });
                                });
                        });
                    }
                    cx.notify()
                } else if let Err(e) = result {
                    ws.shell_menu_feedback(&e.to_string(), cx)
                }
            });
        })
        .detach();
        cx.notify()
    }
    pub(crate) fn open_system_bin(&self, cx: &mut Context<Self>) {
        let api = self.browser.platform.clone();
        cx.spawn(async move |weak, cx| {
            if let Err(e) = cx.background_spawn(async move { api.system_bin() }).await {
                let _ = weak.update(cx, |ws, cx| ws.shell_menu_feedback(&e.to_string(), cx));
            }
        })
        .detach();
    }

    #[cfg(windows)]
    pub(crate) fn confirm_empty_bin(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        self.open_place(true, w, cx);
        let id = self.active;
        if self
            .pane(id)
            .tab()
            .bin
            .as_ref()
            .is_some_and(|b| !b.query.is_empty())
        {
            self.close_filter(id, w, cx);
        }
        // 只允许本次完整列表返回后弹出确认框, 切换标签或再次刷新即失效
        self.read_bin(id, cx);
        if let Some(bin) = self.bin_mut(id)
            && bin.busy
        {
            bin.empty_prompt = Some(w.window_handle());
        }
    }

    pub(crate) fn bin_details(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        self.bin_action(id, Task::Details, w, cx)
    }
    fn bin_action(&mut self, id: PaneId, task: Task, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let Some(bin) = &self.pane(id).tab().bin else {
            return;
        };
        if !bin.ready(task) {
            return;
        }
        if task == Task::Open {
            self.open_system_bin(cx);
            return;
        }
        if matches!(task, Task::Locate | Task::Details) {
            let Some(row) = bin.selected.first().and_then(|i| bin.rows.get(*i)) else {
                return;
            };
            if task == Task::Locate {
                if let Some(parent) = row.item.original.parent() {
                    self.new_tab_at(id, parent.into(), w, cx)
                }
            } else {
                let fields = [
                    ("名称", row.name.clone()),
                    ("原位置", row.origin.clone()),
                    ("类型", row.kind.clone()),
                    ("大小", format_size(row.item.bytes)),
                    ("删除时间", row.date.clone()),
                ];
                crate::tool_window::open(
                    "bin-details",
                    "属性",
                    [500., 255.],
                    [425., 205.],
                    w,
                    cx,
                    move |_, cx| {
                        crate::tool_window::content(
                            move |win, cx| {
                                let p = crate::theme::Palette::new(
                                    gpui_component::Theme::global(cx).is_dark(),
                                );
                                let rows = div()
                                    .id("bin-property-fields")
                                    .overflow_y_scroll()
                                    .max_h(
                                        (win.viewport_size().height - px(30.))
                                            .clamp(px(90.), px(275.)),
                                    )
                                    .children(fields.iter().enumerate().map(|(i, (k, v))| {
                                        let text = v.clone();
                                        div()
                                            .id(("bin-field", i))
                                            .group("bin-field")
                                            .flex()
                                            .gap_2()
                                            .items_center()
                                            .min_h(px(32.))
                                            .px_1()
                                            .rounded_sm()
                                            .hover(move |d| d.bg(p.hover))
                                            .child(
                                                div()
                                                    .w(px(86.))
                                                    .text_color(p.muted)
                                                    .flex_none()
                                                    .child(tr(k)),
                                            )
                                            .child(div().flex_1().min_w_0().child(v.clone()))
                                            .child(
                                                div()
                                                    .id(("bin-copy", i))
                                                    .cursor_pointer()
                                                    .flex_none()
                                                    .opacity(0.55)
                                                    .group_hover("bin-field", |d| d.opacity(1.))
                                                    .child(
                                                        crate::icons::icon("copy")
                                                            .size(px(14.))
                                                            .text_color(p.muted),
                                                    )
                                                    .tooltip(|w, cx| {
                                                        gpui_component::tooltip::Tooltip::new(tr(
                                                            "复制",
                                                        ))
                                                        .build(w, cx)
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            gpui::ClipboardItem::new_string(
                                                                text.clone(),
                                                            ),
                                                        )
                                                    }),
                                            )
                                    }));
                                div().child(rows)
                            },
                            cx,
                        )
                    },
                );
            }
            return;
        }
        let items = if task == Task::Empty {
            bin.rows.iter().map(|r| r.item.clone()).collect::<Vec<_>>()
        } else {
            bin.selected
                .iter()
                .map(|i| bin.rows[*i].item.clone())
                .collect()
        };
        let mut names = items
            .iter()
            .take(4)
            .map(|i| i.original.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        if items.len() > 4 {
            names.push_str("\n...")
        }
        let owner = cx.weak_entity();
        let ticket = bin.ticket.clone();
        let text = tr(if task == Task::Restore {
            "还原到原位置, 遇到同名项目将停止"
        } else {
            "将永久删除以下回收项, 无法撤销"
        });
        let label = format!("{} ({} {})", text, items.len(), tr("项"));
        let items = Arc::new(items);
        let drag = crate::operations::dialog_drag::DialogDrag::named("bin-operation", true, cx);
        w.open_dialog(cx, move |d, win, cx| {
            let p = crate::theme::Palette::new(gpui_component::Theme::global(cx).is_dark());
            let owner = owner.clone();
            let ticket = ticket.clone();
            let items = items.clone();
            drag.standard(d, win, task.title(), 490., 320.)
                .confirm()
                .keyboard(task == Task::Restore)
                .button_props(
                    DialogButtonProps::default()
                        .ok_variant(if task == Task::Restore {
                            gpui_component::button::ButtonVariant::Primary
                        } else {
                            gpui_component::button::ButtonVariant::Danger
                        })
                        .ok_text(task.title())
                        .cancel_text(tr("取消")),
                )
                .child(
                    div()
                        .when(task != Task::Restore, |d| d.text_color(p.error))
                        .child(label.clone()),
                )
                .child(
                    div()
                        .max_h(px(148.))
                        .id("bin-confirm-items")
                        .bg(p.header)
                        .rounded_sm()
                        .p_2()
                        .text_color(p.muted)
                        .overflow_y_scroll()
                        .child(names.clone()),
                )
                .on_ok(move |_, _, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        if !ws.privacy.active()
                            && ws
                                .pane(id)
                                .tab()
                                .bin
                                .as_ref()
                                .is_some_and(|b| Arc::ptr_eq(&ticket, &b.ticket) && !b.busy)
                        {
                            ws.bin_request(id, Some((task, items.as_ref().clone())), cx)
                        }
                    });
                    true
                })
        });
    }

    fn bin_motion(&mut self, id: PaneId, step: isize, extend: bool, cx: &mut Context<Self>) {
        if let Some(b) = self.bin_mut(id)
            && !b.visible.is_empty()
        {
            let last = b.visible.len() - 1;
            let i = b.cursor.map_or(
                if step < 0 && step != isize::MIN || step == isize::MAX {
                    last
                } else {
                    0
                },
                |i| i.saturating_add_signed(step).min(last),
            );
            b.choose(i, extend, false);
            b.scroll.scroll_to_item(i, ScrollStrategy::Center);
            cx.notify()
        }
    }
    pub(super) fn bin_list(&self, id: PaneId, width: f32, cx: &mut Context<Self>) -> Div {
        let Some(bin) = &self.pane(id).tab().bin else {
            return div();
        };
        let p = self.palette;
        let mut root = div()
            .key_context("XfmFileList")
            .track_focus(&self.pane(id).list_focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(p.canvas)
            .on_action(cx.listener(move |ws, _: &SelectAll, _, cx| {
                if let Some(b) = ws.bin_mut(id) {
                    b.selected = b.visible.iter().copied().collect();
                    cx.notify()
                }
            }))
            .on_action(cx.listener(move |ws, _: &ClearSelection, w, cx| {
                if let Some(b) = ws.bin_mut(id) {
                    if !b.query.is_empty() {
                        ws.close_filter(id, w, cx)
                    } else {
                        b.selected.clear();
                        b.cursor = None;
                        b.anchor = None;
                        cx.notify()
                    }
                }
            }));
        macro_rules! keys {
            ($($action:ty => $task:ident),* $(,)?) => {
                $(root = root.on_action(cx.listener(move |ws, _: &$action, w, cx| {
                    ws.bin_action(id, Task::$task, w, cx)
                }));)*
            }
        }
        keys!(
            DeleteSelected => Delete,
            PermanentDelete => Delete,
            OpenSelection => Details,
            FileDetails => Details,
        );
        macro_rules! motions {
            ($($action:ty => $step:expr, $extend:literal);* $(;)?) => {
                $(root = root.on_action(cx.listener(move |ws, _: &$action, _, cx| {
                    ws.bin_motion(id, $step, $extend, cx)
                }));)*
            }
        }
        motions!(
            RowUp => -1, false; RowDown => 1, false;
            ExtendUp => -1, true; ExtendDown => 1, true;
            RowFirst => isize::MIN, false; RowLast => isize::MAX, false;
            RowPageDown => 12, false; RowPageUp => -12, false;
            ExtendFirst => isize::MIN, true; ExtendLast => isize::MAX, true;
            ExtendPageDown => 12, true; ExtendPageUp => -12, true;
        );
        let mut bar = div()
            .flex()
            .items_center()
            .h(theme::TOOLBAR)
            .px(theme::GAP)
            .gap(theme::GAP)
            .border_b_1()
            .border_color(p.border);
        for (i, task) in [
            Task::Restore,
            #[cfg(windows)]
            Task::Empty,
            Task::Open,
        ]
        .into_iter()
        .enumerate()
        {
            bar = bar.child(
                Button::new(("bin-tool", i))
                    .small()
                    .compact()
                    .ghost()
                    .label(task.title())
                    .disabled(!bin.ready(task))
                    .on_click(cx.listener(move |ws, _, w, cx| ws.bin_action(id, task, w, cx))),
            );
        }
        if let Some(stop) = bin.restore_stop.clone() {
            bar = bar.child(
                Button::new("cancel-restore")
                    .small()
                    .compact()
                    .outline()
                    .label(tr("取消"))
                    .disabled(stop.load(Ordering::Relaxed))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        stop.store(true, Ordering::Relaxed);
                        cx.notify();
                    })),
            );
        }
        let fields = [
            (Field::Name, "名称"),
            (Field::Origin, "原位置"),
            (Field::Deleted, "删除时间"),
            (Field::Size, "大小"),
            (Field::Type, "类型"),
        ];
        let shown = if width < 460. {
            2
        } else if width < 580. {
            3
        } else if width < 690. {
            4
        } else {
            5
        };
        let sizes = match shown {
            2 => [width * 0.48, width * 0.52, 0., 0., 0.],
            3 => [(width - 156.) * 0.48, (width - 156.) * 0.52, 156., 0., 0.],
            4 => [(width - 248.) * 0.48, (width - 248.) * 0.52, 156., 92., 0.],
            _ => [(width - 350.) * 0.48, (width - 350.) * 0.52, 160., 96., 94.],
        };
        let mut header = div()
            .flex()
            .items_center()
            .bg(p.header)
            .h(theme::ROW)
            .border_b_1()
            .border_color(p.border);
        for (i, (key, label)) in fields.into_iter().take(shown).enumerate() {
            header = header.child(
                div()
                    .id(("bin-head", i))
                    .flex()
                    .h_full()
                    .items_center()
                    .gap(theme::GAP)
                    .w(px(sizes[i]))
                    .px(theme::INSET)
                    .cursor_pointer()
                    .border_r_1()
                    .border_color(p.border)
                    .hover(move |d| d.bg(p.hover))
                    .child(tr(label))
                    .when(bin.sort == key, |d| {
                        d.child(
                            icon(if bin.desc { "down" } else { "up" })
                                .size(px(11.))
                                .text_color(p.accent),
                        )
                    })
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        ws.activate_pane(id, w, cx);
                        if let Some(bin) = ws.bin_mut(id) {
                            bin.change_sort(key);
                            cx.notify()
                        }
                    })),
            );
        }
        root = root.child(bar).child(header);
        let total = bin.visible.len();
        let scroll = bin.scroll.clone();
        let list = uniform_list(
            ("recycle", id.index()),
            total,
            cx.processor(move |ws, range: std::ops::Range<usize>, _, cx| {
                let Some(b) = &ws.pane(id).tab().bin else {
                    return Vec::new();
                };
                range
                    .filter_map(|pos| {
                        let &i = b.visible.get(pos)?;
                        let row = b.rows.get(i)?;
                        let cells = [
                            row.name.clone(),
                            row.origin.clone(),
                            row.date.clone(),
                            format_size(row.item.bytes),
                            row.kind.clone(),
                        ];
                        let owner = cx.weak_entity();
                        let ticket = b.ticket.clone();
                        let tip = row.item.original.display().to_string();
                        Some(
                            div()
                                .id(i)
                                .w_full()
                                .h(theme::ROW)
                                .flex()
                                .items_center()
                                .bg(if b.selected.contains(&i) {
                                    if ws.active == id {
                                        p.selected
                                    } else {
                                        p.inactive_selected
                                    }
                                } else if pos % 2 == 1 && !ws.desktop.view.hide_stripes {
                                    p.alternate
                                } else {
                                    p.canvas
                                })
                                .when(!b.selected.contains(&i), |d| {
                                    d.hover(move |d| d.bg(p.hover))
                                })
                                .children(cells.into_iter().take(shown).enumerate().map(
                                    |(n, v)| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .px(theme::INSET)
                                            .gap(theme::GAP)
                                            .w(px(sizes[n]))
                                            .when(n == 0, |d| {
                                                d.child(
                                                    icon(if row.item.folder {
                                                        "folder"
                                                    } else {
                                                        "file"
                                                    })
                                                    .size(px(16.))
                                                    .text_color(if row.item.folder {
                                                        p.folder
                                                    } else {
                                                        p.muted
                                                    }),
                                                )
                                            })
                                            .child(div().min_w_0().flex_1().truncate().child(v))
                                    },
                                ))
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                                })
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |ws, _, w, cx| {
                                        ws.activate_pane(id, w, cx);
                                        ws.pane(id).list_focus.focus(w);
                                        if let Some(b) = ws.bin_mut(id)
                                            && !b.selected.contains(&i)
                                        {
                                            b.choose(pos, false, false);
                                            cx.notify()
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |ws, e: &ClickEvent, w, cx| {
                                    ws.activate_pane(id, w, cx);
                                    ws.pane(id).list_focus.focus(w);
                                    if let Some(bin) = ws.bin_mut(id) {
                                        bin.choose(
                                            pos,
                                            e.modifiers().shift,
                                            e.modifiers().control || e.modifiers().platform,
                                        );
                                        cx.notify()
                                    }
                                    if e.click_count() == 2 {
                                        ws.bin_action(id, Task::Details, w, cx)
                                    }
                                }))
                                .context_menu(move |mut menu, _, cx| {
                                    let Some(view) = owner.upgrade() else {
                                        return menu;
                                    };
                                    let Some(b) = view
                                        .read(cx)
                                        .pane(id)
                                        .tab()
                                        .bin
                                        .as_ref()
                                        .filter(|b| Arc::ptr_eq(&ticket, &b.ticket))
                                    else {
                                        return menu;
                                    };
                                    for task in [
                                        Task::Restore,
                                        Task::Locate,
                                        Task::Details,
                                        #[cfg(windows)]
                                        Task::Delete,
                                        Task::Open,
                                    ] {
                                        let target = owner.clone();
                                        let token = ticket.clone();
                                        if task == Task::Delete || task == Task::Open {
                                            menu = menu.separator()
                                        }
                                        menu = menu.item(
                                            PopupMenuItem::new(task.title())
                                                .disabled(!b.ready(task))
                                                .on_click(move |_, w, cx| {
                                                    let _ = target.update(cx, |ws, cx| {
                                                        if ws
                                                            .pane(id)
                                                            .tab()
                                                            .bin
                                                            .as_ref()
                                                            .is_some_and(|b| {
                                                                Arc::ptr_eq(&b.ticket, &token)
                                                            })
                                                        {
                                                            ws.bin_action(id, task, w, cx)
                                                        }
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(scroll.clone())
        .flex_1()
        .w_full();
        let count = format!(
            "{} {}    {} {}",
            total,
            tr("项"),
            tr("已选"),
            bin.selected.len()
        );
        if total == 0 {
            root = root.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.muted)
                    .child(tr(if bin.busy {
                        "正在读取..."
                    } else if bin.error.is_some() {
                        "无法读取目录"
                    } else if bin.query.is_empty() {
                        "回收站为空"
                    } else {
                        "没有匹配项目"
                    })),
            );
        } else {
            root = root.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(Scrollbar::vertical(&scroll)),
            );
        }
        root.child(
            div()
                .h(theme::FOOTER)
                .border_t_1()
                .border_color(p.border)
                .px(theme::INSET)
                .flex()
                .items_center()
                .text_sm()
                .when(bin.error.is_some(), |d| d.text_color(p.error))
                .child(div().truncate().child(bin.error.clone().unwrap_or_else(|| {
                    if bin.busy {
                        tr("正在处理...").to_owned()
                    } else {
                        count
                    }
                }))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_names_stay_distinct_and_filter_drops_hidden_selection() {
        let mut b = Bin::default();
        for (id, dir) in ["A", "B", "C"].into_iter().enumerate() {
            b.rows.push(
                BinItem {
                    item: format!("item{id}").into(),
                    original: PathBuf::from(dir).join("duplicate.txt"),
                    deleted: id as u64,
                    bytes: id as u64,
                    folder: false,
                }
                .into(),
            )
        }
        b.rebuild();
        b.choose(0, false, false);
        b.choose(1, true, false);
        assert_eq!(b.selected, BTreeSet::from([2, 1]));
        b.change_sort(Field::Origin);
        assert_eq!(b.selected.len(), 2);
        b.filter(&format!("C{}", std::path::MAIN_SEPARATOR));
        assert_eq!(b.selected, BTreeSet::from([2]));
        assert!(!b.ready(Task::Empty));
        b.filter("");
        assert_eq!(b.selected.len(), 1);
        b.choose(1, false, true);
        assert_eq!(b.selected.len(), 2);
    }
}
