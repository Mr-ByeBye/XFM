//! 只读工作表在固定窗格和独立窗口间传递位置, 不把表格数据写入会话
mod controls;
mod grid;
mod input;
mod search;

use super::*;
use grid::{Grid, View};
use std::collections::BTreeMap;
use xfm_core::tr;
use xfm_preview::table::{Pos, Sheet, Xlsx, address, ordered, position};

#[derive(Clone, Default)]
pub(crate) struct Position {
    index: usize,
    views: BTreeMap<usize, View>,
    raw: bool,
    expanded: bool,
    page: Option<(usize, Pos, usize)>,
}

pub(super) struct Table {
    book: Option<Arc<Xlsx>>,
    pos: Position,
    grid: Option<Grid>,
    loading: Option<Arc<()>>,
    digit_width: f32,
    prompt: Option<input::Prompt>,
    codec: String,
    copying: Option<Task<()>>,
}

impl Table {
    pub(super) fn office_scale(&self) -> Option<f32> {
        self.book.as_ref()?;
        self.grid.as_ref().map(|g| g.state.zoom)
    }
    pub(super) fn office_zoom(&mut self, delta: f32) {
        if let Some(g) = &mut self.grid {
            g.zoom(if delta == 0. {
                1.
            } else {
                g.state.zoom + delta
            })
        }
    }
    fn new(book: Option<Arc<Xlsx>>, mut pos: Position) -> Self {
        if let Some(b) = &book {
            pos.raw = false;
            pos.index = pos.index.min(b.names().len().saturating_sub(1));
        }
        Self {
            book,
            pos,
            grid: None,
            loading: None,
            digit_width: 7.,
            prompt: None,
            codec: String::new(),
            copying: None,
        }
    }
    pub(super) fn position(&self) -> Position {
        let mut pos = self.pos.clone();
        if let Some(grid) = &self.grid {
            pos.views.insert(pos.index, grid.state.clone());
        }
        pos
    }
    pub(super) fn show_raw(&mut self) {
        self.pos.raw = true;
        self.prompt = None;
    }
    pub(super) fn raw(&self) -> bool {
        self.pos.raw
    }

    fn display(&mut self, sheet: Arc<Sheet>) {
        let saved = self.pos.views.remove(&self.pos.index);
        let mut view = saved.unwrap_or_default();
        if !sheet.visible(view.cursor) || !sheet.visible(view.anchor) {
            view = View::default();
            let (rows, cols) = sheet.size();
            let origin = (
                (1..=rows)
                    .find(|r| !sheet.hidden_rows.contains(r))
                    .unwrap_or(1),
                (1..=cols)
                    .find(|c| !sheet.hidden_cols.contains(c))
                    .unwrap_or(1),
            );
            view.cursor = origin;
            view.anchor = origin;
        }
        self.grid = Some(Grid::new(sheet, view));
    }

    fn leave_sheet(&mut self, index: usize) {
        if let Some(grid) = self.grid.take() {
            self.pos.views.insert(self.pos.index, grid.state);
        }
        self.copying = None;
        self.pos.index = index;
    }

