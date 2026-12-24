use super::*;
#[cfg(target_os = "macos")]
use gpui::{ClipboardEntry, ImageFormat};
use gpui_component::WindowExt;
use std::sync::Arc;

const MAX_BYTES: usize = 64 * 1024 * 1024;
pub(super) struct Clip {
    pub data: Arc<[u8]>,
    pub label: String,
    text: bool,
}

pub(crate) struct StationDrag {
    pub owner: gpui::EntityId,
    pub path: PathBuf,
}

pub(super) struct DragLabel(pub String, pub theme::Palette);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.selected)
            .text_color(self.1.text)
            .text_size(theme::BODY_TEXT)
            .px(theme::INSET)
            .py(theme::GAP)
            .child(self.0.clone())
    }
}

#[cfg(target_os = "macos")]
fn extension(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("png"),
        ImageFormat::Jpeg => Some("jpg"),
        ImageFormat::Webp => Some("webp"),
        ImageFormat::Gif => Some("gif"),
        ImageFormat::Bmp => Some("bmp"),
        ImageFormat::Tiff => Some("tiff"),
        ImageFormat::Svg => None,
    }
}

impl Collection {
    pub(super) fn add_clip(&mut self, bytes: Vec<u8>, ext: &str, preview: Option<String>) {
        let used = self
            .items
            .iter()
            .filter_map(|i| i.clip.as_ref())
            .map(|c| c.data.len())
            .sum::<usize>();
        if bytes.is_empty() {
            self.note = xfm_core::tr("剪贴板内容为空").into();
            return;
        }
        if self.items.len() >= LIMIT || bytes.len() > MAX_BYTES - used {
            self.note = xfm_core::tr("驿站已达数量或 64 MiB 剪贴板容量上限").into();
            return;
        }
        self.serial += 1;
        let kind = if preview.is_some() {
            xfm_core::tr("文本")
        } else {
            xfm_core::tr("图片")
        };
        let path = PathBuf::from(xfm_core::i18n::render(
            "剪贴板{kind}-{}-{}.{ext}",
            &[
                kind.to_string(),
                format!("{}", chrono::Local::now().format("%Y%m%d-%H%M%S")),
                format!("{}", self.serial),
                ext.to_string(),
            ],
        ));
        self.reset_selection();
        self.selected.insert(path.clone());
        self.anchor = Some(self.items.len());
        self.items.push(Item {
            path,
            stamp: None,
            state: State::Ready,
            duplicate: false,
            from_clipboard: true,
            clip: Some(Clip {
                data: bytes.into(),
                text: preview.is_some(),
                label: preview
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or_else(|| format!("{kind} {}.{}", self.serial, ext)),
            }),
        });
        self.note = xfm_core::i18n::render("已加入剪贴板{kind}", &[kind.to_string()]);
        self.scroll.scroll_to_item(
            (self.items.len() - 1) / self.grid_columns.get().max(1),
            gpui::ScrollStrategy::Bottom,
        );
    }

    // 片段先落盘, 文件随后异步入队. 部分成功时仅保留未完成的选择供重试
    fn finish_clips(
        &mut self,
        saved: &[(usize, Result<PathBuf, String>)],
        files: bool,
    ) -> Option<String> {
        let error = saved.iter().find_map(|(_, r)| r.as_ref().err().cloned());
        for (idx, result) in saved {
            let item = &mut self.items[*idx];
            item.state = if result.is_ok() {
                if files || error.is_some() {
                    self.selected.remove(&item.path);
                }
                State::Done
            } else {
                State::Failed
            };
        }
        if self
            .anchor
            .is_some_and(|idx| !self.selected.contains(&self.items[idx].path))
        {
            self.anchor = self
                .items
                .iter()
                .position(|i| self.selected.contains(&i.path));
        }
        self.summarize(!cfg!(windows));
        error
    }

    pub(crate) fn select(&mut self, idx: usize, toggle: bool, range: bool) {
        let Some(item) = self.items.get(idx) else {
            if !toggle {
                self.reset_selection();
            }
            return;
        };
        let path = item.path.clone();
        self.note.clear();
        if !toggle {
            self.selected.clear();
        }
        if range && let Some(a) = self.anchor.filter(|&a| a < self.items.len()) {
            self.selected.extend(
                self.items[a.min(idx)..=a.max(idx)]
                    .iter()
                    .map(|i| i.path.clone()),
            );
        } else {
            self.anchor = Some(idx);
            if !toggle || !self.selected.remove(&path) {
                self.selected.insert(path);
            }
        }
        self.update_summary();
    }
}

