//! 用独立媒体进程读可定位的 WPD 流. 驱动不支持时需用户点击后才暂存.
use super::*;
use async_channel::{Receiver, Sender};
use xfm_preview::media::Event;
pub(super) fn mime(name: &str) -> Option<&'static str> {
    xfm_preview::media::playback_mime(&name.rsplit_once('.')?.1.to_ascii_lowercase())
}
fn run(
    api: &dyn Platform,
    source: DeviceFile,
    mime: &str,
    local: Option<Arc<LocalCopy>>,
    tx: &Sender<Event>,
) -> Option<()> {
    let player = if let Some(copy) = &local {
        api.open_media(&copy.entry.path, mime)
    } else {
        api.open_device_media(&source.device, &source.object, mime)
    }
    .ok()?;
    xfm_preview::media::stream(
        player,
        mime.starts_with("video/"),
        || tx.is_closed(),
        |event| tx.send_blocking(event).is_ok(),
    )
}
impl Preview {
    pub(in crate::preview) fn device_player(
        &mut self,
        mime: &'static str,
        local: Option<Arc<LocalCopy>>,
        delay: Duration,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.device.source.clone() else {
            return;
        };
        let platform = self.device.platform.clone();
        let serial = self.serial;
        let (tx, rx): (Sender<Event>, Receiver<Event>) = async_channel::bounded(2);
        let wait = cx.background_executor().timer(delay);
        self.task = Some(cx.spawn_in(win, async move |weak, cx| {
            wait.await;
            cx.background_spawn(async move {
                let _ = run(&*platform, item, mime, local, &tx);
            })
            .detach();
            while let Ok(event) = rx.recv().await {
                if weak
                    .update_in(cx, |v, w, cx| {
                        if v.serial != serial {
                            return false;
                        }
                        v.receive_media(event, w, cx);
                        cx.notify();
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    return;
                }
            }
            let _ = weak.update_in(cx, |v, w, cx| {
                if v.serial != serial {
                    return;
                }
                v.clear(w);
                v.reason = tr(if v.device.fallback {
                    "无法播放此媒体"
                } else {
                    "无法直接播放, 点击加载以暂存完整文件"
                });
                v.network.offer = !v.device.fallback;
                v.device.fallback = true;
                cx.notify()
            });
        }));
    }
}
