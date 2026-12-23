use super::*;
use xfm_filesystem::{DeviceAction, Operation, PortableCopy};

#[derive(Clone)]
pub(crate) struct DeviceClip {
    cut: bool,
    from: String,
    storage: String,
    sequence: u32,
    device: String,
    items: Vec<PortableEntry>,
}
pub(crate) struct DeviceDrag {
    pub owner: gpui::EntityId,
    pub pane: PaneId,
    pub tab: usize,
    pub index: usize,
    pub token: String,
}
pub(super) struct DragLabel(pub String, pub Palette);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p(theme::INSET)
            .bg(self.1.header)
            .text_color(self.1.accent)
            .child(self.0.clone())
    }
}

impl Page {
    pub(crate) fn writable_target(&self) -> bool {
        self.depth > 1 && self.pending.is_none() && self.error.is_none()
    }
    pub(crate) fn can_copy(&self) -> bool {
        self.writable_target() && self.selected().is_some_and(|e| e.available)
    }
    pub(crate) fn can_rename(&self) -> bool {
        self.can_copy() && self.marked.len() <= 1
    }
    pub(super) fn snapshot(&self) -> Option<Vec<PortableEntry>> {
        if !self.can_copy() {
            return None;
        }
        let items: Vec<_> = if self.marked.is_empty() {
            vec![self.selected()?.clone()]
        } else {
            self.marked.iter().map(|i| self.rows[*i].clone()).collect()
        };
        items.iter().all(|e| e.available).then_some(items)
    }
    pub(crate) fn destination(&self, row: Option<usize>) -> Option<(String, String)> {
        if self.pending.is_some() || self.error.is_some() {
            return None;
        }
        let parent = match row.and_then(|i| self.rows.get(i)) {
            Some(e) if e.folder => {
                if !e.available {
                    return None;
                }
                &e.id
            }
            _ if self.depth > 1 => &self.trail[self.depth - 1].id,
            _ => return None,
        };
        Some((self.id().to_owned(), parent.clone()))
    }
}

