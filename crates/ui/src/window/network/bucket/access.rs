use super::*;
use crate::{
    operations::dialog_drag::DialogDrag,
    preview::{Origin, StationSource},
};
use gpui_component::{WindowExt, dialog::DialogButtonProps};
use object::cache::{self, Policy};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Action {
    Open,
    With,
    Preview,
}

pub(super) fn picture(path: &Path) -> bool {
    matches!(
        suffix(path).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "tif" | "tiff" | "webp" | "bmp" | "avif" | "ico"
    )
}
fn suffix(path: &Path) -> String {
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

// 只有常用数据类型可以交给外部程序. 不自动打开脚本, 快捷方式, 安装包或活动网页.
pub(super) fn allowed(path: &Path) -> bool {
    !path
        .as_os_str()
        .to_string_lossy()
        .contains(['\u{202e}', '\u{202d}', '\u{2066}', '\u{2067}', '\u{2068}'])
        && (picture(path)
            || matches!(
                suffix(path).as_str(),
                "pdf"
                    | "txt"
                    | "md"
                    | "json"
                    | "log"
                    | "csv"
                    | "tsv"
                    | "docx"
                    | "xlsx"
                    | "pptx"
                    | "doc"
                    | "xls"
                    | "ppt"
                    | "odt"
                    | "ods"
                    | "rtf"
                    | "mp3"
                    | "m4a"
                    | "wav"
                    | "flac"
                    | "ogg"
                    | "aac"
                    | "opus"
                    | "mp4"
                    | "mov"
                    | "mkv"
                    | "avi"
                    | "wmv"
                    | "webm"
                    | "m4v"
            ))
}
fn access_error(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::AlreadyExists => tr("缓存副本已被修改, 已保留, 请另行下载"),
        io::ErrorKind::StorageFull | io::ErrorKind::FileTooLarge => {
            tr("缓存空间不足, 请改用下载或调整缓存上限")
        }
        _ => failure(error),
    }
}

impl Workspace {
    pub(super) fn cache_policy(&self) -> Policy {
        Policy {
            mib: self.desktop.object_cache_mib,
            days: self.desktop.object_cache_days,
        }
    }