impl Workspace {
    pub(in crate::window) fn focus_station(&self, w: &mut Window) {
        if let Some(focus) = &self.collection.focus {
            focus.focus(w);
        }
    }
    pub(crate) fn select_station_items(&mut self, w: &Window, cx: &mut Context<Self>) -> bool {
        if !self.station_focused(w) {
            return false;
        }
        if !self.collection_busy() {
            self.collection.selected = self
                .collection
                .items
                .iter()
                .map(|i| i.path.clone())
                .collect();
            self.collection.anchor = Some(0);
            self.collection.note.clear();
            self.collection.update_summary();
            cx.notify();
        }
        true
    }
    pub(crate) fn station_focused(&self, w: &Window) -> bool {
        !self.desktop.view.hide_collection
            && (self.station_tab().is_some()
                || (self.collection_in_sidebar() && self.desktop.view.station_expanded())
                || (self.tools.visible && self.tools.collection()))
            && self
                .collection
                .focus
                .as_ref()
                .is_some_and(|f| f.is_focused(w))
    }
    pub(in crate::window) fn paste_station(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.desktop.view.hide_collection || self.collection_busy() {
            return;
        }
        self.focus_station(w);
        #[cfg(windows)]
        self.read_paste(true, false, w, cx, |v, data, w, cx| {
            use xfm_platform::PasteData;
            if v.desktop.view.hide_collection || v.collection_busy() {
                return;
            }
            match data {
                PasteData::Files(f) => v.collect_pasted(f.paths, w, cx),
                PasteData::Text(text) => {
                    let preview = text
                        .chars()
                        .take(64)
                        .collect::<String>()
                        .replace(['\n', '\r', '\t'], " ");
                    v.collection
                        .add_clip(text.into_bytes(), "txt", Some(preview));
                }
                PasteData::Image(_, "svg") => {
                    v.collection.note = xfm_core::tr("暂不支持此图片格式").into()
                }
                PasteData::Image(bytes, ext) => v.collection.add_clip(bytes, ext, None),
                _ => v.collection.note = xfm_core::tr("剪贴板中没有可用的文字, 图片或文件").into(),
            }
            cx.notify()
        });
        #[cfg(target_os = "macos")]
        self.collect_pasted(self.browser.platform.mac_paste_files(), w, cx);
    }
    fn collect_pasted(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        if !paths.is_empty() {
            let start = self.collection.items.len();
            self.collect_paths(paths, w, cx);
            for i in &mut self.collection.items[start..] {
                i.from_clipboard = true;
            }
            #[cfg(target_os = "macos")]
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let entry = cx
                .read_from_clipboard()
                .and_then(|c| c.into_entries().next());
            let c = &mut self.collection;
            match entry {
                Some(ClipboardEntry::String(s)) => {
                    let text = s.into_text();
                    let preview = text
                        .chars()
                        .take(64)
                        .collect::<String>()
                        .replace(['\n', '\r', '\t'], " ");
                    c.add_clip(text.into_bytes(), "txt", Some(preview));
                }
                Some(ClipboardEntry::Image(img)) => {
                    if let Some(ext) = extension(img.format) {
                        c.add_clip(img.bytes, ext, None);
                    } else {
                        c.note = xfm_core::tr("暂不支持此图片格式").into();
                    }
                }
                None => {
                    c.note = xfm_core::tr("剪贴板中没有可用的文字, 图片或文件").into();
                }
            }
            cx.notify();
        }
    }

