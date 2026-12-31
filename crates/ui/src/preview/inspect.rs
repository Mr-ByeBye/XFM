//! 本地只读查看器与普通预览共用窗口, 所有读取和字形绘制都在后台执行
use super::*;
use gpui::{Entity, Focusable, UniformListScrollHandle};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
};
use xfm_core::tr;
use xfm_preview::{
    font,
    hex::{self, Request},
};
mod selection;
mod view;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Font,
    Hex,
    Utf8,
    Jump,
}
pub(super) struct Inspector {
    mode: Mode,
    field: Entity<InputState>,
    _events: Subscription,
    message: &'static str,
    pending: Option<Arc<()>>,
    scroll: UniformListScrollHandle,
    reveal: bool,
    columns: usize,
    anchor: u64,
    dragging: bool,
    binary: Option<xfm_platform::FileStamp>,
    page: Option<hex::Page>,
    query: Option<Vec<u8>>,
    source: Option<Arc<Vec<u8>>>,
    size: usize,
    index: u32,
    total: u32,
    about: String,
    glyphs: String,
    height: f32,
}
impl Preview {
    fn font_child(&self) -> Option<(Arc<xfm_preview::album::Album>, usize)> {
        let wall = self.wall.as_ref()?;
        let i = wall.single?;
        (!wall.album.remote && font::supports(&wall.album.images.get(i)?.path))
            .then(|| (wall.album.clone(), i))
    }
    pub(super) fn inspectable(&self) -> bool {
        (self.pane.is_none() || font::supports(&self.displayed_entry().path)) && self.can_inspect()
    }
    fn can_inspect(&self) -> bool {
        let child = self.font_child().is_some();
        let item = self.displayed_entry();
        !self.comparing
            && self.zip_editor.is_none()
            && !self.dock_confirm
            && !self.device_file()
            && item.kind == xfm_core::Kind::File
            && !item.symlink
            && matches!(&self.origin, Origin::List(..))
            && (child || self.layout == Layout::Standard)
            && !self.network.remote
            && !self.network.offer
            && (child || !self.album_loaded())
    }
    // 切换字体时沿用试字内容和字号, 不把输入写入历史记录
    pub(super) fn font_trial(&self, cx: &gpui::App) -> Option<(String, usize)> {
        let s = self.inspector.as_ref().filter(|s| s.mode == Mode::Font)?;
        Some((s.field.read(cx).value().to_string(), s.size))
    }
    pub(super) fn inspector_start(
        &mut self,
        font_trial: Option<(String, usize)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.inspectable() || (font_trial.is_none() && self.pane.is_some()) {
            return;
        }
        self.begin_inspector(font_trial, None, w, cx);
    }
    pub(super) fn begin_inspector(
        &mut self,
        font_trial: Option<(String, usize)>,
        binary: Option<xfm_platform::FileStamp>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let as_font = font_trial.is_some();
        let (sample, size) = font_trial.unwrap_or_default();
        if !self.can_inspect() {
            return;
        }
        if !as_font {
            self.resume.font_trial = self.font_trial(cx);
        }
        self.reset_content(w);
        if self.pane.is_none() {
            self.focus.focus(w);
        }
        let field = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(sample)
                .placeholder(tr(if as_font {
                    "输入试字内容"
                } else {
                    "如 50 4B 03 04"
                }))
                .validate(move |s, _| s.len() <= 768 && (!as_font || s.chars().count() <= 128))
        });
        let events = cx.subscribe_in(&field, w, |v, _, event, w, cx| {
            let Some(state) = &mut v.inspector else {
                return;
            };
            match event {
                InputEvent::PressEnter { .. } => v.submit_inspector(w, cx),
                InputEvent::Change if state.mode == Mode::Font => v.render_font(true, w, cx),
                InputEvent::Change => {
                    state.query = None;
                    state.message = "";
                    if state.page.is_some() {
                        state.pending = None;
                        v.task = None;
                    }
                    cx.notify();
                }
                _ => {}
            }
        });
        self.inspector = Some(Inspector {
            mode: if as_font { Mode::Font } else { Mode::Hex },
            field,
            _events: events,
            message: "",
            pending: None,
            scroll: Default::default(),
            reveal: false,
            columns: 0,
            anchor: 0,
            dragging: false,
            binary,
            page: None,
            query: None,
            source: None,
            size,
            index: 0,
            total: 0,
            about: String::new(),
            glyphs: String::new(),
            height: 0.,
        });
        if as_font {
            self.render_font(false, w, cx);
        } else {
            self.read_hex(Request::Offset(0), cx);
        }
    }
    fn submit_inspector(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.inspector else {
            return;
        };
        let text = s.field.read(cx).value();
        if s.mode == Mode::Font {
            self.render_font(false, w, cx);
            return;
        }
        let Some(page) = &s.page else {
            return;
        };
        let fail = |s: &mut Inspector, reason, cx: &mut Context<Self>| {
            s.pending = None;
            s.message = tr(reason);
            cx.notify()
        };
        if s.mode == Mode::Jump {
            let Some(at) = hex::offset(&text).filter(|&at| at < page.stamp.bytes) else {
                return fail(s, "地址超出文件范围", cx);
            };
            s.query = None;
            self.read_hex(Request::Offset(at), cx);
        } else {
            let bytes = if s.mode == Mode::Hex {
                hex::pattern(&text)
            } else {
                (1..=256)
                    .contains(&text.len())
                    .then(|| text.as_bytes().to_vec())
            };
            let Some(bytes) = bytes else {
                return fail(s, "请输入完整的字节, 最多 256 字节", cx);
            };
            let from = page.cursor + u64::from(s.query.as_ref() == Some(&bytes));
            s.query = Some(bytes.clone());
            self.read_hex(Request::Find { from, bytes }, cx);
        }
    }
    fn read_hex(&mut self, request: Request, cx: &mut Context<Self>) {
        let child = self.font_child();
        let Some(s) = &mut self.inspector else {
            return;
        };
        let stamp = s.page.as_ref().map(|p| p.stamp).or(s.binary);
        let token = Arc::downgrade(s.pending.insert(Arc::new(())));
        let check = token.clone();
        let platform = self.platform.clone();
        let path = self.entry.path.clone();
        s.message = tr("正在加载");
        let job = cx.background_spawn(async move {
            if let Some((album, i)) = child {
                return hex::load_child(platform.as_ref(), &album, i, stamp, request, || {
                    check.strong_count() == 0
                });
            }
            hex::load(platform.as_ref(), &path, stamp, request, || {
                check.strong_count() == 0
            })
        });
        self.task = Some(cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |v, cx| {
                let Some(s) = v.inspector.as_mut().filter(|_| token.strong_count() > 0) else {
                    return;
                };
                s.pending = None;
                match result {
                    Ok(Some(page)) => {
                        s.message = if page.data.is_empty() {
                            tr("空文件")
                        } else {
                            ""
                        };
                        s.scroll = Default::default();
                        s.reveal = true;
                        s.anchor = page.cursor;
                        s.dragging = false;
                        s.page = Some(page);
                    }
                    Ok(None) => s.message = tr("未找到匹配项"),
                    Err(_) => {
                        s.message = tr("无法读取本地文件或文件已更改");
                        s.page = None;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn render_font(&mut self, debounce: bool, w: &mut Window, cx: &mut Context<Self>) {
        let child = self.font_child();
        let Some(s) = &mut self.inspector else {
            return;
        };
        let token = Arc::downgrade(s.pending.insert(Arc::new(())));
        let check = token.clone();
        let source = s.source.clone();
        let platform = self.platform.clone();
        let path = self.entry.path.clone();
        let text = s.field.read(cx).value().to_string();
        let index = s.index;
        let size = font::SIZES[s.size];
        let compact = self.pane.is_some();
        let dark = gpui_component::Theme::global(cx).is_dark();
        let wait = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(if debounce {
                100
            } else {
                0
            }));
        self.task = Some(cx.spawn_in(w, async move |weak, cx| {
            wait.await;
            let result = cx
                .background_spawn(async move {
                    let cancel = || check.strong_count() == 0;
                    let source = source.map(Ok).unwrap_or_else(|| match child {
                        Some((album, i)) => font::read_child(platform.as_ref(), &album, i, cancel),
                        None => font::read(platform.as_ref(), &path, cancel),
                    })?;
                    Ok::<_, std::io::Error>(font::draw(
                        source, index, &text, size, dark, compact, cancel,
                    ))
                })
                .await;
            let _ = weak.update_in(cx, |v, w, cx| {
                let Some(s) = v.inspector.as_mut().filter(|_| token.strong_count() > 0) else {
                    return;
                };
                s.pending = None;
                if let Some(old) = v.image.take() {
                    let _ = w.drop_image(old);
                }
                match result {
                    Ok(Some(sample)) => {
                        s.about =
                            format!("{}  {}   {}", sample.family, sample.style, sample.version);
                        s.glyphs = format!(
                            "{} {}    {} {}",
                            tr("字重"),
                            sample.weight,
                            tr("字形数"),
                            sample.glyphs
                        );
                        s.index = sample.index;
                        s.total = sample.total;
                        s.source = Some(sample.source);
                        s.message = if sample.missing > 0 {
                            tr("部分字符缺少字形")
                        } else {
                            ""
                        };
                        s.height = sample.pixels.height() as f32 / 2.;
                        v.image = Some(render(sample.pixels));
                    }
                    Ok(None) => s.message = tr("字体损坏或不支持此轮廓"),
                    Err(_) => s.message = tr("仅支持不超过 48 MiB 的本地字体"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn inspector_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = &self.inspector else {
            return;
        };
        let input = s.field.read(cx).focus_handle(cx).is_focused(w);
        let k = e.keystroke.key.as_str();
        if self.dock_confirm {
            self.key(e, w, cx);
            return;
        }
        if !input && self.folder_key(e, w, cx) {
            return;
        }
        let Some(s) = &self.inspector else { return };
        if !input && s.mode == Mode::Font {
            if self.wall_key(e, w, cx) {
                return;
            }
            if self.pane.is_none() && e.keystroke.modifiers.alt && k == "h" && !e.is_held {
                self.inspector_start(None, w, cx);
                cx.stop_propagation();
                return;
            }
        }
        let Some(s) = &self.inspector else {
            return;
        };
        if self.pane.is_some() && (s.mode == Mode::Font || k == "escape") {
            if k == "escape" {
                self.focus.focus(w);
                self.return_to_list(w, cx);
                cx.stop_propagation();
            }
            return;
        }
        let mods = e.keystroke.modifiers;
        let primary = mods.control || (cfg!(target_os = "macos") && mods.platform);
        if primary
            && !input
            && !mods.alt
            && !mods.shift
            && s.mode != Mode::Font
            && matches!(k, "a" | "c")
        {
            if k == "a" {
                self.select_hex_page(cx);
            } else {
                self.copy_hex(false, cx);
            }
        } else if primary && s.mode != Mode::Font && matches!(k, "f" | "g") {
            let mode = if k == "g" {
                Mode::Jump
            } else if s.mode == Mode::Utf8 {
                Mode::Utf8
            } else {
                Mode::Hex
            };
            self.choose_mode(mode, w, cx);
        } else if k == "escape" && input {
            self.focus.focus(w);
        } else if input {
            return;
        } else if k == "escape" && s.mode != Mode::Font && s.binary.is_none() {
            self.focus.focus(w);
            self.load(false, w, cx);
        } else if k == "f3" && s.mode != Mode::Font {
            self.submit_inspector(w, cx);
        } else if matches!(k, "pageup" | "pagedown") && s.mode != Mode::Font {
            self.turn_hex(k == "pagedown", cx);
        } else if self.pane.is_none() && matches!(k, "left" | "right" | "escape" | "space") {
            self.key(e, w, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }
    fn choose_mode(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.inspector {
            let reset = s.mode != mode;
            s.mode = mode;
            s.field.update(cx, |f, cx| {
                if reset {
                    f.set_placeholder(
                        tr(match mode {
                            Mode::Jump => "十进制或 0x 地址",
                            Mode::Hex => "如 50 4B 03 04",
                            _ => "查找文本",
                        }),
                        w,
                        cx,
                    );
                    f.set_value("", w, cx);
                }
                f.focus(w, cx)
            });
            cx.notify();
        }
    }
    fn turn_hex(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(s) = &mut self.inspector else {
            return;
        };
        let Some(page) = &s.page else {
            return;
        };
        let to = if next {
            page.start.saturating_add(hex::PAGE)
        } else {
            page.start.saturating_sub(hex::PAGE)
        };
        if to >= page.stamp.bytes || to == page.start {
            return;
        }
        s.query = None;
        self.read_hex(Request::Offset(to), cx);
    }
}
