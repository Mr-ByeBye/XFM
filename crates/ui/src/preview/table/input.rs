use super::*;
use gpui::{Entity, Focusable};
use gpui_component::input::{InputEvent, InputState};

pub(super) struct Prompt {
    pub jump: bool,
    pub field: Entity<InputState>,
    _events: Subscription,
    search: Option<Arc<()>>,
    hits: Option<Vec<Pos>>,
    current: usize,
}

impl Prompt {
    pub fn count(&self) -> String {
        match &self.hits {
            Some(v) if v.is_empty() => "0/0".into(),
            Some(v) => format!("{}/{}", self.current + 1, v.len()),
            None if self.search.is_some() => "...".into(),
            None => String::new(),
        }
    }
    fn advance(&mut self, grid: &mut Grid, reverse: bool, initial: bool) {
        let Some(hits) = self.hits.as_ref().filter(|h| !h.is_empty()) else {
            return;
        };
        self.current = hit_index(hits, grid.state.cursor, reverse, initial);
        select(grid, hits[self.current], false);
    }
}

fn hit_index(hits: &[Pos], cursor: Pos, reverse: bool, initial: bool) -> usize {
    if reverse {
        let end = hits.partition_point(|&p| p < cursor || (initial && p == cursor));
        end.checked_sub(1).unwrap_or(hits.len() - 1)
    } else {
        hits.partition_point(|&p| p < cursor || (!initial && p == cursor)) % hits.len()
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
                    p.hits = None;
                    p.search = None;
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
            hits: None,
            current: 0,
            search: None,
        });
        cx.notify();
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
        } else if prompt.hits.is_some() {
            prompt.advance(grid, reverse, false);
        } else if !query.is_empty() && prompt.search.is_none() {
            let token = Arc::new(());
            let weak = Arc::downgrade(&token);
            prompt.search = Some(token);
            let sheet = grid.sheet.clone();
            let job = cx.background_spawn(async move {
                let hits = sheet.matches(&query, || weak.strong_count() == 0);
                (weak, hits)
            });
            cx.spawn(async move |view, cx| {
                let (weak, hits) = job.await;
                if weak.strong_count() != 0 {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(t) = &mut this.table
                            && let (Some(p), Some(grid)) = (&mut t.prompt, &mut t.grid)
                        {
                            p.search = None;
                            p.hits = Some(hits);
                            p.advance(grid, reverse, true);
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

    #[test]
    fn search_wraps_in_both_directions() {
        let hits = [(2, 3), (7, 9), (7, 10)];
        assert_eq!(hit_index(&hits, (2, 3), false, true), 0);
        assert_eq!(hit_index(&hits, (2, 3), false, false), 1);
        assert_eq!(hit_index(&hits, (2, 3), true, false), 2);
        assert_eq!(hit_index(&hits, (7, 10), false, false), 0);
        assert_eq!(hit_index(&hits, (7, 9), true, true), 1);
    }
}
