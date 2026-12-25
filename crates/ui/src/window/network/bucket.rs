//! 对象目录只在网络页内活动. 列表随页面取消, 已确认的传输和更改由窗口持有.
use super::*;
use gpui_component::tooltip::Tooltip;
use std::collections::BTreeSet;
use xfm_core::BucketProfile;
use xfm_filesystem::remote::{
    Progress,
    object::{self, Connection, Object},
};

mod access;
mod clipboard;
mod drag;
mod edit;
pub(crate) use drag::ObjectDrag;
mod dialog;
pub(super) mod home;
mod modes;
mod navigation;
mod permissions;
mod queue;
mod sessions;
mod tiles;
mod uploads;
mod view;
pub(super) use queue::Downloads;

pub(super) struct Panel {
    pub(super) connection: Connection,
    pub(super) prefix: String,
    pub(super) loading: Option<Progress>,
    rows: Vec<Object>,
    menu_row: Option<(usize, Arc<()>)>,
    verify_on_list: bool,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    message: String,
    failed: bool,
    dirty: bool,
    save: bool,
    mode: navigation::Mode,
    scroll: gpui::UniformListScrollHandle,
    cursor: Option<usize>,
    cols: usize,
    opening: Option<Progress>,
    tiles: tiles::Tiles,
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.cancel_reads();
        if let Some(job) = &self.loading {
            job.cancel();
        }
    }
}

impl Panel {
    // 连接快照在传输期间保持不变, 界面按登录 ID 取最新的名称.
    pub(super) fn display_profile<'a>(
        &'a self,
        profiles: &'a [BucketProfile],
    ) -> &'a BucketProfile {
        let login = self.connection.login_profile();
        profiles.iter().find(|p| p.id == login.id).unwrap_or(login)
    }
    pub(super) fn cancel_reads(&self) {
        if let Some(job) = &self.opening {
            job.cancel();
        }
        self.tiles.cancel();
    }
    // 工具栏每帧只做有界检查, 大选择由后台清单生成器逐项验证后才允许执行.
    fn actionable_selection(&self) -> bool {
        self.actionable_with(|_| true)
    }
    fn actionable_with(&self, permits: impl Fn(&Object) -> bool) -> bool {
        !self.connection.is_bucket_list()
            && !self.selected.is_empty()
            && (self.selected.len() > 256
                || self.selected.iter().all(|&i| {
                    self.rows
                        .get(i)
                        .is_some_and(|o| o.actionable() && permits(o))
                }))
    }
    fn select(&mut self, index: usize, control: bool, shift: bool) {
        if index >= self.rows.len() {
            return;
        }
        if !control {
            self.selected.clear();
        }
        self.cursor = Some(index);
        if shift && let Some(anchor) = self.anchor {
            self.selected.extend(anchor.min(index)..=anchor.max(index));
        } else {
            if !self.selected.insert(index) && control {
                self.selected.remove(&index);
            }
            self.anchor = Some(index);
        }
    }
    pub(super) fn parent(&self) -> Option<String> {
        let base = &self.connection.profile().prefix;
        if self.prefix == *base {
            return None;
        }
        let parent = self
            .prefix
            .strip_suffix('/')?
            .rsplit_once('/')
            .map_or(String::new(), |(s, _)| format!("{s}/"));
        parent.starts_with(base).then_some(parent)
    }
}

pub(super) struct Profiles(pub(super) Vec<BucketProfile>);
impl gpui::Global for Profiles {}

fn listing_failure(c: &Connection, error: &io::Error) -> &'static str {
    if let Some(ftp) = c.profile().ftp
        && matches!(
            error.kind(),
            io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::TimedOut
        )
    {
        return if ftp.active {
            tr("FTP 连接失败, 请检查加密方式, 证书和防火墙, 或改用被动模式")
        } else {
            tr("FTP 连接失败, 请检查地址, 加密方式, 证书和被动端口")
        };
    }
    if c.is_bucket_list() && error.kind() == io::ErrorKind::PermissionDenied {
        return tr("无法列出存储桶, 请检查密钥或填写桶名直接连接");
    }
    failure(error)
}

fn operation_target(connection: &Connection, prefix: &str) -> String {
    let profile = connection.profile();
    if profile.ftp.is_some() {
        format!("{}/{}", profile.endpoint.trim_end_matches('/'), prefix)
    } else {
        format!("{}/{}  |  {}", profile.bucket, prefix, profile.endpoint)
    }
}

