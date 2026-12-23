use super::*;
use gpui_component::{WindowExt, dialog::DialogButtonProps};
use std::sync::{
    Weak,
    atomic::{AtomicBool, Ordering},
};

// 窗口共享撤销标志, 注册表既不持有凭据, 也不延长连接的生命周期.
#[derive(Default)]
struct Sessions(
    std::collections::HashMap<String, Weak<AtomicBool>>,
    std::collections::HashSet<String>,
);
impl gpui::Global for Sessions {}

pub(super) fn session(id: &str, cx: &mut App) -> Arc<AtomicBool> {
    if cx.global::<Sessions>().1.contains(id) {
        return Arc::new(AtomicBool::new(false));
    }
    if let Some(s) = cx.global::<Sessions>().0.get(id).and_then(Weak::upgrade) {
        return s;
    }
    let s = Arc::new(AtomicBool::new(true));
    let map = &mut cx.global_mut::<Sessions>().0;
    map.retain(|_, v| v.strong_count() > 0);
    map.insert(id.to_owned(), Arc::downgrade(&s));
    s
}
pub(super) fn finish_removal(id: &str, cx: &mut App) {
    cx.global_mut::<Sessions>().1.remove(id);
}
pub(super) fn revoke(id: &str, cx: &mut App) {
    if let Some(s) = cx
        .global_mut::<Sessions>()
        .0
        .remove(id)
        .and_then(|v| v.upgrade())
    {
        s.store(false, Ordering::Release);
    }
}

impl Workspace {
    pub(super) fn watch_sessions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.network.downloads.window = Some(w.window_handle());
        if cx.try_global::<Sessions>().is_none() {
            cx.set_global(Sessions::default());
        }
        cx.observe_global_in::<Sessions>(w, |ws, _, cx| {
            for tab in ws.panes.iter_mut().flat_map(|p| p.tabs.iter_mut()) {
                if tab
                    .network
                    .bucket
                    .as_ref()
                    .is_some_and(|b| !b.connection.connected())
                {
                    tab.network = Page::default();
                }
            }
            ws.browser.network.downloads.prune();
            cx.notify();
        })
        .detach()
    }

    pub(super) fn disconnect_dialog(
        &self,
        p: BucketProfile,
        forget: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let title = tr(match forget {
            None => "断开连接",
            Some(false) => "忘记凭据",
            Some(true) => "移除连接",
        });
        let owner = cx.weak_entity();
        let drag = crate::operations::dialog_drag::DialogDrag::named("bucket-disconnect", true, cx);
        let token = session(&p.id, cx);
        let (current, queued, retries) = self.browser.network.downloads.pending_for(&p.id);
        let summary = format!(
            "{}  |  {} {current}    {} {queued}    {} {retries}",
            tr("本窗口"),
            tr("执行中"),
            tr("排队中"),
            tr("未完成")
        );
        w.open_dialog(cx, move |d, w, _| {
            let owner = owner.clone();
            let p = p.clone();
            let token = token.clone();
            drag.standard(d, w, title, 508., 213.)
                .confirm()
                .keyboard(false)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(title)
                        .cancel_text(tr("取消")),
                )
                .child(div().truncate().child(if p.bucket.is_empty() {
                    p.label.clone()
                } else {
                    format!("{}  /  {}", p.label, p.bucket)
                }))
                .when(current + queued + retries > 0, |d| d.child(summary.clone()))
                .child(div().whitespace_normal().child(tr(
                    "所有窗口将断开此连接并清空相关队列和重试清单, 已完成的操作保留",
                )))
                .on_ok(move |_, _, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        if ws.privacy.active() || !token.load(Ordering::Acquire) {
                            return;
                        }
                        revoke(&p.id, cx);
                        if let Some(remove) = forget
                            && let Some(current) = cx
                                .global::<Profiles>()
                                .0
                                .iter()
                                .find(|v| v.id == p.id)
                                .cloned()
                            && cx.global_mut::<Sessions>().1.insert(p.id.clone())
                        {
                            ws.forget_bucket(current, remove, cx);
                        }
                    });
                    true
                })
        });
    }

    // 新配置始终有独立凭据标识. 验证期间旧会话仍可使用, 提交时再次核对旧版本.
    pub(in crate::window::network) fn replace_connection(
        &mut self,
        id: PaneId,
        old: BucketProfile,
        c: Connection,
        verify: bool,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab().id;
        let token = session(&old.id, cx);
        let validation = c.clone().attach(token.clone());
        let api = self.browser.platform.clone();
        let store = api.clone();
        self.show_file_message(tr("正在验证连接").into(), cx);
        let task = cx.background_spawn(async move {
            validation.validate_listing()?;
            if validation.profile().remembered {
                validation.remember(store.as_ref())?;
            }
            Ok::<_, io::Error>(())
        });
        cx.spawn(async move |weak, cx| {
            if let Err(err) = task.await {
                let _ = weak.update(cx, |ws, cx| {
                    ws.show_file_error(
                        format!("{} | {}", tr("未替换原连接"), listing_failure(&c, &err)),
                        cx,
                    )
                });
                return;
            }
            let new = c.profile().clone();
            let committed = weak
                .update(cx, |ws, cx| {
                    let list = &cx.global::<Profiles>().0;
                    if !token.load(Ordering::Acquire)
                        || ws.privacy.active()
                        || !list.contains(&old)
                        || list
                            .iter()
                            .any(|p| p.id != old.id && p.label.eq_ignore_ascii_case(&new.label))
                    {
                        ws.show_file_error(tr("未替换原连接").into(), cx);
                        return false;
                    }
                    let Some(slot) = cx
                        .global_mut::<Profiles>()
                        .0
                        .iter_mut()
                        .find(|p| **p == old)
                    else {
                        return false;
                    };
                    *slot = new.clone();
                    for pair in &mut ws.desktop.dashboard.pairs {
                        for target in [&mut pair.left, &mut pair.right] {
                            if let xfm_core::HomeTarget::Bucket(key) = target
                                && *key == old.id
                            {
                                key.clone_from(&new.id);
                            }
                        }
                    }
                    revoke(&old.id, cx);
                    let t = ws.pane(id).tab();
                    if t.id == tab
                        && xfm_core::is_network(t.path())
                        && t.network
                            .bucket
                            .as_ref()
                            .is_none_or(|b| b.failed && b.connection.login_profile().id == old.id)
                    {
                        ws.list_bucket(id, c, new.prefix.clone(), false, cx);
                        if let Some(panel) = ws.bucket_mut(id) {
                            panel.verify_on_list = verify && !new.read_only;
                        }
                    }
                    ws.show_file_message(tr("连接已更新").into(), cx);
                    true
                })
                .unwrap_or(false);
            let obsolete = if committed { old } else { new };
            if obsolete.remembered
                && cx
                    .background_spawn(async move { object::forget(&obsolete, api.as_ref()) })
                    .await
                    .is_err()
            {
                let _ = weak.update(cx, |ws, cx| {
                    ws.show_file_error(tr("无法清理旧密钥, 请检查系统凭据").into(), cx)
                });
            }
        })
        .detach()
    }
}
