use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputState},
};

fn unc(input: &str) -> Option<String> {
    let raw = input.trim().trim_end_matches(['\\', '/']);
    let tail = raw
        .strip_prefix(r"\\")
        .or_else(|| raw.strip_prefix("smb://"))?
        .replace('/', r"\");
    let parts: Vec<_> = tail.split('\\').collect();
    if parts.len() < 2
        || parts[0].contains('@')
        || parts.iter().any(|s| {
            s.is_empty()
                || s.trim() != *s
                || matches!(*s, "." | "..")
                || s.contains([':', '*', '?', '"', '<', '>', '|'])
                || s.chars().any(char::is_control)
        })
    {
        return None;
    }
    Some(format!(r"\\{tail}"))
}

impl Workspace {
    pub(super) fn share_dialog(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.network.mapping {
            return self.show_file_error(tr("正在连接共享目录").into(), cx);
        }
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(r"\\NAS\share"));
        let focus = input.clone();
        let owner = cx.weak_entity();
        let opts = std::rc::Rc::new(std::cell::Cell::new((None::<char>, false, false)));
        let free: Vec<_> = ('A'..='Z')
            .rev()
            .filter(|c| {
                !self
                    .browser
                    .places
                    .iter()
                    .any(|p| p.path == std::path::Path::new(&format!(r"{c}:\")))
            })
            .collect();
        let drag = DialogDrag::named("smb-share", true, cx);
        let p = self.palette;
        w.open_dialog(cx, move |d, w, _cx| {
            let (letter, persist, invalid) = opts.get();
            let menu_opts = opts.clone();
            let save = opts.clone();
            let ok = opts.clone();
            let free = free.clone();
            let owner = owner.clone();
            let input = input.clone();
            drag.standard(d, w, tr("添加 SMB / NAS"), 488., 320.)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr(if letter.is_none() {
                            "打开"
                        } else {
                            "映射网络驱动器"
                        }))
                        .cancel_text(tr("取消")),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(icon("disk").size(px(18.)))
                        .child(tr("共享目录")),
                )
                .child(div().mt_1().mb_2().child(Input::new(&input)))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .items_center()
                        .mb_2()
                        .child(tr("驱动器"))
                        .child(
                            Button::new("smb-letter")
                                .small()
                                .child(icon("down").size(px(14.)))
                                .label(letter.map_or_else(
                                    || tr("仅打开共享目录").to_string(),
                                    |c| format!("{c}:"),
                                ))
                                .dropdown_menu(move |mut m, _, _| {
                                    for c in
                                        std::iter::once(None).chain(free.iter().copied().map(Some))
                                    {
                                        let choice = menu_opts.clone();
                                        m = m.item(
                                            PopupMenuItem::new(c.map_or_else(
                                                || tr("仅打开共享目录").to_string(),
                                                |v| format!("{v}:"),
                                            ))
                                            .checked(letter == c)
                                            .on_click(move |_, w, _| {
                                                choice.set((c, persist && c.is_some(), false));
                                                w.refresh()
                                            }),
                                        );
                                    }
                                    m.scrollable(true).max_h(px(235.))
                                }),
                        ),
                )
                .when(letter.is_some(), |d| {
                    d.child(
                        Checkbox::new("smb-persist")
                            .label(tr("登录时重新连接"))
                            .checked(persist)
                            .on_click(move |v, w, _| {
                                save.set((letter, *v, false));
                                w.refresh()
                            }),
                    )
                })
                .child(
                    div()
                        .mt_1()
                        .text_sm()
                        .text_color(if invalid {
                            gpui::rgb(0xff8070).into()
                        } else {
                            p.muted
                        })
                        .child(if invalid {
                            tr("请输入服务器和共享目录名")
                        } else {
                            tr("需要登录时由 Windows 验证身份")
                        }),
                )
                .on_ok(move |_, w, cx| {
                    let Some(path) = unc(&input.read(cx).value()) else {
                        ok.set((letter, persist, true));
                        w.refresh();
                        return false;
                    };
                    let _ = owner.update(cx, |ws, cx| {
                        ws.connect_share(id, path, letter, persist, w, cx)
                    });
                    true
                })
        });
        w.on_next_frame(move |w, cx| focus.update(cx, |i, cx| i.focus(w, cx)));
    }

    fn connect_share(
        &mut self,
        id: PaneId,
        path: String,
        letter: Option<char>,
        persist: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || self.browser.network.mapping {
            return;
        }
        let Some(hwnd) = crate::native_handle(w) else {
            return self.show_file_error(tr("找不到主窗口").into(), cx);
        };
        self.browser.network.mapping = true;
        let api = self.browser.platform.clone();
        let tab = self.pane(id).tab().id;
        let dest = letter.map_or_else(
            || PathBuf::from(&path),
            |c| PathBuf::from(format!(r"{c}:\")),
        );
        let job = cx.background_spawn(async move {
            api.map_network_drive(hwnd, &path, letter, persist)
                .map(|done| (done, (done && letter.is_some()).then(|| api.places())))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                ws.browser.network.mapping = false;
                match result {
                    Ok((true, places)) => {
                        if let Some(places) = places {
                            ws.browser.places = places;
                            ws.refresh_drives(cx);
                        }
                        if !ws.privacy.active()
                            && ws.pane(id).tab().id == tab
                            && xfm_core::is_network(ws.pane(id).tab().path())
                        {
                            ws.new_tab_at(id, dest, w, cx)
                        }
                    }
                    Err(e) if !ws.privacy.active() => {
                        ws.show_file_error(format!("{} | {e}", tr("连接共享目录失败")), cx)
                    }
                    _ => {}
                }
                cx.notify()
            });
        })
        .detach()
    }
}
#[test]
fn accepts_only_share_paths() {
    assert_eq!(unc("smb://NAS/共享/"), Some(r"\\NAS\共享".into()));
    assert_eq!(
        unc(r"\\NAS\share\子目录"),
        Some(r"\\NAS\share\子目录".into())
    );
    for invalid in [
        r"\\server",
        r"\\?\UNC\foo",
        r"\\.\disk",
        r"\\host\..\x",
        "smb://user@host/share",
        "C:/data",
    ] {
        assert_eq!(unc(invalid), None)
    }
}