fn failure(error: &io::Error) -> &'static str {
    use xfm_filesystem::remote::PrivateKeyError;
    if let Some(reason) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<PrivateKeyError>())
    {
        return tr(match reason {
            PrivateKeyError::Permissions => {
                "私钥文件权限过宽, OpenSSH 已拒绝使用, 请限制为仅本人可读后重试"
            }
            PrivateKeyError::Passphrase => "私钥口令不正确, 请检查后重试",
        });
    }
    if xfm_filesystem::remote::host_changed(error) {
        return tr("主机密钥已变化或已撤销, 已停止连接, 请联系管理员核对指纹");
    }
    if error
        .get_ref()
        .is_some_and(|err| err.is::<object::DirectoryVersionRequired>())
    {
        return tr("WebDAV 未提供可靠的目录版本号, 已停止删除, 请刷新核对");
    }
    tr(match error.kind() {
        io::ErrorKind::DirectoryNotEmpty => "目录非空或有新增内容, 已停止删除, 请刷新核对",
        io::ErrorKind::NotFound => "未找到远端目录或文件",
        io::ErrorKind::PermissionDenied => "访问被拒绝, 请检查登录凭据和目录权限",
        io::ErrorKind::AlreadyExists => "目标已存在, 未覆盖",
        io::ErrorKind::InvalidInput => "文件名或路径无效",
        io::ErrorKind::Interrupted => "已取消",
        io::ErrorKind::ResourceBusy => "服务暂时限流, 请稍后重试",
        io::ErrorKind::WouldBlock => "已有网络请求等待系统响应, 请稍后重试",
        io::ErrorKind::InvalidData => "对象已变化或响应不符合安全限制",
        io::ErrorKind::TimedOut => "网络请求超时",
        io::ErrorKind::FileTooLarge => "超过上传或服务端复制大小限制",
        io::ErrorKind::StorageFull => "磁盘空间不足",
        _ => "操作失败, 请检查网络, 证书和本地路径",
    })
}

impl Workspace {
    pub(crate) fn watch_bucket_profiles(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.watch_sessions(w, cx);
        if let Some(profiles) = cx.try_global::<Profiles>() {
            self.desktop.bucket_profiles.clone_from(&profiles.0);
        } else {
            cx.set_global(Profiles(self.desktop.bucket_profiles.clone()));
        }
        cx.observe_global_in::<Profiles>(w, |ws, w, cx| {
            let profiles = &cx.global::<Profiles>().0;
            if &ws.desktop.bucket_profiles != profiles {
                ws.desktop.bucket_profiles.clone_from(profiles);
                ws.remember(w);
                cx.notify();
            }
        })
        .detach();
    }

