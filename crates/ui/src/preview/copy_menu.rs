//! 内容区拥有复制命令, 不向背后的文件列表转发.
use super::*;
use gpui::{Focusable, WeakEntity};
use gpui_component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use std::{io::Read, path::PathBuf};
use xfm_core::tr;
use xfm_filesystem::preview::ClipboardPng;
#[cfg(windows)]
use xfm_preview::album::actions::Source;
#[derive(Clone, Copy, PartialEq)]
enum Export {
    Pixels,
    File,
    Save,
    #[cfg(windows)]
    Drag,
}
enum Data {
    Pixels(clip::Bitmap),
    File(ClipboardPng),
    Saved(Option<xfm_filesystem::Undo>),
    #[cfg(windows)]
    Drag(String, Arc<[u8]>),
}
impl Preview {
    pub(super) fn copy_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &e.keystroke;
        if !(k.modifiers.control || (cfg!(target_os = "macos") && k.modifiers.platform))
            || k.modifiers.alt
            || k.modifiers.shift
        {
            return false;
        }
        match k.key.as_str() {
            "c" if self.image.is_some() && self.pdf.is_none() => self.copy_image(w, cx),
            "c" if self.archive.is_some() => {
                if let Some(a) = &self.archive {
                    if a.has_selection() {
                        self.archive_files(None, false, w, cx);
                        cx.stop_propagation();
                        return true;
                    }
                    use super::archive::ArchiveView;
                    a.copy(cx)
                }
            }
            "a" if self.reader.is_some() => {
                if let Some(r) = &mut self.reader {
                    r.action("全选", cx)
                }
            }
            _ => return false,
        }
        cx.stop_propagation();
        true
    }
    pub(super) fn content_menu<E: ParentElement + Styled + IntoElement + 'static>(
        el: E,
        table: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<E> {
        let viewer = cx.weak_entity();
        el.context_menu(move |mut menu, w, cx| {
            let Ok((serial, selected, live, focus, local, partial)) =
                viewer.read_with(cx, |v, _| {
                    (
                        v.serial,
                        v.reader.as_ref().is_some_and(|r| r.selected()),
                        v.live_text(),
                        v.focus.clone(),
                        !v.device_file() && matches!(v.origin, Origin::List(..)),
                        v.partial_device(),
                    )
                })
            else {
                return menu;
            };
            menu = menu.action_context(focus);
            menu.focus_handle(cx).focus(w);
            let mut labels = if table {
                vec!["复制选中单元格"]
            } else {
                vec![
                    if selected {
                        "复制选中文本"
                    } else if partial {
                        "复制已加载内容"
                    } else {
                        "复制全文"
                    },
                    "全选",
                ]
            };
            if live || table {
                labels.extend([
                    "查找",
                    if table {
                        "定位单元格"
                    } else {
                        "跳转到行"
                    },
                ]);
            }
            if local {
                labels.extend(["复制文件", "复制完整路径"])
            }
            for label in labels {
                let v = viewer.clone();
                if label == "复制文件" {
                    menu = menu.separator()
                }
                menu = menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, win, cx| {
                    let _ = v.update(cx, |this, cx| {
                        if this.serial != serial
                            || win.has_active_dialog(cx)
                            || this
                                .owner
                                .read_with(cx, |o, _| o.privacy.active())
                                .unwrap_or(true)
                        {
                            return;
                        }
                        this.focus.focus(win);
                        match label {
                            "复制选中单元格" => this.copy_cells(win, cx),
                            "查找" | "定位单元格" if table => {
                                this.table_prompt(label != "查找", win, cx)
                            }
                            "查找" | "跳转到行" => this.text_prompt(label != "查找", win, cx),
                            "复制文件" | "复制完整路径" => {
                                if let Some(hwnd) = clip::owner(win)
                                    && let Ok(api) =
                                        this.owner.read_with(cx, |o, _| o.browser.platform.clone())
                                {
                                    let result = if label == "复制文件" {
                                        clip::files(&*api, hwnd, &this.entry.path).map(|_| ())
                                    } else {
                                        clip::path(&*api, hwnd, &this.entry.path, cx)
                                    };
                                    this.flash(
                                        tr(if result.is_ok() {
                                            "已复制"
                                        } else {
                                            "无法写入系统剪贴板"
                                        }),
                                        cx,
                                    )
                                }
                            }
                            _ => {
                                if let Some(r) = &mut this.reader {
                                    if label == "复制选中文本" && !r.selected() {
                                        return;
                                    }
                                    r.action(
                                        if label == "全选" {
                                            "全选"
                                        } else {
                                            "复制"
                                        },
                                        cx,
                                    );
                                }
                            }
                        }
                    });
                }));
            }
            menu
        })
    }
    pub(super) fn png_items(
        mut menu: PopupMenu,
        viewer: WeakEntity<Self>,
        serial: u64,
        edge: u32,
    ) -> PopupMenu {
        for (label, op) in [
            ("复制为 PNG 文件", Export::File),
            ("另存为 PNG...", Export::Save),
        ] {
            let view = viewer.clone();
            menu = menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, win, cx| {
                let _ = view.update(cx, |v, cx| {
                    if serial == v.serial {
                        v.export_icon(edge, op, win, cx)
                    }
                });
            }));
        }
        menu.separator()
    }
    pub(super) fn icon_menu<E: ParentElement + Styled + IntoElement + 'static>(
        el: E,
        edge: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<E> {
        let viewer = cx.weak_entity();
        el.context_menu(move |menu, win, cx| {
            let Ok((serial, focus, local)) = viewer.read_with(cx, |v, _| {
                (
                    v.serial,
                    v.focus.clone(),
                    !v.device_file() && v.photo_source(None).is_some(),
                )
            }) else {
                return menu;
            };
            let v = viewer.clone();
            menu.focus_handle(cx).focus(win);
            let mut menu = menu.action_context(focus).item(
                PopupMenuItem::new(format!("{} ({edge}px)", tr("复制图像像素"))).on_click(
                    move |_, w, cx| {
                        let _ = v.update(cx, |v, cx| {
                            if v.serial == serial {
                                v.export_icon(edge, Export::Pixels, w, cx)
                            }
                        });
                    },
                ),
            );
            menu = Self::png_items(menu, viewer.clone(), serial, edge);
            if local {
                let v = viewer.clone();
                menu = menu.item(PopupMenuItem::new(tr("复制原始 ICO 文件")).on_click(
                    move |_, w, cx| {
                        let _ = v.update(cx, |v, cx| {
                            if v.serial == serial {
                                v.copy_original(w, cx)
                            }
                        });
                    },
                ));
            }
            menu
        })
    }
    #[cfg(windows)]
    pub(super) fn drag_icon(&mut self, edge: u32, w: &mut Window, cx: &mut Context<Self>) {
        self.export_icon(edge, Export::Drag, w, cx)
    }
    fn export_icon(&mut self, edge: u32, op: Export, win: &mut Window, cx: &mut Context<Self>) {
        let Ok(Some(api)) = self.owner.read_with(cx, |o, _| {
            (!o.privacy.active()).then(|| o.browser.platform.clone())
        }) else {
            return;
        };
        let source = self.photo_source(None);
        #[cfg(windows)]
        let source = source.or_else(|| {
            self.device.active.as_ref().map(|copy| Source {
                entry: copy.entry.clone(),
                child: None,
                remote: false,
                expected: None,
            })
        });
        let Some(source) = source else {
            return;
        };
        let name = format!(
            "{}-{edge}.png",
            std::path::Path::new(self.displayed_entry().name())
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
        );
        let save = if op == Export::Save {
            let Ok(Some(guard)) = self.owner.read_with(cx, |o, _| o.operations.reserve_save())
            else {
                self.flash(tr("请等待当前文件操作结束"), cx);
                return;
            };
            Some(guard)
        } else {
            None
        };
        let dialog = (op == Export::Save).then(|| {
            cx.prompt_for_new_path(
                if self.device_file() {
                    std::path::Path::new("")
                } else {
                    source
                        .entry
                        .path
                        .parent()
                        .unwrap_or(std::path::Path::new(""))
                },
                Some(&name),
            )
        });
        let seq = clip::sequence(&*api);
        let serial = self.serial;
        let owner = self.owner.clone();
        let mut app = cx.to_async();
        let task = cx.spawn_in(win, async move |weak, cx| {
            let _save = save;
            let target = if let Some(rx) = dialog {
                let Ok(Ok(Some(mut p))) = rx.await else {
                    return;
                };
                if !owner
                    .read_with(&app, |o, _| !o.privacy.active())
                    .unwrap_or(false)
                {
                    return;
                }
                p.set_extension("png");
                Some(p)
            } else {
                None
            };
            let worker = api.clone();
            let result = cx
                .background_spawn(async move {
                    let mut pixels = source
                        .read(
                            &*worker,
                            || false,
                            |file, stamp, _| {
                                if stamp.bytes > 64 * 1024 * 1024 {
                                    return None;
                                }
                                let mut data = Vec::new();
                                file.take(stamp.bytes).read_to_end(&mut data).ok()?;
                                xfm_preview::icon_pixels(&data, edge)
                            },
                        )
                        .ok()??;
                    if op == Export::Pixels {
                        return clip::prepare(
                            &*worker,
                            pixels.width(),
                            pixels.height(),
                            pixels.as_raw(),
                        )
                        .ok()
                        .map(Data::Pixels);
                    }
                    for px in pixels.pixels_mut() {
                        px.0.swap(0, 2)
                    }
                    let mut bytes = std::io::Cursor::new(Vec::new());
                    pixels.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
                    #[cfg(windows)]
                    if op == Export::Drag {
                        return Some(Data::Drag(name, bytes.into_inner().into()));
                    }
                    if let Some(p) = target {
                        let (_, undo) = xfm_filesystem::save_with_undo(
                            worker.file_ops()?,
                            p.parent()?,
                            std::path::Path::new(p.file_name()?),
                            bytes.get_ref(),
                        )
                        .ok()?;
                        Some(Data::Saved(undo))
                    } else {
                        ClipboardPng::new(&*worker, &PathBuf::from(name), bytes.get_ref())
                            .ok()
                            .map(Data::File)
                    }
                })
                .await;
            // 保存已提交后, 即使预览切换了条目, 主窗口也必须收到这一笔凭据
            if let Some(Data::Saved(undo)) = result {
                let _ = owner.update(&mut app, |main, cx| {
                    main.record_saved_files(tr("PNG 已保存"), undo.into_iter().collect(), 1, cx);
                    cx.notify();
                });
                let _ = weak.update_in(cx, |v, _, cx| {
                    if v.serial == serial {
                        v.flash(tr("PNG 已保存"), cx);
                    }
                });
                return;
            }
            let _ = weak.update_in(cx, |v, win, cx| {
                if v.serial != serial {
                    return;
                }
                #[cfg(windows)]
                if let Some(Data::Drag(name, bytes)) = result {
                    if let Some(hwnd) = clip::owner(win) {
                        let source = Arc::new(xfm_filesystem::virtual_file::MemoryExport(vec![(
                            name, bytes,
                        )]));
                        cx.spawn_in(win, async move |weak, cx| {
                            if api.export_files(source, Some(hwnd)).is_err() {
                                let _ = weak
                                    .update_in(cx, |v, _, cx| v.flash(tr("无法导出选中项目"), cx));
                            }
                        })
                        .detach();
                    }
                    return;
                }
                if clip::sequence(&*api) != seq {
                    return v.flash(tr("剪贴板已变化, 未覆盖"), cx);
                }
                let Some(hwnd) = clip::owner(win) else {
                    return;
                };
                let ok = match result {
                    Some(Data::Pixels(image)) => clip::publish(image, hwnd, cx).is_ok(),
                    Some(Data::File(png)) => {
                        if let Ok(n) = clip::files(&*api, hwnd, &png.path) {
                            cx.spawn(async move |_, cx| {
                                loop {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_secs(2))
                                        .await;
                                    if clip::sequence(&*api) != Some(n) {
                                        break;
                                    }
                                }
                                cx.background_spawn(async move { drop(png) }).await;
                            })
                            .detach();
                            true
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                v.flash(
                    tr(if ok {
                        "已复制"
                    } else {
                        "无法导出图标, 请检查来源和目标"
                    }),
                    cx,
                )
            });
        });
        if op == Export::Save {
            task.detach();
        } else {
            self.photo_task = Some(task);
        }
    }
}
