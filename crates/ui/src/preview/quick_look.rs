use super::*;
use std::{io, path::PathBuf};
use xfm_platform::PreviewAccess;
use xfm_preview::{MacRenderer, mac_renderer};

struct Request {
    path: PathBuf,
    result: async_channel::Sender<io::Result<bool>>,
    started: Option<async_channel::Sender<()>>,
}

// 每个工作区最多一个系统预览线程和一个待处理请求.取消时关闭接收端,
// 即使当前挂载点检查尚未返回, 快速切换也不会堆积线程或文件名.
#[derive(Default)]
pub(crate) struct QuickLook {
    queue: Option<async_channel::Sender<Request>>,
    active: Option<(PathBuf, Origin, Task<()>)>,
}

impl QuickLook {
    pub(super) fn cancel(&mut self) {
        self.active = None;
    }

    pub(super) fn continues(&self, origin: &Origin) -> bool {
        self.active
            .as_ref()
            .is_some_and(|(_, from, _)| from.same_source(origin))
    }

    pub(super) fn toggle_off(&mut self, file: &Entry, origin: &Origin) -> bool {
        self.active
            .take()
            .is_some_and(|(path, from, _)| path == file.path && from.same_source(origin))
    }

    #[cfg(feature = "perf-probe")]
    pub(crate) fn running(&self) -> bool {
        self.active.is_some()
    }

    fn enqueue(
        &mut self,
        platform: Arc<dyn xfm_platform::Platform>,
        job: Request,
    ) -> io::Result<()> {
        if let Some(queue) = &self.queue
            && !queue.is_closed()
        {
            return queue
                .force_send(job)
                .map(|_| ())
                .map_err(|_| io::ErrorKind::BrokenPipe.into());
        }
        let (queue, requests) = async_channel::bounded::<Request>(1);
        std::thread::Builder::new()
            .name("xfm-quick-look".into())
            .spawn(move || {
                while let Ok(Request {
                    path,
                    result,
                    started,
                }) = requests.recv_blocking()
                {
                    if result.is_closed() {
                        continue;
                    }
                    let outcome = if platform.preview_summary_access(&path) == PreviewAccess::Local
                    {
                        platform
                            .mac_quick_look(&path, &|| result.is_closed(), &|| {
                                if let Some(started) = &started {
                                    let _ = started.try_send(());
                                }
                            })
                            .map(|_| true)
                    } else {
                        Ok(false)
                    };
                    let _ = result.try_send(outcome);
                }
            })?;
        queue.try_send(job).map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.queue = Some(queue);
        Ok(())
    }
}

