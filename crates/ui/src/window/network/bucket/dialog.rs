use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    WindowExt,
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    input::{Input, InputState},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Preset {
    R2,
    Amazon,
    Minio,
    Custom,
}
impl Preset {
    const ALL: [Self; 4] = [Self::R2, Self::Amazon, Self::Minio, Self::Custom];
    fn label(self) -> &'static str {
        match self {
            Self::R2 => "Cloudflare R2",
            Self::Amazon => "Amazon S3",
            Self::Minio => "MinIO",
            Self::Custom => tr("自定义 S3"),
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Self::R2 => "请使用 R2 的 S3 密钥, 修改文件需要对象读写权限",
            Self::Amazon => "根据区域自动填写 AWS 端点, 默认使用虚拟主机式寻址",
            Self::Minio => "填写 MinIO 的 HTTPS API 地址, 不使用控制台地址",
            Self::Custom => "仅 HTTPS, 默认路径式寻址, 不读取系统 AWS 配置",
        }
    }
}

fn amazon_endpoint(region: &str) -> Option<String> {
    let region = region.trim();
    if !(3..=64).contains(&region.len())
        || !region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || region.starts_with('-')
        || region.ends_with('-')
    {
        return None;
    }
    let suffix = if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    };
    Some(format!("https://s3.{region}.{suffix}"))
}

#[derive(Clone, Copy)]
struct Options {
    preset: Preset,
    save: bool,
    remember: bool,
    host: bool,
    read_only: bool,
    verify: bool,
    error: Option<&'static str>,
}

// 表单为替换连接生成新 ID. 只有名称可在原 ID 上直接修改.
fn name_only(
    old: &BucketProfile,
    draft: &BucketProfile,
    verify: bool,
    credentials_empty: bool,
) -> bool {
    if verify || !credentials_empty {
        return false;
    }
    let mut expected = old.clone();
    expected.label.clone_from(&draft.label);
    expected.id.clone_from(&draft.id);
    expected == *draft
}

fn field(label: &'static str, state: &Entity<InputState>, locked: bool) -> Div {
    div()
        .flex()
        .gap_2()
        .items_center()
        .child(div().w(px(138.)).flex_none().child(label))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(state).disabled(locked)),
        )
}

