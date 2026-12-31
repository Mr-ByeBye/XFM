use super::{Entry, format_size, modified_text, theme};
use crate::{icons::file, theme::Palette};
use gpui::{Div, FontWeight, div, prelude::*, px};
use xfm_filesystem::preview::Summary;

fn title(entry: &Entry, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(theme::INSET)
        .flex_none()
        .child(file::entry(entry, p).size(theme::TOOLBAR))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(entry.name().to_string_lossy().into_owned()),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(p.muted)
                        .child(entry.path.to_string_lossy().into_owned()),
                ),
        )
}

use super::Preview;
use crate::icons::icon;
use gpui::{Context, uniform_list};
use std::{ops::Range, sync::Arc};
use xfm_platform::FileId;
mod navigation;
pub(crate) use navigation::FolderTarget;
pub(super) use navigation::Parent;

#[derive(Default)]
pub(super) struct Tree {
    rows: Vec<Row>,
    nav: Option<Box<navigation::Navigation>>,
    show_hidden: bool,
    count: usize,
}

struct Row {
    depth: usize,
    item: Item,
}
enum Item {
    Entry(Arc<Entry>, Option<FileId>),
    Note(&'static str),
    Loading(Arc<()>),
}

fn children(items: Vec<Entry>, depth: usize, hidden: bool, more: bool) -> Vec<Row> {
    let note = if more {
        Some(xfm_core::tr("仅显示本层的部分项目"))
    } else if items.is_empty() {
        Some(if hidden {
            xfm_core::tr("仅含隐藏项目")
        } else {
            xfm_core::tr("空文件夹")
        })
    } else {
        None
    };
    items
        .into_iter()
        .map(|entry| Row {
            depth,
            item: Item::Entry(Arc::new(entry), None),
        })
        .chain(note.map(|text| Row {
            depth,
            item: Item::Note(text),
        }))
        .collect()
}

impl Tree {
    pub fn reset(&mut self, mut value: Summary, show_hidden: bool) -> Summary {
        if let Summary::Folder {
            items,
            more,
            hidden,
            ..
        } = &mut value
        {
            self.nav = Some(Box::default());
            self.count = items.len();
            self.show_hidden = show_hidden;
            self.rows = children(std::mem::take(items), 0, *hidden, *more);
        }
        value
    }
    fn expanded(&self, i: usize) -> bool {
        self.rows
            .get(i + 1)
            .is_some_and(|next| next.depth > self.rows[i].depth)
    }
    fn collapse(&mut self, i: usize) {
        let depth = self.rows[i].depth;
        let count = self.rows[i + 1..]
            .iter()
            .take_while(|r| r.depth > depth)
            .count();
        self.rows.drain(i + 1..i + 1 + count);
        if let Item::Entry(_, id) = &mut self.rows[i].item {
            *id = None;
        }
    }
    fn finish(&mut self, token: &std::sync::Weak<()>, result: std::io::Result<Summary>) {
        let Some(i) = self
            .rows
            .iter()
            .position(|r| matches!(&r.item, Item::Loading(t) if token.ptr_eq(&Arc::downgrade(t))))
        else {
            return;
        };
        let depth = self.rows[i].depth;
        let text = match result {
            Ok(Summary::Folder {
                id,
                items,
                hidden,
                more,
            }) => {
                if let Item::Entry(_, parent) = &mut self.rows[i - 1].item {
                    *parent = Some(id);
                }
                self.rows
                    .splice(i..=i, children(items, depth, hidden, more));
                return;
            }
            Ok(Summary::Status(text)) => text,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                xfm_core::tr("没有读取权限")
            }
            _ => xfm_core::tr("无法读取目录, 折叠后可重试"),
        };
        self.rows[i].item = Item::Note(text);
    }
}

