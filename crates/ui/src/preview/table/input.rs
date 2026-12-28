use super::*;
use gpui::{Entity, Focusable};
use gpui_component::input::{InputEvent, InputState};
use search::{Matches, Query};

pub(super) struct Prompt {
    pub jump: bool,
    pub field: Entity<InputState>,
    _events: Subscription,
    search: Option<Arc<()>>,
    pub matches: Option<Matches>,
    pub workbook: bool,
}

impl Prompt {
    pub fn count(&self) -> String {
        match &self.matches {
            Some(v) => v.count(),
            None if self.search.is_some() => "...".into(),
            None => String::new(),
        }
    }
    fn reset(&mut self) {
        self.matches = None;
        self.search = None;
    }
}

fn select(grid: &mut Grid, pos: Pos, extend: bool) {
    grid.state.headers = false;
    grid.state.cursor = grid.sheet.anchor(pos);
    if !extend {
        grid.state.anchor = grid.state.cursor;
    }
    grid.ensure_visible();
}

// 从合并区域的边界移出. 隐藏行列不作为键盘焦点
fn navigate(sheet: &Sheet, pos: Pos, key: &str, ctrl: bool, page: usize) -> Option<Pos> {
    let (rows, cols) = sheet.size();
    let (a, b) = sheet.merged(pos).unwrap_or((pos, pos));
    let (r, c) = pos;
    let row = |n: &usize| !sheet.hidden_rows.contains(n);
    let col = |n: &usize| !sheet.hidden_cols.contains(n);
    let last = || Some(((1..=rows).rev().find(row)?, (1..=cols).rev().find(col)?));
    let first = || Some(((1..=rows).find(row)?, (1..=cols).find(col)?));
    let dest = match key {
        "home" if ctrl => first()?,
        "end" if ctrl => last()?,
        "home" => (r, first()?.1),
        "end" => (r, last()?.1),
        "up" => ((1..a.0).rev().find(row)?, c),
        "down" => ((b.0 + 1..=rows).find(row)?, c),
        "left" => (r, (1..a.1).rev().find(col)?),
        "right" => (r, (b.1 + 1..=cols).find(col)?),
        "pageup" => ((1..a.0).rev().filter(row).take(page).last()?, c),
        "pagedown" => ((b.0 + 1..=rows).filter(row).take(page).last()?, c),
        _ => return None,
    };
    Some(sheet.anchor(dest))
}

impl Preview {
    pub(in crate::preview) fn table_prompt(
        &mut self,
        jump: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.table.as_mut().filter(|t| !t.raw() && t.grid.is_some()) else {
            return;
        };
        if t.prompt.as_ref().is_some_and(|p| p.jump == jump) {
            t.prompt = None;
            self.focus.focus(win);
            cx.notify();
            return;
        }
        let field = cx.new(|cx| {
            InputState::new(win, cx)
                .placeholder(tr(if jump {
                    "单元格地址, 如 AA520"
                } else {
                    "查找, Enter 下一个"
                }))
                .validate(|s, _| s.len() <= 512)
        });
        let events = cx.subscribe_in(&field, win, |this, _, event, win, cx| match event {
            InputEvent::PressEnter { secondary } => this.table_submit(*secondary, win, cx),
            InputEvent::Change => {
                if let Some(p) = this.table.as_mut().and_then(|t| t.prompt.as_mut()) {
                    p.reset();
                    cx.notify();
                }
            }
            _ => {}
        });
        field.update(cx, |f, cx| f.focus(win, cx));
        t.prompt = Some(Prompt {
            jump,
            field,
            _events: events,
            matches: None,
            workbook: false,
            search: None,
        });
        cx.notify();
    }

    pub(super) fn table_scope(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.table.as_mut().and_then(|t| t.prompt.as_mut()) {
            p.reset();
            p.workbook = !p.workbook;
            p.field.update(cx, |field, cx| field.focus(win, cx));
            self.table_submit(false, win, cx);
        }
    }