    pub(super) fn external_station(
        &mut self,
        event: &gpui::DragMoveEvent<StationDrag>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = event.event.position;
        let size = w.viewport_size();
        if pos.x >= px(0.) && pos.y >= px(0.) && pos.x < size.width && pos.y < size.height {
            return;
        }
        let drag = event.drag(cx);
        if self.collection_busy() || self.privacy.active() || drag.owner != cx.entity_id() {
            return;
        }
        #[cfg(windows)]
        let Some(hwnd) = crate::title_bar::native_handle(w) else {
            return;
        };
        let c = &mut self.collection;
        if !c.select_context(&drag.path) {
            return;
        }
        let mut paths = vec![];
        let mut clips = vec![];
        #[cfg(target_os = "macos")]
        let mut directories = vec![];
        for item in c.items.iter().filter(|i| c.selected.contains(&i.path)) {
            if let Some(clip) = &item.clip {
                clips.push((item.path.to_string_lossy().into_owned(), clip.data.clone()))
            } else {
                #[cfg(target_os = "macos")]
                directories.push(item.stamp.is_some_and(|s| s.kind == ObjectKind::Directory));
                paths.push(item.path.clone())
            }
        }
        cx.stop_active_drag(w);
        if !paths.is_empty() && !clips.is_empty() {
            self.shell_menu_feedback(xfm_core::tr("请分开拖出本地文件和剪贴板内容"), cx);
            return;
        }
        let api = self.browser.platform.clone();
        #[cfg(target_os = "macos")]
        {
            let result = if clips.is_empty() {
                crate::file_drag::macos::files(&*api, w, &paths, &directories, 0)
            } else {
                clips
                    .into_iter()
                    .map(|(name, data)| {
                        xfm_filesystem::promises::bytes(api.clone(), name, move || Ok(data.clone()))
                    })
                    .collect::<std::io::Result<Vec<_>>>()
                    .and_then(|items| crate::file_drag::macos::promise(&*api, w, items))
            };
            if result.is_err() {
                self.shell_menu_feedback(xfm_core::tr("无法导出选中项目"), cx)
            }
        }
        #[cfg(windows)]
        cx.spawn_in(w, async move |weak, cx| {
            let result = if clips.is_empty() {
                api.windows_drag_files(hwnd, &paths)
            } else {
                api.export_files(
                    Arc::new(xfm_filesystem::virtual_file::MemoryExport(clips)),
                    Some(hwnd),
                )
                .map(|_| ())
            };
            if result.is_err() {
                let _ = weak.update_in(cx, |v, _, cx| {
                    v.shell_menu_feedback(xfm_core::tr("无法导出选中项目"), cx)
                });
            }
        })
        .detach()
    }
    pub(crate) fn drop_station(
        &mut self,
        drag: &StationDrag,
        id: PaneId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drag.owner == cx.entity_id() {
            self.copy_station_to(&drag.path, id, w, cx);
        }
    }

    pub(super) fn copy_station_to(
        &mut self,
        path: &Path,
        id: PaneId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.view.hide_collection
            || self.privacy.active()
            || (!self.dual && self.active != id)
            || id == PaneId::Results
            || w.has_active_dialog(cx)
        {
            return;
        }
        let tab = self.pane(id).tab();
        if tab.navigation.pending().is_some()
            || tab.listing.is_none()
            || tab.search.active()
            || self.collection_busy()
            || self.collection.checking
        {
            self.shell_menu_feedback(xfm_core::tr("请等待操作结束并选择普通文件夹作为目标"), cx);
            return;
        }
        let dest = tab.path().to_owned();
        let c = &mut self.collection;
        if !c.select_context(path) {
            return;
        }
        if self.desktop.view.ask_collection_format
            && c.items.iter().any(|i| {
                c.selected.contains(&i.path) && i.clip.as_ref().is_some_and(|clip| clip.text)
            })
        {
            let owner = cx.weak_entity();
            let drag =
                crate::operations::dialog_drag::DialogDrag::named("station-format", true, cx);
            w.open_dialog(cx, move |d, w, _| {
                let header = div()
                    .id("station-format-heading")
                    .child(xfm_core::tr("保存剪贴板文本"));
                drag.place(d, w, header, px(400.), px(130.))
                    .child(xfm_core::tr("保留 UTF-8 原文, 选择文件扩展名"))
                    .child(
                        div().flex().gap(theme::GAP).children(
                            [
                                ("TXT", "txt"),
                                ("Markdown", "md"),
                                ("CSV", "csv"),
                                (xfm_core::tr("取消"), ""),
                            ]
                            .map(|(label, ext)| {
                                let owner = owner.clone();
                                let dest = dest.clone();
                                Button::new(label)
                                    .small()
                                    .label(label)
                                    .on_click(move |_, w, cx| {
                                        w.close_dialog(cx);
                                        if !ext.is_empty() {
                                            let _ = owner.update(cx, |this, cx| {
                                                this.export_station(dest.clone(), ext, w, cx)
                                            });
                                        }
                                    })
                            }),
                        ),
                    )
            });
        } else {
            self.export_station(dest, "txt", w, cx);
        }
    }

