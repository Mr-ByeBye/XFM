use super::*;
use crate::{icons, theme};
use gpui::{
    Div, IntoElement, MouseButton, StatefulInteractiveElement, Styled, deferred, div, point,
    prelude::FluentBuilder, px, size,
};

const PAD: f32 = 5.;
const HEIGHT: f32 = 24.;
const ICON_WIDTH: f32 = 16.;
const ITEM_GAP: f32 = 8.;
fn height(r: &Row) -> f32 {
    if r.line() { 9. } else { HEIGHT }
}
fn content_height(rows: &[Row]) -> Pixels {
    px(rows.iter().map(height).sum::<f32>() + PAD * 2. + 2.)
}

fn menu_width(rows: &[Row], hide_icons: bool) -> f32 {
    let width = rows
        .iter()
        .map(|r| {
            r.label
                .chars()
                .map(|c| if c.is_ascii() { 7. } else { 13. })
                .sum::<f32>()
                + r.hint.len() as f32 * 7.
                + if r.access.is_some() && !r.hint.is_empty() {
                    15.
                } else {
                    0.
                }
                + 75.
        })
        .fold(218., f32::max)
        .min(354.);
    if hide_icons {
        width - ICON_WIDTH - ITEM_GAP
    } else {
        width
    }
}

fn rect(
    rows: &[Row],
    at: Point<Pixels>,
    w: &Window,
    previous: Option<Bounds<Pixels>>,
    hide_icons: bool,
) -> Bounds<Pixels> {
    let view = w.viewport_size();
    let width = px(menu_width(rows, hide_icons)).min(view.width - px(12.));
    let h = content_height(rows).min(view.height - px(16.));
    let left = if let Some(prev) = previous
        && at.x + width > view.width - px(6.)
    {
        prev.left() - width + px(2.)
    } else {
        at.x
    };
    Bounds::new(
        point(
            left.min(view.width - width - px(6.)).max(px(6.)),
            at.y.min(view.height - h - px(8.)).max(px(8.)),
        ),
        size(width, h),
    )
}
impl Popup {
    pub(super) fn push(&mut self, id: u32, at: Point<Pixels>, w: &Window) {
        let bounds = rect(
            self.rows(id),
            at,
            w,
            self.levels.last().map(|l| l.bounds),
            self.hide_icons,
        );
        self.levels.push(Level {
            id,
            bounds,
            scroll: ScrollHandle::new(),
            selected: None,
        });
    }
    pub(super) fn anchor(&self, n: usize) -> Point<Pixels> {
        if n == 0 {
            return self.at;
        }
        let l = &self.levels[n - 1];
        let offset = self
            .rows(l.id)
            .iter()
            .take(l.selected.unwrap_or_default())
            .map(height)
            .sum::<f32>();
        point(
            l.bounds.right() - px(2.),
            l.bounds.top() + px(offset) + l.scroll.offset().y,
        )
    }
    pub(super) fn resize(&mut self, w: &Window) {
        for n in 0..self.levels.len() {
            let prev = n.checked_sub(1).map(|i| self.levels[i].bounds);
            let level = &self.levels[n];
            if n == 0 && self.presented == Some(w.viewport_size()) {
                continue;
            }
            let b = rect(
                self.rows(level.id),
                self.anchor(n),
                w,
                prev,
                self.hide_icons,
            );
            if n == 0 && self.presented.is_some() {
                self.presented = Some(w.viewport_size());
            }
            self.levels[n].bounds = b;
        }
    }
    pub(super) fn select(&mut self, n: usize, index: usize, branch: bool, w: &Window) {
        let Some(l) = self.levels.get(n) else { return };
        let Some(r) = self.rows(l.id).get(index) else {
            return;
        };
        let open = if let Action::Branch(id) = r.action
            && r.enabled
            && branch
        {
            Some(id)
        } else {
            None
        };
        if l.selected == Some(index) && self.levels.get(n + 1).map(|l| l.id) == open {
            return;
        }
        self.levels.truncate(n + 1);
        self.levels[n].selected = Some(index);
        if let Some(id) = open {
            self.push(id, self.anchor(n + 1), w);
        }
    }
    pub(super) fn step(&mut self, n: usize, key: &str, w: &Window) {
        let l = &self.levels[n];
        let rows = self.rows(l.id);
        let len = rows.len();
        let back = matches!(key, "up" | "end");
        let start = match key {
            "home" => len.saturating_sub(1),
            "end" => 0,
            _ => l
                .selected
                .unwrap_or(if back { 0 } else { len.saturating_sub(1) }),
        };
        for j in 1..=len {
            let i = if back {
                (start + len - j) % len
            } else {
                (start + j) % len
            };
            if rows[i].enabled {
                l.scroll.scroll_to_item(i);
                self.select(n, i, false, w);
                break;
            }
        }
    }
}

