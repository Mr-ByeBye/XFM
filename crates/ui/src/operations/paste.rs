use super::*;
#[cfg(target_os = "macos")]
use gpui::ClipboardEntry;
use std::sync::Arc;
enum Content {
    Image(Vec<u8>),
    Text(String),
}
impl Content {
    #[cfg(target_os = "macos")]
    fn from(
        entries: impl Iterator<Item = ClipboardEntry>,
        bitmap: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Self> {
        let mut text = None;
        for item in entries {
            match item {
                ClipboardEntry::Image(img) => return Some(Self::Image(img.bytes)),
                ClipboardEntry::String(s) => text = Some(s.into_text()),
            }
        }
        bitmap()
            .map(Self::Image)
            .or_else(|| text.filter(|s| !s.is_empty()).map(Self::Text))
    }
    fn encode(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Text(s) => Ok(s.as_bytes().to_vec()),
            Self::Image(bytes) => {
                let reader = image::ImageReader::new(io::Cursor::new(bytes))
                    .with_guessed_format()
                    .map_err(|e| e.to_string())?;
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(256 << 20);
                limits.max_image_width = Some(32768);
                limits.max_image_height = Some(32768);
                let mut reader = reader;
                reader.limits(limits);
                let img = reader.decode().map_err(|e| e.to_string())?;
                let mut out = io::Cursor::new(Vec::new());
                img.write_to(&mut out, image::ImageFormat::Png)
                    .map_err(|e| e.to_string())?;
                Ok(out.into_inner())
            }
        }
    }
}
struct Paste {
    content: Content,
    parent: PathBuf,
    name: PathBuf,
}
#[cfg(windows)]
impl Workspace {
    pub(crate) fn read_paste(
        &mut self,
        content: bool,
        device: bool,
        w: &Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, xfm_platform::PasteData, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        if self.operations.reading_clipboard.is_some() {
            return;
        }
        let api = self.browser.platform.clone();
        let Some(sequence) = api.clipboard_sequence().filter(|s| *s != 0) else {
            self.shell_menu_feedback(xfm_core::tr("系统剪贴板没有可用的文件列表"), cx);
            return;
        };
        let started = std::time::Instant::now();
        let read = (started, self.file_target());
        self.operations.reading_clipboard = Some(read);
        self.operations.cancel_read = Arc::default();
        let cancel = self.operations.cancel_read.clone();
        let timer = cx.background_executor().timer(Duration::from_millis(550));
        cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |v, cx| {
                if v.operations.reading_clipboard == Some(read) {
                    cx.notify()
                }
            });
        })
        .detach();
        cx.spawn_in(w, async move |weak, cx| {
            let result = cx
                .background_spawn(async move { api.read_paste(content, device, sequence, &cancel) })
                .await;
            let _ = weak.update_in(cx, |v, w, cx| {
                if v.operations.reading_clipboard != Some(read) {
                    return;
                }
                v.operations.reading_clipboard = None;
                cx.notify();
                if v.privacy.active() || w.has_active_dialog(cx) {
                    return;
                }
                match result {
                    // 延迟提供的格式在读取时可能推进序号. 子进程已在独占期间校验原序号.
                    Ok((current, data))
                        if current != 0
                            && v.browser.platform.clipboard_sequence() == Some(current) =>
                    {
                        finish(v, data, w, cx)
                    }
                    Ok(_) => v.shell_menu_feedback(xfm_core::tr("剪贴板已更改, 请重新粘贴"), cx),
                    Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                        v.shell_menu_feedback(xfm_core::tr("剪贴板响应超时, 已停止等待"), cx)
                    }
                    Err(e) => v.shell_menu_feedback(&e.to_string(), cx),
                }
            });
        })
        .detach()
    }
    pub(super) fn paste_windows(
        &mut self,
        pane: PaneId,
        parent: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use xfm_platform::PasteData;
        if self.paste_bucket_files(&parent, cx) || self.paste_device(&parent, w, cx) {
            return;
        }
        let tab = self.pane(pane).tab();
        let origin = (tab.id, tab.path().to_owned());
        let mode = self.desktop.paste_content;
        self.read_paste(matches!(mode, 1 | 2), true, w, cx, move |v, data, w, cx| {
            let tab = v.pane(pane).tab();
            if v.active != pane
                || tab.id != origin.0
                || tab.path() != origin.1
                || tab.navigation.pending().is_some()
                || tab.preview.is_some()
                || !v.operations.can_transfer()
                || mode != v.desktop.paste_content
            {
                v.shell_menu_feedback(xfm_core::tr("目标目录已改变"), cx);
                return;
            }
            match data {
                PasteData::Device(req) => v.receive_shell(req, Ok(parent), w, cx),
                PasteData::Virtual(source) => v.queue_device(
                    xfm_filesystem::PortableCopy::virtual_files(source, parent),
                    w,
                    cx,
                ),
                PasteData::Files(f) if f.cut => {
                    v.confirm_move(f.paths, parent, Some(f.sequence), w, cx)
                }
                PasteData::Files(f) => v.start_file_task(
                    Operation::Copy {
                        sources: f.paths,
                        parent,
                    },
                    xfm_core::i18n::render(
                        "复制到{}",
                        &[pane.label(v.dual && v.stacked).to_string()],
                    ),
                    w,
                    cx,
                ),
                PasteData::Image(bytes, _) => v.save_paste(parent, Content::Image(bytes), w, cx),
                PasteData::Text(text) if !text.is_empty() => {
                    v.save_paste(parent, Content::Text(text), w, cx)
                }
                _ => v.shell_menu_feedback(xfm_core::tr("剪贴板中没有可用的文字, 图片或文件"), cx),
            }
        })
    }
}
impl Workspace {
    #[cfg(target_os = "macos")]
    pub(super) fn paste_content(
        &mut self,
        parent: PathBuf,
        seq: Option<u32>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = cx
            .read_from_clipboard()
            .into_iter()
            .flat_map(|c| c.into_entries());
        let bitmap = || None;
        let Some(content) = Content::from(entries, bitmap) else {
            self.shell_menu_feedback(xfm_core::tr("剪贴板中没有可用的文字, 图片或文件"), cx);
            return;
        };
        let current = self.browser.platform.mac_clipboard_sequence();
        if seq.is_none() || seq != current {
            self.shell_menu_feedback(xfm_core::tr("剪贴板已更改, 请重新粘贴"), cx);
            return;
        }
        self.save_paste(parent, content, w, cx)
    }
    fn save_paste(
        &mut self,
        parent: PathBuf,
        content: Content,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ext = match content {
            Content::Image(_) => "png",
            Content::Text(_) => "txt",
        };
        let name = PathBuf::from(format!(
            "XFM-{}.{ext}",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        let data = Arc::new(Paste {
            content,
            parent,
            name,
        });
        if self.desktop.paste_content == 1 {
            self.write_content(data, cx);
            return;
        }
        let owner = cx.weak_entity();
        let drag = crate::operations::dialog_drag::DialogDrag::named("paste-content", true, cx);
        w.open_dialog(cx, move |d, win, _| {
            let data = data.clone();
            let owner = owner.clone();
            drag.standard(d, win, xfm_core::tr("粘贴图片或文字为文件"), 480., 210.)
                .confirm()
                .child(
                    div().child(
                        xfm_filesystem::operation_display_path(&data.parent.join(&data.name))
                            .into_owned(),
                    ),
                )
                .on_ok(move |_, _, cx| {
                    let _ = owner.update(cx, |v, cx| v.write_content(data.clone(), cx));
                    true
                })
        });
    }
    fn write_content(&mut self, data: Arc<Paste>, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let Some(save) = self.operations.reserve_save() else {
            self.shell_menu_feedback(xfm_core::tr("请等待当前文件操作结束"), cx);
            return;
        };
        let platform = self.browser.platform.clone();
        self.show_file_message(xfm_core::tr("正在保存剪贴板内容").into(), cx);
        let target = self.notice_target(Some(&data.parent));
        let job = cx.background_spawn(async move {
            let ops = platform
                .file_ops()
                .ok_or_else(|| xfm_core::tr("系统不支持写入").to_owned())?;
            xfm_filesystem::save_with_undo(ops, &data.parent, &data.name, &data.content.encode()?)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |v, cx| {
            let _save = save;
            let result = job.await;
            let _ = v.update(cx, |v, cx| match result {
                Ok((path, undo)) => {
                    let msg = xfm_core::i18n::render(
                        "已保存 {}",
                        &[xfm_filesystem::operation_display_path(&path).into_owned()],
                    );
                    v.pane_feedback(target, FileNotice::finished(msg), cx);
                    v.record_saved_files(
                        xfm_core::tr("粘贴图片或文字为文件"),
                        undo.into_iter().collect(),
                        1,
                        cx,
                    );
                }
                Err(e) => v.shell_menu_feedback(&e, cx),
            });
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paste_alpha_utf8_and_invalid() {
        let mut out = io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([31, 32, 33, 47]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        let data = Content::Image(out.into_inner()).encode().unwrap();
        assert_eq!(
            image::load_from_memory(&data).unwrap().to_rgba8().as_raw(),
            &[31, 32, 33, 47]
        );
        assert_eq!(
            Content::Text("文本\r\n".into()).encode().unwrap(),
            "文本\r\n".as_bytes()
        );
        assert!(Content::Image(vec![0; 5]).encode().is_err());
    }
}
