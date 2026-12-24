use super::*;

fn saved_action(
    owner: gpui::WeakEntity<Workspace>,
    id: PaneId,
    p: BucketProfile,
    label: &'static str,
    f: impl Fn(&mut Workspace, PaneId, BucketProfile, &mut Window, &mut Context<Workspace>) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(tr(label)).on_click(move |_, w, cx| {
        let _ = owner.update(cx, |ws, cx| {
            if !ws.privacy.active() && ws.desktop.bucket_profiles.contains(&p) {
                f(ws, id, p.clone(), w, cx);
            }
        });
    })
}

use crate::icons::line_icon;
use gpui_component::{
    WindowExt,
    menu::{ContextMenuExt, PopupMenu},
};

// 在渲染时检查, 右键或更多菜单打开前已排队的提示也必须隐藏
struct HomeTip(gpui::AnyView);

impl gpui::Render for HomeTip {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let blocked = w.has_active_dialog(cx)
            || w.context_stack()
                .iter()
                .any(|context| context.contains("PopupMenu"));
        div().when(!blocked, |d| d.child(self.0.clone()))
    }
}

fn home_tip(text: String) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |w, cx| {
        let tip = Tooltip::new(text.clone()).build(w, cx);
        cx.new(|_| HomeTip(tip)).into()
    }
}

fn connection_actions(
    mut menu: PopupMenu,
    owner: &gpui::WeakEntity<Workspace>,
    id: PaneId,
    profile: &BucketProfile,
) -> PopupMenu {
    menu = menu.item(saved_action(
        owner.clone(),
        id,
        profile.clone(),
        "连接",
        Workspace::reconnect_bucket,
    ));
    menu = menu
        .item(saved_action(
            owner.clone(),
            id,
            profile.clone(),
            "编辑连接",
            |ws, id, p, w, cx| ws.bucket_form(id, p, true, w, cx),
        ))
        .item(saved_action(
            owner.clone(),
            id,
            profile.clone(),
            "断开连接",
            |ws, _, p, w, cx| ws.disconnect_dialog(p, None, w, cx),
        ));
    if profile.remembered {
        menu = menu.item(saved_action(
            owner.clone(),
            id,
            profile.clone(),
            "忘记凭据",
            |ws, _, p, w, cx| ws.disconnect_dialog(p, Some(false), w, cx),
        ));
    }
    menu.separator().item(saved_action(
        owner.clone(),
        id,
        profile.clone(),
        "移除连接",
        |ws, _, p, w, cx| ws.disconnect_dialog(p, Some(true), w, cx),
    ))
}

#[derive(Clone, Copy)]
enum Service {
    Local,
    R2,
    S3,
    WebDav,
    Sftp,
    Ftp,
    Share,
}
impl Service {
    const ALL: [Self; 6] = [
        Self::Local,
        Self::WebDav,
        Self::Sftp,
        Self::Ftp,
        Self::Share,
        Self::S3,
    ];
    fn files(profile: &BucketProfile) -> Self {
        if profile.ftp.is_some() {
            Self::Ftp
        } else if profile.bucket == "SFTP" {
            Self::Sftp
        } else {
            Self::WebDav
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Local => tr("关联云盘目录"),
            Self::R2 => "Cloudflare R2",
            Self::S3 => tr("S3 兼容"),
            Self::WebDav => "WebDAV",
            Self::Sftp => "SFTP",
            Self::Ftp => "FTP / FTPS",
            Self::Share => "SMB / NAS",
        }
    }
    fn symbol(self, p: Palette) -> (&'static str, gpui::Hsla) {
        match self {
            Self::Local => ("cloud", p.accent),
            Self::R2 => ("cloud", p.archive),
            Self::S3 | Self::Sftp => ("cloud", p.code),
            Self::WebDav | Self::Ftp => ("cloud", p.image),
            Self::Share => ("disk", p.muted),
        }
    }
    fn open(self, ws: &mut Workspace, id: PaneId, w: &mut Window, cx: &mut Context<Workspace>) {
        if ws.privacy.active() {
            return;
        }
        ws.activate_pane(id, w, cx);
        match self {
            Self::R2 | Self::S3 => ws.bucket_dialog(
                id,
                BucketProfile {
                    r2: true,
                    ..Default::default()
                },
                w,
                cx,
            ),
            Self::WebDav => ws.remote_form(id, "https://", w, cx),
            Self::Sftp => ws.remote_form(id, "sftp://", w, cx),
            Self::Ftp => ws.remote_form(id, "ftps://", w, cx),
            Self::Local => ws.edit_cloud(None, w, cx),
            Self::Share => ws.share_dialog(id, w, cx),
        }
    }
}

