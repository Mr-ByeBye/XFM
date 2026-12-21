use super::*;
use gpui::{
    EntityInputHandler, MouseButton, SharedString, UniformListScrollHandle, anchored, deferred,
    uniform_list,
};
use gpui_component::input::{Escape, IndentInline, MoveDown, MoveUp};
use gpui_component::scroll::{Scrollbar, ScrollbarShow};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const VISIBLE_ROWS: usize = 8;

pub(crate) struct Completion {
    text: SharedString,
    names: Vec<String>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    cancel: Arc<AtomicBool>,
    _task: gpui::Task<()>,
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn split(text: &str) -> Option<(&str, &str)> {
    let end = text.rfind(std::path::is_separator)? + 1;
    Some(text.split_at(end))
}

fn step(index: Option<usize>, len: usize, down: bool) -> usize {
    match (index, down) {
        (None, true) => 0,
        (Some(i), true) => (i + 1) % len,
        (Some(i), false) if i > 0 => i - 1,
        _ => len - 1,
    }
}

impl Completion {
    fn expand(&self, row: usize, append_separator: bool) -> Option<String> {
        let (head, _) = split(&self.text)?;
        let mut text = head.to_owned();
        text.push_str(self.names.get(row)?);
        if append_separator {
            text.push(head.chars().next_back()?);
        }
        Some(text)
    }
}

impl Workspace {
    pub(super) fn suggest_address(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.panes[id.index()];
        if pane
            .completion
            .take()
            .is_some_and(|old| !old.names.is_empty())
        {
            cx.notify();
        }
        if !self.desktop.view.address_completion || !pane.editing_address {
            return;
        }
        let input = pane.address.read(cx);
        if !input.focus_handle(cx).is_focused(window) || input.cursor() != input.text().len() {
            return;
        }
        let text = input.value();
        let Some((head, prefix)) = split(&text) else {
            return;
        };
        let tab = pane.tab();
        let Ok(parent) = xfm_filesystem::resolve_typed(tab.path(), head) else {
            return;
        };
        if !parent.is_absolute() || tab.navigation.pending().is_some() {
            return;
        }
        let listing = tab
            .listing
            .as_ref()
            .filter(|_| parent == tab.path() && !tab.search.active() && tab.preview.is_none())
            .map(|l| l.directory.clone());
        let show_hidden = tab.sort.show_hidden;
        let tab_id = tab.id;
        let prefix = prefix.to_owned();
        let platform = self.browser.platform.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |weak, cx| {
            // 当前列表只在后台筛选内存,输入新路径时等待停顿再访问本地目录.
            if listing.is_none() {
                executor.timer(Duration::from_millis(100)).await;
            }
            let flag = stop.clone();
            let result = executor
                .spawn(async move {
                    xfm_filesystem::address::suggestions(
                        platform.as_ref(),
                        &parent,
                        &prefix,
                        show_hidden,
                        listing.as_ref(),
                        &flag,
                    )
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let pane = &mut this.panes[id.index()];
                if !pane.editing_address
                    || pane.tab().id != tab_id
                    || pane.tab().sort.show_hidden != show_hidden
                {
                    return;
                }
                if let Some(menu) = &mut pane.completion
                    && Arc::ptr_eq(&menu.cancel, &stop)
                {
                    // 未输完,无权限和空目录均收起候选;回车时由导航流程报告实际错误.
                    match result {
                        Ok(names) if !names.is_empty() => {
                            menu.names = names;
                            cx.notify();
                        }
                        _ => pane.completion = None,
                    }
                }
            });
        });
        pane.completion = Some(Completion {
            text,
            names: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            cancel,
            _task: task,
        });
    }