    pub(super) fn cache_menu(&self, id: PaneId, cx: &Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        let policy = self.cache_policy();
        crate::window::tool(("object-cache", id.index()), "cache", Some(tr("缓存管理")))
            .dropdown_menu(move |menu, w, cx| {
                let sizes = owner.clone();
                let ages = owner.clone();
                let mut menu = menu
                    .submenu(
                        format!("{}   {} MiB", tr("容量上限"), policy.mib),
                        w,
                        cx,
                        move |mut menu, _, _| {
                            for n in [256, 1024, 4096] {
                                let owner = sizes.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{n} MiB"))
                                        .checked(policy.mib == n)
                                        .on_click(move |_, w, cx| {
                                            let _ = owner.update(cx, |ws, cx| {
                                                ws.desktop.object_cache_mib = n;
                                                ws.remember(w);
                                                ws.trim_object_cache(false, cx);
                                            });
                                        }),
                                );
                            }
                            menu
                        },
                    )
                    .submenu(
                        format!("{}   {} {}", tr("保留时间"), policy.days, tr("天")),
                        w,
                        cx,
                        move |mut menu, _, _| {
                            for n in [1, 7, 30] {
                                let owner = ages.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{n} {}", tr("天")))
                                        .checked(policy.days == n)
                                        .on_click(move |_, w, cx| {
                                            let _ = owner.update(cx, |ws, cx| {
                                                ws.desktop.object_cache_days = n;
                                                ws.remember(w);
                                                ws.trim_object_cache(false, cx);
                                            });
                                        }),
                                );
                            }
                            menu
                        },
                    );
                for (clear, label) in [(false, "查看缓存占用"), (true, "清理未修改的缓存副本")]
                {
                    let owner = owner.clone();
                    menu = menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |ws, cx| ws.trim_object_cache(clear, cx));
                    }));
                }
                menu
            })
    }

    fn trim_object_cache(&self, clear: bool, cx: &mut Context<Self>) {
        let policy = self.cache_policy();
        let task = cx.background_spawn(async move { cache::local()?.clean(policy, clear) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |ws, cx| {
                match result {
                    Ok(bytes) => ws.show_file_message(
                        format!("{}  {}", tr("对象缓存占用"), xfm_core::format_size(bytes)),
                        cx,
                    ),
                    Err(e) => ws.show_file_error(access_error(&e).into(), cx),
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn access_object(
        &mut self,
        id: PaneId,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active()
            || w.has_active_dialog(cx)
            || (action == Action::Preview && !self.desktop.quick_preview)
        {
            return;
        }
        let Some(item) = self
            .pane(id)
            .tab()
            .network
            .bucket
            .as_ref()
            .and_then(Panel::selected_item)
            .cloned()
        else {
            return;
        };
        if item.folder {
            return;
        }
        if item.requires_mapping() || !allowed(Path::new(&item.name)) || !item.downloadable() {
            if action == Action::Open && item.downloadable() {
                self.choose_download(id, cx);
            } else {
                self.show_file_error(tr("此类型仅支持手动下载").into(), cx);
            }
            return;
        }
        if item.size <= 100 * 1024 * 1024 {
            return self.fetch_object(id, item, action, w, cx);
        }
        let drag = DialogDrag::named("large-bucket-object", true, cx);
        let owner = cx.weak_entity();
        w.open_dialog(cx, move |d, w, _| {
            let item = item.clone();
            let weak = owner.clone();
            drag.standard(d, w, tr("打开大文件"), 480., 210.)
                .confirm()
                .keyboard(false)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(tr("继续"))
                        .cancel_text(tr("取消")),
                )
                .child(div().truncate().child(item.name.clone()))
                .child(format!(
                    "{}  {}",
                    tr("缓存未命中时将下载完整文件"),
                    xfm_core::format_size(item.size)
                ))
                .on_ok(move |_, w, cx| {
                    let _ = weak.update(cx, |ws, cx| {
                        ws.fetch_object(id, item.clone(), action, w, cx)
                    });
                    true
                })
        });
    }

    fn fetch_object(
        &mut self,
        id: PaneId,
        item: Object,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        if self.privacy.active()
            || tab.network.bucket.as_ref().and_then(Panel::selected_item) != Some(&item)
        {
            return;
        }
        let serial = tab.id;
        let policy = self.cache_policy();
        let page = &mut self.panes[id.index()].tab_mut().network;
        let Some(panel) = page.bucket.as_mut() else {
            return;
        };
        let connection = panel.connection.clone();
        let ticket = Arc::new(());
        page.loading = Some(ticket.clone());
        let job = Progress::default();
        panel.opening = Some(job.clone());
        panel.tiles.cancel();
        let api = self.browser.platform.clone();
        let task = cx.background_spawn(async move {
            let copy = cache::local()?.get(&connection, &item, policy, &job)?;
            let (_, stamp) = xfm_filesystem::preview::local_text(api.as_ref(), &copy.file.path)?;
            Ok::<_, io::Error>((copy, stamp.id))
        });
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                let Some(page) = ws.pending_network(&ticket) else {
                    return;
                };
                page.loading = None;
                let Some(panel) = page.bucket.as_mut() else {
                    return;
                };
                let cancelled = panel.opening.take().is_none_or(|job| job.is_cancelled());
                cx.notify();
                if cancelled
                    || ws.privacy.active()
                    || ws.pane(id).tab().id != serial
                    || ws.file_target() != id
                    || w.has_active_dialog(cx)
                {
                    return;
                }
                let (copy, identity) = match result {
                    Ok(v) => v,
                    Err(e) => {
                        ws.show_file_error(access_error(&e).into(), cx);
                        return;
                    }
                };
                if action == Action::Preview {
                    ws.preview_entry(
                        copy.file,
                        Origin::Station(StationSource::Path(identity)),
                        None,
                        w,
                        cx,
                    );
                    return;
                }
                #[cfg(windows)]
                let Some(hwnd) = crate::title_bar::native_handle(w) else {
                    return;
                };
                let api = ws.browser.platform.clone();
                #[cfg(target_os = "macos")]
                let application = (action == Action::With).then(|| {
                    cx.prompt_for_paths(gpui::PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(tr("选择应用程序").into()),
                    })
                });
                let task = cx.background_spawn(async move {
                    let path = &copy.file.path;
                    #[cfg(windows)]
                    let result = if action == Action::With {
                        api.file_dialog(hwnd, path, xfm_platform::FileDialog::OpenWith)
                    } else {
                        api.open(path)
                    };
                    #[cfg(target_os = "macos")]
                    let result = if let Some(prompt) = application {
                        match prompt.await {
                            Ok(Ok(Some(paths)))
                                if paths.first().is_some_and(|app| api.is_application(app)) =>
                            {
                                api.mac_open_with(path, &paths[0])
                            }
                            Ok(Ok(None)) => Err(io::ErrorKind::Interrupted.into()),
                            _ => Err(io::ErrorKind::InvalidInput.into()),
                        }
                    } else {
                        api.open(path)
                    };
                    drop(copy);
                    result
                });
                cx.spawn(async move |weak, cx| {
                    let result = task.await;
                    let _ = weak.update(cx, |ws, cx| match result {
                        Ok(()) => {
                            ws.show_file_message(tr("已打开本地副本, 修改不会上传").into(), cx)
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => ws.show_file_error(
                            tr("无法打开本地副本, 请尝试打开方式或下载").into(),
                            cx,
                        ),
                    });
                })
                .detach();
            });
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_download_for_active_and_misleading_names() {
        for bad in [
            "a.exe",
            "a.bat",
            "a.url",
            "a.png.lnk",
            "a.html",
            "a.svg",
            "a.xlsm",
            "a.ps1",
            "a\u{202e}exe.jpg",
            "a.pdf.scr",
        ] {
            assert!(!allowed(Path::new(bad)));
        }
        for good in ["中文.JPEG", "a.Pdf", "a.docx", "a.wav", "two spaces.mp4"] {
            assert!(allowed(Path::new(good)));
        }
    }
}