impl Workspace {
    // 只跟随原列表的单选. 不让另一个面板或多选意外打开新的预览窗口
    pub(crate) fn follow_quick_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, Origin::List(id, serial), _)) = &self.quick_look.active else {
            return;
        };
        let pane = self.pane(*id);
        let tab = pane.tab();
        if self.file_target() != *id
            || tab.id != *serial
            || !pane.list_focus.is_focused(window)
            || self.privacy.active()
            || window.has_active_dialog(cx)
            || self.file_drag.is_some()
            || tab.navigation.pending().is_some()
            || tab.preview.is_some()
            || tab.selection_count() != 1
        {
            return;
        }
        let Some(next) = tab.selection.cursor().filter(|p| tab.selection.contains(p)) else {
            return;
        };
        if next == path.as_path() {
            return;
        }
        let Some(entry) = tab
            .listing
            .as_ref()
            .and_then(|list| list.entry(list.row_for(next)?))
            .cloned()
        else {
            return;
        };
        let origin = Origin::List(*id, *serial);
        if mac_renderer(&entry, xfm_core::MacPreviewEngine::System, true) == MacRenderer::External {
            self.preview_entry(entry, origin, None, window, cx);
        } else {
            self.quick_look.cancel();
        }
    }

    pub(crate) fn menu_quick_look(
        &mut self,
        pane: PaneId,
        file: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = Origin::List(pane, self.pane(pane).tab().id);
        if self.quick_look.toggle_off(file, &origin) {
            return;
        }
        if !self.try_quick_look(
            file,
            xfm_core::MacPreviewEngine::System,
            &origin,
            None,
            window.window_handle(),
            cx,
        ) {
            self.preview_entry(file.clone(), origin, None, window, cx);
        }
    }

    pub(super) fn try_quick_look(
        &mut self,
        file: &Entry,
        engine: xfm_core::MacPreviewEngine,
        origin: &Origin,
        pop: Option<&Bookmark>,
        parent: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(origin, Origin::List(..))
            || mac_renderer(file, engine, true) != MacRenderer::External
        {
            return false;
        }
        let (result, rx) = async_channel::bounded(1);
        // 系统预览结束时才返回结果, 从窗格弹出时需要单独确认进程已启动
        let (started, opening) = pop.map(|_| async_channel::bounded(1)).unzip();
        let job = Request {
            path: file.path.clone(),
            result,
            started,
        };
        if let Err(error) = self.quick_look.enqueue(self.browser.platform.clone(), job) {
            eprintln!("Quick Look queue: {:?}", error.kind());
            return false;
        }
        let entry = file.clone();
        let from = origin.clone();
        let position = pop.cloned();
        let task = cx.spawn(async move |weak, cx| {
            let mut popping = position.is_some();
            if let Some(opening) = opening
                && opening.recv().await.is_ok()
            {
                popping = false;
                let _ = parent.update(cx, |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if !this.privacy.active()
                            && this.pane_preview_item(cx).is_some_and(|item| {
                                same_file(&item.entry, &entry) && item.origin.same_source(&from)
                            })
                        {
                            this.finish_pop_preview(window, cx);
                        }
                    });
                });
            }
            let result = rx.recv().await;
            let _ = parent.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this
                        .quick_look
                        .active
                        .as_ref()
                        .is_none_or(|(path, source, _)| {
                            *path != entry.path || !source.same_source(&from)
                        })
                    {
                        return;
                    }
                    this.quick_look.cancel();
                    // 仅原列表仍在显示此次预览的文件时才恢复焦点或回退, 不抢其他窗口或输入框的焦点
                    let Origin::List(id, serial) = &from else {
                        return;
                    };
                    let pane = this.pane(*id);
                    let tab = pane.tab();
                    if tab.id != *serial
                        || this.file_target() != *id
                        || !tab.visible_selection().contains(&entry.path)
                        || this.privacy.active()
                        || this.file_drag.is_some()
                        || window.has_active_dialog(cx)
                        || tab.navigation.pending().is_some()
                    {
                        return;
                    }
                    match result {
                        Ok(Ok(true)) => {
                            if window.is_window_active() && window.focused(cx).is_none() {
                                pane.list_focus.focus(window);
                            }
                            return;
                        }
                        Ok(Ok(false)) => {}
                        Ok(Err(err)) => eprintln!("Quick Look: {:?}", err.kind()),
                        Err(_) => eprintln!("Quick Look worker disconnected"),
                    }
                    if !pane.list_focus.is_focused(window) {
                        return;
                    }
                    this.open_xfm_preview(entry, from, position, popping, window, cx);
                });
            });
        });
        self.quick_look.active = Some((file.path.clone(), origin.clone(), task));
        true
    }
}

pub(super) struct MacRequest {
    pub native_view: bool,
    pub check_access: bool,
}

impl Preview {
    pub(super) fn has_builtin_fallback(&self) -> bool {
        mac_renderer(&self.entry, xfm_core::MacPreviewEngine::Xfm, false) == MacRenderer::Builtin
    }

    pub(super) fn mac_preview_request(&self) -> MacRequest {
        if self.wall.is_some()
            || matches!(self.origin, Origin::Station(StationSource::Clipboard(_)))
        {
            return MacRequest {
                native_view: false,
                check_access: false,
            };
        }
        let standalone = self.pane.is_none() && matches!(self.origin, Origin::List(..));
        let requested = mac_renderer(&self.entry, self.prefs.mac_engine, standalone);
        // 独立窗口已经尝试过外部 Quick Look, 支持的文件回到内置解析.
        let native = match requested {
            MacRenderer::Builtin => false,
            MacRenderer::Embedded => true,
            MacRenderer::External => !self.has_builtin_fallback(),
        };
        MacRequest {
            native_view: native && !self.native_failed,
            check_access: requested != MacRenderer::Builtin,
        }
    }
}