impl Preview {
    fn toggle_folder(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(Summary::Folder { id, .. }) = &self.summary else {
            return;
        };
        let tree = &mut self.folders;
        if tree.expanded(i) {
            tree.collapse(i);
            cx.notify();
            return;
        }
        let Some(Row {
            depth,
            item: Item::Entry(entry, _),
        }) = tree.rows.get(i)
        else {
            return;
        };
        let depth = *depth + 1;
        let limit = if depth > 12 {
            Some(xfm_core::tr("已达预览深度上限"))
        } else if tree
            .rows
            .iter()
            .filter(|row| matches!(row.item, Item::Loading(_) | Item::Entry(_, Some(_))))
            .count()
            >= 16
        {
            Some(xfm_core::tr("请先折叠其他目录"))
        } else {
            None
        };
        if let Some(text) = limit {
            tree.rows.insert(
                i + 1,
                Row {
                    depth,
                    item: Item::Note(text),
                },
            );
            cx.notify();
            return;
        }
        let platform = self.platform.clone();
        let ancestors = tree.ancestors(&self.entry.path, *id, i);
        let entry = entry.clone();
        let show_hidden = tree.show_hidden;
        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        tree.rows.insert(
            i + 1,
            Row {
                depth,
                item: Item::Loading(token),
            },
        );
        cx.notify();
        // 行被折叠或切换到另一份预览就释放唯一强引用, 迟到的结果不能写入重开的同名目录
        let job = cx.background_spawn(async move {
            let result = xfm_filesystem::preview::child_summary(
                platform.as_ref(),
                &ancestors,
                &entry,
                show_hidden,
                || weak.strong_count() == 0,
            );
            (weak, result)
        });
        cx.spawn(async move |view, cx| {
            let (weak, result) = job.await;
            if weak.strong_count() != 0 {
                let _ = view.update(cx, |this, cx| {
                    this.folders.finish(&weak, result);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

fn folder_row(tree: &Tree, i: usize, p: Palette, cx: &Context<Preview>) -> gpui::AnyElement {
    let row = &tree.rows[i];
    let depth = row.depth.saturating_sub(tree.level());
    let line = div()
        .w_full()
        .h(theme::ROW)
        .flex()
        .items_center()
        .gap(theme::GAP)
        .pl(px(depth as f32 * 15. + 4.))
        .pr(px(16.))
        .overflow_hidden();
    let entry = match &row.item {
        Item::Entry(entry, _) => entry,
        other => {
            return line
                .pl(px(depth as f32 * 15. + 22.))
                .text_color(p.muted)
                .child(match other {
                    Item::Note(text) => *text,
                    _ => xfm_core::tr("正在读取..."),
                })
                .into_any_element();
        }
    };
    let link = entry.symlink || entry.details.attributes().is_some_and(|a| a.link);
    let folder = !link && entry.kind == xfm_core::Kind::Directory;
    let detail = if link {
        xfm_core::tr("链接").into()
    } else {
        entry.size.map(format_size).unwrap_or_default()
    };
    let shown = entry.clone();
    line.id(("folder-item", i))
        .when(tree.selected(entry), |d| d.bg(p.selected))
        .when(tree.highlight(entry), |d| {
            d.bg(p.selected).border_1().border_color(p.accent)
        })
        .child(
            div()
                .id(("folder-arrow", i))
                .flex_none()
                .w(px(16.))
                .h_full()
                .flex()
                .items_center()
                .when(folder, |d| {
                    let expected = shown.clone();
                    d.cursor_pointer()
                        .hover(|d| d.bg(p.inactive_selected))
                        .on_click(cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            if let Some(at) = this.folders.shown_index(&expected) {
                                this.focus.focus(win);
                                this.toggle_folder(at, cx);
                            }
                        }))
                        .child(
                            icon(if tree.expanded(i) { "down" } else { "chevron" })
                                .size(px(13.))
                                .text_color(p.muted),
                        )
                }),
        )
        .child(file::entry(entry, p).size(px(16.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(entry.name().to_string_lossy().into_owned()),
        )
        .child(
            div()
                .flex_none()
                .ml(px(6.))
                .text_color(p.muted)
                .child(detail),
        )
        .when(!link, |d| {
            d.cursor_pointer()
                .hover(|d| d.bg(p.hover))
                .on_click(cx.listener(move |this, _, win, cx| {
                    cx.stop_propagation();
                    this.open_row(&shown, win, cx)
                }))
        })
        .into_any_element()
}

#[test]
fn folding_discards_pending_descendants_only() {
    let token = Arc::new(());
    let weak = Arc::downgrade(&token);
    let mut tree = Tree {
        rows: vec![
            Row {
                depth: 0,
                item: Item::Note("a"),
            },
            Row {
                depth: 1,
                item: Item::Note("b"),
            },
            Row {
                depth: 2,
                item: Item::Loading(token),
            },
            Row {
                depth: 0,
                item: Item::Note("c"),
            },
        ],
        ..Tree::default()
    };
    assert!(tree.expanded(0));
    tree.collapse(0);
    assert_eq!(weak.strong_count(), 0);
    tree.finish(&weak, Ok(Summary::Status("stale")));
    assert!(!tree.expanded(0));
    assert_eq!(tree.rows.len(), 2);
}

pub(super) fn view(
    value: &Summary,
    preview: &Preview,
    p: Palette,
    cx: &Context<Preview>,
) -> (Div, String) {
    let serial = preview.serial;
    let entry = &preview.entry;
    let content = div()
        .flex()
        .flex_col()
        .w_full()
        .p(theme::INSET)
        .gap(theme::INSET);
    if let Summary::Folder { more, hidden, .. } = value {
        let tree = &preview.folders;
        let visible = tree.visible();
        let info = if tree.level() > 0 {
            let count = tree.rows[visible.clone()]
                .iter()
                .filter(|r| r.depth == tree.level() && matches!(r.item, Item::Entry(..)))
                .count();
            xfm_core::i18n::render("{} 项", &[count.to_string()])
        } else if *more {
            xfm_core::i18n::render("首层仅显示部分项目 ({} 项)", &[format!("{}", tree.count)])
        } else if *hidden {
            xfm_core::i18n::render("首层 {} 项可见", &[format!("{}", tree.count)])
        } else {
            xfm_core::i18n::render("首层共 {} 项", &[format!("{}", tree.count)])
        };
        let start = visible.start;
        let list = uniform_list(
            ("folder-preview", serial),
            visible.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|i| i + start)
                    .filter(|i| *i < this.folders.rows.len())
                    .map(|i| folder_row(&this.folders, i, p, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .when_some(tree.scroll(), |list, scroll| list.track_scroll(scroll))
        .flex_1()
        .min_h_0()
        .border_t_1()
        .border_color(p.line);
        if preview.pane.is_some() {
            return (
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(list)
                    .children(preview.folder_drop_bar(p, cx)),
                info,
            );
        }
        return (content.h_full().child(title(entry, p)).child(list), info);
    }
    let mut details = div().border_t_1().border_color(p.line).pt(theme::GAP);
    let row = |name: &'static str, value: String| {
        div()
            .h(theme::ROW)
            .flex()
            .items_center()
            .child(div().w(px(92.)).text_color(p.muted).child(name))
            .child(div().flex_1().min_w_0().truncate().child(value))
    };
    let mut size = entry.size;
    let status = match value {
        Summary::Executable {
            architecture,
            bytes,
        } => {
            size = Some(*bytes);
            details = details.child(row(
                xfm_core::tr("PE 架构"),
                architecture.unwrap_or(xfm_core::tr("未识别")).into(),
            ));
            xfm_core::tr("EXE 文件信息")
        }
        Summary::Status(message) => *message,
        Summary::Folder { .. } => "",
    };
    if let Some(bytes) = size {
        details = details.child(row(xfm_core::tr("大小"), format_size(bytes)));
    }
    if let Some(value) = entry.modified.and_then(modified_text) {
        details = details.child(row(xfm_core::tr("修改时间"), value));
    }
    if let Some(value) = entry.details.created.and_then(modified_text) {
        details = details.child(row(xfm_core::tr("创建时间"), value));
    }
    let view = content.max_w(px(520.)).max_h_full().child(
        div()
            .id(("file-summary", serial))
            .overflow_y_scroll()
            .when(preview.pane.is_none(), |d| {
                d.child(title(entry, p).mb(theme::INSET))
            })
            .child(details),
    );
    (view, status.to_owned())
}
