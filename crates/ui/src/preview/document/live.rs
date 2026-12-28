//! 复用普通文档的绘制和选区. 滚动只移动当前可见位置附近的小段正文,
//! 后台保存稀疏索引, UI 中的选区和书签则使用全局 UTF-8 偏移.
mod find;
use super::*;
use gpui::{Entity, Focusable, KeyDownEvent, Subscription, Task, Window};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use std::time::Duration;
use xfm_core::tr;
use xfm_preview::document::stream::{Action, CODECS, Codec, Port, Slice, Update};

#[derive(Default, Clone, Copy)]
pub(super) struct Resume {
    manual: Option<Codec>,
    pub(super) flat: bool,
    follow: bool,
    paused: bool,
}

pub(super) struct Prompt {
    line: bool,
    field: Entity<InputState>,
    _events: Subscription,
    office: Option<find::Search>,
}

pub(super) struct Live {
    port: Port,
    revision: u64,
    busy: bool,
    watch: bool,
    jumping: bool,
    pub(super) start: usize,
    pub(super) last: bool,
    pub(super) mode: Resume,
    bytes: u64,
    codec: Codec,
    selected_all: bool,
    hit: Option<Range<usize>>,
    note: Option<&'static str>,

    _timer: Task<()>,
}
impl Live {
    fn send(&mut self, action: Action) {
        self.revision = self.revision.wrapping_add(1);
        self.jumping = matches!(action, Action::Line(_));
        self.watch = matches!(action, Action::Watch { .. });
        self.busy = self.port.force_send((self.revision, action)).is_ok();
        if !self.watch {
            self.note = None;
        }
        if !self.busy {
            self.note = Some("预览任务已中断, 请重新预览");
        }
    }
    fn tracking(&self) -> bool {
        self.mode.follow && !self.mode.paused
    }
    fn pause(&mut self) {
        if self.mode.follow {
            self.mode.paused = true;
        }
    }
    pub(super) fn status(&self) -> String {
        if self.busy && !self.watch {
            return tr("正在读取, Esc 取消").into();
        }
        if let Some(note) = self.note {
            return tr(note).into();
        }
        let follow = if self.tracking() {
            tr("跟随中")
        } else if self.mode.follow {
            tr("已暂停")
        } else {
            ""
        };
        format!("{}  {}", super::super::format_size(self.bytes), follow)
    }
    pub(super) fn clear(&mut self) {
        self.selected_all = false;
        self.hit = None;
    }
}

impl Reader {
    pub(in crate::preview) fn resume_table(&mut self) {
        if let Some(live) = &mut self.live {
            self.prompt = None;
            // 切换模式后原文复制等异步操作不得再覆盖剪贴板
            live.send(Action::Table {
                at: live.start + self.top.get(),
                codec: live.mode.manual,
            });
        }
    }

    pub(in crate::preview) fn accepts(&self, revision: u64) -> bool {
        self.live.as_ref().is_some_and(|s| s.revision == revision)
    }

