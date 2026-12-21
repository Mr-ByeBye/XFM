use super::*;
use gpui::{Div, FontWeight, IntoElement, MouseButton, ObjectFit, div, img, prelude::*};
use xfm_core::tr;

pub(crate) fn bar(work: &Workspace, id: PaneId, cx: &Context<Workspace>) -> Div {
    let p = work.palette;
    let tab = work.pane(id).tab();
    let engine = &work.photo_engines[id.index()];
    let count = format!("{}  {}", tr("照片流"), tab.photos.count);
    let message = engine.failure.map(tr).unwrap_or_else(|| {
        if engine.reader.is_some() {
            tr("读取拍摄时间...")
        } else {
            ""
        }
    });
    div()
        .flex()
        .items_center()
        .flex_none()
        .h(px(28.))
        .px(px(6.))
        .gap(px(3.))
        .bg(p.header)
        .border_b_1()
        .border_color(p.border)
        .text_size(px(12.))
        .text_color(p.text)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.muted)
                .child(format!("{count}  {message}")),
        )
        .children(
            [
                (1, tr("年")),
                (0, tr("月")),
                (2, tr("日")),
                (3, tr("不分组")),
            ]
            .into_iter()
            .map(|(group, label)| {
                div()
                    .id(("photo-group", group as usize))
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .text_color(p.text)
                    .hover(move |d| d.bg(p.hover))
                    .when(tab.photo_group == group, |d| {
                        d.bg(p.selected)
                            .text_color(p.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(label)
                    .on_click(cx.listener(move |work, _, win, cx| {
                        work.activate_pane(id, win, cx);
                        work.pane(id).list_focus.focus(win);
                        work.panes[id.index()].tab_mut().photo_group = group;
                        work.store_directory_view(id, None);
                        work.remember(win);
                        cx.notify();
                    }))
            }),
        )
}

pub(crate) fn rail(
    work: &Workspace,
    id: PaneId,
    wall: Arc<Wall>,
    cx: &Context<Workspace>,
) -> impl IntoElement + use<> {
    let p = work.palette;
    let owner = cx.weak_entity();
    let tab = work.pane(id).tab();
    let scroll = tab.scroll.clone();
    let top = -f32::from(scroll.0.borrow().base_handle.offset().y);
    let current = wall
        .groups
        .partition_point(|g| g.top <= top + 12.)
        .saturating_sub(1);
    let width = wall.rail;
    let for_click = wall.clone();
    div()
        .absolute()
        .right(px(12.))
        .top_0()
        .h_full()
        .w(px(width))
        .bg(p.canvas)
        .border_l_1()
        .border_color(p.border)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            gpui::uniform_list(
                ("photo-times", tab.id),
                wall.groups.len(),
                move |range, _, _| {
                    range
                        .map(|i| {
                            let group = &for_click.groups[i];
                            let target = group.top;
                            let owner = owner.clone();
                            let scroll = scroll.clone();
                            div()
                                .id(("photo-jump", i))
                                .w_full()
                                .h(px(23.))
                                .text_size(px(11.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(p.muted)
                                .hover(move |d| d.bg(p.hover))
                                .when(i == current, |d| d.text_color(p.accent).bg(p.selected))
                                .child(if group.label == tr("文件夹和其他文件") {
                                    tr("其他").to_owned()
                                } else {
                                    group.label.clone()
                                })
                                .on_click(move |_, win, cx| {
                                    let _ = owner.update(cx, |work, cx| {
                                        work.activate_pane(id, win, cx);
                                        work.pane(id).list_focus.focus(win);
                                        scroll.0.borrow().base_handle.set_offset(gpui::point(
                                            px(0.),
                                            px(-(target - 5.).max(0.)),
                                        ));
                                        cx.notify();
                                    });
                                })
                        })
                        .collect()
                },
            )
            .size_full(),
        )
}

pub(crate) fn tile(
    work: &Workspace,
    id: PaneId,
    row: usize,
    top: f32,
    selected: bool,
    cx: &Context<Workspace>,
) -> Option<gpui::AnyElement> {
    let tab = work.pane(id).tab();
    let list = tab.visible()?;
    let wall = tab.photos.wall.as_ref()?;
    let rect = wall.tiles.get(row)?;
    let file = list.entry(row)?;
    let key = *list.order.get(row)?;
    let engine = &work.photo_engines[id.index()];
    let frame = engine.tiles.get(key);
    let name = crate::file_list::display_name(file, &work.desktop.view);
    let path = file.path.clone();
    let p = work.palette;
    let edit = work
        .operations
        .inline_rename(id, tab.id)
        .filter(|e| e.path == file.path);
    let mut item = div()
        .id(("photo-tile", row))
        .absolute()
        .left(rect.left())
        .top(rect.top() - px(top))
        .w(rect.size.width)
        .h(rect.size.height)
        .overflow_hidden()
        .group("photo-item")
        .bg(p.alternate)
        .rounded(px(3.))
        .flex()
        .items_center()
        .justify_center()
        .hover(move |d| d.bg(p.hover));
    if let Some(image) = frame {
        item = item.child(img(image).size_full().object_fit(ObjectFit::Contain));
    } else {
        item = item.child(crate::file_list::entry_icon(file, p, None, 28.));
    }
    if let Some(edit) = edit {
        item = item.child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .bg(p.canvas)
                .child(crate::file_list::rename_editor(work, edit)),
        );
    } else {
        item = item.child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .px(px(4.))
                .py(px(2.))
                .text_size(px(12.))
                .text_color(gpui::white())
                .bg(gpui::black().opacity(0.69))
                .when(engine.tiles.get(key).is_some(), |d| {
                    d.opacity(0.).group_hover("photo-item", |d| d.opacity(1.))
                })
                .truncate()
                .child(name),
        );
        if !work.operations.rename_recognizes_click() {
            item =
                item.on_click(cx.listener(move |work, event, win, cx| {
                    work.select_row(id, &path, event, win, cx)
                }));
        }
    }
    if selected {
        item = item.child(
            div()
                .absolute()
                .inset_0()
                .border_2()
                .rounded(px(3.))
                .border_color(p.accent)
                .bg(p.accent.opacity(0.15)),
        );
    }
    Some(item.into_any_element())
}