    pub(super) fn list_bucket(
        &mut self,
        id: PaneId,
        connection: Connection,
        prefix: String,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || !xfm_core::is_network(self.pane(id).tab().path()) {
            return;
        }
        if !connection.connected() {
            return;
        }
        let show_modes = self.toolbar_settings.remote_mode_column;
        let token = sessions::session(&connection.login_profile().id, cx);
        let connection = connection.attach(token);
        if !connection.connected() {
            return;
        }
        let page = &mut self.panes[id.index()].tab_mut().network;
        let ticket = Arc::new(());
        let job = Progress::default();
        let mut rows = Vec::new();
        let mut prior = None;
        let mut save = save;
        let mode = page
            .bucket
            .as_ref()
            .filter(|old| old.connection.profile().id == connection.profile().id)
            .map(|old| old.mode)
            .unwrap_or_default();
        if let Some(old) = &mut page.bucket
            && old.connection.profile().id == connection.profile().id
            && old.prefix == prefix
        {
            if old.ready() && !old.selected.is_empty() {
                prior = Some((
                    std::mem::take(&mut old.rows),
                    std::mem::take(&mut old.selected),
                    old.cursor,
                ));
            } else if old.loading.is_none() {
                rows = std::mem::take(&mut old.rows);
            }
            save |= old.save;
        }
        *page = Page {
            loading: Some(ticket.clone()),
            bucket: Some(Panel {
                connection: connection.clone(),
                prefix: prefix.clone(),
                loading: Some(job.clone()),
                rows,
                menu_row: None,
                verify_on_list: false,
                selected: Default::default(),
                anchor: None,
                message: tr("正在读取").into(),
                failed: false,
                dirty: false,
                save,
                mode,
                scroll: Default::default(),
                cursor: None,
                cols: 1,
                opening: None,
                tiles: Default::default(),
            }),
            ..Default::default()
        };
        cx.notify();
        let first_open = page.bucket.as_ref().is_some_and(|b| b.rows.is_empty());
        let (tx, rx) = async_channel::bounded(2);
        let task = cx.background_spawn(async move {
            // 仅保留旧选择的键和版本, 避免刷新后误选同名替换对象.
            let mut selected = std::collections::HashMap::new();
            if let Some((prev, indices, cursor)) = prior {
                for (i, o) in prev.into_iter().enumerate() {
                    if indices.contains(&i) {
                        let (key, etag) = o.into_identity();
                        selected.insert(key, (etag, Some(i) == cursor));
                    }
                }
            }
            let mut last = None::<std::time::Instant>;
            let mut rows = connection.list_progressive(&prefix, &job, |sample, n| {
                if !sample.is_empty()
                    || last.is_none_or(|t| t.elapsed() >= Duration::from_millis(125))
                {
                    let sample = if first_open {
                        sample.to_vec()
                    } else {
                        Vec::new()
                    };
                    if tx.try_send((sample, n)).is_ok() {
                        last = Some(std::time::Instant::now());
                    }
                }
            })?;
            drop(tx);
            if show_modes && connection.supports_modes() {
                connection.supply_modes(&prefix, &mut rows, &job)?;
            }
            mode.sort(&mut rows);
            let mut keep = BTreeSet::new();
            let mut cursor = None;
            if !selected.is_empty() {
                for (i, o) in rows.iter().enumerate() {
                    let (key, version) = o.identity();
                    if let Some((etag, active)) = selected.get(key)
                        && etag.as_deref() == version
                    {
                        keep.insert(i);
                        if *active {
                            cursor = Some(i);
                        }
                    }
                }
            }
            Ok::<_, io::Error>((rows, keep, cursor))
        });
        cx.spawn(async move |weak, cx| {
            while let Ok((sample, n)) = rx.recv().await {
                let _ = weak.update(cx, |ws, cx| {
                    if !ws.privacy.active()
                        && let Some(panel) =
                            ws.pending_network(&ticket).and_then(|p| p.bucket.as_mut())
                        && panel.loading.as_ref().is_some_and(|p| !p.is_cancelled())
                    {
                        if !sample.is_empty() {
                            panel.rows = sample;
                        }
                        panel.message = format!("{} {n} ...", tr("正在读取"));
                        cx.notify();
                    }
                });
            }
            let result = task.await;
            let _ = weak.update(cx, |ws, cx| {
                let locked = ws.privacy.active();
                let Some(page) = ws.pending_network(&ticket) else {
                    return;
                };
                page.loading = None;
                let Some(panel) = page.bucket.as_mut() else {
                    return;
                };
                let cancelled = panel.loading.take().is_some_and(|p| p.is_cancelled());
                cx.notify();
                if first_open && (cancelled || locked || result.is_err()) {
                    panel.rows.clear();
                }
                if cancelled || locked {
                    panel.failed = true;
                    panel.message = tr("已取消").into();
                    return;
                }
                match result {
                    Ok((rows, keep, cursor)) => {
                        panel.rows = rows;
                        panel.cursor = cursor.or_else(|| keep.first().copied());
                        panel.anchor = panel.cursor;
                        panel.selected = keep;
                        panel.message = tr("没有可显示的项目").into();
                        let check = std::mem::take(&mut panel.verify_on_list)
                            .then(|| (panel.connection.clone(), panel.prefix.clone()));
                        if panel.save {
                            panel.save = false;
                            let connection = panel.connection.clone();
                            ws.save_bucket_profile(connection, cx);
                        }
                        if let Some((c, prefix)) = check {
                            ws.run_permission_check(c, prefix, cx);
                        }
                    }
                    Err(e) => {
                        panel.failed = true;
                        panel.message = listing_failure(&panel.connection, &e).into();
                        if !panel.rows.is_empty() {
                            panel.message.push_str(tr(" (上次列表, 请刷新)"));
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn save_bucket_profile(&mut self, connection: Connection, cx: &mut Context<Self>) {
        let profile = connection.profile().clone();
        let Some(catalog) = cx.try_global::<Profiles>() else {
            return;
        };
        if catalog
            .0
            .iter()
            .any(|p| p.id == profile.id || p.label.eq_ignore_ascii_case(&profile.label))
            || catalog.0.len() >= 32
        {
            self.show_file_error(tr("连接未保存, 名称重复或已达 32 个连接").into(), cx);
            return;
        }
        // 先保存无密钥的描述. 系统存储成功后才能在菜单标记为可直接连接.
        cx.global_mut::<Profiles>().0.push(BucketProfile {
            remembered: false,
            ..profile.clone()
        });
        if !profile.remembered {
            return;
        }
        let api = self.browser.platform.clone();
        let cleanup = api.clone();
        let live = connection.clone();
        let task = cx.background_spawn(async move { connection.remember(api.as_ref()) });
        cx.spawn(async move |weak, cx| {
            if task.await.is_err() {
                let _ = weak.update(cx, |ws, cx| {
                    ws.show_file_error(tr("系统未保存密钥, 下次连接请重新输入").into(), cx)
                });
                return;
            }
            let saved = cx
                .update(|cx| {
                    if !live.connected() {
                        return false;
                    }
                    let Some(item) = cx
                        .global_mut::<Profiles>()
                        .0
                        .iter_mut()
                        .find(|p| p.id == profile.id)
                    else {
                        return false;
                    };
                    item.remembered = true;
                    true
                })
                .unwrap_or(false);
            if !saved {
                let _ = cx
                    .background_executor()
                    .spawn(async move { object::forget(&profile, cleanup.as_ref()) })
                    .await;
            }
        })
        .detach();
    }

    pub(in crate::window) fn reconnect_bucket(
        &mut self,
        id: PaneId,
        profile: BucketProfile,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = &mut self.panes[id.index()].tab_mut().network;
        page.restore = None;
        if profile
            .ftp
            .is_some_and(|o| o.security == xfm_core::FtpSecurity::Plain)
            || !profile.remembered && !(profile.file_service && profile.anonymous)
        {
            self.bucket_dialog(id, profile, w, cx);
            return;
        }
        let request = page.begin_restore();
        let api = self.browser.platform.clone();
        let tab = self.pane(id).tab().id;
        let token = sessions::session(&profile.id, cx);
        let query = profile.clone();
        let job = cx.background_spawn(async move { Connection::restore(query, api.as_ref()) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                if !ws.panes[id.index()]
                    .tab_mut()
                    .network
                    .finish_restore(&request)
                {
                    return;
                }
                let t = ws.pane(id).tab();
                if ws.privacy.active()
                    || !token.load(std::sync::atomic::Ordering::Acquire)
                    || tab != t.id
                    || !xfm_core::is_network(t.path())
                    || t.navigation.pending().is_some()
                    || t.network.is_child()
                    || !ws.desktop.bucket_profiles.contains(&profile)
                {
                    return;
                }
                if let Ok(c) = result {
                    ws.list_bucket(id, c, profile.prefix, false, cx);
                } else {
                    ws.bucket_dialog(id, profile, w, cx);
                }
            });
        })
        .detach();
    }

    fn forget_bucket(&mut self, profile: BucketProfile, remove: bool, cx: &mut Context<Self>) {
        let api = self.browser.platform.clone();
        let task = cx.background_spawn(async move {
            let ok = !profile.remembered || object::forget(&profile, api.as_ref()).is_ok();
            (profile, ok)
        });
        cx.spawn(async move |weak, cx| {
            let (profile, ok) = task.await;
            let _ = cx.update(|cx| {
                sessions::finish_removal(&profile.id, cx);
                if !ok {
                    let _ = weak.update(cx, |ws, cx| {
                        ws.show_file_error(tr("无法移除系统凭据, 已保留连接").into(), cx)
                    });
                    return;
                }
                sessions::revoke(&profile.id, cx);
                let list = &mut cx.global_mut::<Profiles>().0;
                if remove {
                    list.retain(|p| p.id != profile.id);
                } else if let Some(p) = list.iter_mut().find(|p| p.id == profile.id) {
                    p.remembered = false;
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
pub(super) fn test_page(connection: Connection, job: Progress) -> Page {
    Page {
        bucket: Some(Panel {
            connection,
            prefix: String::new(),
            loading: Some(job),
            rows: Vec::new(),
            menu_row: None,
            verify_on_list: false,
            selected: Default::default(),
            anchor: None,
            message: String::new(),
            failed: false,
            dirty: false,
            save: false,
            mode: Default::default(),
            scroll: Default::default(),
            cursor: None,
            cols: 1,
            opening: None,
            tiles: Default::default(),
        }),
        loading: Some(Arc::new(())),
        ..Default::default()
    }
}
#[test]
fn leaving_network_cancels_pending_work_and_dropping_the_page_releases_it() {
    let make = |job: Progress| {
        let loc =
            xfm_filesystem::remote::Location::parse("https://localhost/dav/", "", String::new())
                .unwrap();
        test_page(Connection::files(loc).unwrap(), job)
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