mod layout;
#[cfg(target_os = "macos")]
mod mac_share;
#[cfg(windows)]
mod share;
pub(in crate::window::network) use layout::Layout;
impl super::super::Page {
    pub(crate) fn sidebar_connection(&self) -> Option<&str> {
        self.bucket
            .as_ref()
            .filter(|b| !b.failed)
            .map(|b| b.connection.login_profile().id.as_str())
    }
}

impl Workspace {
    pub(crate) fn open_sidebar_connection(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let saved_key = key.to_owned();
        if self.leave_rename_before(w, cx, move |ws, w, cx| {
            ws.open_sidebar_connection(&saved_key, w, cx);
        }) {
            return;
        }
        let id = self.active;
        self.panes[id.index()].tab_mut().network.restore = None;
        for pane in [id, id.other()] {
            if pane == PaneId::Right && !self.dual {
                continue;
            }
            if let Some(tab) = self.pane(pane).tabs.iter().find(|tab| {
                xfm_core::is_network(tab.path())
                    && tab.navigation.pending().is_none()
                    && tab.network.sidebar_connection() == Some(key)
            }) {
                let serial = tab.id;
                let group = tab.group.clone();
                self.panes[pane.index()].collapsed_groups.remove(&group);
                self.show_network_tab(pane, serial, w, cx);
                return;
            }
        }
        let Some(profile) = self
            .desktop
            .bucket_profiles
            .iter()
            .find(|p| p.id == key)
            .cloned()
        else {
            return;
        };
        self.sidebar_network_home(w, cx);
        let tab = self.pane(id).tab();
        if xfm_core::is_network(tab.path())
            && !tab.network.is_child()
            && tab.navigation.pending().is_none()
        {
            self.reconnect_bucket(id, profile, w, cx);
        }
    }

