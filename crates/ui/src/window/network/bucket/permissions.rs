use super::*;
use gpui_component::{WindowExt, dialog::DialogButtonProps};
use object::{Access, ProbeIssue};

pub(super) const CHECK_HINT: &str = "将在当前目录创建并尝试删除临时对象, 可能留下文件或历史版本";

pub(super) fn status(access: Access) -> &'static str {
    tr(match access {
        Access::ReadOnly => "只读模式",
        Access::WriteDenied => "写入被拒, 已只读",
        Access::DeleteDenied => "删除受限",
        Access::Verified => "写入和删除已验证",
        Access::Unknown => "写入和删除未验证",
    })
}

impl Panel {
    pub(super) fn writable(&self) -> bool {
        self.ready() && self.connection.access(&self.prefix).can_write()
    }
}
impl Workspace {
    pub(super) fn verify_bucket_dialog(
        &mut self,
        id: PaneId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let Some(b) = self
            .pane(id)
            .tab()
            .network
            .bucket
            .as_ref()
            .filter(|b| b.ready())
        else {
            return;
        };
        if b.connection.is_bucket_list() || b.connection.profile().read_only {
            return;
        }
        let c = b.connection.clone();
        let prefix = b.prefix.clone();
        let target = format!(
            "{}/{}  |  {}",
            c.profile().bucket,
            prefix,
            c.profile().endpoint
        );
        let owner = cx.weak_entity();
        let drag = crate::operations::dialog_drag::DialogDrag::named("bucket-check", true, cx);
        w.open_dialog(cx, move |d, w, _| {
            let owner = owner.clone();
            let c = c.clone();
            let prefix = prefix.clone();
            drag.standard(d, w, tr("验证权限"), 555., 230.)
                .confirm()
                .keyboard(false)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("验证权限"))
                        .cancel_text(tr("取消")),
                )
                .child(div().whitespace_normal().child(target.clone()))
                .child(tr(CHECK_HINT))
                .child(tr("结果仅供当前连接参考, 个别对象的权限可能不同"))
                .on_ok(move |_, _, cx| {
                    let _ = owner.update(cx, |ws, cx| {
                        ws.run_permission_check(c.clone(), prefix.clone(), cx)
                    });
                    true
                })
        });
    }
    pub(super) fn run_permission_check(
        &mut self,
        c: Connection,
        prefix: String,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || c.profile().read_only {
            return;
        }
        let q = &mut self.browser.network.downloads;
        if q.checking || q.closing || q.busy() {
            return self.show_file_error(tr("请等待当前操作完成").into(), cx);
        }
        q.checking = true;
        cx.notify();
        let bucket = c.profile().bucket.clone();
        let job = cx.background_spawn(async move { c.check_permissions(&prefix) });
        cx.spawn(async move |weak, cx| {
            let res = job.await;
            let _ = weak.update(cx, |ws, cx| {
                ws.browser.network.downloads.checking = false;
                cx.notify();
                match res {
                    Err(e) => {
                        ws.show_file_error(format!("{} | {}", tr("未能验证权限"), failure(&e)), cx)
                    }
                    Ok(r) => {
                        if let Some(key) = r.remaining_key {
                            ws.show_file_error(
                                format!(
                                    "{} | {} {bucket}/{key}",
                                    match r.issue {
                                        Some(ProbeIssue::Write) => tr("临时文件写入未确认"),
                                        Some(ProbeIssue::ReadBack) => tr("临时文件回读失败"),
                                        Some(ProbeIssue::Changed) =>
                                            tr("临时文件内容或版本已变化, 未删除"),
                                        Some(ProbeIssue::NoVersion) =>
                                            tr("写入成功, 无法获取可靠的 ETag, 未尝试删除"),
                                        Some(ProbeIssue::Cleanup) =>
                                            tr("写入成功, 临时文件删除未确认"),
                                        None => status(r.access),
                                    },
                                    tr("请核对可能残留的临时对象")
                                ),
                                cx,
                            )
                        } else {
                            ws.show_file_message(format!("{bucket} | {}", status(r.access)), cx)
                        }
                    }
                }
            });
        })
        .detach()
    }
}