    pub(super) fn export_station(
        &mut self,
        dest: PathBuf,
        ext: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.collection_busy() || self.collection.checking || self.desktop.view.hide_collection {
            return;
        }
        let c = &mut self.collection;
        let mut clips = Vec::new();
        let mut files = 0;
        for (idx, item) in c
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| c.selected.contains(&i.path))
        {
            if let Some(clip) = &item.clip {
                let mut name = item.path.clone();
                if clip.text {
                    name.set_extension(ext);
                }
                clips.push((idx, name, clip.data.clone()));
            } else {
                files += 1;
            }
        }
        if files > 0 && !self.operations.can_transfer() {
            c.note = xfm_core::tr("队列暂时不可用, 未写入任何项目").into();
            cx.notify();
            return;
        }
        c.batch = CopySummary {
            files,
            ..Default::default()
        };
        if clips.is_empty() {
            self.check_collection(Some(dest), false, w, cx);
            return;
        }
        let Some(save) = self.operations.reserve_save() else {
            c.note = xfm_core::tr("请等待当前文件操作结束").into();
            cx.notify();
            return;
        };
        c.copying = true;
        c.note = xfm_core::tr("正在保存剪贴板内容").into();
        let platform = self.browser.platform.clone();
        let task = cx.background_spawn(async move {
            let mut saved = Vec::new();
            let mut history = Vec::new();
            for (idx, name, data) in clips {
                let result = platform
                    .file_ops()
                    .ok_or_else(|| xfm_core::tr("系统不支持写入").to_owned())
                    .and_then(|ops| {
                        xfm_filesystem::save_with_undo(ops, &dest, &name, &data)
                            .map_err(|e| e.to_string())
                    })
                    .map(|(path, proof)| {
                        history.extend(proof);
                        path
                    });
                let failed = result.is_err();
                saved.push((idx, result));
                if failed {
                    break;
                }
            }
            (saved, dest, history)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let _save = save;
            let (saved, dest, history) = task.await;
            let _ = weak.update_in(cx, move |this, w, cx| {
                let committed = saved.iter().filter(|(_, result)| result.is_ok()).count();
                this.record_saved_files(xfm_core::tr("文件驿站"), history, committed, cx);
                let c = &mut this.collection;
                c.copying = false;
                c.batch.clips = committed;
                if let Some(e) = c.finish_clips(&saved, files > 0) {
                    if files > 0 {
                        c.copy_stopped(&e);
                    } else {
                        c.note = xfm_core::i18n::render(
                            "已保存 {} 项, {e}",
                            &[format!("{}", c.batch.clips), e.to_string()],
                        );
                    }
                } else if files > 0 {
                    this.check_collection(Some(dest), false, w, cx);
                } else {
                    c.note = if let [(.., Ok(path))] = saved.as_slice() {
                        xfm_core::i18n::render("已保存 {}", &[format!("{}", path.display())])
                    } else {
                        xfm_core::i18n::render("已保存 {} 项", &[format!("{}", saved.len())])
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_clip_success_leaves_only_unfinished_items_selected() {
        let mut c = Collection::default();
        for _ in 0..2 {
            c.add_clip(vec![1], "png", None);
        }
        c.add(vec![std::env::temp_dir().join("source")]);
        c.select_marquee(0..3, false);
        let error = c.finish_clips(
            &[(0, Ok("saved.png".into())), (1, Err("失败".into()))],
            true,
        );
        assert_eq!(error.as_deref(), Some("失败"));
        assert_eq!(c.anchor, Some(1));
        assert_eq!(c.selected.len(), 2);
        assert!(!c.selected.contains(&c.items[0].path));
        assert!(
            c.finish_clips(&[(1, Ok("saved2.png".into()))], true)
                .is_none()
        );
        assert_eq!(c.anchor, Some(2));
        assert_eq!(c.selected.len(), 1);
        assert_eq!(c.done, 2);
        assert!(c.selected.contains(&c.items[2].path));
    }

    #[test]
    fn pasted_values_are_in_memory_and_do_not_become_file_references() {
        let mut c = Collection::default();
        let text = "文件\n片段";
        c.add_clip(text.as_bytes().to_vec(), "txt", Some("文件 片段".into()));
        c.add_clip(vec![1, 2, 3], "png", None);
        assert_eq!(c.items.len(), 2);
        assert!(
            c.items
                .iter()
                .all(|i| i.from_clipboard && i.stamp.is_none() && !i.path.is_absolute())
        );
        let first = c.items[0].clip.as_ref().unwrap();
        assert!(first.text);
        assert_eq!(&*first.data, text.as_bytes());
        assert_eq!(c.items[1].clip.as_ref().unwrap().label, "图片 2.png");
        c.select(0, true, false);
        assert!(c.plan(&c.selected.clone()).0.is_empty());
        c.add_clip(vec![], "txt", Some(String::new()));
        assert_eq!(c.items.len(), 2);
    }
}