    pub(in crate::preview) fn open(
        slice: Slice,
        port: Port,
        position: Position,
        cx: &mut Context<Preview>,
    ) -> Self {
        let mut reader = Self::new(slice.doc);
        let timer = cx.spawn(async move |weak, cx| {
            loop {
                let Ok(delay) = weak.read_with(cx, |this, _| {
                    this.reader
                        .as_ref()
                        .and_then(|r| r.live.as_ref())
                        .map(|s| if s.tracking() { 550 } else { 2000 })
                }) else {
                    break;
                };
                let Some(delay) = delay else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                if weak
                    .update(cx, |this, _| {
                        if !this.grid_mode()
                            && let Some(reader) = &mut this.reader
                            && !reader.drag
                            && let Some(s) = &mut reader.live
                            && !s.busy
                        {
                            s.send(Action::Watch {
                                follow: s.tracking(),
                            });
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut live = Live {
            port,
            revision: 0,
            busy: false,
            watch: false,
            jumping: false,
            start: slice.start,
            last: slice.last,
            codec: slice.codec,
            bytes: slice.bytes,
            mode: position.live,
            hit: None,
            selected_all: false,
            note: None,

            _timer: timer,
        };
        if live.mode.manual.is_some() {
            live.send(Action::Reload {
                codec: live.mode.manual,
                at: if live.tracking() {
                    usize::MAX
                } else {
                    position.top
                },
            });
        } else if live.tracking() {
            live.send(Action::End);
        } else if position.top > 0 {
            live.send(Action::Around(position.top));
        }
        reader.live = Some(live);
        reader
    }

    pub(in crate::preview) fn receive(
        &mut self,
        revision: u64,
        update: Update,
        cx: &mut Context<Preview>,
    ) -> bool {
        let Some(s) = &mut self.live else {
            return false;
        };
        if revision != s.revision {
            return false;
        }
        let dismiss = s.jumping
            && matches!(update, Update::Show(..))
            && self.prompt.as_ref().is_some_and(|p| p.line);
        if dismiss {
            self.prompt = None;
        }
        s.busy = false;
        match update {
            Update::Show(slice, note) => {
                let current = s.start + self.top.get();
                let changing_window =
                    !slice.bottom && slice.hit.is_none() && slice.start + slice.anchor == current;
                if !changing_window {
                    self.head = 0;
                    self.tail = 0;
                    s.clear();
                }
                self.flat_width = Default::default();
                self.doc = slice.doc;
                s.bytes = slice.bytes;
                s.start = slice.start;
                s.last = slice.last;
                s.codec = slice.codec;
                s.note = note;
                if let Some(hit) = slice.hit {
                    s.hit = Some(hit.clone());
                    self.head = hit.start;
                    self.tail = hit.end;
                }
                self.drag = false;
                self.top.set(slice.anchor);
                self.restore.set(Some(if slice.bottom || s.tracking() {
                    usize::MAX
                } else {
                    slice.anchor
                }));
                let offset = self.scroll.offset();
                self.scroll = ScrollHandle::new();
                if changing_window && s.mode.flat {
                    self.scroll.set_offset(gpui::point(offset.x, px(0.)));
                }
            }
            Update::Clipboard(text) => {
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Update::Note(note) if note == "文件有新增内容" && s.mode.paused => {}
            Update::Note(note) => s.note = Some(note),
            Update::Unchanged => {}
        }
        dismiss
    }

    pub(super) fn live_action(&mut self, label: &str, cx: &mut Context<Preview>) {
        let selected = self.range();
        let len = self.text().body.len();
        let Some(s) = &mut self.live else {
            return;
        };
        match label {
            "全选" => {
                s.selected_all = true;
                self.head = 0;
                self.tail = usize::MAX;
            }
            "复制" => s.send(Action::Copy(
                (!s.selected_all && !selected.is_empty()).then_some(selected),
            )),
            "跟随" => {
                s.mode.follow = !s.mode.follow;
                s.mode.paused = false;
                if s.mode.follow {
                    s.send(Action::End);
                } else if s.busy {
                    s.send(Action::Around(s.start + self.top.get()));
                }
            }
            "换行" => {
                s.mode.flat = !s.mode.flat;
                self.restore.set(Some(if s.tracking() {
                    usize::MAX
                } else {
                    self.top.get()
                }));
                self.scroll = ScrollHandle::new();
            }
            "重新加载" => s.send(Action::Reload {
                codec: s.mode.manual,
                at: if s.tracking() {
                    usize::MAX
                } else {
                    s.start + self.top.get()
                },
            }),
            "上段" | "下段" => {
                s.pause();
                s.send(Action::Around(if label == "上段" {
                    s.start.saturating_sub(1)
                } else {
                    s.start + len
                }));
            }
            "首页" => {
                s.pause();
                s.send(Action::Around(0));
            }
            "末页" => {
                s.mode.paused = false;
                s.send(Action::End);
            }
            "上页" | "下页" => {
                let mut offset = self.scroll.offset();
                let page = (self.scroll.bounds().size.height - px(44.)).max(px(22.));
                offset.y += if label == "上页" { page } else { -page };
                self.scroll.set_offset(offset);
            }
            _ => return,
        }
        cx.notify();
    }

    fn submit(&mut self, backwards: bool, cx: &mut Context<Preview>) {
        let Some(prompt) = &self.prompt else {
            return;
        };
        let query = prompt.field.read(cx).value().to_string();
        if prompt.office.is_some() {
            self.find_office(query, backwards, cx);
            return;
        }
        let line = prompt.line;
        self.find_query(query, line, backwards, cx);
    }
    fn search_from(&self, backwards: bool) -> usize {
        if self.selected() {
            if backwards {
                self.range().start
            } else {
                self.range().end
            }
        } else {
            self.text().pages[self.page].range.start + self.top.get()
        }
    }
    fn show_hit(&mut self, hit: Range<usize>, line: bool) {
        self.note = None;
        if line {
            self.source = self.doc.has_formatted() && self.doc.book().is_none();
            self.prompt = None;
        }
        self.page = self
            .text()
            .pages
            .partition_point(|p| p.range.start <= hit.start)
            .saturating_sub(1);
        self.head = hit.start;
        // 页码跳转不产生文本选区, 否则会无意中从幻灯片切换到阅读视图
        self.tail = if line && self.slides() && !self.reading_slides {
            hit.start
        } else {
            hit.end
        };
        self.drag = false;
        let local = hit.start - self.text().pages[self.page].range.start;
        self.top.set(local);
        self.restore.set(Some(local));
        self.scroll = ScrollHandle::new();
    }
    pub(in crate::preview) fn find_query(
        &mut self,
        query: String,
        line: bool,
        backwards: bool,
        cx: &mut Context<Preview>,
    ) {
        let Some(s) = &mut self.live else {
            let from = self.search_from(backwards);
            match self.doc.locate(self.source, &query, line, from, backwards) {
                Ok(hit) => self.show_hit(hit, line),
                Err(note) => self.note = Some(note),
            }
            cx.notify();
            return;
        };
        s.pause();
        if line {
            if let Ok(n) = query.trim().parse::<usize>() {
                s.send(Action::Line(n));
            } else {
                s.note = Some("请输入有效行号");
            }
        } else {
            let from = s.hit.as_ref().map_or(s.start + self.top.get(), |hit| {
                if backwards { hit.start } else { hit.end }
            });
            s.send(Action::Search {
                query,
                from,
                backwards,
            });
        }
        cx.notify();
    }

    // 只在视口靠近分块边界时换入相邻内容, 保留原来的第一行.
    fn scrolled(&mut self, cx: &mut Context<Preview>) {
        let Some(s) = &mut self.live else {
            return;
        };
        if self.restore.get().is_some() || self.drag {
            return;
        }
        let handle = &self.scroll;
        let top = -handle.offset().y;
        let remaining = handle.max_offset().height - top;
        if s.mode.follow {
            if s.last && remaining <= px(2.) && s.mode.paused {
                s.mode.paused = false;
                s.send(Action::End);
                cx.notify();
                return;
            }
            if !s.mode.paused && (remaining > px(2.) || !s.last) {
                s.pause();
                if s.busy {
                    s.send(Action::Around(s.start + self.top.get()));
                }
                cx.notify();
            }
        }
        if handle.max_offset().height > px(240.)
            && (!s.busy || s.watch)
            && ((top < px(120.) && s.start > 0) || (remaining < px(120.) && !s.last))
        {
            s.send(Action::Around(s.start + self.top.get()));
        }
    }
}

impl Preview {
    pub(crate) fn live_text(&self) -> bool {
        !self.grid_mode() && self.reader.is_some()
    }

    pub(in crate::preview) fn text_prompt(
        &mut self,
        line: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.reader.as_mut() else {
            return;
        };
        // 上一次跳行的后台响应只能关闭当时的输入框.
        if let Some(live) = &mut s.live {
            live.jumping = false;
        }
        let dismiss = s.prompt.as_ref().is_some_and(|p| p.line == line);
        s.dismiss_prompt();
        if dismiss {
            self.focus.focus(win);
            cx.notify();
            return;
        }
        let slides = s.slides();
        let field = cx.new(|cx| {
            InputState::new(win, cx)
                .placeholder(tr(if slides && line {
                    "原始页码, Enter 跳转"
                } else if line {
                    "行号, Enter 跳转"
                } else {
                    "查找, Enter 下一个"
                }))
                .validate(|text, _| text.len() <= 512)
        });
        let events = cx.subscribe_in(&field, win, |this, _, event, win, cx| {
            if let Some(reader) = &mut this.reader {
                match event {
                    InputEvent::PressEnter { secondary } => {
                        reader.submit(*secondary, cx);
                        if reader.prompt.is_none() {
                            this.focus.focus(win)
                        }
                    }
                    InputEvent::Change => {
                        reader.note = None;
                        reader.reset_office_search();
                        if let Some(s) = &mut reader.live {
                            s.hit = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            }
        });
        field.update(cx, |field, cx| field.focus(win, cx));
        s.prompt = Some(Prompt {
            line,
            field,
            _events: events,
            office: (!line && s.doc.book().is_some()).then(Default::default),
        });
        cx.notify();
    }

    pub(in crate::preview) fn text_key(
        &mut self,
        event: &KeyDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.grid_mode() {
            return false;
        }
        let Some(r) = &mut self.reader else {
            return false;
        };

        let mods = event.keystroke.modifiers;
        let primary = mods.control || (cfg!(target_os = "macos") && mods.platform);
        let key = event.keystroke.key.as_str();
        let editing = r
            .prompt
            .as_ref()
            .is_some_and(|p| p.field.read(cx).focus_handle(cx).is_focused(win));
        match key {
            "f" | "g" if primary && !mods.alt && !mods.shift => {
                if !event.is_held {
                    self.text_prompt(key == "g", win, cx);
                }
            }
            "escape"
                if let Some(s) = &mut r.live
                    && s.busy
                    && !s.watch =>
            {
                s.pause();
                s.send(Action::Watch { follow: false });
                cx.notify();
            }
            "escape" if r.prompt.is_some() => {
                r.dismiss_prompt();
                self.focus.focus(win);
                cx.notify();
            }
            "f3" if r.prompt.is_some() => r.submit(mods.shift, cx),
            "enter" if editing && mods.shift && !primary && !mods.alt => r.submit(true, cx),
            // 交给 Input 生成字符消息. stop_propagation 会在 Windows 上吞掉普通键入.
            _ if editing => return true,
            "0" | "=" | "+" | "-" if primary && r.office_scale().is_some() => {
                r.office_zoom(match key {
                    "0" => 0.,
                    "-" => -0.1,
                    _ => 0.1,
                });
                cx.notify()
            }
            "a" if primary => r.action("全选", cx),
            "c" if primary => r.action("复制", cx),
            "home" if primary => r.action("首页", cx),
            "end" if primary => r.action("末页", cx),
            "left" | "right" if r.slides() && mods == Default::default() => {
                r.action(if key == "left" { "上页" } else { "下页" }, cx)
            }
            "pageup" | "pagedown" if mods == Default::default() => {
                r.action(if key == "pageup" { "上页" } else { "下页" }, cx);
                self.after_text_scroll(win, cx);
            }
            _ => return false,
        }
        cx.stop_propagation();
        true
    }

    pub(super) fn after_text_scroll(&self, win: &mut Window, cx: &Context<Self>) {
        let owner = cx.weak_entity();
        win.on_next_frame(move |_, cx| {
            let _ = owner.update(cx, |this, cx| {
                if let Some(r) = &mut this.reader {
                    r.scrolled(cx);
                }
            });
        });
    }
}
impl Reader {
    pub(super) fn controls(&self, p: theme::Palette, cx: &mut Context<Preview>) -> gpui::Div {
        use gpui_component::{
            button::{Button, ButtonVariants},
            menu::{DropdownMenu, PopupMenuItem},
        };
        let owner = cx.weak_entity();
        let encoding = self.live.as_ref().map(|live| {
            let manual = live.mode.manual;
            Button::new("text-codec")
                .xsmall()
                .ghost()
                .dropdown_caret(true)
                .label(live.codec.name())
                .dropdown_menu(move |menu, _, _| {
                    std::iter::once(None)
                        .chain(CODECS.iter().copied().map(Some))
                        .fold(menu, |menu, codec| {
                            let owner = owner.clone();
                            let label = codec.map_or(tr("自动识别"), |c| c.name());
                            menu.item(PopupMenuItem::new(label).checked(codec == manual).on_click(
                                move |_, win, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.focus.focus(win);
                                        if let Some(r) = &mut this.reader
                                            && let Some(s) = &mut r.live
                                        {
                                            s.mode.manual = codec;
                                            r.live_action("重新加载", cx);
                                        }
                                    });
                                },
                            ))
                        })
                })
        });
        let row = || {
            div()
                .flex()
                .items_center()
                .w_full()
                .flex_shrink_0()
                .overflow_hidden()
                .gap(px(2.))
                .px(px(4.))
                .h(px(28.))
                .bg(p.chrome)
                .border_b_1()
                .border_color(p.border)
                .text_size(px(12.))
        };
        let button = |id: &'static str, label: &'static str, tip: &'static str, active: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .h(px(22.))
                .px(px(4.))
                .rounded(theme::RADIUS)
                .when(active, |d| d.bg(p.selected).text_color(p.accent))
                .hover(move |s| s.bg(p.hover))
                .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                .when_else(
                    matches!(id, "find" | "reload"),
                    |d| {
                        d.child(
                            super::super::icon(if id == "find" { "search" } else { "refresh" })
                                .size(px(14.)),
                        )
                    },
                    |d| d.child(tr(label)),
                )
                .on_click(cx.listener(move |this, _, win, cx| match id {
                    "find" | "goto" => this.text_prompt(id == "goto", win, cx),
                    "next" | "prev" => {
                        if let Some(r) = &mut this.reader {
                            r.submit(id == "prev", cx);
                        }
                    }
                    _ => {
                        this.focus.focus(win);
                        if let Some(r) = &mut this.reader {
                            if id == "dismiss" {
                                r.dismiss_prompt();
                                cx.notify();
                            } else {
                                r.live_action(label, cx);
                            }
                        }
                    }
                }))
        };
        let controls = row()
            .children(self.outline(cx))
            .children(encoding)
            .when_some(self.live.as_ref(), |d, live| {
                d.child(button("wrap", "换行", "自动换行", !live.mode.flat))
                    .child(button("follow", "跟随", "跟随文件尾部", live.mode.follow))
            })
            .child(div().flex_1().min_w_0())
            .child(button(
                "goto",
                if self.slides() { "跳页" } else { "跳行" },
                if self.slides() {
                    "跳到幻灯片 (Ctrl+G)"
                } else {
                    "跳到指定行 (Ctrl+G)"
                },
                false,
            ))
            .child(button("find", "查找", "查找文本 (Ctrl+F)", false))
            .when(self.live.is_some(), |d| {
                d.child(button("reload", "重新加载", "重新加载", false))
            });
        div()
            .flex()
            .flex_col()
            .w_full()
            .flex_shrink_0()
            .when(self.office_scale().is_none(), |d| d.child(controls))
            .when_some(self.prompt.as_ref(), |d, prompt| {
                d.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                // Input 自带的查找命令先于按键事件处理. 仅在文档输入框内
                                // 接管它, 保留工作区,地址栏和其他输入框的原有快捷键.
                                .capture_action(cx.listener(
                                    |this, _: &gpui_component::input::Search, win, cx| {
                                        this.text_prompt(false, win, cx);
                                        cx.stop_propagation();
                                    },
                                ))
                                .child(Input::new(&prompt.field).small()),
                        )
                        .when_some(prompt.office.as_ref(), |d, search| {
                            d.child(div().text_color(p.muted).child(search.count(self.range())))
                        })
                        .when(!prompt.line, |d| {
                            d.child(button("prev", "↑", "上一个匹配项", false))
                        })
                        .child(button(
                            "next",
                            if prompt.line { "跳转" } else { "↓" },
                            if prompt.line {
                                "跳转"
                            } else {
                                "下一个匹配项"
                            },
                            false,
                        ))
                        .child(button("dismiss", "×", "关闭", false)),
                )
            })
    }
}