    pub(super) fn table_submit(&mut self, reverse: bool, win: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &mut self.table else {
            return;
        };
        let (Some(grid), Some(prompt)) = (&mut t.grid, &mut t.prompt) else {
            return;
        };
        let query = prompt.field.read(cx).value().to_string();
        if prompt.jump {
            let Some(pos) = position(&query).filter(|&p| grid.sheet.visible(p)) else {
                self.flash(tr("地址无效, 已隐藏或超出预览范围"), cx);
                return;
            };
            select(grid, pos, false);
            t.prompt = None;
            self.focus.focus(win);
        } else if !query.is_empty() && prompt.search.is_none() {
            if let Some(found) = &mut prompt.matches {
                if let Some(pos) = found.advance(grid.state.cursor, reverse, false) {
                    select(grid, pos, false);
                    cx.notify();
                    return;
                }
                if !prompt.workbook || found.position().is_none() {
                    if let Some(pos) = found.wrap(reverse) {
                        select(grid, pos, false);
                    }
                    cx.notify();
                    return;
                }
            }
            let token = Arc::new(());
            let weak = Arc::downgrade(&token);
            prompt.search = Some(token);
            let request = Query {
                book: t.book.clone().filter(|_| prompt.workbook),
                digit_width: t.digit_width,
                index: t.pos.index,
                sheet: grid.sheet.clone(),
                cursor: grid.state.cursor,
                reverse,
                text: query,
                previous: prompt.matches.take(),
            };
            let job = cx.background_spawn(async move {
                let answer = request.run(|| weak.strong_count() == 0);
                (weak, answer)
            });
            cx.spawn(async move |view, cx| {
                let (weak, answer) = job.await;
                if let Some(answer) = answer
                    && weak.strong_count() != 0
                {
                    let _ = view.update(cx, |this, cx| {
                        let Some(t) = &mut this.table else { return };
                        if let Some((index, sheet)) = answer.switch {
                            t.leave_sheet(index);
                            t.display(Arc::new(sheet));
                        }
                        if let (Some(p), Some(grid)) = (&mut t.prompt, &mut t.grid) {
                            p.search = None;
                            if let Some(pos) = answer.matches.position() {
                                select(grid, pos, false);
                            }
                            p.matches = Some(answer.matches);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(in crate::preview) fn table_key(
        &mut self,
        event: &KeyDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(t) = self.table.as_ref().filter(|t| !t.raw()) else {
            return false;
        };
        let editing = t
            .prompt
            .as_ref()
            .is_some_and(|p| p.field.read(cx).focus_handle(cx).is_focused(win));
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let primary = mods.control || (cfg!(target_os = "macos") && mods.platform);
        if mods.alt || mods.platform && cfg!(windows) {
            return false;
        }
        let h = f32::from(self.stage_bounds(win).size.height);
        let Some(t) = &mut self.table else {
            return false;
        };
        match key {
            "f" | "g" if primary && !mods.shift => {
                if !event.is_held {
                    self.table_prompt(key == "g", win, cx);
                }
            }
            "escape" if t.prompt.is_some() => {
                t.prompt = None;
                self.focus.focus(win);
            }
            "escape" if t.pos.expanded => t.pos.expanded = false,
            "f3" if t.prompt.is_some() => self.table_submit(mods.shift, win, cx),
            "enter" if editing && mods.shift && !primary => self.table_submit(true, win, cx),
            _ if editing => return true,
            "c" if primary => self.copy_cells(win, cx),
            "pageup" | "pagedown" if primary => {
                if let Some(book) = &t.book {
                    let count = book.names().len();
                    if count > 1 {
                        let index = if key == "pagedown" {
                            t.pos.index + 1
                        } else {
                            t.pos.index + count - 1
                        };
                        t.switch(index % count, cx);
                    }
                }
            }
            "enter" if !primary => t.pos.expanded = !t.pos.expanded,
            "a" if primary => {
                if let Some(g) = &mut t.grid
                    && let Some((first, last)) = g.visible_bounds()
                {
                    g.state.headers = true;
                    g.state.anchor = first;
                    g.state.cursor = last;
                    g.state.scrolled = true;
                }
            }
            "0" | "=" | "+" | "-" if primary => {
                if let Some(g) = &mut t.grid {
                    g.zoom(match key {
                        "0" => 1.,
                        "-" => g.state.zoom - 0.1,
                        _ => g.state.zoom + 0.1,
                    });
                }
            }
            "home" | "end" | "left" | "right" | "up" | "down" | "pageup" | "pagedown" => {
                if let Some(g) = &mut t.grid {
                    let page = ((h - 64.) / (24. * g.state.zoom)).max(1.) as usize;
                    if let Some(pos) = navigate(&g.sheet, g.state.cursor, key, primary, page) {
                        select(g, pos, mods.shift);
                    }
                }
            }
            _ => return false,
        }
        cx.notify();
        cx.stop_propagation();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moves_out_of_merges_and_skips_hidden_rows_and_cols() {
        let s = Sheet {
            rows: 520,
            cols: 27,
            hidden_rows: [3].into(),
            hidden_cols: [1, 4].into(),
            merges: vec![((1, 2), (2, 3))],
            ..Default::default()
        };
        assert_eq!(navigate(&s, (1, 2), "down", false, 1), Some((4, 2)));
        assert_eq!(navigate(&s, (1, 2), "right", false, 1), Some((1, 5)));
        assert_eq!(navigate(&s, (1, 5), "left", false, 1), Some((1, 2)));
        assert_eq!(navigate(&s, (1, 2), "end", true, 1), Some((520, 27)));
        assert_eq!(navigate(&s, (520, 27), "home", true, 1), Some((1, 2)));
        assert_eq!(navigate(&s, (1, 2), "left", false, 1), None);
    }
}