impl Workspace {
    fn hover_menu_row(
        &mut self,
        n: usize,
        i: usize,
        pos: Point<Pixels>,
        layer: gpui::EntityId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.menus.generation;
        let Some(p) = self.menus.open.as_mut() else {
            return;
        };
        let Some(current) = p.levels.get(n) else {
            return;
        };
        let id = current.id;
        let aiming = p
            .aim
            .approaching(n, pos, p.levels.get(n + 1).map(|child| child.bounds));
        let old = p.hover.replace((n, i));
        // 从菜单左上角进入首行时还没有跨行样本. 在固定入口继续向下移动时,
        // 只在越过行中心并接近下边缘后准备下一项, 水平进入子菜单不触发
        if n == 0
            && !aiming
            && p.presented.is_some()
            && p.pending.0.is_none()
            && !p.sessions.contains_key(&0)
            && (i == 0
                && matches!(p.root.first().map(|r| r.action), Some(Action::Open))
                && aim::entering(p.at, pos)
                || old == Some((0, i))
                    && p.root.get(i).and_then(native::slot).is_some()
                    && current.scroll.bounds_for_item(i).is_some_and(|b| {
                        p.aim
                            .leaving_down(pos, b.bottom() + current.scroll.offset().y)
                    }))
            && let Some((target, next)) = p
                .root
                .iter()
                .enumerate()
                .skip(i + 1)
                .find(|(_, r)| !r.line())
            && next.enabled
            && let Some(route) = native::prefetch_target(next)
            && (route == 0
                || (!p.requested.contains(&route)
                    && p.paths
                        .first()
                        .is_some_and(|path| native::archive_hint(path))))
            && current
                .scroll
                .bounds_for_item(target)
                .is_some_and(|bounds| {
                    current
                        .scroll
                        .bounds()
                        .contains(&(bounds.center() + current.scroll.offset()))
                })
        {
            self.prepare_extensions(route, w, cx);
        }
        let Some(p) = self.menus.open.as_mut() else {
            return;
        };
        let Some(current) = p.levels.get(n) else {
            return;
        };
        if current.selected == Some(i)
            && (p.levels.get(n + 1).is_some()
                || !p
                    .rows(id)
                    .get(i)
                    .is_some_and(|r| r.enabled && matches!(r.action, Action::Branch(_))))
        {
            p.hover_task = None;
            return;
        }
        if !aiming {
            p.hover_task = None;
            p.select(n, i, true, w);
            if p.levels.len() > n + 1 {
                self.request_branch(w, cx);
            } else if n == 0
                && p.root
                    .get(i)
                    .is_some_and(|row| !matches!(row.action, Action::Program(_)))
                && p.presented.is_some()
                && p.pending.0.is_none()
                && let Some(target) = p.root.iter().enumerate().find_map(|(target, r)| {
                    (r.enabled
                        && native::prefetch_target(r).is_some()
                        && aim::nearing(old, i, target))
                    .then_some(target)
                })
                && let Some(bounds) = p.levels[0].scroll.bounds_for_item(target)
                && p.levels[0]
                    .scroll
                    .bounds()
                    .contains(&(bounds.center() + p.levels[0].scroll.offset()))
            {
                let route = native::slot(&p.root[target]).unwrap_or(0);
                self.prepare_extensions(route, w, cx);
            }
            gpui::App::notify(cx, layer);
            return;
        }

        // 只有斜向进入子菜单才保护路径, 穿过多行也不重置等待时间.
        if p.hover_task.is_some() && old.is_some_and(|(level, _)| level == n) {
            return;
        }
        p.hover_task = Some(cx.spawn_in(w, async move |weak, cx| {
            gpui::Timer::after(std::time::Duration::from_millis(120)).await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                if ws.menus.generation != generation {
                    return;
                }
                let Some(p) = ws.menus.open.as_mut() else {
                    return;
                };
                p.hover_task = None;
                let Some((level, index)) = p.hover else {
                    return;
                };
                let Some(parent) = p.levels.get(n) else {
                    return;
                };
                // 进入子菜单留白,分隔线或离开菜单后, 不再触发先前经过的行.
                let at = w.mouse_position();
                if level == n
                    && parent.id == id
                    && parent.scroll.bounds().contains(&at)
                    && !p.levels.iter().skip(n + 1).any(|l| l.bounds.contains(&at))
                    && parent
                        .scroll
                        .bounds_for_item(index)
                        .is_some_and(|bounds| bounds.contains(&(at - parent.scroll.offset())))
                {
                    p.select(n, index, true, w);
                    gpui::App::notify(cx, layer);
                }
            });
        }));
    }

    pub(crate) fn menu_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menus.cancel_press();
        if let Some(flag) = self.menus.native.take() {
            flag.store(true, Ordering::Release)
        }
        let Some(p) = self.menus.open.as_mut() else {
            return;
        };
        p.hover_task = None;
        p.hover = None;
        p.aim = super::aim::Aim::default();
        p.present(w);
        p.keyboard = true;
        let key = event.keystroke.key.as_str();
        let n = p.levels.len() - 1;
        if p.waiting(p.levels[n].id) {
            cx.stop_propagation();
            w.prevent_default();
            match key {
                "left" | "escape" if n != 0 => {
                    p.levels.pop();
                    cx.notify();
                }
                "tab" | "escape" => self.dismiss_menu(w, cx),
                _ => {}
            }
            return;
        }
        let l = &p.levels[n];
        let mods = event.keystroke.modifiers;
        let access = if !event.is_held && !mods.control && !mods.platform && key.len() == 1 {
            let ch = key.as_bytes()[0].to_ascii_uppercase() as char;
            p.rows(l.id)
                .iter()
                .position(|r| r.enabled && r.access == Some(ch))
        } else {
            None
        };
        let active = access.or(l.selected).and_then(|index| {
            p.rows(l.id)
                .get(index)
                .filter(|r| r.enabled)
                .map(|r| (index, r.action))
        });
        cx.stop_propagation();
        w.prevent_default();
        if let Some(i) = access {
            l.scroll.scroll_to_item(i);
        }
        match if access.is_some() { "enter" } else { key } {
            "escape" | "left" if n != 0 => {
                p.levels.pop();
            }
            "escape" | "tab" => self.dismiss_menu(w, cx),
            "home" | "end" | "up" | "down" => p.step(n, key, w),
            "enter" | "right" | "space" => {
                if let Some((index, act)) = active {
                    if matches!(act, Action::Branch(_)) {
                        p.select(n, index, true, w);
                        if let Some(next) = p.levels.get(n + 1)
                            && !p.waiting(next.id)
                        {
                            p.step(n + 1, "home", w)
                        }
                    } else if key != "right" {
                        self.run_menu(act, w, cx)
                    }
                }
            }
            _ => {}
        }
        cx.notify()
    }

    pub(crate) fn menu_overlay(
        &mut self,
        w: &mut Window,
        layer: gpui::EntityId,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let p = self.menus.open.as_mut()?;
        if self.privacy.active() || !p.focus.is_focused(w) || !w.is_window_active() {
            self.menus.open = None;
            return None;
        }
        self.request_branch(w, cx);
        let p = self.menus.open.as_mut()?;
        if !p.hide_icons
            && (!p.shortcuts.is_empty()
                || p.programs.is_some()
                || p.levels.iter().any(|level| level.id == 0)
                || p.root.iter().any(|r| native::slot(r).is_some()))
        {
            let paths = p
                .levels
                .iter()
                .flat_map(|l| p.rows(l.id))
                .filter_map(|r| p.program_icon(r));
            let keys = self.shell_icons.missing_programs(paths);
            if !keys.is_empty() {
                self.load_shell_icons(keys, w, cx);
            }
        }
        let p = self.menus.open.as_mut()?;
        p.present(w);
        p.resize(w);
        let palette = self.palette;
        let gen_id = self.menus.generation;
        let issue = p.issue.map(|reason| {
            format!(
                "{}{}\n{}",
                reason,
                self.menu_health.recent_slow(),
                tr("点击警告图标检测并屏蔽异常扩展")
            )
        });

        let color_icons = self.desktop.view.menu_uses_color();
        let mut surface = div()
            .absolute()
            .inset_0()
            .track_focus(&p.focus)
            .font_family(theme::FONT)
            .text_size(theme::BODY_TEXT)
            .text_color(palette.text)
            .capture_key_down(
                cx.listener(|this, event: &gpui::KeyDownEvent, w, cx| this.menu_key(event, w, cx)),
            )
            .key_context("XfmMenu");
        for (n, l) in p
            .levels
            .iter()
            .enumerate()
            .take_while(|(_, level)| p.presented.is_some() && !p.waiting(level.id))
        {
            let bounds = l.bounds;
            let overflow = content_height(p.rows(l.id)) > bounds.size.height;
            let panel = div()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
                .bg(palette.canvas)
                .border_1()
                .border_color(palette.border)
                .rounded(px(7.))
                .shadow_md()
                .p(px(PAD))
                .occlude()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id(("xfm-popup-list", n))
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&l.scroll)
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .children(p.rows(l.id).iter().enumerate().map(|(i, r)| {
                            if r.line() {
                                return div()
                                    .h(px(9.))
                                    .flex()
                                    .items_center()
                                    .mx(px(5.))
                                    .child(div().h(px(1.)).w_full().bg(palette.line))
                                    .into_any_element();
                            }
                            let selected = l.selected == Some(i) && r.enabled;
                            let color = if !r.enabled {
                                palette.muted.opacity(0.68)
                            } else {
                                palette.text
                            };
                            let branch = matches!(r.action, Action::Branch(_));
                            let affected = matches!(
                                r.action,
                                Action::Branch(0) | Action::Native | Action::Retry
                            ) || (r.binding.is_some() && !r.enabled);
                            let affected = affected || native::slot(r).is_some();
                            let id = l.id;
                            let icon = if r.icon == "menu-warning" {
                                palette.folder
                            } else if r.icon == "trash" {
                                palette.error
                            } else if selected || r.icon == "check" {
                                palette.accent
                            } else {
                                palette.muted
                            };
                            div()
                                .id((
                                    "xfm-menu-row",
                                    i * 2 + usize::from(matches!(r.action, Action::Waiting)),
                                ))
                                .flex()
                                .items_center()
                                .h(px(HEIGHT))
                                .px(px(8.))
                                .gap(px(ITEM_GAP))
                                .rounded(theme::RADIUS)
                                .text_size(theme::BODY_TEXT)
                                .text_color(color)
                                .when(selected, |d| d.bg(palette.selected))
                                .when(!p.hide_icons, |d| {
                                    d.child(
                                        div()
                                            .w(px(ICON_WIDTH))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .when(!r.icon.is_empty(), |d| {
                                                if let Some(image) = p
                                                    .program_icon(r)
                                                    .and_then(|key| self.shell_icons.get(&key))
                                                {
                                                    return d.child(gpui::img(image).size(px(16.)));
                                                }
                                                d.when(!r.enabled && color_icons, |d| {
                                                    d.opacity(0.45)
                                                })
                                                .child(
                                                    icons::icon(r.icon)
                                                        .colored(color_icons)
                                                        .text_color(if r.enabled {
                                                            icon
                                                        } else {
                                                            color
                                                        }),
                                                )
                                            }),
                                    )
                                })
                                .child(div().flex_1().min_w_0().truncate().child(r.label.clone()))
                                .when(p.hide_icons && r.checked, |d| {
                                    d.child(
                                        icons::icon("check")
                                            .monochrome(true)
                                            .size(px(13.))
                                            .text_color(palette.accent),
                                    )
                                })
                                .when_some(r.access.filter(|_| p.keyboard), |d, k| {
                                    d.child(hint(&k.to_string(), palette))
                                })
                                .when(!r.hint.is_empty(), |d| d.child(hint(&r.hint, palette)))
                                .when(affected && issue.is_some(), |d| {
                                    let mark = div()
                                        .id(("menu-health", i))
                                        .flex_none()
                                        .size(px(18.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            icons::icon("menu-warning")
                                                .colored(color_icons)
                                                .size(px(15.))
                                                .text_color(palette.folder),
                                        );
                                    d.child(mark.cursor_pointer().on_click(cx.listener(
                                        move |ws, _, w, cx| {
                                            cx.stop_propagation();
                                            if ws.menus.generation == gen_id
                                                && ws
                                                    .menus
                                                    .open
                                                    .as_ref()
                                                    .is_some_and(|p| p.issue.is_some())
                                            {
                                                ws.dismiss_menu(w, cx);
                                                ws.open_menu_health(w, cx);
                                            }
                                        },
                                    )))
                                })
                                .when(affected, |d| {
                                    d.when_some(issue.clone(), |d, reason| {
                                        d.tooltip(move |w, cx| {
                                            gpui_component::tooltip::Tooltip::new(reason.clone())
                                                .build(w, cx)
                                        })
                                    })
                                })
                                .when(branch, |d| {
                                    d.child(
                                        icons::icon("chevron")
                                            .monochrome(true)
                                            .size(px(12.))
                                            .text_color(palette.muted),
                                    )
                                })
                                .on_mouse_move(cx.listener(
                                    move |ws, event: &gpui::MouseMoveEvent, w, cx| {
                                        if ws.menus.generation == gen_id
                                            && ws
                                                .menus
                                                .open
                                                .as_ref()
                                                .and_then(|p| p.levels.get(n))
                                                .is_some_and(|l| l.id == id)
                                        {
                                            ws.hover_menu_row(n, i, event.position, layer, w, cx)
                                        }
                                    },
                                ))
                                .when(
                                    !p.drive
                                        && (matches!(id, ROOT | OTHER_EXTENSIONS)
                                            || is_group(id)
                                            || id < priority::END)
                                        && (r.binding.is_some()
                                            || matches!(
                                                r.action,
                                                Action::Shell(_) | Action::Branch(_)
                                            )),
                                    |d| {
                                        d.on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |ws, _, w, cx| {
                                                cx.stop_propagation();
                                                if ws.menus.generation == gen_id
                                                    && ws.menus.open.as_ref().is_some_and(|p| {
                                                        p.levels.get(n).is_some_and(|l| l.id == id)
                                                    })
                                                {
                                                    ws.edit_pin_menu(n, i, w, cx);
                                                }
                                            }),
                                        )
                                    },
                                )
                                .when(r.enabled, |d| {
                                    d.on_click(cx.listener(move |ws, _, w, cx| {
                                        cx.stop_propagation();
                                        if ws.menus.generation != gen_id {
                                            return;
                                        }
                                        // 固定项可能在按下和松开之间由另一 STA 补全. 不使用旧命令编号.
                                        let Some(row) = ws
                                            .menus
                                            .open
                                            .as_ref()
                                            .filter(|p| p.levels.get(n).is_some_and(|l| l.id == id))
                                            .and_then(|p| p.rows(id).get(i))
                                            .filter(|row| row.enabled)
                                        else {
                                            return;
                                        };
                                        let action = row.action;
                                        if matches!(action, Action::Branch(_)) {
                                            if let Some(p) = ws.menus.open.as_mut() {
                                                p.hover_task = None;
                                                p.select(n, i, true, w);
                                                cx.notify()
                                            }
                                        } else {
                                            ws.run_menu(action, w, cx)
                                        }
                                    }))
                                })
                                .into_any_element()
                        })),
                )
                .when(overflow, |d| {
                    d.child(
                        div().absolute().inset_0().child(
                            gpui_component::scroll::Scrollbar::vertical(&l.scroll)
                                .scrollbar_show(gpui_component::scroll::ScrollbarShow::Always),
                        ),
                    )
                });
            surface = surface.child(panel);
        }
        Some(deferred(surface).with_priority(2))
    }
}
fn hint(s: &str, p: theme::Palette) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_size(px(12.))
        .text_color(p.muted)
        .child(s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_height_accounts_for_visible_rows_and_dividers() {
        let rows = [
            Row::new("A", Action::Open),
            Row::separator(),
            Row::new("B", Action::Shell(2)),
        ];
        assert_eq!(content_height(&rows), px(2. * HEIGHT + 9. + PAD * 2. + 2.));
        assert_eq!(
            menu_width(&rows, false) - menu_width(&rows, true),
            ICON_WIDTH + ITEM_GAP
        );
    }
}
