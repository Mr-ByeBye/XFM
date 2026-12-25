use super::*;
use gpui::{
    FontWeight, MouseButton, Pixels, Point, Render, ScrollStrategy, UniformListScrollHandle,
    WeakEntity, anchored, point,
};
use gpui_component::{
    input::{Enter, Escape, MoveDown, MoveUp},
    tooltip::Tooltip,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::tr;

pub(super) fn arrow(
    ws: &Workspace,
    id: PaneId,
    dir: Option<PathBuf>,
    i: usize,
    cx: &Context<Workspace>,
) -> impl IntoElement + use<> {
    let active = ws.folder_picker.as_ref().is_some_and(|m| {
        let m = m.read(cx);
        m.pane == id && m.dir == dir
    });
    let p = ws.palette;
    let tip = if dir.is_some() {
        tr("显示子文件夹")
    } else {
        tr("磁盘与位置")
    };
    div()
        .id(("path-children", i))
        .flex_none()
        .w(px(17.))
        .h(px(23.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .cursor_pointer()
        .when(active, |d| d.bg(p.selected))
        .hover(move |s| s.bg(p.hover))
        .when(!active, |d| {
            d.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        })
        .child(
            icon(if active { "down" } else { "chevron" })
                .size(px(11.))
                .text_color(p.muted),
        )
        .on_click(cx.listener(move |ws, _, w, cx| ws.pick_folder(id, dir.clone(), w, cx)))
}
struct Item {
    name: String,
    path: PathBuf,
    current: bool,
}
pub(crate) struct Picker {
    owner: WeakEntity<Workspace>,
    pane: PaneId,
    tab: usize,
    path: PathBuf,
    dir: Option<PathBuf>,
    anchor: Point<Pixels>,
    field: Entity<InputState>,
    rows: Arc<Vec<Item>>,
    found: Arc<Vec<usize>>,
    cursor: usize,
    scroll: UniformListScrollHandle,
    cancel: Arc<AtomicBool>,
    _watch: Subscription,
    task: Option<gpui::Task<()>>,
    filter: Option<gpui::Task<()>>,
    status: &'static str,
}
impl Drop for Picker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl Workspace {
    fn pick_folder(
        &mut self,
        id: PaneId,
        dir: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        self.activate_pane(id, w, cx);
        let tab = self.pane(id).tab();
        let key = tab.id;
        let path = tab.path().to_owned();
        let hidden = tab.sort.show_hidden;
        let listing = tab
            .normal_listing()
            .filter(|_| dir.as_deref() == Some(path.as_path()))
            .map(|l| l.directory.clone());
        let drives = self
            .browser
            .places
            .iter()
            .filter(|p| p.kind == xfm_platform::PlaceKind::Volume)
            .map(|p| Item {
                path: p.path.clone(),
                name: crate::sidebar::place_label(p).1,
                current: path.starts_with(&p.path),
            })
            .collect();
        let field = cx.new(|cx| InputState::new(w, cx).placeholder(tr("输入名称或首字母")));
        let owner = cx.weak_entity();
        let platform = self.browser.platform.clone();
        let pos = w.mouse_position();
        let anchor = point(pos.x - px(8.), pos.y + px(14.));
        self.folder_picker = Some(cx.new(|cx| {
            let watch = cx.subscribe(&field, |this: &mut Picker, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.refine(cx)
                }
            });
            let mut picker = Picker {
                owner,
                pane: id,
                tab: key,
                path: path.clone(),
                dir: dir.clone(),
                anchor,
                field: field.clone(),
                rows: Default::default(),
                found: Default::default(),
                cursor: 0,
                scroll: Default::default(),
                cancel: Arc::new(AtomicBool::new(false)),
                _watch: watch,
                task: None,
                filter: None,
                status: tr("正在读取目录"),
            };
            if let Some(parent) = dir {
                let stop = picker.cancel.clone();
                let load = cx.background_spawn(async move {
                    xfm_filesystem::address::child_folders(
                        platform.as_ref(),
                        &parent,
                        hidden,
                        listing.as_ref(),
                        &stop,
                    )
                    .map(|folders| {
                        folders
                            .into_iter()
                            .map(|p| Item {
                                name: path_title(&p),
                                current: path.starts_with(&p),
                                path: p,
                            })
                            .collect()
                    })
                });
                picker.task = Some(cx.spawn(async move |weak, cx| {
                    let result = load.await;
                    let _ = weak.update(cx, |this, cx| match result {
                        Ok(rows) => this.loaded(rows, cx),
                        Err(_) => {
                            this.status = tr("无法读取目录");
                            cx.notify();
                        }
                    });
                }));
            } else {
                picker.loaded(drives, cx);
            }
            picker
        }));
        field.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }
}
impl Picker {
    fn loaded(&mut self, rows: Vec<Item>, cx: &mut Context<Self>) {
        self.status = tr("没有匹配项");
        self.rows = Arc::new(rows);
        self.refine(cx);
    }
    fn refine(&mut self, cx: &mut Context<Self>) {
        self.filter = None;
        let q = self.field.read(cx).value().trim().to_lowercase();
        let rows = self.rows.clone();
        self.cursor = 0;
        self.found = Default::default();
        if q.is_empty() {
            self.found = Arc::new((0..rows.len()).collect());
            self.cursor = rows.iter().position(|i| i.current).unwrap_or(0);
            self.scroll
                .scroll_to_item(self.cursor, ScrollStrategy::Center);
        } else {
            let job = cx.background_spawn(async move {
                rows.iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let name = item.name.to_lowercase();
                        (name.contains(&q)
                            || (!name.is_ascii()
                                && q.is_ascii()
                                && crate::commands::phonetic_keys(&name).1.starts_with(&q)))
                        .then_some(i)
                    })
                    .collect()
            });
            self.filter = Some(cx.spawn(async move |weak, cx| {
                let indices = job.await;
                let _ = weak.update(cx, |this, cx| {
                    this.found = Arc::new(indices);
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }
    fn choose(&self, index: Option<usize>, new_tab: bool, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |ws, cx| {
            ws.folder_picker = None;
            let tab = ws.pane(self.pane).tab();
            if !ws.privacy.active()
                && tab.id == self.tab
                && tab.path() == self.path
                && let Some(item) = index.and_then(|i| self.rows.get(i))
            {
                if new_tab {
                    ws.new_tab_at(self.pane, item.path.clone(), w, cx);
                } else {
                    ws.navigate(self.pane, item.path.clone(), w, cx);
                }
            } else {
                ws.pane(ws.active).list_focus.focus(w);
            }
            cx.notify();
        });
    }
}
impl Render for Picker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let p = owner.read(cx).palette;
        let n = self.found.len();
        let entity = cx.entity();
        let list = gpui::uniform_list("folder-list", n, move |range, _, cx| {
            entity.update(cx, |this, cx| {
                range
                    .filter_map(|i| {
                        let index = *this.found.get(i)?;
                        let row = this.rows.get(index)?;
                        let tip = row.path.display().to_string();
                        Some(
                            div()
                                .id(("folder-option", index))
                                .w_full()
                                .h(theme::ROW)
                                .px_2()
                                .flex()
                                .gap_2()
                                .items_center()
                                .cursor_pointer()
                                .when(i == this.cursor, |d| d.bg(p.selected))
                                .hover(move |s| s.bg(p.hover))
                                .child(
                                    icon(if this.dir.is_some() { "folder" } else { "disk" })
                                        .size(px(15.)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .when(row.current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                        .child(row.name.clone()),
                                )
                                .when(row.current, |d| {
                                    d.child(icon("check").size(px(13.)).text_color(p.accent))
                                })
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.choose(Some(index), false, w, cx)
                                }))
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.choose(Some(index), true, w, cx)
                                    }),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        })
        .track_scroll(self.scroll.clone())
        .w_full()
        .h(theme::ROW * n.min(11) as f32);
        let panel = div()
            .id("folder-picker")
            .flex()
            .flex_col()
            .w(px(268.).min(w.viewport_size().width - px(12.)))
            .p_1()
            .gap_1()
            .bg(p.canvas)
            .text_color(p.text)
            .rounded(theme::RADIUS)
            .border_1()
            .border_color(p.border)
            .shadow_lg()
            .occlude()
            .child(Input::new(&self.field).small())
            .when(n > 0, |d| d.child(list))
            .when(n == 0, |d| {
                d.child(div().p_2().text_color(p.muted).child(self.status))
            })
            .capture_action(cx.listener(|this, _: &Escape, w, cx| {
                cx.stop_propagation();
                this.choose(None, false, w, cx)
            }))
            .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                cx.stop_propagation();
                if let Some(&i) = this.found.get(this.cursor) {
                    this.choose(Some(i), false, w, cx)
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                if n > 0 {
                    this.cursor = (this.cursor + 1) % n;
                    this.scroll
                        .scroll_to_item(this.cursor, ScrollStrategy::Center);
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                if n > 0 {
                    this.cursor = (this.cursor + n - 1) % n;
                    this.scroll
                        .scroll_to_item(this.cursor, ScrollStrategy::Center);
                    cx.notify();
                }
            }));
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("dismiss-folder-picker")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.choose(None, false, w, cx)
                        }),
                    ),
            )
            .child(
                anchored()
                    .position(self.anchor)
                    .snap_to_window()
                    .child(panel),
            )
    }
}
