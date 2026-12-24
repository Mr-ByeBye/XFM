use super::*;
use gpui_component::{
    WindowExt,
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputState},
    radio::RadioGroup,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use xfm_core::{BucketProfile, SshIdentity, SshOptions};
use xfm_filesystem::remote::{self, Location, SshHost, object::Connection};

fn address_text(endpoint: &str) -> &str {
    let value = endpoint.strip_prefix("sftp://").unwrap_or(endpoint);
    match value.split_once('/') {
        Some((host, "")) => host,
        _ => value,
    }
}

struct Form {
    address: Entity<InputState>,
    label: Entity<InputState>,
    user: Entity<InputState>,
    key: Entity<InputState>,
    password: Entity<InputState>,
    phrase: Entity<InputState>,
    mode: Cell<usize>,
    save: Cell<bool>,
    remember: Cell<bool>,
    busy: Cell<bool>,
    error: Cell<Option<&'static str>>,
    candidate: RefCell<Option<(String, SshHost)>>,
    trusted: Cell<bool>,
}

impl Form {
    fn probe(self: &Rc<Self>, address: String, loc: Location, w: &mut Window, cx: &mut App) {
        self.busy.set(true);
        self.error.set(None);
        self.trusted.set(false);
        self.candidate.take();
        w.refresh();
        let weak = Rc::downgrade(self);
        let job = cx.background_spawn(async move { loc.probe_ssh_host() });
        w.spawn(cx, async move |cx| {
            let result = job.await;
            if let Some(form) = weak.upgrade() {
                form.busy.set(false);
                match result {
                    Ok(info) => {
                        form.candidate.replace(Some((address, info)));
                    }
                    Err(e) if remote::host_changed(&e) => form.error.set(Some(tr(
                        "主机密钥已变化或已撤销, 已停止连接, 请联系管理员核对指纹",
                    ))),
                    Err(_) => form
                        .error
                        .set(Some(tr("无法读取主机指纹, 请检查地址, 端口和 OpenSSH"))),
                }
                let _ = cx.refresh();
            }
        })
        .detach()
    }

    fn identity(&self, cx: &App) -> SshIdentity {
        match self.mode.get() {
            1 => SshIdentity::Password,
            2 => SshIdentity::PrivateKey(self.key.read(cx).value().trim().into()),
            _ => SshIdentity::System,
        }
    }

    fn apply(
        self: &Rc<Self>,
        ws: &mut Workspace,
        id: PaneId,
        previous: Option<&BucketProfile>,
        editing: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Result<bool, &'static str> {
        if self.busy.get() {
            return Ok(false);
        }
        let raw = self.address.read(cx).value().trim().to_owned();
        let url = if raw.contains("://") {
            raw.clone()
        } else {
            format!("sftp://{raw}")
        };
        let name = self.label.read(cx).value().trim().to_owned();
        let user = self.user.read(cx).value().trim().to_owned();
        let identity = self.identity(cx);
        let secret = match self.mode.get() {
            1 => self.password.read(cx).value(),
            2 => self.phrase.read(cx).value(),
            _ => Default::default(),
        };
        let invalid = tr("请检查主机和端口, 用户名请单独填写");
        let loc = Location::parse(&url, &user, String::new())
            .ok()
            .filter(Location::secure_shell)
            .ok_or(invalid)?;
        let old = previous.filter(|p| !p.id.is_empty());
        let save = self.save.get();
        let remember = self.remember.get() && save;
        let profile = Connection::named_files(loc.clone(), &name, false)
            .map_err(|_| tr("请检查连接名称, 最多 64 个字符"))?;
        let new = profile.profile();
        let profiles = &cx.global::<bucket::Profiles>().0;
        if old.is_some_and(|p| !profiles.contains(p)) {
            return Err(tr("未替换原连接"));
        }
        if save
            && ((old.is_none() && profiles.len() >= 32)
                || profiles
                    .iter()
                    .any(|p| Some(p) != old && p.label.eq_ignore_ascii_case(&new.label)))
        {
            return Err(tr("连接未保存, 名称重复或已达 32 个连接"));
        }
        // 仅编辑名称时保持原 ID, 不读取系统凭据, 也不撤销正在传输的会话
        if editing
            && let Some(p) = old
            && user.is_empty()
            && secret.is_empty()
            && new.endpoint == p.endpoint
            && p.remembered == remember
            && p.ssh
                .as_ref()
                .map(|opts| &opts.identity)
                .unwrap_or(&SshIdentity::System)
                == &identity
        {
            let slot = cx
                .global_mut::<bucket::Profiles>()
                .0
                .iter_mut()
                .find(|v| *v == p)
                .ok_or(tr("未替换原连接"))?;
            slot.label.clone_from(&new.label);
            ws.show_file_message(tr("连接已更新").into(), cx);
            return Ok(true);
        }
        if identity != SshIdentity::System && user.is_empty() {
            return Err(tr("请输入用户名"));
        }
        if identity == SshIdentity::Password && secret.is_empty() {
            return Err(tr("请输入登录密码"));
        }
        if let SshIdentity::PrivateKey(path) = &identity
            && !Path::new(path).is_absolute()
        {
            return Err(tr("请选择私钥文件或输入绝对路径"));
        }
        let mut pin = None;
        for p in profiles
            .iter()
            .chain(previous)
            .filter(|p| p.file_service && loc.same_ssh_host(&p.endpoint))
        {
            if let Some(ssh) = &p.ssh {
                if pin.is_some_and(|s| s != &ssh.host_key) {
                    return Err(tr(
                        "主机密钥已变化或已撤销, 已停止连接, 请联系管理员核对指纹",
                    ));
                }
                pin = Some(&ssh.host_key);
            }
        }
        let host_key = if let Some(pin) = pin {
            pin.clone()
        } else {
            let candidate = self
                .candidate
                .borrow()
                .as_ref()
                .filter(|(a, _)| a == &raw)
                .map(|(_, c)| c.key.clone());
            let Some(key) = candidate else {
                self.probe(raw, loc, w, cx);
                return Ok(false);
            };
            if !self.trusted.get() {
                return Err(tr("请先核对并确认主机指纹"));
            }
            key
        };
        let loc = loc
            .with_ssh(SshOptions { identity, host_key }, secret.to_string())
            .map_err(|_| tr("请检查用户名, 密码或私钥路径"))?;
        let c = Connection::named_files(loc, &name, remember).map_err(|_| invalid)?;
        if let Some(p) = old {
            let c = c.reuse_file_profile(p);
            if c.profile() == p {
                ws.list_bucket(id, c, String::new(), false, cx)
            } else {
                ws.replace_connection(id, p.clone(), c, false, cx)
            }
        } else {
            ws.list_bucket(id, c, String::new(), save, cx)
        }
        Ok(true)
    }
}