impl Workspace {
    pub(super) fn bucket_dialog(
        &self,
        id: PaneId,
        profile: BucketProfile,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bucket_form(id, profile, false, w, cx);
    }
    pub(super) fn bucket_form(
        &self,
        id: PaneId,
        profile: BucketProfile,
        editing: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if profile.file_service && profile.bucket == "SFTP" {
            return self.sftp_form(id, Some(profile), editing, w, cx);
        }
        if profile.file_service {
            let scheme = if profile.ftp.is_some() {
                "ftps://"
            } else {
                "https://"
            };
            return self.remote_profile_form(id, scheme, Some(profile), w, cx);
        }
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        let owner = cx.weak_entity();
        let serial = self.pane(id).tab().id;
        let r2 = profile.r2;
        let saved = !editing && !profile.id.is_empty();
        let session = (!profile.id.is_empty()).then(|| super::sessions::session(&profile.id, cx));
        let drag = DialogDrag::named("bucket-login", true, cx);
        let caption = if editing {
            tr("编辑连接")
        } else if saved && r2 {
            tr("连接 Cloudflare R2")
        } else {
            tr("连接 S3 兼容存储")
        };
        let mut make = |text: &str, hint: &'static str, secure: bool| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(text.to_owned())
                    .placeholder(hint)
                    .masked(secure)
            })
        };
        let name = make(&profile.label, tr("留空使用桶名或端点"), false);
        let r2_address = make(
            &profile.endpoint,
            tr("账号 ID 或完整 R2 S3 API 地址"),
            false,
        );
        let custom_address = make(&profile.endpoint, "https://s3.example.com", false);
        let minio_address = make("", "https://minio.example.com:9000", false);
        let region = make(
            if !saved && profile.region.is_empty() {
                "us-east-1"
            } else {
                &profile.region
            },
            "us-east-1",
            false,
        );
        let bucket = make(&profile.bucket, tr("留空列出存储桶"), false);
        let prefix = make(&profile.prefix, tr("可选, 例如 photos/2026/"), false);
        let access = make("", "Access Key ID", true);
        let secret = make("", "Secret Access Key", true);
        let token = make("", tr("仅临时凭据需要, 不保存"), true);
        let initial = if editing {
            name.clone()
        } else if saved {
            access.clone()
        } else if r2 {
            r2_address.clone()
        } else {
            custom_address.clone()
        };
        let p = self.palette;
        let options = std::rc::Rc::new(std::cell::Cell::new(Options {
            preset: if r2 { Preset::R2 } else { Preset::Custom },
            save: editing,
            remember: editing && profile.remembered,
            host: profile.virtual_host,
            read_only: profile.read_only,
            verify: false,
            error: None,
        }));
        w.open_dialog(cx, move |d, w, _| {
            let opts = options.get();
            let r2 = opts.preset == Preset::R2;
            let amazon = opts.preset == Preset::Amazon;
            let endpoint = match opts.preset {
                Preset::R2 => r2_address.clone(),
                Preset::Minio => minio_address.clone(),
                _ => custom_address.clone(),
            };
            let presets = div()
                .flex()
                .items_center()
                .flex_none()
                .gap_1()
                .mb_1()
                .children(Preset::ALL.into_iter().map(|preset| {
                    let options = options.clone();
                    let selected = opts.preset == preset;
                    let focus = match preset {
                        Preset::R2 => r2_address.clone(),
                        Preset::Amazon => region.clone(),
                        Preset::Minio => minio_address.clone(),
                        Preset::Custom => custom_address.clone(),
                    };
                    let credentials = [access.clone(), secret.clone(), token.clone()];
                    let region = region.clone();
                    div()
                        .id(("s3-preset", preset as usize))
                        .min_w_0()
                        .flex_1()
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(if selected { p.accent } else { p.border })
                        .bg(if selected { p.selected } else { p.alternate })
                        .when(!selected, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(p.hover).border_color(p.accent))
                        })
                        .child(div().truncate().child(preset.label()))
                        .on_click(move |_, w, cx| {
                            if options.get().preset == preset {
                                return;
                            }
                            // 切换服务时不携带上一服务的凭据.
                            for field in &credentials {
                                field.update(cx, |s, cx| s.set_value("", w, cx));
                            }
                            region.update(cx, |s, cx| s.set_value("us-east-1", w, cx));
                            options.set(Options {
                                preset,
                                remember: false,
                                host: preset == Preset::Amazon,
                                verify: false,
                                error: None,
                                ..options.get()
                            });
                            focus.update(cx, |s, cx| s.focus(w, cx));
                            w.refresh();
                        })
                }));
            let toggle =
                |id: &'static str, text: &'static str, value: bool, set: fn(&mut Options, bool)| {
                    let options = options.clone();
                    Checkbox::new(id)
                        .label(tr(text))
                        .checked(value)
                        .on_click(move |v, w, _| {
                            let mut opts = options.get();
                            set(&mut opts, *v);
                            opts.error = None;
                            options.set(opts);
                            w.refresh();
                        })
                };
            let fields = div()
                .id("bucket-fields")
                .max_h(px(36.
                    + if saved {
                        454.
                    } else if r2 || amazon {
                        434.
                    } else {
                        498.
                    }))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .text_size(theme::BODY_TEXT)
                .when(!saved, |d| d.child(presets))
                .when(!amazon, |d| {
                    d.child(field(
                        if r2 { "Account ID / URL" } else { "Endpoint" },
                        &endpoint,
                        saved,
                    ))
                })
                .when(!r2, |d| d.child(field("Region", &region, saved)))
                .child(field("Bucket", &bucket, saved))
                .child(field(tr("目录前缀"), &prefix, saved))
                .child(field("Access Key ID", &access, false))
                .child(field("Secret Access Key", &secret, false))
                .child(field("Session Token", &token, false))
                .when(!saved, |d| d.child(field(tr("连接名称"), &name, false)))
                .when(!saved && !r2, |d| {
                    d.child(toggle(
                        "virtual-host",
                        "虚拟主机式寻址",
                        opts.host,
                        |o, v| o.host = v,
                    ))
                })
                .when(!saved, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .when(!editing, |d| {
                                d.child(toggle("save-bucket", "保存连接", opts.save, |o, v| {
                                    o.save = v;
                                    if !v {
                                        o.remember = false;
                                    }
                                }))
                            })
                            .child(toggle(
                                "save-keys",
                                if cfg!(target_os = "macos") {
                                    "在 macOS 钥匙串记住密钥"
                                } else {
                                    "在 Windows 凭据管理器记住密钥"
                                },
                                opts.remember,
                                |o, v| {
                                    o.remember = v;
                                    if v {
                                        o.save = true;
                                    }
                                },
                            )),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(toggle(
                            "read-only",
                            "只读模式",
                            opts.read_only,
                            |o, v| {
                                o.read_only = v;
                                if v {
                                    o.verify = false;
                                }
                            },
                        ))
                        .when(!opts.read_only, |d| {
                            d.child(toggle(
                                "check-access",
                                "连接时验证写入和删除",
                                opts.verify,
                                |o, v| o.verify = v,
                            ))
                        }),
                )
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .whitespace_normal()
                        .text_color(if opts.error.is_some() {
                            p.error
                        } else {
                            p.muted
                        })
                        .child(tr(opts.error.unwrap_or(if opts.verify {
                            super::permissions::CHECK_HINT
                        } else if editing {
                            "仅改名称时密钥留空, 修改其他设置需重新输入密钥并断开旧会话"
                        } else if opts.read_only {
                            "仅浏览和下载, 禁止通过此连接更改远端内容"
                        } else {
                            opts.preset.hint()
                        }))),
                );
            let owner = owner.clone();
            let options = options.clone();
            let profile = profile.clone();
            let session = session.clone();
            let inputs = [
                name.clone(),
                endpoint.clone(),
                bucket.clone(),
                region.clone(),
                prefix.clone(),
                access.clone(),
                secret.clone(),
                token.clone(),
            ];
            let h = if saved {
                if r2 { 398. } else { 440. }
            } else if r2 {
                512.
            } else if amazon {
                542.
            } else {
                582.
            };
            drag.standard(d, w, caption, 575., h + 42.)
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr(if editing { "保存" } else { "连接" }))
                        .cancel_text(tr("取消")),
                )
                .child(fields)
                .on_ok(move |_, w, cx| {
                    let read = |i: usize| inputs[i].read(cx).value().to_string();
                    let opts = options.get();
                    let report = |text: &'static str, w: &mut Window| {
                        options.set(Options {
                            error: Some(text),
                            ..opts
                        });
                        w.refresh();
                        false
                    };
                    if session
                        .as_ref()
                        .is_some_and(|t| !t.load(std::sync::atomic::Ordering::Acquire))
                    {
                        return report("连接已断开, 请重新打开", w);
                    }
                    if opts.remember && !read(7).is_empty() {
                        return report("临时凭据不能保存, 请取消记住密钥", w);
                    }
                    let p = if saved {
                        BucketProfile {
                            remembered: false,
                            read_only: opts.read_only,
                            ..profile.clone()
                        }
                    } else {
                        BucketProfile {
                            r2,
                            endpoint: if amazon {
                                let Some(endpoint) = amazon_endpoint(&read(3)) else {
                                    return report("请检查 HTTPS 端点, 区域, 桶名和前缀", w);
                                };
                                endpoint
                            } else {
                                read(1)
                            },
                            region: read(3),
                            bucket: read(2),
                            prefix: read(4),
                            label: read(0),
                            virtual_host: opts.host,
                            remembered: opts.remember,
                            read_only: opts.read_only,
                            ..Default::default()
                        }
                    };
                    if p.bucket.trim().is_empty() && !p.prefix.is_empty() {
                        return report("使用前缀时请填写桶名", w);
                    }
                    if p.bucket.trim().is_empty() && opts.verify {
                        return report("请关闭连接时验证, 进入桶后可验证权限", w);
                    }
                    if p.virtual_host && p.bucket.bytes().any(|b| b.is_ascii_uppercase()) {
                        return report("桶名包含大写字母, 请关闭虚拟主机式寻址", w);
                    }
                    let Ok(p) = object::profile(p) else {
                        return report(
                            if r2 {
                                "请检查 32 位账号 ID 或 R2 端点, 桶名和前缀"
                            } else {
                                "请检查 HTTPS 端点, 区域, 桶名和前缀"
                            },
                            w,
                        );
                    };
                    if opts.save
                        && cx.try_global::<Profiles>().is_some_and(|all| {
                            (!editing && all.0.len() >= 32)
                                || all.0.iter().any(|v| {
                                    v.id != profile.id && v.label.eq_ignore_ascii_case(&p.label)
                                })
                        })
                    {
                        return report("连接未保存, 名称重复或已达 32 个连接", w);
                    }
                    if editing
                        && name_only(
                            &profile,
                            &p,
                            opts.verify,
                            inputs[5..]
                                .iter()
                                .all(|input| input.read(cx).value().is_empty()),
                        )
                    {
                        let renamed = owner
                            .update(cx, |ws, cx| {
                                if ws.privacy.active() || ws.pane(id).tab().id != serial {
                                    return false;
                                }
                                let Some(slot) = cx
                                    .global_mut::<Profiles>()
                                    .0
                                    .iter_mut()
                                    .find(|v| **v == profile)
                                else {
                                    return false;
                                };
                                slot.label = p.label;
                                ws.show_file_message(tr("连接已更新").into(), cx);
                                true
                            })
                            .unwrap_or(false);
                        return renamed || report("未替换原连接", w);
                    }
                    let prefix = p.prefix.clone();
                    let Ok(c) = Connection::new(p, read(5), read(6), read(7)) else {
                        return report("请检查 Access Key ID, Secret Access Key 和临时令牌", w);
                    };
                    let _ = owner.update(cx, |ws, cx| {
                        if ws.pane(id).tab().id == serial && !ws.privacy.active() {
                            if editing {
                                return ws.replace_connection(
                                    id,
                                    profile.clone(),
                                    c,
                                    opts.verify,
                                    cx,
                                );
                            }
                            ws.list_bucket(id, c, prefix, opts.save, cx);
                            if let Some(panel) = ws.bucket_mut(id) {
                                panel.verify_on_list = opts.verify && !opts.read_only;
                            }
                        }
                    });
                    true
                })
        });
        w.on_next_frame(move |w, cx| initial.update(cx, |s, cx| s.focus(w, cx)));
    }
}