impl Workspace {
    pub(crate) fn queue_device(&mut self, job: PortableCopy, w: &Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let title = match &job {
            PortableCopy::Manage { action, .. } => action.title(),
            PortableCopy::Virtual { .. } => tr("复制选中项目"),
            PortableCopy::Download { .. } => tr("从便携设备复制"),
            PortableCopy::Upload { .. } => tr("复制到便携设备"),
        };
        self.start_file_task(Operation::Portable(job), title.into(), w, cx);
    }
    pub(crate) fn device_command(
        &mut self,
        pane: PaneId,
        cmd: FileCommand,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.pane(pane).tab().device() else {
            return;
        };
        if self.privacy.active() {
            return;
        }
        match cmd {
            FileCommand::Create(true) | FileCommand::Rename => {
                self.device_editor(pane, matches!(cmd, FileCommand::Rename), w, cx);
                return;
            }
            FileCommand::Paste => {
                self.device_paste_at(pane, None, w, cx);
                return;
            }
            _ => {}
        }
        let Some(items) = page.snapshot() else {
            self.shell_menu_feedback(tr(device_error(std::io::ErrorKind::Unsupported)), cx);
            return;
        };
        let device = page.id().to_owned();
        let from = page.trail[page.depth - 1].id.clone();
        if matches!(cmd, FileCommand::Delete(_)) {
            self.device_confirm(
                device,
                DeviceAction::Delete {
                    parent: from,
                    items,
                },
                None,
                w,
                cx,
            );
            return;
        }
        let mut clip = DeviceClip {
            sequence: 0,
            device,
            from,
            storage: page.trail[1].id.clone(),
            items,
            cut: matches!(cmd, FileCommand::Cut | FileCommand::MoveOther),
        };
        if matches!(cmd, FileCommand::CopyOther | FileCommand::MoveOther) {
            let tab = self.pane(pane.other()).tab();
            if tab.device().is_some() {
                self.between(clip, pane.other(), None, w, cx)
            } else {
                self.send_to_local(clip, tab.path().to_owned(), w, cx)
            }
        } else if let Some(sequence) = crate::title_bar::native_handle(w).and_then(|owner| {
            if clip.cut {
                self.browser.platform.mark_device_copy(owner).ok()
            } else {
                self.browser
                    .platform
                    .export_files(self.device_source(&clip), None)
                    .ok()
            }
        }) {
            clip.sequence = sequence;
            let text = if clip.cut {
                tr("已剪切设备项目, 请在本窗口粘贴")
            } else {
                tr("已复制设备项目, 可在 XFM 或资源管理器粘贴")
            };
            self.device_clip = Some(clip);
            self.show_file_message(text.into(), cx);
        } else {
            self.shell_menu_feedback(tr("无法写入系统剪贴板"), cx)
        }
    }
    pub(super) fn device_paste_at(
        &mut self,
        pane: PaneId,
        row: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self
            .pane(pane)
            .tab()
            .device()
            .and_then(|p| p.destination(row))
        else {
            return;
        };
        if let Some(clip) = self.current_device_clip().cloned() {
            self.between(clip, pane, row, w, cx);
            return;
        }
        if let Some(source) = self.browser.platform.virtual_clipboard() {
            self.virtual_upload(source, pane, row, w, cx);
            return;
        }
        self.read_paste(false, true, w, cx, move |v, data, w, cx| {
            use xfm_platform::PasteData;
            if v.pane(pane)
                .tab()
                .device()
                .and_then(|p| p.destination(row))
                .as_ref()
                != Some(&target)
                || !v.operations.can_transfer()
            {
                v.shell_menu_feedback(tr("目标目录已改变"), cx);
                return;
            }
            match data {
                PasteData::Device(req) => v.receive_shell(req, Err((pane, row)), w, cx),
                PasteData::Virtual(source) => v.virtual_upload(source, pane, row, w, cx),
                PasteData::Files(f) if f.cut => {
                    v.device_push(target, f.paths, Some(f.sequence), w, cx)
                }
                PasteData::Files(f) => v.device_upload(target, f.paths, w, cx),
                _ => v.shell_menu_feedback(tr("剪贴板中没有文件"), cx),
            }
        })
    }
    fn between(
        &mut self,
        clip: DeviceClip,
        pane: PaneId,
        row: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.pane(pane).tab().device() else {
            return;
        };
        let Some((target, parent)) = page.destination(row) else {
            return;
        };
        let storage = page.trail.get(1).map_or(&parent, |l| &l.id);
        let native = target == clip.device && *storage == clip.storage;
        if clip.cut && target == clip.device && parent == clip.from {
            self.shell_menu_feedback(tr("项目已在目标目录"), cx);
            return;
        }
        let action = DeviceAction::Between {
            from: clip.from,
            items: clip.items,
            target,
            parent,
            moving: clip.cut,
            native,
        };
        if clip.cut {
            self.device_confirm(
                clip.device,
                action,
                (clip.sequence != 0).then_some(clip.sequence),
                w,
                cx,
            )
        } else {
            self.queue_device(
                PortableCopy::Manage {
                    device: clip.device,
                    action,
                },
                w,
                cx,
            )
        }
    }
    fn send_to_local(
        &mut self,
        clip: DeviceClip,
        parent: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if clip.cut {
            self.device_confirm(
                clip.device,
                DeviceAction::Pull {
                    from: clip.from,
                    items: clip.items,
                    parent,
                },
                (clip.sequence != 0).then_some(clip.sequence),
                w,
                cx,
            )
        } else {
            self.queue_device(
                PortableCopy::Download {
                    device: clip.device,
                    items: clip.items,
                    parent,
                },
                w,
                cx,
            )
        }
    }
    pub(crate) fn device_push(
        &mut self,
        (device, parent): (String, String),
        sources: Vec<PathBuf>,
        sequence: Option<u32>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.device_confirm(
            device,
            DeviceAction::Push { parent, sources },
            sequence,
            w,
            cx,
        )
    }
    fn current_device_clip(&self) -> Option<&DeviceClip> {
        self.device_clip
            .as_ref()
            .filter(|clip| self.browser.platform.clipboard_sequence() == Some(clip.sequence))
    }
    pub(crate) fn paste_device(
        &mut self,
        parent: &Path,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(clip) = self.current_device_clip() else {
            self.device_clip = None;
            if let Some(source) = self.browser.platform.virtual_clipboard() {
                self.queue_device(
                    PortableCopy::virtual_files(source, parent.to_owned()),
                    w,
                    cx,
                );
                return true;
            }
            return false;
        };
        self.send_to_local(clip.clone(), parent.to_owned(), w, cx);
        true
    }
    pub(crate) fn device_upload(
        &mut self,
        (device, parent): (String, String),
        sources: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !sources.is_empty() {
            self.queue_device(
                PortableCopy::Upload {
                    lease: None,
                    device,
                    parent,
                    sources,
                },
                w,
                cx,
            );
        }
    }
    fn drag_clip(&self, drag: &DeviceDrag) -> Option<DeviceClip> {
        let tab = self.pane(drag.pane).tab();
        let page = tab.device().filter(|_| tab.id == drag.tab)?;
        let e = page
            .rows
            .get(drag.index)
            .filter(|e| e.id == drag.token && e.available)?;
        let items = if page.marked.contains(&drag.index) {
            page.snapshot()
        } else {
            Some(vec![e.clone()])
        };
        let items = items?;
        let storage = page.trail.get(1)?;
        Some(DeviceClip {
            items,
            from: page.trail[page.depth - 1].id.clone(),
            device: page.id().to_owned(),
            sequence: 0,
            cut: false,
            storage: storage.id.clone(),
        })
    }
    fn device_source(&self, clip: &DeviceClip) -> Arc<dyn xfm_platform::ExportFiles> {
        Arc::new(xfm_filesystem::virtual_file::DeviceExport {
            platform: self.browser.platform.clone(),
            storage: clip.storage.clone(),
            compatibility: self.desktop.preview.device.export_compat,
            device: clip.device.clone(),
            parent: clip.from.clone(),
            items: clip.items.clone(),
        })
    }
    pub(super) fn drag_out(
        &mut self,
        event: &gpui::DragMoveEvent<DeviceDrag>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = event.event.position;
        let size = w.viewport_size();
        if pos.x >= px(0.) && pos.y >= px(0.) && pos.x < size.width && pos.y < size.height {
            return;
        }
        let drag = event.drag(cx);
        if self.privacy.active() || drag.owner != cx.entity_id() {
            return;
        }
        let Some(clip) = self.drag_clip(drag) else {
            return;
        };
        let Some(hwnd) = crate::title_bar::native_handle(w) else {
            return;
        };
        let source = self.device_source(&clip);
        let api = self.browser.platform.clone();
        cx.stop_active_drag(w);
        cx.spawn_in(w, async move |weak, cx| {
            if api.export_files(source, Some(hwnd)).is_err() {
                let _ = weak.update_in(cx, |this, _, cx| {
                    this.shell_menu_feedback(tr("无法拖出设备项目"), cx)
                });
            }
        })
        .detach()
    }
    pub(crate) fn virtual_upload(
        &mut self,
        source: Arc<dyn xfm_platform::ExportFiles>,
        pane: PaneId,
        row: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((device, from, storage, items)) = source.device_items() {
            self.between(
                DeviceClip {
                    sequence: 0,
                    cut: false,
                    device: device.into(),
                    from: from.into(),
                    storage: storage.into(),
                    items: items.to_vec(),
                },
                pane,
                row,
                w,
                cx,
            );
            return;
        }
        let Some(target) = self
            .pane(pane)
            .tab()
            .device()
            .and_then(|p| p.destination(row))
        else {
            return;
        };
        let Some(ready) = self.stage_for_upload(source, cx) else {
            self.blocked_drop_notice(cx);
            return;
        };
        cx.spawn_in(w, async move |weak, cx| {
            let result = ready.recv().await;
            let _ = weak.update_in(cx, |v, w, cx| match result {
                Ok(Ok(lease))
                    if v.pane(pane)
                        .tab()
                        .device()
                        .and_then(|p| p.destination(row))
                        .as_ref()
                        == Some(&target) =>
                {
                    v.queue_device(
                        xfm_filesystem::PortableCopy::virtual_upload(target, lease),
                        w,
                        cx,
                    )
                }
                _ => v.shell_menu_feedback(tr("无法导出选中项目"), cx),
            });
        })
        .detach()
    }
    pub(crate) fn receive_shell(
        &mut self,
        request: xfm_platform::ShellRequest,
        dest: Result<PathBuf, (PaneId, Option<usize>)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = dest
            .as_ref()
            .err()
            .and_then(|(pane, row)| self.pane(*pane).tab().device()?.destination(*row));
        let api = self.browser.platform.clone();
        self.show_file_message(tr("正在读取设备项目").into(), cx);
        let task = cx.background_spawn(async move {
            let s = request()?;
            let device = s.device.clone();
            let (storage, from, items) =
                xfm_filesystem::virtual_file::resolve_shell(api.as_ref(), s, Default::default())?;
            Ok::<_, std::io::Error>(DeviceClip {
                device,
                storage,
                from,
                items,
                cut: false,
                sequence: 0,
            })
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if this.privacy.active() {
                    return;
                }
                let clip = match result {
                    Ok(clip) => clip,
                    Err(e) => {
                        this.shell_menu_feedback(
                            &format!("{} ({e})", tr("无法确认设备项目, 请解锁设备并重新复制")),
                            cx,
                        );
                        return;
                    }
                };
                match dest {
                    Ok(path) => this.send_to_local(clip, path, w, cx),
                    Err((pane, row))
                        if target.is_some()
                            && target
                                == this
                                    .pane(pane)
                                    .tab()
                                    .device()
                                    .and_then(|p| p.destination(row)) =>
                    {
                        this.between(clip, pane, row, w, cx)
                    }
                    _ => this.shell_menu_feedback(tr("目标目录已改变"), cx),
                }
            });
        })
        .detach()
    }
    pub(crate) fn drop_device(
        &mut self,
        drag: &DeviceDrag,
        pane: PaneId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (!self.dual && pane != drag.pane) || self.tools.maximized || drag.owner != cx.entity_id()
        {
            return;
        }
        let Some(mut clip) = self.drag_clip(drag) else {
            return;
        };
        clip.cut = w.modifiers().shift;
        if let Some(dest) = self.pane(pane).tab().device() {
            let cursor = w.mouse_position();
            let Some(b) = self.list_bounds[pane.index()]
                .get()
                .filter(|b| b.contains(&cursor))
            else {
                return;
            };
            let index = (f32::from(cursor.y - b.top() - dest.device_offset())
                / f32::from(theme::ROW))
            .floor() as usize;
            let Some((device, parent)) = dest.destination(Some(index)) else {
                return;
            };
            if pane == drag.pane && parent == clip.from && !w.modifiers().control {
                return;
            }
            let same = device == clip.device
                && dest.trail.get(1).map_or(&parent, |l| &l.id) == &clip.storage;
            clip.cut = !w.modifiers().control && (same || clip.cut);
            self.between(clip, pane, Some(index), w, cx)
        } else if let Some(parent) = self.device_local_drop(pane, w.mouse_position()) {
            self.send_to_local(clip, parent, w, cx)
        }
    }
    pub(crate) fn after_device_job(
        &mut self,
        job: &PortableCopy,
        success: bool,
        seq: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let (device, target) = match job {
            PortableCopy::Virtual { .. } | PortableCopy::Download { .. } => return,
            PortableCopy::Upload { device, .. } => (device, None),
            PortableCopy::Manage { device, action } => {
                if success
                    && self
                        .device_clip
                        .as_ref()
                        .is_some_and(|clip| Some(clip.sequence) == seq)
                {
                    self.device_clip = None
                }
                (
                    device,
                    if let DeviceAction::Between { target, .. } = action {
                        Some(target)
                    } else {
                        None
                    },
                )
            }
        };
        for pane in [PaneId::Left, PaneId::Right] {
            if self
                .pane(pane)
                .tab()
                .device()
                .is_some_and(|p| p.id() == device || target.is_some_and(|t| t == p.id()))
            {
                self.read_device_directory(pane, cx)
            }
        }
    }
    pub(super) fn save_device_file(
        &mut self,
        pane: PaneId,
        row: PortableEntry,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.panes[pane.index()].tab_mut().device_mut() else {
            return;
        };
        if page.copying.is_some() || row.folder {
            return;
        }
        let device = page.id().to_owned();
        let flag = Arc::new(AtomicBool::new(false));
        page.copying = Some(flag.clone());
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("另存到电脑...").into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let outcome = prompt.await;
            let _ = weak.update_in(cx, move |this, w, cx| {
                let Some(page) = this
                    .panes
                    .iter_mut()
                    .flat_map(|p| &mut p.tabs)
                    .filter_map(|t| t.portable.as_deref_mut())
                    .find(|p| p.copying.as_ref().is_some_and(|f| Arc::ptr_eq(f, &flag)))
                else {
                    return;
                };
                page.copying = None;
                cx.notify();
                if this.privacy.active() || flag.load(Ordering::Acquire) {
                    return;
                }
                match outcome {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => this.queue_device(
                        PortableCopy::Download {
                            device,
                            items: vec![row],
                            parent: paths[0].clone(),
                        },
                        w,
                        cx,
                    ),
                    Ok(Ok(_)) => {}
                    _ => this.show_file_error(tr("无法选择目标文件夹").to_owned(), cx),
                }
            });
        })
        .detach();
        cx.notify();
    }
}