impl Workspace {
    pub(super) fn sftp_form(
        &self,
        id: PaneId,
        previous: Option<BucketProfile>,
        editing: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let serial = self.pane(id).tab().id;
        let owner = cx.weak_entity();
        let p = self.palette;
        let old = previous.as_ref();
        let (mode, path) = match old.and_then(|p| p.ssh.as_ref()).map(|s| &s.identity) {
            Some(SshIdentity::Password) => (1, String::new()),
            Some(SshIdentity::PrivateKey(path)) => (2, path.clone()),
            _ => (0, String::new()),
        };
        let mut input = |value: String, hint: &'static str, masked: bool| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(value)
                    .placeholder(hint)
                    .masked(masked)
            })
        };
        let form = Rc::new(Form {
            address: input(
                old.map(|p| address_text(&p.endpoint).to_owned())
                    .unwrap_or_default(),
                "192.168.1.1:22",
                false,
            ),
            label: input(
                old.map(|p| p.label.clone()).unwrap_or_default(),
                tr("连接名称 (留空使用主机名)"),
                false,
            ),
            user: input(String::new(), tr("用户名"), false),
            key: input(path, tr("私钥文件路径"), false),
            password: input(String::new(), tr("登录密码"), true),
            phrase: input(String::new(), tr("私钥口令 (可选)"), true),
            mode: Cell::new(mode),
            save: Cell::new(old.is_some_and(|p| !p.id.is_empty())),
            remember: Cell::new(old.is_some_and(|p| p.remembered)),
            busy: Cell::new(false),
            error: Cell::new(None),
            candidate: RefCell::new(None),
            trusted: Cell::new(false),
        });
        let initial = if editing {
            form.label.clone()
        } else if old.is_some() {
            form.user.clone()
        } else {
            form.address.clone()
        };
        let title = crate::operations::dialog_drag::DialogDrag::named("sftp-connect", true, cx);
        w.open_dialog(cx, move |d, w, cx| {
            let f = form.clone();
            let mode = RadioGroup::horizontal("sftp-auth")
                .children([tr("系统密钥"), tr("密码"), tr("指定私钥")])
                .selected_index(Some(f.mode.get()))
                .on_click(move |i, w, _| {
                    f.mode.set(*i);
                    f.error.set(None);
                    w.refresh()
                });
            let pick = form.key.clone();
            let browse = Button::new("ssh-key-file")
                .small()
                .outline()
                .label(tr("浏览..."))
                .on_click(move |_, w, cx| {
                    let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(tr("选择私钥文件").into()),
                    });
                    let input = pick.clone();
                    w.spawn(cx, async move |cx| {
                        if let Ok(Ok(Some(paths))) = prompt.await
                            && let Some(path) = paths.first().and_then(|p| p.to_str())
                        {
                            let _ =
                                input.update_in(cx, |s, w, cx| s.set_value(path.to_owned(), w, cx));
                        }
                    })
                    .detach()
                });
            let options = div()
                .flex()
                .items_center()
                .gap_3()
                .when(!old_saved(&previous), |d| {
                    let f = form.clone();
                    d.child(
                        Checkbox::new("sftp-save")
                            .label(tr("保存连接"))
                            .checked(f.save.get())
                            .on_click(move |v, w, _| {
                                f.save.set(*v);
                                if !*v {
                                    f.remember.set(false)
                                }
                                w.refresh()
                            }),
                    )
                })
                .child({
                    let f = form.clone();
                    Checkbox::new("sftp-remember")
                        .label(tr("记住登录信息"))
                        .checked(f.remember.get())
                        .on_click(move |v, w, _| {
                            f.remember.set(*v);
                            if *v {
                                f.save.set(true)
                            }
                            w.refresh()
                        })
                });
            let mut fields = div()
                .id("sftp-fields")
                .flex()
                .flex_col()
                .gap_2()
                .max_h(px(437.))
                .overflow_y_scroll()
                .child(Input::new(&form.address))
                .child(Input::new(&form.label))
                .child(mode)
                .child(Input::new(&form.user))
                .when(form.mode.get() == 1, |d| {
                    d.child(Input::new(&form.password))
                })
                .when(form.mode.get() == 2, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(Input::new(&form.key)))
                            .child(browse),
                    )
                    .child(Input::new(&form.phrase))
                })
                .child(options);
            if let Some((_, info)) = form
                .candidate
                .borrow()
                .as_ref()
                .filter(|(a, _)| a == form.address.read(cx).value().trim())
            {
                let f = form.clone();
                fields = fields
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .whitespace_normal()
                            .child(format!(
                                "{}  {}\n{}",
                                tr("首次连接, 请向管理员核对指纹"),
                                info.address,
                                info.fingerprint
                            )),
                    )
                    .child(
                        Checkbox::new("trust-host")
                            .checked(f.trusted.get())
                            .label(tr("已核对指纹, 信任此主机"))
                            .on_click(move |v, w, _| {
                                f.trusted.set(*v);
                                f.error.set(None);
                                w.refresh()
                            }),
                    );
            }
            let hint = if form.busy.get() {
                tr("正在读取主机指纹...")
            } else if editing {
                tr("仅改名时登录信息留空, 原凭据保持不变")
            } else if form.remember.get() {
                if cfg!(windows) {
                    tr("登录信息保存在 Windows 凭据管理器, 私钥只记录路径")
                } else {
                    tr("登录信息保存在 macOS 钥匙串, 私钥只记录路径")
                }
            } else {
                tr("登录信息仅本次使用, 保存连接时私钥只记录路径")
            };
            fields = fields.child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .whitespace_normal()
                    .text_color(if form.error.get().is_some() {
                        p.error
                    } else {
                        p.muted
                    })
                    .child(form.error.get().unwrap_or(hint)),
            );
            let f = form.clone();
            let previous = previous.clone();
            let owner = owner.clone();
            title
                .standard(
                    d,
                    w,
                    tr("连接 SFTP"),
                    554.,
                    if form.mode.get() == 2 { 571. } else { 521. },
                )
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(if editing { tr("保存") } else { tr("连接") })
                        .cancel_text(tr("取消")),
                )
                .child(fields)
                .on_ok(move |_, w, cx| {
                    owner
                        .update(cx, |ws, cx| {
                            if ws.privacy.active() || ws.pane(id).tab().id != serial {
                                return true;
                            }
                            match f.apply(ws, id, previous.as_ref(), editing, w, cx) {
                                Ok(close) => close,
                                Err(message) => {
                                    f.error.set(Some(message));
                                    w.refresh();
                                    false
                                }
                            }
                        })
                        .unwrap_or(true)
                })
        });
        w.on_next_frame(move |w, cx| initial.update(cx, |s, cx| s.focus(w, cx)));
    }
}
fn old_saved(previous: &Option<BucketProfile>) -> bool {
    previous.as_ref().is_some_and(|p| !p.id.is_empty())
}

#[test]
fn compact_sftp_addresses_round_trip_without_changing_the_saved_endpoint() {
    for (endpoint, display) in [
        ("sftp://192.168.1.1:22/", "192.168.1.1:22"),
        ("sftp://host/", "host"),
        ("sftp://[::1]:2222/", "[::1]:2222"),
        ("sftp://host:2200/files%20here/", "host:2200/files%20here/"),
    ] {
        assert_eq!(address_text(endpoint), display);
        let loc = Location::parse(&format!("sftp://{display}"), "", String::new()).unwrap();
        assert_eq!(Connection::files(loc).unwrap().profile().endpoint, endpoint);
    }
}
