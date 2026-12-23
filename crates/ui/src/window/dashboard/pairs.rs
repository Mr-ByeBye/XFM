use super::*;
use crate::operations::dialog_drag::DialogDrag;
use gpui_component::{
    WindowExt,
    dialog::DialogButtonProps,
    input::{Input, InputState},
};
impl Workspace {
    fn pair_text(&self, t: &HomeTarget) -> String {
        match t {
            HomeTarget::Folder(path) => path.display().to_string(),
            HomeTarget::Bucket(key) => self
                .desktop
                .bucket_profiles
                .iter()
                .find(|b| &b.id == key)
                .map_or_else(
                    || tr("连接已移除").into(),
                    |b| {
                        if b.bucket.is_empty() {
                            return format!("@{}", b.label);
                        }
                        format!(
                            "@{} / {}{}",
                            b.label,
                            b.bucket,
                            if b.prefix.is_empty() {
                                String::new()
                            } else {
                                format!("/{}", b.prefix)
                            }
                        )
                    },
                ),
        }
    }
    pub(super) fn pair_grid(&self, width: f32, limit: usize, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut rows = grid();
        for (i, pair) in self
            .desktop
            .dashboard
            .pairs
            .iter()
            .take(limit)
            .cloned()
            .enumerate()
        {
            let owner = cx.weak_entity();
            let edit = pair.clone();
            let run = pair.clone();
            let line = |label: &'static str, t: &HomeTarget| {
                let text = self.pair_text(t);
                let symbol = match t {
                    HomeTarget::Bucket(_) => "cloud",
                    HomeTarget::Folder(path)
                        if self.browser.places.iter().any(|v| {
                            v.drive_kind == Some(xfm_platform::DriveKind::Network)
                                && path.starts_with(&v.path)
                        }) =>
                    {
                        "disk"
                    }
                    _ => "folder",
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(23.))
                    .child(div().text_color(p.muted).child(tr(label)))
                    .child(icon(symbol).size(px(16.)))
                    .child(div().truncate().child(text))
            };
            let hint = format!(
                "{}\n{}",
                self.pair_text(&pair.left),
                self.pair_text(&pair.right)
            );
            rows = rows.child(
                div()
                    .flex()
                    .items_start()
                    .w(cell(width, 250., 3))
                    .rounded(theme::RADIUS)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.header)
                    .hover(|d| d.border_color(p.accent))
                    .p_2()
                    .child(
                        div()
                            .id(("pair-open", i))
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .h(px(25.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(icon("dual").size(px(18.)).text_color(p.accent))
                                    .child(div().truncate().child(pair.name.clone())),
                            )
                            .child(line(if self.stacked { "上" } else { "左" }, &pair.left))
                            .child(line(if self.stacked { "下" } else { "右" }, &pair.right))
                            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                            .on_click(cx.listener(move |ws, _, w, cx| ws.open_pair(&run, w, cx))),
                    )
                    .child(tool(("pair-options", i), "menu-more", None).dropdown_menu(
                        move |m, _, _| {
                            let target = owner.clone();
                            let original = edit.clone();
                            let remove = edit.clone();
                            let first = edit.clone();
                            m.item(
                                PopupMenuItem::new(tr("编辑组合")).on_click(move |_, w, cx| {
                                    let _ = target.update(cx, |ws, cx| {
                                        if ws.desktop.dashboard.pairs.get(i) == Some(&original) {
                                            ws.edit_pair(Some(i), w, cx)
                                        }
                                    });
                                }),
                            )
                            .item(item(&owner, tr("置顶"), false, move |h| {
                                if h.pairs.get(i) == Some(&first) {
                                    let v = h.pairs.remove(i);
                                    h.pairs.insert(0, v)
                                }
                            }))
                            .item(item(
                                &owner,
                                tr("移除组合"),
                                false,
                                move |h| {
                                    if h.pairs.get(i) == Some(&remove) {
                                        h.pairs.remove(i);
                                    }
                                },
                            ))
                        },
                    )),
            );
        }
        rows.child(
            add("home-add", "添加组合")
                .on_click(cx.listener(|ws, _, w, cx| ws.edit_pair(None, w, cx))),
        )
    }
    fn open_pair(&mut self, pair: &FolderPair, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || self.operations.rename_recognizes_click() {
            return;
        }
        let mut plans = Vec::new();
        for (id, t) in [(PaneId::Left, &pair.left), (PaneId::Right, &pair.right)] {
            match t {
                HomeTarget::Folder(path) if path.is_absolute() => {
                    plans.push((id, path.clone(), None))
                }
                HomeTarget::Bucket(key) => {
                    let Some(profile) = self
                        .desktop
                        .bucket_profiles
                        .iter()
                        .find(|b| &b.id == key)
                        .cloned()
                    else {
                        return self.show_file_error(tr("连接已移除").into(), cx);
                    };
                    plans.push((id, PathBuf::from(xfm_core::NETWORK), Some(profile)))
                }
                _ => return,
            }
        }
        self.reset_dual_tools();
        self.set_dual_layout(true, w, cx);
        for (id, path, _) in &plans {
            self.new_tab_at(*id, path.clone(), w, cx)
        }
        self.activate_pane(PaneId::Left, w, cx);
        for (id, _, profile) in plans {
            if let Some(profile) = profile {
                self.reconnect_bucket(id, profile, w, cx)
            }
        }
    }
    pub(super) fn edit_pair(&self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let old = index
            .and_then(|i| self.desktop.dashboard.pairs.get(i))
            .cloned();
        let labels = self
            .desktop
            .bucket_profiles
            .iter()
            .map(|p| {
                (
                    self.pair_text(&HomeTarget::Bucket(p.id.clone())),
                    p.id.clone(),
                )
            })
            .collect::<Vec<_>>();
        let mut states = Vec::new();
        for (i, id) in [PaneId::Left, PaneId::Right].into_iter().enumerate() {
            let start = old
                .as_ref()
                .map(|v| self.pair_text(if i == 0 { &v.left } else { &v.right }))
                .or_else(|| {
                    std::iter::once(self.pane(id).tab())
                        .chain(self.pane(id).tabs.iter().rev())
                        .find(|t| t.path().is_absolute())
                        .map(|t| t.path().display().to_string())
                })
                .unwrap_or_default();
            states.push(cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(tr("文件夹路径"))
                    .default_value(start)
            }));
        }
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("组合名称"))
                .default_value(old.as_ref().map(|v| v.name.clone()).unwrap_or_default())
        });
        let focus = name.clone();
        let owner = cx.weak_entity();
        let drag = DialogDrag::named("home-pair", true, cx);
        let error = std::rc::Rc::new(std::cell::Cell::new(None::<&'static str>));
        let stacked = self.stacked;
        w.open_dialog(cx, move |d, w, _cx| {
            let mut d = drag
                .standard(
                    d,
                    w,
                    tr(if index.is_some() {
                        "编辑组合"
                    } else {
                        "添加组合"
                    }),
                    560.,
                    326.,
                )
                .confirm()
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("保存"))
                        .cancel_text(tr("取消")),
                )
                .child(Input::new(&name));
            for (i, state) in states.iter().enumerate() {
                let input = state.clone();
                let pick = state.clone();
                let choices = labels.clone();
                let owner = owner.clone();
                let mut row = div()
                    .mt_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(tr(if stacked {
                        ["上", "下"][i]
                    } else {
                        ["左", "右"][i]
                    }))
                    .child(div().flex_1().min_w_0().child(Input::new(state)))
                    .child(
                        tool(("choose-folder", i), "folder", Some(tr("选择文件夹"))).on_click(
                            move |_, w, cx| {
                                let _ = owner.update(cx, |_, cx| {
                                    let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
                                        files: false,
                                        directories: true,
                                        multiple: false,
                                        prompt: None,
                                    });
                                    let state = pick.clone();
                                    cx.spawn_in(w, async move |weak, cx| {
                                        if let Ok(Ok(Some(paths))) = picker.await
                                            && let Some(path) = paths.first()
                                        {
                                            let _ = weak.update_in(cx, |ws, w, cx| {
                                                if !ws.privacy.active() {
                                                    state.update(cx, |s, cx| {
                                                        s.set_value(
                                                            path.display().to_string(),
                                                            w,
                                                            cx,
                                                        )
                                                    })
                                                }
                                            });
                                        }
                                    })
                                    .detach();
                                });
                            },
                        ),
                    );
                if !choices.is_empty() {
                    row = row.child(tool(("choose-cloud", i), "cloud", None).dropdown_menu(
                        move |mut m, _, _| {
                            for (label, _) in &choices {
                                let v = label.clone();
                                let input = input.clone();
                                m = m.item(PopupMenuItem::new(label.clone()).on_click(
                                    move |_, w, cx| {
                                        input.update(cx, |s, cx| s.set_value(v.clone(), w, cx))
                                    },
                                ))
                            }
                            m
                        },
                    ))
                }
                d = d.child(row);
            }
            let owner = owner.clone();
            let name = name.clone();
            let states = states.clone();
            let choices = labels.clone();
            let error = error.clone();
            let old = old.clone();
            d.child(
                div().mt_2().text_sm().child(tr(error
                    .get()
                    .unwrap_or("支持本地目录, 网络驱动器和一个已保存的 S3 连接"))),
            )
            .on_ok(move |_, w, cx| {
                let name = name.read(cx).value().trim().to_string();
                let parse = |i: usize| {
                    let value = states[i].read(cx).value();
                    let text = value.trim();
                    let mut found = choices.iter().filter(|(label, _)| label == text);
                    if let Some((_, key)) = found.next() {
                        return found
                            .next()
                            .is_none()
                            .then(|| HomeTarget::Bucket(key.clone()));
                    }
                    let path = PathBuf::from(text);
                    path.is_absolute().then_some(HomeTarget::Folder(path))
                };
                let fail = |msg, w: &mut Window| {
                    error.set(Some(msg));
                    w.refresh();
                    false
                };
                let (Some(left), Some(right)) = (parse(0), parse(1)) else {
                    return fail("请选择两个有效位置", w);
                };
                if matches!(
                    (&left, &right),
                    (HomeTarget::Bucket(_), HomeTarget::Bucket(_))
                ) {
                    return fail("每个组合最多添加一个 S3 连接", w);
                }
                owner
                    .update(cx, |ws, cx| {
                        if ws.privacy.active() {
                            return false;
                        }
                        let pairs = &mut ws.desktop.dashboard.pairs;
                        if name.is_empty()
                            || name.chars().count() > 64
                            || pairs
                                .iter()
                                .enumerate()
                                .any(|(i, p)| Some(i) != index && p.name == name)
                        {
                            return fail("请输入不重复的组合名称, 最多 64 个字符", w);
                        }
                        let pair = FolderPair { name, left, right };
                        if let Some(i) = index {
                            if pairs.get(i) != old.as_ref() {
                                return false;
                            }
                            pairs[i] = pair
                        } else if pairs.len() < 32 {
                            pairs.insert(0, pair)
                        } else {
                            return fail("最多保存 32 个组合", w);
                        }
                        ws.remember(w);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
            })
        });
        w.on_next_frame(move |w, cx| focus.update(cx, |i, cx| i.focus(w, cx)));
    }
}