    fn select_address(
        &mut self,
        id: PaneId,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.panes[id.index()];
        if let Some(menu) = &mut pane.completion
            && !menu.names.is_empty()
            && current(&pane.address, &menu.text, window, cx)
        {
            let row = step(menu.selected, menu.names.len(), down);
            menu.selected = Some(row);
            menu.scroll
                .scroll_to_item(row, gpui::ScrollStrategy::Center);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn complete_address(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let pane = &mut self.panes[id.index()];
        if let Some(menu) = &pane.completion
            && let Some(next) = menu.expand(menu.selected.unwrap_or(0), true)
            && current(&pane.address, &menu.text, window, cx)
        {
            cx.stop_propagation();
            pane.completion = None;
            pane.address
                .update(cx, |input, cx| input.set_value(next, window, cx));
            cx.notify();
        }
    }

    pub(super) fn accept_address(
        &mut self,
        id: PaneId,
        clicked: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = &mut self.panes[id.index()];
        let chosen = pane.completion.as_ref().and_then(|menu| {
            let row = clicked.or(menu.selected)?;
            if !current(&pane.address, &menu.text, window, cx) {
                return None;
            }
            menu.expand(row, false)
        });
        if clicked.is_some() && chosen.is_none() {
            return;
        }
        // 仅显式选择后才替换路径.直接回车仍然访问输入框中的原文.
        let text = chosen
            .map(SharedString::from)
            .unwrap_or_else(|| pane.address.read(cx).value());
        pane.completion = None;
        pane.editing_address = false;
        pane.list_focus.focus(window);
        self.submit_address(id, &text, window, cx);
        cx.notify();
    }
}

// 输入法组合,光标移到中间或全文选中时,把按键交还给输入框.
fn current(input: &Entity<InputState>, text: &str, window: &mut Window, cx: &mut App) -> bool {
    input.update(cx, |state, cx| {
        state.cursor() == text.len()
            && state.value() == text
            && state.marked_text_range(window, cx).is_none()
            && state
                .selected_text_range(false, window, cx)
                .is_some_and(|s| s.range.is_empty())
    })
}

pub(super) fn editor(
    bar: Div,
    id: PaneId,
    pane: &Pane,
    width: f32,
    p: Palette,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> Div {
    let mut input = div()
        .relative()
        .flex_1()
        .min_w_0()
        .child(Input::new(&pane.address).small().w_full().min_w_0());
    if let Some(menu) = &pane.completion
        && !menu.names.is_empty()
    {
        // 上下至少一侧能留出半个窗口减去地址栏的空间,小窗口据此减少可见行数.
        let available = f32::from(window.viewport_size().height - theme::ADDRESS) / 2.;
        let visible = ((available / f32::from(theme::ROW)) as usize).clamp(1, VISIBLE_ROWS);
        let list = uniform_list(
            ("address-folders", id.index()),
            menu.names.len(),
            cx.processor(move |this, rows: Range<usize>, _, cx| {
                let Some(menu) = &this.pane(id).completion else {
                    return Vec::new();
                };
                rows.filter_map(|row| {
                    let name = menu.names.get(row)?.clone();
                    Some(
                        div()
                            .id(("address-folder", row))
                            .w_full()
                            .h(theme::ROW)
                            .flex()
                            .items_center()
                            .gap(theme::GAP)
                            .px(theme::GAP)
                            .cursor_pointer()
                            .when(menu.selected == Some(row), |d| d.bg(p.selected))
                            .hover(move |d| d.bg(p.hover))
                            .child(icon("folder").size(px(14.)).text_color(p.folder))
                            .child(div().min_w_0().flex_1().truncate().child(name))
                            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                w.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.accept_address(id, Some(row), w, cx)
                            })),
                    )
                })
                .collect::<Vec<_>>()
            }),
        )
        .track_scroll(menu.scroll.clone())
        .w_full()
        .h(theme::ROW * menu.names.len().min(visible) as f32);
        input = input.child(
            // GPUI 翻转锚点后会舍弃偏移量.以上边缘为原点,向下展开时再让出一行.
            div().absolute().left_0().top_0().child(
                deferred(
                    anchored().offset(gpui::point(px(0.), theme::ROW)).child(
                        div()
                            .relative()
                            .occlude()
                            .w(px((width - 48.).clamp(160., 520.)))
                            .bg(p.canvas)
                            .text_color(p.text)
                            .text_size(theme::BODY_TEXT)
                            .border_1()
                            .border_color(p.border)
                            .rounded(theme::RADIUS)
                            .shadow_sm()
                            .child(list)
                            .when(menu.names.len() > visible, |popup| {
                                popup.child(
                                    div().absolute().inset_0().child(
                                        Scrollbar::vertical(&menu.scroll)
                                            .scrollbar_show(ScrollbarShow::Always),
                                    ),
                                )
                            }),
                    ),
                )
                .with_priority(1),
            ),
        );
    }
    bar.key_context(commands::FILTER)
        .gap(theme::GAP)
        .capture_action(
            cx.listener(move |this, _: &MoveUp, w, cx| this.select_address(id, false, w, cx)),
        )
        .capture_action(
            cx.listener(move |this, _: &MoveDown, w, cx| this.select_address(id, true, w, cx)),
        )
        .capture_action(
            cx.listener(move |this, _: &IndentInline, w, cx| this.complete_address(id, w, cx)),
        )
        .capture_action(cx.listener(move |this, _: &Escape, w, cx| {
            let pane = &mut this.panes[id.index()];
            if let Some(menu) = &pane.completion
                && current(&pane.address, &menu.text, w, cx)
            {
                pane.completion = None;
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .child(icon("address").text_color(p.muted))
        .child(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_paths_keep_the_last_separator_and_unicode() {
        assert_eq!(split(r"E:\项目\"), Some((r"E:\项目\", "")));
        assert_eq!(split(r"E:\项目/配"), Some((r"E:\项目/", "配")));
        assert_eq!(split("E:/"), Some(("E:/", "")));
        assert_eq!(split("config"), None);
    }

    #[test]
    fn arrows_start_at_either_end_and_wrap() {
        assert_eq!(step(None, 3, true), 0);
        assert_eq!(step(None, 3, false), 2);
        assert_eq!(step(Some(2), 3, true), 0);
        assert_eq!(step(Some(0), 3, false), 2);
    }
}
