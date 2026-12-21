//! 当前标签的连接及下载状态. 标签关闭或离开网络页时取消工作, 不写入会话
use super::*;
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputState},
    tooltip::Tooltip,
};
use xfm_filesystem::remote::{Entry, Location, Progress};

pub(super) struct Panel {
    pub(super) location: Location,
    rows: Vec<Entry>,
    transfer: Option<Progress>,
    downloading: bool,
    expected: Option<u64>,
    list_failed: bool,
    status: String,
}
impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.transfer.is_some()
    }
}
impl Page {
    pub(crate) fn cancel_transfer(&self) {
        if let Some(job) = self.remote.as_ref().and_then(|p| p.transfer.as_ref()) {
            job.cancel();
        }
    }
}

#[test]
fn leaving_network_cancels_pending_work_and_dropping_the_page_releases_it() {
    let make = |job: Progress| Page {
        remote: Some(Panel {
            location: Location::parse("https://localhost/dav/", "", String::new()).unwrap(),
            rows: Vec::new(),
            transfer: Some(job),
            downloading: true,
            expected: Some(100),
            list_failed: false,
            status: String::new(),
        }),
        loading: Some(Arc::new(())),
        ..Default::default()
    };
    let a = Progress::default();
    let b = Progress::default();
    let page = make(a.clone());
    let peer = make(b.clone());
    page.cancel_transfer();
    assert!(a.is_cancelled());
    assert!(!b.is_cancelled());
    drop(peer);
    assert!(b.is_cancelled());
}
impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(work) = &self.transfer {
            work.cancel();
        }
    }
}
fn failure(e: &io::Error, ssh: bool) -> &'static str {
    match e.kind() {
        io::ErrorKind::AlreadyExists => tr("目标已存在, 未覆盖"),
        io::ErrorKind::Interrupted => tr("已取消"),
        io::ErrorKind::TimedOut => tr("网络请求超时"),
        io::ErrorKind::WouldBlock => tr("已有网络请求等待系统响应, 请稍后重试"),
        io::ErrorKind::InvalidInput => tr("文件名或路径无效"),
        _ if ssh => tr("SFTP 请求失败, 请检查 OpenSSH, 已信任主机和密钥"),
        _ => tr("WebDAV 请求失败, 请检查地址, 证书和访问权限"),
    }
}

