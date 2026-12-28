use super::*;
use gpui_component::scroll::Scrollbar;
use inspect::Digests;
type ResultRow = Result<Digests, String>;
enum Update {
    Progress(usize, u64, u64),
    Rows(Vec<ResultRow>),
}
pub(super) struct Checks {
    api: Arc<dyn Platform>,
    paths: Arc<Vec<PathBuf>>,
    results: Vec<ResultRow>,
    stop: Arc<AtomicBool>,
    busy: bool,
    progress: f32,
    selected: usize,
    scroll: UniformListScrollHandle,
    input: Entity<InputState>,
    _watch: Subscription,
    owner: WeakEntity<Workspace>,
    message: String,
    saving: bool,
}
impl Drop for Checks {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}
pub(super) fn create(
    api: Arc<dyn Platform>,
    paths: Arc<Vec<PathBuf>>,
    owner: WeakEntity<Workspace>,
    w: &mut Window,
    cx: &mut App,
) -> Entity<Checks> {
    let input = cx
        .new(|cx| InputState::new(w, cx).placeholder(tr("粘贴 SHA-256 或 SHA-512 校验值进行对比")));
    cx.new(|cx| {
        let watch = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let mut v = Checks {
            api,
            paths,
            owner,
            results: vec![],
            stop: Arc::default(),
            busy: false,
            progress: 0.,
            selected: 0,
            scroll: Default::default(),
            input,
            _watch: watch,
            message: String::new(),
            saving: false,
        };
        v.start(cx);
        v
    })
}
fn verify(text: &str, d: &Digests) -> Option<bool> {
    let clean: String = text.split_whitespace().collect();
    if !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let actual = match clean.len() {
        64 => &d.sha256,
        128 => &d.sha512,
        _ => return None,
    };
    Some(actual.eq_ignore_ascii_case(&clean))
}
fn report(paths: &[PathBuf], rows: &[ResultRow]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for (path, row) in paths.iter().zip(rows) {
        let _ = writeln!(text, "{}", path.display());
        match row {
            Ok(d) => {
                let _ = writeln!(text, "SHA-256  {}\nSHA-512  {}\n", d.sha256, d.sha512);
            }
            Err(e) => {
                let _ = writeln!(text, "{}  {e}\n", tr("失败"));
            }
        }
    }
    text
}
pub(super) fn list_height(count: usize, w: &Window) -> Pixels {
    let max = (w.viewport_size().height - px(355.)).clamp(px(60.), px(160.));
    (theme::ROW * count as f32 + px(2.)).clamp(px(54.), max)
}
impl Checks {
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.results.clear();
        self.progress = 0.;
        self.message.clear();
        self.busy = true;
        self.stop = Arc::default();
        let stop = self.stop.clone();
        let paths = self.paths.clone();
        let api = self.api.clone();
        let (tx, rx) = async_channel::bounded(4);
        cx.background_spawn(async move {
            let mut buffer = Vec::new();
            let mut tick = std::time::Instant::now();
            for (i, path) in paths.iter().enumerate() {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let result = inspect::checksum(api.as_ref(), path, &stop, |n, total| {
                    let _ = tx.try_send(Update::Progress(i, n, total));
                });
                if stop.load(Ordering::Acquire) {
                    break;
                }
                buffer.push(result.map_err(|e| e.to_string()));
                if tick.elapsed().as_millis() > 100 || buffer.len() >= 128 {
                    if tx
                        .send_blocking(Update::Rows(std::mem::take(&mut buffer)))
                        .is_err()
                    {
                        return;
                    }
                    tick = std::time::Instant::now();
                }
            }
            if !buffer.is_empty() {
                let _ = tx.send_blocking(Update::Rows(buffer));
            }
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            while let Ok(update) = rx.recv().await {
                if weak
                    .update(cx, |v, cx| {
                        match update {
                            Update::Progress(i, n, total) => {
                                v.progress = (i as f32 + n as f32 / total.max(1) as f32)
                                    / v.paths.len() as f32
                            }
                            Update::Rows(rows) => {
                                v.results.extend(rows);
                                v.progress = v
                                    .progress
                                    .max(v.results.len() as f32 / v.paths.len() as f32)
                            }
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = weak.update(cx, |v, cx| {
                v.busy = false;
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    fn export(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.saving || self.results.is_empty() {
            return;
        }
        self.saving = true;
        self.message.clear();
        let picker = cx.prompt_for_new_path(
            self.paths[0].parent().unwrap_or(Path::new("")),
            Some("XFM-checksums.txt"),
        );
        let owner = self.owner.clone();
        cx.spawn(async move |weak, cx| {
            let message = match picker.await {
                Ok(Ok(None)) => String::new(),
                Ok(Ok(Some(path))) => {
                    if !owner
                        .read_with(cx, |v, _| !v.privacy.active())
                        .unwrap_or(false)
                    {
                        String::new()
                    } else if let Ok((paths, rows)) =
                        weak.read_with(cx, |v, _| (v.paths.clone(), v.results.clone()))
                    {
                        match cx
                            .background_spawn(async move {
                                inspect::export_report(&path, &report(&paths, &rows))
                            })
                            .await
                        {
                            Ok(()) => tr("已导出").into(),
                            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                                tr("文件已存在, 请使用新名称").into()
                            }
                            Err(e) => e.to_string(),
                        }
                    } else {
                        return;
                    }
                }
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = weak.update(cx, |v, cx| {
                v.saving = false;
                v.message = message;
                cx.notify()
            });
        })
        .detach();
    }
    fn batch(&self, w: &Window, p: Palette, cx: &mut Context<Self>) -> Div {
        let list = uniform_list(
            "checksum-list",
            self.paths.len(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let path = v.paths[i].clone();
                        let status = match v.results.get(i) {
                            Some(Ok(_)) => tr("已完成"),
                            Some(Err(_)) => tr("失败"),
                            None if !v.busy => tr("已取消"),
                            None if i == v.results.len() => tr("计算中..."),
                            _ => tr("等待中"),
                        };
                        div()
                            .id(i)
                            .w_full()
                            .flex()
                            .h(theme::ROW)
                            .items_center()
                            .px_2()
                            .gap_2()
                            .when(i == v.selected, |d| d.bg(p.selected))
                            .hover(move |d| d.bg(p.hover))
                            .child(div().flex_1().min_w_0().truncate().child(basename(&path)))
                            .child(div().w(px(120.)).text_color(p.muted).child("SHA-256 / 512"))
                            .child(
                                div()
                                    .w(px(78.))
                                    .text_color(if matches!(v.results.get(i), Some(Err(_))) {
                                        p.error
                                    } else {
                                        p.muted
                                    })
                                    .child(status),
                            )
                            .tooltip(move |w, cx| {
                                Tooltip::new(path.display().to_string()).build(w, cx)
                            })
                            .on_click(cx.listener(move |v, _, w, cx| {
                                if v.selected != i {
                                    v.selected = i;
                                    v.input.update(cx, |field, cx| field.set_value("", w, cx));
                                    cx.notify()
                                }
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        div()
            .relative()
            .w_full()
            .border_1()
            .border_color(p.border)
            .h(list_height(self.paths.len(), w))
            .child(list)
            .child(Scrollbar::vertical(&self.scroll))
    }
    fn fields(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_h(px(if self.paths.len() > 1 { 128. } else { 178. }));
        match self.results.get(self.selected) {
            Some(Ok(d)) => {
                for (i, (name, value)) in [("SHA-256", &d.sha256), ("SHA-512", &d.sha512)]
                    .into_iter()
                    .enumerate()
                {
                    let text = value.clone();
                    let chunks = value
                        .as_bytes()
                        .chunks(if self.paths.len() > 1 { 64 } else { 32 })
                        .map(|b| String::from_utf8_lossy(b))
                        .collect::<Vec<_>>()
                        .join("\n");
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(65.)).flex_none().text_color(p.muted).child(name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(
                                        gpui_component::Theme::global(cx).mono_font_family.clone(),
                                    )
                                    .text_size(px(13.))
                                    .line_height(px(17.))
                                    .child(chunks),
                            )
                            .child(button(("copy-digest", i), "复制").ghost().on_click(
                                cx.listener(move |v, _, _, cx| {
                                    copy(text.clone(), cx);
                                    v.message = format!("{} {}", tr("已复制"), name);
                                    cx.notify()
                                }),
                            )),
                    );
                }
                let text = self.input.read(cx).value();
                body = body.child(Input::new(&self.input).small());
                if !text.trim().is_empty() {
                    let (status, color) = match verify(&text, d) {
                        Some(true) => (tr("校验值一致"), p.accent),
                        Some(false) => (tr("校验值不一致"), p.error),
                        None => (tr("请输入 64 或 128 位十六进制校验值"), p.muted),
                    };
                    body = body.child(div().text_color(color).child(status));
                }
            }
            Some(Err(e)) => body = body.child(div().text_color(p.error).child(e.clone())),
            None => {
                body = body
                    .justify_center()
                    .items_center()
                    .text_color(p.muted)
                    .child(tr(if !self.busy {
                        "已取消"
                    } else if self.selected == self.results.len() {
                        "正在计算校验值..."
                    } else {
                        "等待中"
                    }))
            }
        }
        body
    }
}
impl Render for Checks {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let batch = self.paths.len() > 1;
        let mut bar = div().flex().gap_2().items_center();
        if self.busy {
            bar = bar.child(button("stop", "取消").on_click(cx.listener(|v, _, _, cx| {
                v.stop.store(true, Ordering::Release);
                cx.notify()
            })));
        } else {
            bar = bar.child(
                button("retry", "重新计算")
                    .disabled(self.saving)
                    .on_click(cx.listener(|v, _, _, cx| v.start(cx))),
            );
        }
        if batch {
            bar = bar
                .child(
                    button("copy-all", "复制全部")
                        .disabled(self.busy || self.results.is_empty())
                        .on_click(cx.listener(|v, _, _, cx| {
                            copy(report(&v.paths, &v.results), cx);
                            v.message = tr("已复制").into();
                            cx.notify()
                        })),
                )
                .child(
                    button("export", "导出...")
                        .disabled(self.saving || self.busy || self.results.is_empty())
                        .on_click(cx.listener(|v, _, _, cx| v.export(cx))),
                );
        }
        let status = if !self.message.is_empty() {
            self.message.clone()
        } else if self.busy {
            format!("{:.0}%", self.progress * 100.)
        } else if self.results.len() != self.paths.len() {
            tr("已取消").into()
        } else {
            String::new()
        };
        bar = bar
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(p.muted)
                    .child(status),
            )
            .when(batch, |d| {
                d.child(
                    button("close-report", "关闭")
                        .primary()
                        .on_click(|_, w, _| w.remove_window()),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(13.))
            .text_color(p.text)
            .when(batch, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(basename(&self.paths[self.selected])),
                        )
                        .child(format!("{} / {}", self.results.len(), self.paths.len())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px_2()
                        .gap_2()
                        .text_color(p.muted)
                        .child(div().flex_1().child(tr("名称")))
                        .child(div().w(px(120.)).child(tr("算法")))
                        .child(div().w(px(78.)).child(tr("状态"))),
                )
                .child(self.batch(w, p, cx))
            })
            .child(meter(self.progress, p))
            .child(self.fields(p, cx))
            .child(bar)
    }
}
#[cfg(test)]
mod tests {
    use super::{Digests, verify};
    #[test]
    fn detects_hash_length_and_rejects_prefixes() {
        let d = Digests {
            sha256: "a1".repeat(32),
            sha512: "f0".repeat(64),
        };
        assert_eq!(
            verify(&format!(" {}\n", d.sha256.to_uppercase()), &d),
            Some(true)
        );
        assert_eq!(verify(&"f0".repeat(64), &d), Some(true));
        assert_eq!(verify(&"aa".repeat(64), &d), Some(false));
        assert_eq!(verify("a1", &d), None);
        assert_eq!(verify(&"zz".repeat(32), &d), None);
    }
}
