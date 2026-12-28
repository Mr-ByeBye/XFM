use super::*;
use gpui_component::scroll::Scrollbar;
use xfm_filesystem::duplicates::{self, Results};

#[derive(Clone, Copy)]
struct Row {
    group: usize,
    item: Option<usize>,
}
struct Finder {
    parent: AnyWindowHandle,
    owner: WeakEntity<Workspace>,
    platform: Arc<dyn Platform>,
    roots: Vec<PathBuf>,
    stop: Arc<AtomicBool>,
    busy: bool,
    message: String,
    complete: bool,
    repeated: u64,
    scope_scroll: UniformListScrollHandle,
    results: Results,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
}
impl Drop for Finder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Workspace {
    pub(crate) fn show_duplicates(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.pane(self.file_target()).tab();
        if tab.virtual_location() {
            return;
        }
        let mut roots = tab
            .visible()
            .filter(|_| tab.selection_count() > 0)
            .into_iter()
            .flat_map(|list| list.directory.entries.iter())
            .filter(|e| {
                e.kind == xfm_core::Kind::Directory && !e.symlink && tab.selection.contains(&e.path)
            })
            .map(|e| e.path.clone())
            .collect::<Vec<_>>();
        if roots.is_empty() {
            roots.push(tab.path().to_owned());
        }
        let owner = cx.weak_entity();
        let platform = self.browser.platform.clone();
        let parent = w.window_handle();
        crate::tool_window::open(
            "duplicates",
            "查找重复文件",
            [820., 570.],
            [560., 340.],
            w,
            cx,
            move |_, cx| {
                cx.new(|_| Finder {
                    parent,
                    owner,
                    platform,
                    roots,
                    stop: Arc::default(),
                    busy: false,
                    message: String::new(),
                    complete: false,
                    repeated: 0,
                    scope_scroll: Default::default(),
                    results: Default::default(),
                    rows: vec![],
                    scroll: Default::default(),
                })
            },
        );
    }
}

