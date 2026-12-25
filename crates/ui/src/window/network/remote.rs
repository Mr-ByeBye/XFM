//! 保存地址与系统凭据分开选择, 目录读取成功后才写入连接
use super::*;
use gpui_component::{
    WindowExt,
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputState},
    radio::RadioGroup,
};
use std::{cell::Cell, rc::Rc};
use xfm_core::{FtpOptions, FtpSecurity};
use xfm_filesystem::remote::{Location, object::Connection};
impl Page {
    pub(crate) fn cancel_reads_on_hide(&self) {
        if let Some(page) = &self.bucket {
            page.cancel_reads();
        }
    }
    pub(crate) fn cancel_transfer(&self) {
        self.cancel_reads_on_hide();

        if let Some(job) = self.bucket.as_ref().and_then(|p| p.loading.as_ref()) {
            job.cancel();
        }
    }
}
impl Workspace {
    pub(super) fn remote_form(
        &self,
        id: PaneId,
        initial_url: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote_profile_form(id, initial_url, None, w, cx)
    }
    pub(super) fn remote_profile_form(
        &self,
        id: PaneId,
        initial_url: &'static str,
        previous: Option<xfm_core::BucketProfile>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if initial_url == "sftp://" {
            return self.sftp_form(id, previous, false, w, cx);
        }
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let view = cx.weak_entity();
        let serial = self.pane(id).tab().id;
        let ftp = initial_url == "ftps://";
        let settings = Rc::new(Cell::new(
            previous.as_ref().and_then(|p| p.ftp).unwrap_or_default(),
        ));
        let (caption, placeholder, help, invalid_hint) = match initial_url {
            "ftps://" => (
                tr("连接 FTP / FTPS"),
                "host[:port]/path",
                tr("留空用户名可匿名访问, FTPS 验证服务器证书"),
                tr("请核对 FTP 地址和加密方式, 用户名和密码请单独填写"),
            ),
            "https://" => (
                tr("连接 WebDAV"),
                "https://host/dav/",
                tr("使用 HTTPS, 登录信息仅保存在系统凭据库"),
                tr("请检查 HTTPS 地址, 用户名和密码请单独填写"),
            ),
            _ => (
                tr("连接网络位置"),
                "https://host/dav/   /   sftp://host:22/",
                tr("不保存凭据\nWebDAV 仅支持 HTTPS, SFTP 使用 OpenSSH 已信任主机和密钥"),
                tr("请输入 HTTPS 或 SFTP 地址, 用户名和密码请单独填写"),
            ),
        };
        let editing = previous.as_ref().is_some_and(|p| !p.id.is_empty());
        let saved = std::rc::Rc::new(std::cell::Cell::new(editing));
        let remember = std::rc::Rc::new(std::cell::Cell::new(
            previous.as_ref().is_some_and(|p| p.remembered),
        ));
        let label = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(
                    previous
                        .as_ref()
                        .map(|p| p.label.clone())
                        .unwrap_or_default(),
                )
                .placeholder(tr("连接名称 (留空使用主机名)"))
        });
        let endpoint = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(
                    previous
                        .as_ref()
                        .map(|p| {
                            if ftp {
                                p.endpoint
                                    .split_once("://")
                                    .map_or(p.endpoint.as_str(), |(_, address)| address)
                                    .to_owned()
                            } else {
                                p.endpoint.clone()
                            }
                        })
                        .unwrap_or_default(),
                )
                .placeholder(placeholder)
        });
        let user = cx.new(|cx| InputState::new(w, cx).placeholder(tr("用户名")));
        let password = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(if ftp {
                    tr("密码")
                } else {
                    tr("WebDAV 密码 (可选)")
                })
                .masked(true)
        });
        let p = self.palette;
        let title = crate::operations::dialog_drag::DialogDrag::named("remote-connect", true, cx);
        let initial = endpoint.clone();
        let invalid = std::rc::Rc::new(std::cell::Cell::new(None));
        w.open_dialog(cx, move |d, w, _| {
            let owner = view.clone();
            let (address, name, secret) = (endpoint.clone(), user.clone(), password.clone());
            let invalid = invalid.clone();
            let hint = invalid.get().unwrap_or(help);
            let previous = previous.clone();
            let label = label.clone();
            let saved = saved.clone();
            let remember = remember.clone();
            let current = settings.get();
            let plain = ftp && current.security == FtpSecurity::Plain;
            let options = div()
                .flex()
                .gap_3()
                .items_center()
                .when(!editing, |d| {
                    let save = saved.clone();
                    let login = remember.clone();
                    d.child(
                        Checkbox::new("remote-save")
                            .label(tr("保存连接"))
                            .checked(save.get())
                            .on_click(move |v, w, _| {
                                save.set(*v);
                                if !v {
                                    login.set(false)
                                }
                                w.refresh()
                            }),
                    )
                })
                .when(!plain, |d| {
                    d.child({
                        let save = saved.clone();
                        let login = remember.clone();
                        Checkbox::new("remote-remember")
                            .label(tr("记住登录信息"))
                            .checked(login.get())
                            .on_click(move |v, w, _| {
                                login.set(*v);
                                if *v {
                                    save.set(true)
                                }
                                w.refresh()
                            })
                    })
                });
            let fields = div()
                .id("connection-fields")
                .max_h(px(if ftp { 395. } else { 281. }))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .when(ftp, |d| {
                    let security = settings.clone();
                    let data = settings.clone();
                    let login = remember.clone();
                    let error = invalid.clone();
                    d.child(
                        RadioGroup::horizontal("ftp-security")
                            .children([
                                format!("{} (21)", tr("显式 FTPS")),
                                format!("{} (990)", tr("隐式 FTPS")),
                                tr("FTP (明文)").to_owned(),
                            ])
                            .selected_index(Some(match current.security {
                                FtpSecurity::ExplicitTls => 0,
                                FtpSecurity::ImplicitTls => 1,
                                FtpSecurity::Plain => 2,
                            }))
                            .on_click(move |i, w, _| {
                                let mode = match *i {
                                    1 => FtpSecurity::ImplicitTls,
                                    2 => FtpSecurity::Plain,
                                    _ => FtpSecurity::ExplicitTls,
                                };
                                if mode == FtpSecurity::Plain {
                                    login.set(false);
                                }
                                security.set(FtpOptions {
                                    security: mode,
                                    ..security.get()
                                });
                                error.set(None);
                                w.refresh()
                            }),
                    )
                    .child(
                        RadioGroup::horizontal("ftp-data")
                            .children([tr("被动模式"), tr("主动模式")])
                            .selected_index(Some(usize::from(current.active)))
                            .on_click(move |i, w, _| {
                                data.set(FtpOptions {
                                    active: *i == 1,
                                    ..data.get()
                                });
                                w.refresh()
                            }),
                    )
                })
                .child(Input::new(&endpoint))
                .child(Input::new(&label))
                .child(Input::new(&user))
                .child(Input::new(&password))
                .child(options)
                .when(plain, |d| {
                    d.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.error)
                            .whitespace_normal()
                            .child(tr("明文 FTP 会暴露账号, 密码和文件内容, 仅用于可信网络")),
                    )
                })
                .when(ftp && current.active, |d| {
                    d.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(p.muted)
                            .whitespace_normal()
                            .child(tr("主动模式需要服务器回连, 防火墙或路由器可能阻止连接")),
                    )
                })
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(if invalid.get().is_some() {
                            p.error
                        } else {
                            p.muted
                        })
                        .whitespace_normal()
                        .child(if plain && invalid.get().is_none() {
                            tr("不记住明文 FTP 密码")
                        } else {
                            hint
                        }),
                );
            title
                .standard(
                    d,
                    w,
                    caption,
                    if ftp { 540. } else { 500. },
                    if ftp { 535. } else { 425. },
                )
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("连接"))
                        .cancel_text(tr("取消")),
                )
                .child(fields)
                .on_ok(move |_, w, cx| {
                    let raw = address.read(cx).value();
                    let raw = raw.trim();
                    let complete;
                    let address = if !initial_url.is_empty()
                        && !raw.is_empty()
                        && !raw.contains("://")
                        && !raw.starts_with('/')
                    {
                        let scheme = if plain { "ftp://" } else { initial_url };
                        complete = format!("{scheme}{raw}");
                        &complete
                    } else {
                        raw
                    };
                    let user = name.read(cx).value();
                    let password = secret.read(cx).value().to_string();
                    let Some(loc) = (if ftp {
                        Location::ftp(
                            address,
                            user.trim(),
                            password,
                            FtpOptions {
                                writable: true,
                                ..current
                            },
                        )
                    } else {
                        Location::parse(address, user.trim(), password)
                    })
                    .ok()
                    .filter(|loc| {
                        initial_url.is_empty() || loc.secure_shell() == (initial_url == "sftp://")
                    }) else {
                        invalid.set(Some(invalid_hint));
                        w.refresh();
                        return false;
                    };
                    let Ok(c) =
                        Connection::named_files(loc, &label.read(cx).value(), remember.get())
                    else {
                        invalid.set(Some(tr("请检查连接名称, 最多 64 个字符")));
                        w.refresh();
                        return false;
                    };
                    let old = previous.as_ref().filter(|p| !p.id.is_empty());
                    if saved.get()
                        && cx.try_global::<bucket::Profiles>().is_some_and(|list| {
                            (old.is_none() && list.0.len() >= 32)
                                || list.0.iter().any(|p| {
                                    old != Some(p)
                                        && p.label.eq_ignore_ascii_case(&c.profile().label)
                                })
                        })
                    {
                        invalid.set(Some(tr("连接未保存, 名称重复或已达 32 个连接")));
                        w.refresh();
                        return false;
                    }
                    let _ = owner.update(cx, |ws, cx| {
                        if !ws.privacy.active() && ws.pane(id).tab().id == serial {
                            if let Some(old) = old {
                                if ws.desktop.bucket_profiles.contains(old) {
                                    let c = c.reuse_file_profile(old);
                                    if c.profile() == old {
                                        ws.list_bucket(id, c, String::new(), false, cx);
                                    } else {
                                        ws.replace_connection(id, old.clone(), c, false, cx);
                                    }
                                }
                            } else {
                                ws.list_bucket(id, c, String::new(), saved.get(), cx)
                            }
                        }
                    });
                    true
                })
        });
        w.on_next_frame(move |w, cx| initial.update(cx, |s, cx| s.focus(w, cx)));
    }
}
