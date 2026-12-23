use super::*;
use crate::operations::FileCommand;

pub(super) struct Clip {
    pub(super) source: Connection,
    sequence: u32,
    profile: String,
    tab: usize,
    prefix: String,
    items: Vec<Object>,
}
impl Workspace {
    fn remote_clip_sequence(&self) -> Option<u32> {
        #[cfg(windows)]
        {
            self.browser.platform.clipboard_sequence()
        }
        #[cfg(target_os = "macos")]
        {
            self.browser.platform.mac_clipboard_sequence()
        }
    }
    pub(super) fn bucket_clip(
        &mut self,
        id: PaneId,
        cmd: FileCommand,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane(id).tab();
        let Some(b) = tab.network.bucket.as_ref() else {
            return;
        };
        let serial = tab.id;
        let prefix = b.prefix.clone();
        if b.connection.is_bucket_list() {
            return;
        }
        let profile = b.connection.profile().id.clone();
        if matches!(cmd, FileCommand::Copy) {
            let items: Vec<_> = b.selected.iter().map(|&i| b.rows[i].clone()).collect();
            #[cfg(windows)]
            let Some(hwnd) = crate::title_bar::native_handle(w) else {
                return;
            };
            let text = if items.len() > 256 {
                format!(
                    "{} ({} {})",
                    if b.connection.is_files() {
                        b.connection.profile().bucket.as_str()
                    } else {
                        tr("对象存储")
                    },
                    items.len(),
                    tr("项")
                )
            } else {
                items
                    .iter()
                    .map(|o| {
                        if let Some(url) = b.connection.file_address(o) {
                            return url;
                        }
                        format!(
                            "s3://{}/{}{}{}",
                            b.connection.profile().bucket,
                            prefix,
                            o.name,
                            if o.folder { "/" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\r\n")
            };
            #[cfg(windows)]
            {
                let api = &self.browser.platform;
                let Ok(()) = api.set_clipboard_text(hwnd, &text, api.clipboard_sequence()) else {
                    return self.show_file_error(tr("无法写入系统剪贴板").into(), cx);
                };
            }
            #[cfg(target_os = "macos")]
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                if cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref()
                    != Some(text.as_str())
                {
                    return self.show_file_error(tr("无法写入系统剪贴板").into(), cx);
                }
            }
            let Some(sequence) = self.remote_clip_sequence().filter(|s| *s != 0) else {
                return self.show_file_error(tr("剪贴板已变化, 未覆盖").into(), cx);
            };
            self.browser.network.downloads.clip = Some(Clip {
                source: b.connection.clone(),
                sequence,
                profile,
                tab: serial,
                prefix,
                items,
            });
            self.show_file_message(tr("已复制, 可在本窗口的本地目录粘贴下载").into(), cx);
        } else {
            if let Some(clip) = &self.browser.network.downloads.clip
                && self.remote_clip_sequence() == Some(clip.sequence)
            {
                if b.connection.is_files() {
                    return self.show_file_error(tr("请粘贴到本地目录").into(), cx);
                }
                if clip.profile != profile || clip.prefix == prefix {
                    return self.show_file_error(tr("请粘贴到同一连接的其他目录").into(), cx);
                }
                let changes = clip
                    .items
                    .iter()
                    .cloned()
                    .map(object::Change::Duplicate)
                    .collect();
                return self.enqueue_changes(b.connection.clone(), prefix, changes, w, cx);
            }
            #[cfg(target_os = "macos")]
            {
                let before = self.remote_clip_sequence();
                let paths = self.browser.platform.mac_paste_files();
                if before.is_none() || self.remote_clip_sequence() != before {
                    return self.show_file_error(tr("剪贴板已更改, 请重新粘贴").into(), cx);
                }
                if paths.is_empty() {
                    return self.show_file_error(tr("剪贴板中没有文件").into(), cx);
                }
                self.upload_objects(id, paths, w, cx)
            }
            #[cfg(windows)]
            self.read_paste(false, false, w, cx, move |ws, data, w, cx| {
                let tab = ws.pane(id).tab();
                if ws.privacy.active()
                    || tab.id != serial
                    || !tab.network.bucket.as_ref().is_some_and(|b| {
                        b.ready() && b.prefix == prefix && b.connection.profile().id == profile
                    })
                {
                    return ws.show_file_error(tr("目标目录已改变").into(), cx);
                }
                if let xfm_platform::PasteData::Files(f) = data {
                    ws.upload_objects(id, f.paths, w, cx)
                } else if matches!(data, xfm_platform::PasteData::VirtualAvailable) {
                    ws.show_file_error(tr("请先将远程文件粘贴到本地文件夹, 再上传").into(), cx)
                } else {
                    ws.show_file_error(tr("剪贴板中没有文件").into(), cx)
                }
            });
        }
    }
    pub(crate) fn paste_bucket_files(&mut self, parent: &Path, cx: &mut Context<Self>) -> bool {
        let Some(clip) = &self.browser.network.downloads.clip else {
            return false;
        };
        if self.remote_clip_sequence() != Some(clip.sequence) {
            self.browser.network.downloads.clip = None;
            return false;
        }
        let connection = self
            .panes
            .iter()
            .flat_map(|pane| pane.tabs.iter())
            .find(|t| t.id == clip.tab)
            .and_then(|t| t.network.bucket.as_ref())
            .filter(|b| b.connection.profile().id == clip.profile)
            .map(|b| b.connection.clone());
        if let Some(c) = connection {
            self.enqueue_downloads(
                c,
                clip.prefix.clone(),
                clip.items.clone(),
                parent.into(),
                cx,
            )
        } else {
            self.show_file_error(tr("请重新连接并复制源项目").into(), cx)
        }
        true
    }
}