impl Workspace {
    pub(super) fn connect_remote(&self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let view = cx.weak_entity();
        let serial = self.pane(id).tab().id;
        let endpoint = cx.new(|cx| {
            InputState::new(w, cx).placeholder("https://host/dav/   /   sftp://host:22/")
        });
        let user = cx.new(|cx| InputState::new(w, cx).placeholder(tr("用户名")));
        let password = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("WebDAV 密码 (可选)"))
                .masked(true)
        });
        let p = self.palette;
        let title = crate::operations::dialog_drag::DialogDrag::named("remote-connect", true, cx);
        let initial = endpoint.clone();
        let invalid = std::rc::Rc::new(std::cell::Cell::new(false));
        let help =
            tr("仅浏览和下载, 不保存凭据\nWebDAV 仅支持 HTTPS, SFTP 使用 OpenSSH 已信任主机和密钥");
        w.open_dialog(cx, move |d, w, _| {
            let owner = view.clone();
            let (address, name, secret) = (endpoint.clone(), user.clone(), password.clone());
            let invalid = invalid.clone();
            let hint = if invalid.get() {
                tr("请输入 HTTPS 或 SFTP 地址, 用户名和密码请单独填写")
            } else {
                help
            };
            let fields = div()
                .id("connection-fields")
                .max_h(px(195.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .child(Input::new(&endpoint))
                .child(Input::new(&user))
                .child(Input::new(&password))
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(if invalid.get() { p.error } else { p.muted })
                        .whitespace_normal()
                        .child(hint),
                );
            title
                .standard(d, w, tr("连接网络位置"), 500., 345.)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("连接"))
                        .cancel_text(tr("取消")),
                )
                .child(fields)
                .on_ok(move |_, w, cx| {
                    let Ok(loc) = Location::parse(
                        &address.read(cx).value(),
                        name.read(cx).value().trim(),
                        secret.read(cx).value().to_string(),
                    ) else {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    };
                    let _ = owner.update(cx, |ws, cx| {
                        if !ws.privacy.active() && ws.pane(id).tab().id == serial {
                            ws.visit_remote(id, loc, cx);
                        }
                    });
                    true
                })
        });
        w.on_next_frame(move |w, cx| initial.update(cx, |s, cx| s.focus(w, cx)));
    }

    pub(super) fn visit_remote(&mut self, id: PaneId, location: Location, cx: &mut Context<Self>) {
        if self.privacy.active() || !xfm_core::is_network(self.pane(id).tab().path()) {
            return;
        }
        let token = Arc::new(());
        let p = Progress::default();
        self.panes[id.index()].tab_mut().network = Page {
            loading: Some(token.clone()),
            remote: Some(Panel {
                location: location.clone(),
                rows: Vec::new(),
                transfer: Some(p.clone()),
                downloading: false,
                expected: None,
                list_failed: false,
                status: tr("正在读取").into(),
            }),
            ..Default::default()
        };
        cx.notify();
        let task = cx.background_spawn(async move { location.list(&p) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |ws, cx| {
                let Some(page) = ws.pending_network(&token) else {
                    return;
                };
                page.loading = None;
                let Some(panel) = &mut page.remote else {
                    return;
                };
                panel.transfer = None;
                match result {
                    Ok(rows) => {
                        panel.status = if rows.is_empty() {
                            tr("没有可显示的项目").into()
                        } else {
                            format!("{} {}", rows.len(), tr("项"))
                        };
                        panel.rows = rows;
                    }
                    Err(e) => {
                        panel.list_failed = true;
                        panel.status = failure(&e, panel.location.secure_shell()).into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn remote_download(&mut self, id: PaneId, entry: Entry, _w: &Window, cx: &mut Context<Self>) {
        let page = &mut self.panes[id.index()].tab_mut().network;
        let Some(panel) = page.remote.as_mut().filter(|p| !p.busy()) else {
            return;
        };
        let loc = panel.location.clone();
        let ticket = Arc::new(());
        page.loading = Some(ticket.clone());
        let progress = Progress::default();
        panel.transfer = Some(progress.clone());
        panel.downloading = true;
        panel.expected = entry.bytes;
        panel.status = entry.name.clone();
        cx.notify();
        let dest = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择下载目录").into()),
        });
        let bg = cx.background_executor().clone();
        let watch = ticket.clone();
        let meter = progress.clone();
        cx.spawn(async move |weak, cx| {
            let mut last = 0;
            loop {
                gpui::Timer::after(Duration::from_millis(240)).await;
                if weak
                    .update(cx, |ws, cx| {
                        if ws.pending_network(&watch).is_none() {
                            return false;
                        }
                        let current = meter.bytes();
                        if last != current {
                            last = current;
                            cx.notify();
                        }
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            let result = match dest.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    bg.spawn(async move { loc.download(&entry, &paths[0], &progress) })
                        .await
                }
                _ => Err(io::ErrorKind::Interrupted.into()),
            };
            let _ = weak.update(cx, |ws, cx| {
                let Some(page) = ws.pending_network(&ticket) else {
                    return;
                };
                page.loading = None;
                let Some(panel) = &mut page.remote else {
                    return;
                };
                panel.transfer = None;
                panel.downloading = false;
                panel.status = match result {
                    Ok(()) => tr("下载完成"),
                    Err(e) => failure(&e, panel.location.secure_shell()),
                }
                .into();
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn remote_view(
        &self,
        id: PaneId,
        panel: &Panel,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        let loc = panel.location.clone();
        let up = loc.parent();
        let count = panel.rows.len();
        let busy = panel.busy();
        let mut status = panel.status.clone();
        if panel.downloading
            && let Some(job) = &panel.transfer
        {
            let bytes = job.bytes();
            let done = xfm_core::format_size(bytes);
            status = match panel.expected.filter(|&size| size > 0) {
                Some(size) => format!(
                    "{:.0}%   {} / {}   {}",
                    100. * (bytes as f64 / size as f64).min(1.),
                    done,
                    xfm_core::format_size(size),
                    status
                ),
                None => format!("{done}   {status}"),
            };
        }
        let bar = div()
            .flex()
            .items_center()
            .flex_none()
            .px(theme::GAP)
            .h(theme::ADDRESS)
            .gap(theme::GAP)
            .bg(p.header)
            .child(
                tool(("remote-back", id.index()), "back", Some(tr("网络位置"))).on_click(
                    cx.listener(move |ws, _, _, cx| {
                        ws.panes[id.index()].tab_mut().network = Page::default();
                        cx.notify();
                    }),
                ),
            )
            .when_some(up.filter(|_| !busy), |bar, parent| {
                bar.child(
                    tool(("remote-parent", id.index()), "up", Some(tr("上级"))).on_click(
                        cx.listener(move |ws, _, _, cx| ws.visit_remote(id, parent.clone(), cx)),
                    ),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(loc.address()))
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.accent)
                    .child(tr("只读")),
            )
            .when(!busy, |bar| {
                bar.child(
                    tool(("remote-refresh", id.index()), "refresh", Some(tr("刷新")))
                        .on_click(cx.listener(move |ws, _, _, cx| ws.refresh_network(id, cx))),
                )
            })
            .when_some(panel.transfer.clone(), |bar, job| {
                bar.child(
                    Button::new(("remote-stop", id.index()))
                        .small()
                        .outline()
                        .label(tr("取消"))
                        .on_click(move |_, _, _| job.cancel()),
                )
            });
        if count == 0 {
            let message = div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_2()
                .px_3()
                .child(icon("database").size(px(25.)).text_color(p.accent))
                .child(
                    div()
                        .whitespace_normal()
                        .text_center()
                        .text_color(p.muted)
                        .child(status),
                )
                .when(panel.list_failed, |d| {
                    d.child(
                        Button::new(("remote-again", id.index()))
                            .small()
                            .outline()
                            .label(tr("重试"))
                            .on_click(cx.listener(move |ws, _, _, cx| ws.refresh_network(id, cx))),
                    )
                });
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(bar)
                .child(message);
        }
        let list = uniform_list(
            ("remote-rows", id.index()),
            count,
            cx.processor(move |ws, range: std::ops::Range<usize>, _, cx| {
                let page = &ws.pane(id).tab().network;
                range
                    .filter_map(|i| {
                        let entry = page.remote.as_ref()?.rows.get(i)?.clone();
                        let name = entry.name.clone();
                        let file = !entry.folder;
                        let location = loc.clone();
                        let hint = name.clone();
                        let size = entry.bytes.map(xfm_core::format_size).unwrap_or_default();
                        Some(
                            div()
                                .id(("remote-item", i))
                                .w(px(width))
                                .h(theme::ROW)
                                .flex()
                                .items_center()
                                .px(theme::INSET)
                                .gap(theme::GAP)
                                .hover(|d| d.bg(p.hover))
                                .child(
                                    icon(if file { "file" } else { "folder" })
                                        .text_color(if file { p.accent } else { p.folder }),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .when(file && width > 300., |d| {
                                    d.child(div().text_color(p.muted).child(size))
                                })
                                .child(
                                    icon(if file { "download" } else { "chevron" })
                                        .text_color(p.accent),
                                )
                                .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                                .when(!busy, |d| {
                                    d.cursor_pointer()
                                        .on_click(cx.listener(move |ws, _, w, cx| {
                                            if ws.privacy.active() {
                                                return;
                                            }
                                            if file {
                                                ws.remote_download(id, entry.clone(), w, cx);
                                            } else if let Ok(next) = location.child(&entry) {
                                                ws.visit_remote(id, next, cx);
                                            }
                                        }))
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(bar)
            .child(list.flex_1().min_h_0())
            .child(
                div()
                    .flex_none()
                    .px(theme::INSET)
                    .py(theme::GAP)
                    .bg(p.header)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .truncate()
                    .child(status),
            )
    }
}