    pub(crate) fn sidebar_network_home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let id = self.active;
        // 不重置其他连接, 复用空闲网络首页或为新连接打开独立标签
        if let Some(index) = self.pane(id).tabs.iter().position(|tab| {
            xfm_core::is_network(tab.path())
                && !tab.network.is_child()
                && tab.navigation.pending().is_none()
        }) {
            self.panes[id.index()].tabs[index].network.restore = None;
            let group = self.pane(id).tabs[index].group.clone();
            self.panes[id.index()].collapsed_groups.remove(&group);
            self.switch_tab(id, index, w, cx);
        } else {
            self.new_tab_at(id, xfm_core::NETWORK.into(), w, cx);
        }
    }

    fn show_network_tab(
        &mut self,
        id: PaneId,
        serial: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.privacy.active()
            && (id != PaneId::Right || self.dual)
            && let Some(index) = self
                .pane(id)
                .tabs
                .iter()
                .position(|t| t.id == serial && t.network.bucket.is_some())
        {
            self.switch_tab(id, index, w, cx);
        }
    }
    pub(in crate::window::network) fn storage_home(
        &self,
        id: PaneId,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        let n = id.index();
        let roots = &self.browser.clouds.rows;
        let profiles = &self.desktop.bucket_profiles;
        let saved = &self.desktop.network_locations;
        let mounted: Vec<_> = self
            .browser
            .places
            .iter()
            .filter(|place| {
                place.drive_kind == Some(xfm_platform::DriveKind::Network)
                    && !saved
                        .iter()
                        .any(|path| crate::window::cloud::same(path, &place.path))
                    && !roots
                        .iter()
                        .any(|root| crate::window::cloud::same(&root.path, &place.path))
            })
            .collect();
        let mut body = div()
            .id(("storage-home", n))
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(layout::inset(width)))
            .pt_2()
            .pb_4();
        let collapsed = self.desktop.network_add_collapsed;
        body = body.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .mb_1()
                .gap_2()
                .child(
                    div()
                        .id(("add-storage", n))
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(theme::ADDRESS)
                        .cursor_pointer()
                        .hover(move |d| d.text_color(p.accent))
                        .child(icon(if collapsed { "chevron" } else { "down" }).size(px(13.)))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(tr("添加连接")),
                        )
                        .on_click(cx.listener(move |ws, _, w, cx| {
                            ws.pane(id).list_focus.focus(w);
                            ws.desktop.network_add_collapsed = !ws.desktop.network_add_collapsed;
                            ws.remember(w);
                            cx.notify();
                        })),
                )
                .child(div().flex_1().h(px(1.)).bg(p.line))
                .child(self.cache_menu(id, cx))
                .child(self.storage_layout_menu(id, cx)),
        );
        if !collapsed {
            let cols = if width >= 900. {
                6
            } else if width >= 470. {
                3
            } else if width >= 290. {
                2
            } else {
                1
            };
            for group in Service::ALL.chunks(cols) {
                body = body.child(
                    div()
                        .flex()
                        .flex_none()
                        .max_w(px(1000.))
                        .gap_2()
                        .mb_1()
                        .children(group.iter().copied().map(|s| {
                            let (symbol, tint) = s.symbol(p);
                            div()
                                .id(("connection-service", s as usize))
                                .flex_1()
                                .min_w_0()
                                .h(px(35.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .rounded(px(5.))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.alternate)
                                .hover(move |d| d.bg(p.hover).border_color(tint))
                                .cursor_pointer()
                                .child(
                                    icon(symbol)
                                        .monochrome(!matches!(s, Service::Share))
                                        .size(px(17.))
                                        .text_color(tint),
                                )
                                .child(div().truncate().child(s.label()))
                                .when(matches!(s, Service::S3), |d| {
                                    d.tooltip(home_tip(format!(
                                        "{}\n{}",
                                        tr("S3 支持 Cloudflare R2, Amazon S3, MinIO 和自定义端点"),
                                        tr(if cfg!(target_os = "macos") {
                                            "记住的密钥由 macOS 钥匙串保管"
                                        } else {
                                            "记住的密钥由 Windows 凭据管理器保管"
                                        })
                                    )))
                                })
                                .on_click(cx.listener(move |ws, _, w, cx| s.open(ws, id, w, cx)))
                        })),
                );
            }
        }
        let settings = self.desktop.network_layout;
        let layout = Layout::new(self.pane(id).tab().display, width);
        let group = || div().flex_none().flex().flex_wrap().w_full();
        let mut clouds = group();
        let show_clouds = layout::show_clouds(settings, roots.len());
        if show_clouds && !settings.clouds_collapsed {
            if roots.is_empty() {
                clouds = clouds.child(
                    layout
                        .line(p)
                        .child(
                            layout
                                .tile(
                                    ("associate", n),
                                    p,
                                    Service::Local.symbol(p),
                                    tr("未发现本机云盘").into(),
                                    tr("选择已同步的 iCloud Drive, Google Drive 等目录").into(),
                                )
                                .on_click(cx.listener(move |ws, _, w, cx| {
                                    Service::Local.open(ws, id, w, cx)
                                })),
                        )
                        .child(layout.actions().child(
                            tool(("local-add", n), "plus", Some(tr("关联云盘目录"))).on_click(
                                cx.listener(move |ws, _, w, cx| Service::Local.open(ws, id, w, cx)),
                            ),
                        )),
                );
            }
            for (i, row) in roots.iter().enumerate() {
                let item = row.clone();
                let edit = row.clone();
                let owner = cx.weak_entity();
                let tip = row.path.display().to_string();
                clouds = clouds.child(
                    layout
                        .line(p)
                        .child(
                            layout
                                .tile_with_icon(
                                    ("cloud-root", i),
                                    p,
                                    Service::Local.symbol(p).1,
                                    self.browser.clouds.glyph(row, layout.size()),
                                    row.label.clone(),
                                    tip.clone(),
                                )
                                .tooltip(home_tip(tip))
                                .on_click(cx.listener(move |ws, _, w, cx| {
                                    ws.activate_pane(id, w, cx);
                                    ws.open_cloud(item.clone(), false, w, cx)
                                }))
                                .context_menu(move |menu, _, _| {
                                    Workspace::cloud_actions(menu, &owner, edit.clone())
                                }),
                        )
                        .when(row.offline, |d| {
                            d.child(
                                layout.actions().child(
                                    div()
                                        .bg(p.canvas)
                                        .text_size(theme::SMALL_TEXT)
                                        .text_color(p.error)
                                        .child(tr("离线")),
                                ),
                            )
                        })
                        .when(layout.detailed, |d| {
                            d.child(icon("chevron").text_color(p.muted))
                        }),
                );
            }
        }
        // 会话仅在当前窗口有效. 首页切回已有标签, 不在渲染时重连或保存口令.
        let mut active = Vec::new();
        let mut linked = std::collections::HashMap::new();
        for pane in [PaneId::Left, PaneId::Right] {
            if pane == PaneId::Right && !self.dual {
                continue;
            }
            for tab in &self.pane(pane).tabs {
                let page = &tab.network;
                if let Some(bucket) = page
                    .bucket
                    .as_ref()
                    .filter(|b| !b.failed && b.loading.is_none())
                {
                    let profile = bucket.connection.login_profile();
                    if bucket.connection.is_files() && !profiles.iter().any(|p| p.id == profile.id)
                    {
                        let service = Service::files(profile);
                        active.push((
                            pane,
                            tab.id,
                            service,
                            profile.label.clone(),
                            format!("{}{}", profile.endpoint, bucket.prefix),
                        ));
                    } else if profiles.iter().any(|p| p.id == profile.id) {
                        linked.entry(profile.id.as_str()).or_insert((pane, tab.id));
                    } else {
                        let service = if profile.r2 { Service::R2 } else { Service::S3 };
                        active.push((
                            pane,
                            tab.id,
                            service,
                            profile.label.clone(),
                            format!(
                                "{}   /   {}/{}",
                                service.label(),
                                bucket.connection.profile().bucket,
                                bucket.prefix
                            ),
                        ));
                    }
                }
            }
        }
        let total = profiles.len() + active.len() + saved.len() + mounted.len();

        let mut storage = group();
        if !settings.storage_collapsed {
            if total == 0 {
                storage = storage.child(
                    div()
                        .flex_none()
                        .py_2()
                        .px_2()
                        .text_color(p.muted)
                        .child(tr("暂无连接, 可在上方添加网络存储")),
                );
            }
            for (i, (pane, serial, service, label, detail)) in active.into_iter().enumerate() {
                storage = storage.child(
                    layout
                        .line(p)
                        .child(
                            layout
                                .tile(
                                    ("network-open-tab", i),
                                    p,
                                    service.symbol(p),
                                    label,
                                    detail.clone(),
                                )
                                .tooltip(home_tip(detail))
                                .on_click(cx.listener(move |ws, _, w, cx| {
                                    ws.show_network_tab(pane, serial, w, cx)
                                })),
                        )
                        .when(layout.detailed, |d| {
                            d.child(
                                div()
                                    .text_color(p.accent)
                                    .text_size(theme::SMALL_TEXT)
                                    .child(tr("已打开")),
                            )
                        }),
                );
            }
            for (i, profile) in profiles.iter().take(32).enumerate() {
                let service = if profile.file_service {
                    Service::files(profile)
                } else if profile.r2 {
                    Service::R2
                } else {
                    Service::S3
                };
                let open = linked.get(profile.id.as_str()).copied();
                let item = profile.clone();
                let settings = item.clone();
                let owner = cx.weak_entity();
                let context = owner.clone();
                let right = item.clone();
                let caption = if profile.file_service {
                    profile.bucket.clone()
                } else if item.bucket.is_empty() {
                    format!("{}   /   {}", service.label(), item.endpoint)
                } else {
                    format!("{}   /   {}/{}", service.label(), item.bucket, item.prefix)
                };
                let tip = format!("{}\n{}", caption, item.endpoint);
                storage = storage.child(
                    layout
                        .line(p)
                        .child(
                            layout
                                .tile(
                                    ("bucket-link", i),
                                    p,
                                    service.symbol(p),
                                    profile.label.clone(),
                                    caption,
                                )
                                .tooltip(home_tip(tip))
                                .on_click(cx.listener(move |ws, _, w, cx| {
                                    if let Some((pane, serial)) = open {
                                        ws.show_network_tab(pane, serial, w, cx);
                                    } else if !ws.privacy.active()
                                        && ws.desktop.bucket_profiles.contains(&item)
                                    {
                                        ws.activate_pane(id, w, cx);
                                        ws.reconnect_bucket(id, item.clone(), w, cx);
                                    }
                                }))
                                .context_menu(move |menu, _, _| {
                                    connection_actions(menu, &context, id, &right)
                                }),
                        )
                        .child(
                            layout
                                .controls()
                                .when(layout.detailed, |d| {
                                    d.child(
                                        div()
                                            .text_size(theme::SMALL_TEXT)
                                            .text_color(if open.is_some() {
                                                p.accent
                                            } else {
                                                p.muted
                                            })
                                            .child(if open.is_some() {
                                                tr("已打开")
                                            } else {
                                                tr("已保存")
                                            }),
                                    )
                                })
                                .when(profile.remembered, |d| {
                                    d.child(icon("lock").text_color(p.muted))
                                })
                                .child(
                                    Button::new(("bucket-more", i))
                                        .small()
                                        .ghost()
                                        .icon(line_icon("menu-more"))
                                        .dropdown_menu(move |menu, _, _| {
                                            connection_actions(menu, &owner, id, &settings)
                                        }),
                                ),
                        ),
                );
            }
            if !saved.is_empty() || !mounted.is_empty() {
                for (i, path) in saved.iter().enumerate() {
                    storage =
                        storage.child(self.network_row(id, i, path, true, width, cx).flex_none());
                }
                for (i, place) in mounted.iter().enumerate() {
                    storage = storage.child(
                        self.network_row(id, saved.len() + i, &place.path, false, width, cx)
                            .flex_none(),
                    );
                }
            }
            if !self.browser.network.failures.is_empty() {
                storage = storage.child(
                    div()
                        .text_color(p.error)
                        .child(tr("部分离线清单未能更新或移除")),
                );
            }
        }
        let storage = div()
            .flex_none()
            .flex()
            .flex_col()
            .child(self.storage_heading(id, false, total, cx))
            .child(storage);
        if show_clouds {
            let local = div()
                .flex_none()
                .flex()
                .flex_col()
                .child(self.storage_heading(id, true, roots.len(), cx))
                .child(clouds);
            body = if settings.storage_first {
                body.child(storage).child(local)
            } else {
                body.child(local).child(storage)
            };
        } else {
            body = body.child(storage);
        }
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .children(self.bucket_progress(id, cx))
            .child(body)
    }
}

#[test]
fn remote_services_use_cloud_and_mounted_shares_keep_disk() {
    let p = Palette::new(true);
    for service in [
        Service::Local,
        Service::R2,
        Service::S3,
        Service::WebDav,
        Service::Sftp,
        Service::Ftp,
    ] {
        assert_eq!(service.symbol(p).0, "cloud");
    }
    assert_eq!(Service::Share.symbol(p).0, "disk");
}
