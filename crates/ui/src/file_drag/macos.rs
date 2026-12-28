//! GPUI 仍在处理左键事件时把拖动交给 AppKit, 不在异步任务中保存视图指针.
use gpui::{AppContext, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::c_void, io, path::PathBuf, ptr::NonNull};
use xfm_platform::{MacPromise, Platform};

use super::{Arc, Context, PaneId, Workspace};

static RECEIVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        RECEIVING.store(false, std::sync::atomic::Ordering::Release)
    }
}

impl Workspace {
    pub(super) fn receive_attachments(
        &mut self,
        id: PaneId,
        tab: usize,
        parent: PathBuf,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if RECEIVING.swap(true, std::sync::atomic::Ordering::AcqRel) {
            self.shell_menu_feedback(xfm_core::tr("请等待当前文件操作结束"), cx);
            return;
        }
        let permit = Permit;
        let Ok(receive) = self.browser.platform.mac_incoming() else {
            self.shell_menu_feedback(xfm_core::tr("当前无法拖入, 未复制"), cx);
            return;
        };
        let Some(source) = self.pane(id).tabs.iter().find(|t| t.id == tab) else {
            return;
        };
        let source = source.path().to_owned();
        let platform = self.browser.platform.clone();
        let target = parent.clone();
        self.open_wait_feedback(xfm_core::tr("正在接收附件..."), cx);
        cx.spawn_in(w,async move|weak,cx|{
            let _permit=permit;
            let result=async{
                let (folder,expected)=cx.background_spawn(async move{
                    let expected=platform.file_ops().ok_or(io::ErrorKind::Unsupported)?.inspect(&target)?.stamp.id;
                    Ok::<_,io::Error>((xfm_filesystem::promises::Incoming::create()?,expected))
                }).await?;
                let (tx,rx)=async_channel::bounded(64);
                let n=receive(folder.root(),Arc::new(move|item|{let _=tx.try_send(item);}))?;
                let fetch=async{
                    let mut paths=Vec::with_capacity(n);
                    for _ in 0..n{ paths.push(rx.recv().await.map_err(|_|io::ErrorKind::BrokenPipe)??); }
                    Ok::<_,io::Error>(paths)
                };
                let paths=futures_lite::future::race(fetch,async{
                    gpui::Timer::after(std::time::Duration::from_secs(60)).await;
                    Err(io::ErrorKind::TimedOut.into())
                }).await;
                let api=weak.read_with(cx,|ws,_|ws.browser.platform.clone()).map_err(|_|io::ErrorKind::Interrupted)?;
                let target=parent.clone();
                cx.background_spawn(async move{
                    let paths=paths?;
                    if api.file_ops().ok_or(io::ErrorKind::Unsupported)?.inspect(&target)?.stamp.id!=expected{return Err(io::ErrorKind::InvalidData.into())}
                    folder.finish(paths)
                }).await
            }.await;
            let _=weak.update_in(cx,|ws,w,cx|{
                if ws.privacy.active() {cx.background_spawn(async move{drop(result)}).detach();return}
                match result{
                    Ok(files) if ws.pane(id).tabs.iter().any(|t| t.id == tab && t.path() == source && t.navigation.pending().is_none() && !t.virtual_location() && !t.search.active()) && ws.operations.can_transfer()=>{
                        ws.enqueue_staged(files,parent,w,cx);
                    }
                    other=>{
                        let text=if matches!(other,Err(ref e) if e.kind()==io::ErrorKind::TimedOut){"接收附件超时, 未复制"}else{"当前无法拖入, 未复制"};
                        cx.background_spawn(async move{drop(other)}).detach();
                        ws.shell_menu_feedback(xfm_core::tr(text),cx)
                    }
                }
            });
        }).detach();
    }
}
fn view(window: &Window) -> io::Result<NonNull<c_void>> {
    match HasWindowHandle::window_handle(window)
        .map_err(|err| io::Error::other(err.to_string()))?
        .as_raw()
    {
        RawWindowHandle::AppKit(handle) => Ok(handle.ns_view),
        _ => Err(io::ErrorKind::Unsupported.into()),
    }
}

pub(crate) fn promise(api: &dyn Platform, w: &Window, items: Vec<MacPromise>) -> io::Result<()> {
    // 当前 UI 线程同步借用 w 的 NSView, 不在回调结束后持有.
    unsafe { api.mac_drag_promises(view(w)?, items) }
}

pub(crate) fn files(
    api: &dyn Platform,
    w: &Window,
    paths: &[PathBuf],
    directories: &[bool],
    leader: usize,
) -> io::Result<()> {
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| !p.is_absolute() || p.file_name().is_none())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // 同上.只将文件 URL 交给 AppKit, 会话只允许复制.
    unsafe { api.mac_drag_files(view(w)?, paths, directories, leader) }
}
