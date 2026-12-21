//! 拖放和右键共用落点.先把当前可见的两行固定下来, 再移动项目.
//! 这样拖到第一行末尾和第二行开头即使前后邻居相同, 仍是不同的位置.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Existing(Item),
    NewGap,
    NewSeparator,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    At(&'static str, bool),
    Edge(usize, bool),
}

#[derive(Clone, Copy)]
pub(super) struct Edit {
    pub fixed: bool,
    pub auto_wrap: Option<&'static str>,
    pub can_gap: bool,
    pub can_separator: bool,
}

impl Edit {
    pub fn new(opts: &ToolbarSettings, auto_wrap: Option<&'static str>) -> Self {
        Self {
            fixed: is_fixed(opts),
            auto_wrap,
            can_gap: can_add_gap(opts),
            can_separator: can_add_separator(opts),
        }
    }

    pub fn preserve(self, opts: &mut ToolbarSettings) {
        if !is_fixed(opts)
            && let Some(id) = self.auto_wrap
        {
            fix_rows(opts, Some(id));
        }
    }

    pub fn place(self, opts: &mut ToolbarSettings, source: Drag, target: Target) {
        match source {
            Drag::Existing(it) if matches!(target, Target::At(to, _) if to == it.id) => return,
            Drag::NewGap if !can_add_gap(opts) => return,
            Drag::NewSeparator if !can_add_separator(opts) => return,
            _ => {}
        }
        if matches!(target, Target::Edge(2.., _)) {
            return;
        }
        self.preserve(opts);
        match target {
            Target::At(to, after) => match source {
                Drag::Existing(it) => reposition(opts, it.id, to, after),
                Drag::NewSeparator => {
                    insert_separator(opts, to, after);
                }
                Drag::NewGap => {
                    insert_gap(opts, to, after);
                }
            },
            Target::Edge(row, end) => {
                let single = !is_fixed(opts);
                if single {
                    fix_rows(opts, None);
                }
                let id = match source {
                    Drag::Existing(it) => Some(it.id),
                    Drag::NewSeparator => insert_separator(opts, "", true),
                    Drag::NewGap => insert_gap(opts, "", true),
                };
                if let Some(id) = id {
                    order::place_at_edge(opts, id, row, end);
                }
                // 仅在单行内重排不改变自动换行偏好.
                if single && row == 0 {
                    auto_rows(opts);
                }
            }
        }
    }

    pub fn zone(
        self,
        target: Target,
        mark_right: bool,
        p: Palette,
        cx: &Context<Workspace>,
    ) -> Div {
        div()
            .h_full()
            .drag_over::<Drag>(move |style, _, _, _| {
                if mark_right {
                    style.border_r_2().border_color(p.accent)
                } else {
                    style.border_l_2().border_color(p.accent)
                }
            })
            .on_drop(cx.listener(move |this, source: &Drag, window, cx| {
                if !this.editing_toolbar {
                    return;
                }
                self.place(&mut this.toolbar_settings, *source, target);
                if let Target::Edge(row, end) = target {
                    this.show_toolbar_edge(row, end);
                }
                this.remember(window);
                cx.notify();
            }))
    }

    pub fn between(self, id: &'static str, gap: f32, p: Palette, cx: &Context<Workspace>) -> Div {
        self.zone(Target::At(id, false), false, p, cx)
            .w(px(gap))
            .flex_shrink_0()
    }

    pub fn edge(self, index: usize, end: bool, p: Palette, cx: &Context<Workspace>) -> Div {
        self.zone(Target::Edge(index, end), !end, p, cx)
            .w(theme::INSET)
            .flex_shrink_0()
    }

    pub fn fill(
        self,
        row: Stateful<Div>,
        index: usize,
        empty: bool,
        has_gap: bool,
        p: Palette,
        cx: &Context<Workspace>,
    ) -> Stateful<Div> {
        // 有弹性间隔时剩余宽度已全部分配给间隔, 不能再多放一个 flex 子项.
        if has_gap {
            return row;
        }
        let tail = self
            .zone(Target::Edge(index, true), false, p, cx)
            .flex_1()
            .min_w_0()
            .when(empty, |area| {
                area.flex()
                    .items_center()
                    .justify_center()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .bg(p.header)
                    .rounded_sm()
                    .child(if index == 0 {
                        xfm_core::tr("拖到这里放入第一行")
                    } else {
                        xfm_core::tr("拖到这里放入第二行")
                    })
            });
        row.child(tail)
    }
}

impl Workspace {
    pub(super) fn show_toolbar_edge(&self, row: usize, end: bool) {
        let scroll = &self.toolbar_scroll[row];
        if !end {
            scroll.set_offset(Default::default());
        } else if is_fixed(&self.toolbar_settings) {
            let items = ordered(&self.toolbar_settings);
            let mut lines = items.split(|item| item.id == ROW_BREAK);
            if let Some(line) = lines.nth(row) {
                // 编辑行在相邻按钮间各有一个放置区, 末项需等下一帧布局后才可见.
                let count = line
                    .iter()
                    .filter(|item| !item.hidden(&self.toolbar_settings))
                    .count();
                if count > 0 {
                    scroll.scroll_to_item((count - 1) * 2);
                }
            }
        }
    }
}