    fn switch(&mut self, index: usize, cx: &mut Context<Preview>) {
        let Some(book) = self.book.clone().filter(|b| index < b.names().len()) else {
            return;
        };
        self.leave_sheet(index);
        self.prompt = None;
        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        self.loading = Some(token);
        cx.notify();
        // 仅在切表时测量, 不在绘制过程中反复解析工作簿字体.
        let digit_width = book
            .default_font()
            .and_then(|(family, size)| {
                let system = cx.text_system();
                let font = system.resolve_font(&gpui::font(family.to_owned()));
                ('0'..='9')
                    .filter_map(|digit| system.advance(font, px(size), digit).ok())
                    .map(|advance| f32::from(advance.width))
                    .reduce(f32::max)
            })
            .unwrap_or(7.);
        self.digit_width = digit_width;
        // 只保留压缩包和共享样式. 不持有源文件句柄, 也不缓存每一页解压后的数据
        let task = cx.background_spawn(async move {
            let sheet = book.load_with_digit_width(index, digit_width, || weak.strong_count() == 0);
            (weak, sheet)
        });
        cx.spawn(async move |view, cx| {
            let (weak, sheet) = task.await;
            if weak.strong_count() != 0 {
                let _ = view.update(cx, |this, cx| {
                    if let Some(table) = &mut this.table {
                        table.loading = None;
                        if let Some(sheet) = sheet {
                            table.display(Arc::new(sheet));
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

impl Preview {
    pub(super) fn grid_mode(&self) -> bool {
        self.table.as_ref().is_some_and(|t| !t.raw())
    }

    pub(super) fn open_workbook(&mut self, book: Arc<Xlsx>, cx: &mut Context<Self>) {
        let mut table = Table::new(Some(book), std::mem::take(&mut self.resume.table));
        table.switch(table.pos.index, cx);
        self.table = Some(table);
    }
    pub(super) fn delimited(&mut self, sheet: Arc<Sheet>, codec: &str) {
        let pos = if let Some(t) = &self.table {
            if t.grid
                .as_ref()
                .is_some_and(|g| Arc::ptr_eq(&g.sheet, &sheet))
            {
                return;
            }
            t.position()
        } else {
            std::mem::take(&mut self.resume.table)
        };
        let mut table = Table::new(None, pos);
        table.codec = codec.to_owned();
        table.display(sheet);
        self.table = Some(table);
    }
    pub(super) fn toggle_raw(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.table
            && t.book.is_none()
        {
            if t.pos.raw
                && let Some(reader) = &mut self.reader
            {
                reader.resume_table();
            }
            t.copying = None;
            t.pos.raw = !t.pos.raw;
            t.prompt = None;
            self.focus.focus(win);
            cx.notify();
        }
    }

    pub(super) fn copy_cells(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = &mut self.table else {
            return;
        };
        let Some(grid) = table.grid.as_ref() else {
            return;
        };
        let (a, b) = selection(&grid.sheet, &grid.state);
        let sheet = grid.sheet.clone();
        #[cfg(windows)]
        let Ok(platform) = self
            .owner
            .read_with(cx, |owner, _| owner.browser.platform.clone())
        else {
            return;
        };
        #[cfg(windows)]
        let sequence = platform.clipboard_sequence();
        table.copying = Some(cx.spawn_in(win, async move |view, cx| {
            let value = cx.background_spawn(async move { sheet.tsv(a, b) }).await;
            let _ = view.update_in(cx, |this, win, cx| {
                if win.has_active_dialog(cx)
                    || this
                        .owner
                        .read_with(cx, |o, _| o.privacy.active())
                        .unwrap_or(true)
                {
                    return;
                }
                let Some(value) = value else {
                    return this.flash(tr("选区过大或不可用, 请缩小范围"), cx);
                };
                if value.text.is_empty() {
                    return this.flash(tr("单元格为空"), cx);
                }
                #[cfg(windows)]
                {
                    let Some(hwnd) = crate::title_bar::native_handle(win) else {
                        return this.flash(tr("无法获取窗口"), cx);
                    };
                    if let Err(e) = platform.set_clipboard_text(hwnd, &value.text, sequence) {
                        return this.flash(
                            tr(if e.kind() == std::io::ErrorKind::Interrupted {
                                "剪贴板已变化, 未覆盖"
                            } else {
                                "无法写入系统剪贴板"
                            }),
                            cx,
                        );
                    }
                }
                #[cfg(not(windows))]
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.text));
                this.flash(
                    tr(if value.protected {
                        "已复制, 疑似公式已转为文本"
                    } else {
                        "已复制"
                    }),
                    cx,
                );
            });
        }));
    }
}

fn selection(sheet: &Sheet, view: &View) -> (Pos, Pos) {
    let (a, b) = (view.anchor, view.cursor);
    if view.headers {
        return ordered(a, b);
    }
    if a == b {
        return (a, b);
    }
    let first = sheet.merged(a).unwrap_or((a, a));
    let last = sheet.merged(b).unwrap_or((b, b));
    let start = ordered(first.0, last.0).0;
    let end = ordered(first.1, last.1).1;
    (start, end)
}
