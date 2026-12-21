use super::*;
use std::{io, path::PathBuf};
use xfm_platform::PreviewAccess;
use xfm_preview::{MacRenderer, mac_renderer};

struct Request {
    path: PathBuf,
    result: async_channel::Sender<io::Result<bool>>,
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
                while let Ok(Request { path, result }) = requests.recv_blocking() {
                    if result.is_closed() {
                        continue;
                    }
                    let outcome = if platform.preview_summary_access(&path) == PreviewAccess::Local
                    {
                        platform
                            .mac_quick_look(&path, &|| result.is_closed())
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
    pub(super) fn try_quick_look(
        &mut self,
        file: &Entry,
        origin: &Origin,
        pop: Option<&Bookmark>,
        parent: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(origin, Origin::List(..))
            || mac_renderer(file, self.desktop.preview.mac_engine, true) != MacRenderer::External
        {
            return false;
        }
        let (result, rx) = async_channel::bounded(1);
        let job = Request {
            path: file.path.clone(),
            result,
        };
        if let Err(error) = self.quick_look.enqueue(self.browser.platform.clone(), job) {
            eprintln!("Quick Look queue: {:?}", error.kind());
            return false;
        }
        let entry = file.clone();
        let from = origin.clone();
        let position = pop.cloned();
        let task = cx.spawn(async move |weak, cx| {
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
                    match result {
                        Ok(Ok(true)) => return,
                        Ok(Ok(false)) => {}
                        Ok(Err(err)) => eprintln!("Quick Look: {:?}", err.kind()),
                        Err(_) => eprintln!("Quick Look worker disconnected"),
                    }
                    if this.privacy.active()
                        || this.file_drag.is_some()
                        || window.has_active_dialog(cx)
                    {
                        return;
                    }
                    this.open_xfm_preview(entry, from, position, window, cx);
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
