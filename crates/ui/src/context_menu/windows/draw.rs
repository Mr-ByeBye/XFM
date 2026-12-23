use super::*;
use crate::{icons, theme};
use gpui::{
    Div, IntoElement, MouseButton, StatefulInteractiveElement, Styled, deferred, div, point,
    prelude::FluentBuilder, px, size,
};

const PAD: f32 = 5.;
const HEIGHT: f32 = 26.;
fn height(r: &Row) -> f32 {
    if r.line() { 9. } else { HEIGHT }
}
fn rect(
    rows: &[Row],
    at: Point<Pixels>,
    w: &Window,
    previous: Option<Bounds<Pixels>>,
) -> Bounds<Pixels> {
    let view = w.viewport_size();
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
    let width = px(width).min(view.width - px(12.));
    let h = px(rows.iter().map(height).sum::<f32>() + PAD * 2. + 2.).min(view.height - px(16.));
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
        let bounds = rect(self.rows(id), at, w, self.levels.last().map(|l| l.bounds));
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
            let mut b = rect(self.rows(level.id), self.anchor(n), w, prev);
            // Shift 展开的条目只向下补入, 不把原来的按钮移到指针下方.
            if n == 0 && self.inline_start.is_some() && !self.drive {
                b.origin = level.bounds.origin;
                let view = w.viewport_size();
                b.size.width = level.bounds.size.width.min(view.width - px(12.));
                b.origin.x = b.left().min(view.width - b.size.width - px(6.)).max(px(6.));
                b.origin.y = b
                    .top()
                    .min(view.height - level.bounds.size.height - px(8.))
                    .max(px(8.));
                b.size.height = b
                    .size
                    .height
                    .min((w.viewport_size().height - b.top() - px(8.)).max(px(1.)));
            }
            // 磁盘通常靠近窗口底部, Shell 返回后向上展开, 取消旧坐标的悬停与点击
            if self.drive && n == 0 && level.bounds.origin != b.origin {
                self.hover_task = None;
                self.hover = None;
                self.aim = aim::Aim::default();
                self.compacted = Some((w.mouse_position(), std::time::Instant::now()));
                if !self.keyboard {
                    self.levels[n].selected = None;
                }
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
            let quick = self.quick.as_ref();
            self.branches.entry(id).or_insert_with(|| {
                let sent = if is_quick(id) {
                    quick.is_some_and(|q| q.expand(id))
                } else {
                    !self.failed && self.send.try_send(id).is_ok()
                };
                if !sent {
                    vec![Row::new(tr("无法读取扩展, 点击重试"), Action::Retry)]
                } else {
                    vec![Row::disabled(tr("正在读取 Windows 菜单..."))]
                }
            });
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
        if let Some(flag) = self.menus.native.take() {
            flag.store(true, Ordering::Release)
        }
        let Some(p) = self.menus.open.as_mut() else {
            return;
        };
        p.hover_task = None;
        p.hover = None;
        p.aim = super::aim::Aim::default();
        p.keyboard = true;
        let key = event.keystroke.key.as_str();
        let n = p.levels.len() - 1;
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
                        p.step(n + 1, "home", w)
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
            p.cancel.store(true, Ordering::Release);
            self.menus.open = None;
            return None;
        }
        p.resize(w);
        let palette = self.palette;
        let gen_id = self.menus.generation;
        let compacted = p.compacted.is_some();
        let issue = p.issue.map(|reason| {
            format!(
                "{}{}\n{}",
                reason,
                self.menu_health.recent_slow(),
                tr("点击警告图标检测并屏蔽异常扩展")
            )
        });
        let loading = p.loading;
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
        for (n, l) in p.levels.iter().enumerate() {
            let bounds = l.bounds;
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
                            ) || (r.binding.is_some() && !r.enabled)
                                || (p.inline_start == Some(i)
                                    && l.id == ROOT
                                    && matches!(r.action, Action::Waiting));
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
                                .id(("xfm-menu-row", i * 2 + usize::from(compacted)))
                                .flex()
                                .items_center()
                                .h(px(HEIGHT))
                                .px(px(8.))
                                .gap(px(8.))
                                .rounded(theme::RADIUS)
                                .text_size(theme::BODY_TEXT)
                                .text_color(color)
                                .when(selected, |d| d.bg(palette.selected))
                                .child(div().w(px(16.)).flex_shrink_0().flex().items_center().when(
                                    !r.icon.is_empty(),
                                    |d| {
                                        d.child(
                                            icons::icon(r.icon)
                                                .monochrome(true)
                                                .text_color(if r.enabled { icon } else { color }),
                                        )
                                    },
                                ))
                                .child(div().flex_1().min_w_0().truncate().child(r.label.clone()))
                                .when_some(r.access.filter(|_| p.keyboard), |d, k| {
                                    d.child(hint(&k.to_string(), palette))
                                })
                                .when(!r.hint.is_empty(), |d| d.child(hint(&r.hint, palette)))
                                .when(affected && (loading || issue.is_some()), |d| {
                                    let mark = div()
                                        .id(("menu-health", i))
                                        .flex_none()
                                        .size(px(18.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            icons::icon(if issue.is_some() {
                                                "menu-warning"
                                            } else {
                                                "history"
                                            })
                                            .monochrome(
                                                issue.is_none() || !self.desktop.view.color_icons,
                                            )
                                            .size(px(15.))
                                            .text_color(if issue.is_some() {
                                                palette.folder
                                            } else {
                                                palette.muted
                                            }),
                                        );
                                    d.child(mark.when(issue.is_some(), |b| {
                                        b.cursor_pointer().on_click(cx.listener(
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
                                        ))
                                    }))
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
                                        && (id == 0 || id == ROOT || is_group(id))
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
                                                            && !p.stale_pointer(w)
                                                            && compacted == p.compacted.is_some()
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
                                            .filter(|p| {
                                                p.levels.get(n).is_some_and(|l| l.id == id)
                                                    && compacted == p.compacted.is_some()
                                                    && !p.stale_pointer(w)
                                            })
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
                );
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