#[test]
fn rename_keeps_existing_login_only_for_unchanged_settings() {
    for remembered in [false, true] {
        let old = object::profile(BucketProfile {
            r2: true,
            endpoint: "a".repeat(32),
            remembered,
            ..Default::default()
        })
        .unwrap();
        let draft = object::profile(BucketProfile {
            id: String::new(),
            label: "Photos".into(),
            ..old.clone()
        })
        .unwrap();
        assert_ne!(draft.id, old.id);
        assert!(name_only(&old, &draft, false, true));
        assert!(!name_only(&old, &draft, true, true));
        assert!(!name_only(&old, &draft, false, false));
        for changed in [
            BucketProfile {
                bucket: "images".into(),
                ..draft.clone()
            },
            BucketProfile {
                endpoint: "https://other.example.org".into(),
                ..draft.clone()
            },
            BucketProfile {
                remembered: !remembered,
                ..draft.clone()
            },
            BucketProfile {
                read_only: !draft.read_only,
                ..draft.clone()
            },
        ] {
            assert!(!name_only(&old, &changed, false, true));
        }
    }
}

#[test]
fn region_is_one_dns_label_and_selects_the_correct_partition() {
    assert_eq!(
        amazon_endpoint("us-east-1").as_deref(),
        Some("https://s3.us-east-1.amazonaws.com")
    );
    assert_eq!(
        amazon_endpoint("cn-north-1").as_deref(),
        Some("https://s3.cn-north-1.amazonaws.com.cn")
    );
    for bad in ["", "../x", "a.example", "ru@other", "-east-1", "us-east-1/"] {
        assert!(amazon_endpoint(bad).is_none());
    }
}
