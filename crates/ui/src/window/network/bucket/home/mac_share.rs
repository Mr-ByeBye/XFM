use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    dialog::DialogButtonProps,
    input::{Input, InputState},
};

fn host(value: &str) -> Option<String> {
    let raw = value.trim();
    let name = raw
        .strip_prefix("smb://")
        .or_else(|| raw.strip_prefix(r"\\"))
        .unwrap_or(raw)
        .trim_end_matches(['/', '\\']);
    if name.len() > 253
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
    {
        return None;
    }
    Some(name.to_owned())
}
impl Workspace {
    pub(super) fn share_dialog(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("smb://nas.local"));
        let focus = input.clone();
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("smb-share", true, cx);
        let invalid = std::rc::Rc::new(std::cell::Cell::new(false));
        let palette = self.palette;
        w.open_dialog(cx, move |d, w, _| {
            let owner = owner.clone();
            let input = input.clone();
            let invalid = invalid.clone();
            drag.standard(d, w, tr("添加 SMB / NAS"), 448., 206.)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("连接"))
                        .cancel_text(tr("取消")),
                )
                .child(div().mt_1().mb_2().child(Input::new(&input)))
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.muted)
                        .child(tr(if invalid.get() {
                            "请输入主机名或 IP 地址"
                        } else {
                            "在 Finder 中登录并选择共享目录"
                        })),
                )
                .on_ok(move |_, w, cx| {
                    let Some(name) = host(&input.read(cx).value()) else {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    };
                    let _ = owner.update(cx, |ws, cx| ws.browse_shares(id, name, w, cx));
                    true
                })
        });
        w.on_next_frame(move |w, cx| focus.update(cx, |i, cx| i.focus(w, cx)));
    }
}
#[test]
fn smb_host_only() {
    assert_eq!(host("smb://nas.local/").as_deref(), Some("nas.local"));
    assert_eq!(host(r"\\10.0.0.2").as_deref(), Some("10.0.0.2"));
    for value in [
        "",
        "..",
        "user@nas",
        "nas/share",
        "smb://user:pass@host",
        "host?x",
        "file:///tmp",
    ] {
        assert!(host(value).is_none());
    }
}