fn short_directory(path: &Path) -> String {
    let text = path.to_string_lossy();
    if text.chars().count() <= 42 {
        return text.into_owned();
    }
    let end = text.char_indices().rev().nth(31).map_or(0, |(i, _)| i);
    format!(
        "{}...{}",
        text.chars().take(4).collect::<String>(),
        &text[end..]
    )
}
impl Finder {
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.complete = false;
        self.rows.clear();
        self.results = Default::default();
        self.scroll = Default::default();
        self.message.clear();
        cx.notify();
    }
    fn add(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("添加目录").into()),
        });
        cx.spawn(async move |weak, cx| {
            let chosen = picker.await;
            let _ = weak.update(cx, |s, cx| {
                if s.busy {
                    return;
                }
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        s.invalidate(cx);
                        for path in paths {
                            if !s.roots.contains(&path) {
                                s.roots.push(path);
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => s.message = tr("无法打开文件选择器").into(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.roots.is_empty() {
            return;
        }
        self.invalidate(cx);
        self.busy = true;
        self.stop = Arc::default();
        let stop = self.stop.clone();
        let platform = self.platform.clone();
        let roots = self.roots.clone();
        let (tx, rx) = async_channel::bounded(1);
        let job = cx.background_spawn(async move {
            let mut last = std::time::Instant::now();
            duplicates::search(platform.as_ref(), &roots, &stop, |files, checked| {
                if last.elapsed().as_millis() >= 100 {
                    let _ = tx.try_send((files, checked));
                    last = std::time::Instant::now();
                }
            })
            .map(|results| {
                let mut rows = Vec::new();
                let mut repeated = 0u64;
                for (group, g) in results.groups.iter().enumerate() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    rows.push(Row { group, item: None });
                    rows.extend((0..g.paths.len()).map(|i| Row {
                        group,
                        item: Some(i),
                    }));
                    repeated = repeated.saturating_add(g.repeated());
                }
                (results, rows, repeated)
            })
        });
        self.message = tr("正在扫描").into();
        cx.spawn(async move |weak, cx| {
            while let Ok((files, checked)) = rx.recv().await {
                if weak
                    .update(cx, |s, cx| {
                        s.message = format!(
                            "{} {}    {} {}",
                            tr("已扫描"),
                            files,
                            tr("内容校验"),
                            checked
                        );
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = job.await;
            let _ = weak.update(cx, |s, cx| {
                s.busy = false;
                if s.stop.load(Ordering::Acquire) {
                    s.message = tr("已取消").into();
                } else if let Ok((results, rows, repeated)) = result {
                    s.results = results;
                    s.rows = rows;
                    s.complete = true;
                    s.repeated = repeated;
                    s.message = format!(
                        "{} {}    {} {}",
                        tr("已扫描"),
                        s.results.files,
                        tr("未计入"),
                        s.results.skipped
                    );
                } else {
                    s.message = tr("扫描失败").into();
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn row(&self, i: usize, p: Palette) -> Div {
        let entry = self.rows[i];
        let group = &self.results.groups[entry.group];
        let row = div()
            .flex()
            .items_center()
            .h(px(34.))
            .w_full()
            .px(theme::INSET)
            .gap(px(9.))
            .text_size(theme::BODY_TEXT);
        if let Some(item) = entry.item {
            let (path, hidden) = group.paths[item].clone();
            let detail = path.to_string_lossy().into_owned();
            let main = self.parent;
            let owner = self.owner.clone();
            let parent = path.parent().unwrap_or(&path);
            let folder = basename(parent);
            let dir = parent.parent().map(short_directory).unwrap_or_default();
            row.child(
                div()
                    .id(("dupe-file", i))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .size_full()
                    .pl(px(10.))
                    .pr(px(8.))
                    .border_l_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .tooltip(move |w, cx| Tooltip::new(detail.clone()).build(w, cx))
                    .child(icon("file").size(px(15.)).text_color(p.muted))
                    .child(div().w(relative(0.35)).truncate().child(basename(&path)))
                    .child(icon("folder").size(px(14.)))
                    .child(div().max_w(relative(0.24)).truncate().child(folder))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .text_size(px(12.))
                            .child(dir),
                    )
                    .child(div().flex_none().text_color(p.accent).child(tr("定位")))
                    .on_click(move |_, w, cx| {
                        let _ = main.update(cx, |_, parent, cx| {
                            if parent.has_active_dialog(cx) {
                                return;
                            }
                            let _ = owner.update(cx, |ws, cx| {
                                if !ws.privacy.active() {
                                    super::properties::reveal_in_tab(
                                        ws,
                                        path.clone(),
                                        hidden,
                                        parent,
                                        cx,
                                    );
                                    parent.activate_window();
                                    w.remove_window();
                                }
                            });
                        });
                    }),
            )
        } else {
            row.bg(p.header)
                .border_b_1()
                .border_color(p.line)
                .child(icon("copy").size(px(15.)).text_color(p.accent))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                    "{} {:02}",
                    tr("重复组"),
                    entry.group + 1
                )))
                .child(
                    div()
                        .text_color(p.accent)
                        .bg(p.accent.opacity(0.1))
                        .rounded(theme::RADIUS)
                        .px(px(6.))
                        .child(format!("{} {}", group.paths.len(), tr("个文件"))),
                )
                .child(div().text_color(p.muted).child(format_size(group.bytes)))
                .child(div().flex_1())
                .child(div().text_color(p.muted).child(tr("重复内容")))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format_size(group.repeated())),
                )
        }
    }
}
impl Render for Finder {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let available = f32::from(w.viewport_size().height);
        let scope = 32.
            * self
                .roots
                .len()
                .clamp(1, if available < 550. { 1 } else { 3 }) as f32;
        let run = if self.busy {
            button("cancel", "取消")
                .on_click(cx.listener(|s, _, _, _| s.stop.store(true, Ordering::Release)))
        } else {
            button(
                "scan",
                if self.complete {
                    "重新查找"
                } else {
                    "开始查找"
                },
            )
            .primary()
            .disabled(self.roots.is_empty())
            .on_click(cx.listener(|s, _, _, cx| s.start(cx)))
        };
        let title = |label| div().font_weight(FontWeight::SEMIBOLD).child(tr(label));
        let section = || div().flex().items_center().h(px(26.)).gap(px(8.));
        let panel = || {
            div()
                .relative()
                .w_full()
                .bg(p.canvas)
                .rounded(theme::RADIUS)
                .border_1()
                .border_color(p.border)
                .overflow_hidden()
        };
        let mut roots = panel().h(px(scope + 2.));
        if self.roots.is_empty() {
            roots = roots
                .flex()
                .items_center()
                .px(theme::INSET)
                .text_color(p.muted)
                .child(tr("请选择要查找的文件夹"));
        } else {
            roots = roots
                .child(
                    uniform_list(
                        "root-list",
                        self.roots.len(),
                        cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|i| {
                                    v.roots.get(i).map(|path| {
                                        let path = path.clone();
                                        let detail = path.display().to_string();
                                        div()
                                            .id(("dupe-root", i))
                                            .flex()
                                            .items_center()
                                            .w_full()
                                            .h(px(32.))
                                            .gap(px(8.))
                                            .px(theme::INSET)
                                            .when(i > 0, |d| d.border_t_1().border_color(p.line))
                                            .hover(move |s| s.bg(p.alternate))
                                            .tooltip(move |w, cx| {
                                                Tooltip::new(detail.clone()).build(w, cx)
                                            })
                                            .child(icon("folder").size(px(16.)))
                                            .child(
                                                div()
                                                    .max_w(relative(0.38))
                                                    .truncate()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(basename(&path)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_color(p.muted)
                                                    .child(
                                                        path.parent()
                                                            .map(short_directory)
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                            .child(
                                                button(("remove", i), "移除")
                                                    .ghost()
                                                    .disabled(v.busy)
                                                    .on_click(cx.listener(move |s, _, _, cx| {
                                                        if !s.busy {
                                                            s.roots.retain(|p| *p != path);
                                                            s.invalidate(cx);
                                                        }
                                                    })),
                                            )
                                    })
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .pr(px(8.))
                    .track_scroll(self.scope_scroll.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&self.scope_scroll)),
                );
        }
        let mut results = panel().h(px((available - 148. - scope).max(68.)));
        if self.rows.is_empty() {
            let label = if self.busy {
                "正在扫描"
            } else if self.complete {
                if self.results.files == 0 {
                    "没有可扫描的本地文件"
                } else {
                    "未找到重复文件"
                }
            } else {
                "按文件内容查找重复项"
            };
            results = results
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap(px(8.))
                .when(available > 470., |d| {
                    d.child(
                        icon(if self.complete { "check" } else { "search" })
                            .size(px(26.))
                            .text_color(p.accent),
                    )
                })
                .child(title(label))
                .child(
                    div()
                        .px(theme::INSET)
                        .text_color(p.muted)
                        .text_size(px(12.))
                        .child(tr(
                            "只读扫描本地目录, 按文件内容分组, 跳过链接和云端占位文件",
                        )),
                );
        } else {
            results = results
                .child(
                    uniform_list(
                        "duplicates",
                        self.rows.len(),
                        cx.processor(move |s, range: std::ops::Range<usize>, _, _| {
                            range.map(|i| s.row(i, p)).collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .pr(px(9.))
                    .track_scroll(self.scroll.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&self.scroll)),
                );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .text_size(theme::BODY_TEXT)
            .text_color(p.text)
            .child(
                section()
                    .child(title("查找范围"))
                    .child(div().text_color(p.muted).child(format!(
                        "{} {}",
                        self.roots.len(),
                        tr("个文件夹")
                    )))
                    .child(div().flex_1())
                    .child(
                        button("add", "添加目录")
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, _, cx| s.add(cx))),
                    )
                    .child(run),
            )
            .child(roots)
            .child(section().child(title("查找结果")).when(self.complete, |d| {
                d.child(div().text_color(p.muted).child(format!(
                    "{} {}",
                    self.results.groups.len(),
                    tr("个重复组")
                )))
                .child(div().flex_1())
                .child(div().text_color(p.muted).child(tr("重复内容")))
                .child(
                    div()
                        .text_color(p.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format_size(self.repeated)),
                )
            }))
            .child(results)
            .child(
                section()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .child(self.message.clone()),
                    )
                    .when(self.results.limited, |d| {
                        d.child(
                            div()
                                .text_color(p.accent)
                                .child(tr("已达到 25 万项上限, 仅显示部分结果")),
                        )
                    })
                    .child(
                        button("dismiss", "关闭")
                            .w(px(68.))
                            .on_click(|_, w, _| w.remove_window()),
                    ),
            )
    }
}
