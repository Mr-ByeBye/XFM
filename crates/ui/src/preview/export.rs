use super::*;
use xfm_core::tr;
#[derive(Clone, Copy)]
pub(super) enum Part {
    Member(usize),
    Photo(usize),
    Icon(u32),
}
struct Label;
impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(tr("复制"))
    }
}
impl Preview {
    pub(super) fn draggable(
        el: gpui::Stateful<gpui::Div>,
        part: Part,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let view = cx.weak_entity();
        el.on_drag(part, move |_, _, w, cx| {
            let view = view.clone();
            w.defer(cx, move |w, cx| {
                if !cx.stop_active_drag(w) {
                    return;
                }
                let _ = view.update(cx, |v, cx| match part {
                    Part::Photo(i) => v.export_photos(Some(i), true, w, cx),
                    Part::Member(i) => v.archive_files(Some(i), true, w, cx),
                    Part::Icon(edge) => v.drag_icon(edge, w, cx),
                });
            });
            cx.new(|_| Label)
        })
    }
    pub(super) fn archive_files(
        &mut self,
        index: Option<usize>,
        drag: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(Some(api)) = self.owner.read_with(cx, |o, _| {
            (!o.privacy.active()).then(|| o.browser.platform.clone())
        }) else {
            return;
        };
        let Some(a) = &mut self.archive else { return };
        if let Some(i) = index
            && !a.chosen(i)
        {
            a.select(i, false, false);
            cx.notify()
        }
        #[cfg(target_os = "macos")]
        {
            let Ok(items) = a
                .export(api.clone(), self.entry.clone())
                .and_then(|source| xfm_filesystem::promises::archive(api.clone(), source))
            else {
                return self.flash(tr("请检查名称冲突, 路径或选中内容是否超过 1 GiB"), cx);
            };
            if drag {
                if crate::file_drag::macos::promise(&*api, w, items).is_err() {
                    self.flash(tr("无法导出选中项目"), cx);
                }
                return;
            }
            let Some(seq) = clip::sequence(&*api) else {
                return;
            };
            let serial = self.serial;
            self.photo_task = Some(cx.spawn_in(w, async move |weak, cx| {
                let result = cx
                    .background_spawn(async move { xfm_filesystem::promises::clipboard(items) })
                    .await;
                let _ = weak.update_in(cx, |v, _, cx| {
                    if v.serial != serial
                        || !v
                            .owner
                            .read_with(cx, |o, _| !o.privacy.active())
                            .unwrap_or(false)
                    {
                        return;
                    }
                    let Ok((lease, paths)) = result else {
                        return v.flash(tr("无法导出选中项目"), cx);
                    };
                    if clip::sequence(&*api) != Some(seq) {
                        return v.flash(tr("剪贴板已变化, 未覆盖"), cx);
                    }
                    if api.mac_copy_files(&paths).is_err() {
                        return v.flash(tr("无法导出选中项目"), cx);
                    }
                    let stamp = clip::sequence(&*api);
                    cx.spawn(async move |_, cx| {
                        while stamp.is_some() && clip::sequence(&*api) == stamp {
                            cx.background_executor()
                                .timer(std::time::Duration::from_secs(2))
                                .await;
                        }
                        cx.background_spawn(async move { drop(lease) }).await;
                    })
                    .detach();
                    v.flash(tr("已复制"), cx)
                });
            }));
        }
        #[cfg(windows)]
        {
            let lease = self.device.active.clone();
            let entry = lease
                .as_ref()
                .map_or_else(|| self.entry.clone(), |l| l.entry.clone());
            let Ok(source) = a.export(api.clone(), entry, lease) else {
                return self.flash(tr("请检查名称冲突, 路径或选中内容是否超过 1 GiB"), cx);
            };
            let Some(hwnd) = clip::owner(w) else { return };
            cx.spawn_in(w, async move |weak, cx| {
                let ok = api.export_files(source, drag.then_some(hwnd)).is_ok();
                let _ = weak.update_in(cx, |v, _, cx| {
                    if !ok {
                        v.flash(tr("无法导出选中项目"), cx)
                    } else if !drag {
                        v.flash(tr("已复制"), cx)
                    }
                });
            })
            .detach();
        }
    }

    #[cfg(target_os = "macos")]
    fn drag_icon(&mut self, edge: u32, w: &mut Window, cx: &mut Context<Self>) {
        use std::io::{self, Read};
        let Ok(Some(api)) = self.owner.read_with(cx, |o, _| {
            (!o.privacy.active()).then(|| o.browser.platform.clone())
        }) else {
            return;
        };
        let Some(source) = self.photo_source(None) else {
            return;
        };
        let name = format!(
            "{}-{edge}.png",
            source
                .entry
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
        );
        let worker = api.clone();
        let result = xfm_filesystem::promises::bytes(api.clone(), name, move || {
            source
                .read(
                    &*worker,
                    || false,
                    |file, stamp, _| {
                        if stamp.bytes > 64 * 1024 * 1024 {
                            return Err(io::ErrorKind::FileTooLarge.into());
                        }
                        let mut data = Vec::new();
                        file.take(stamp.bytes).read_to_end(&mut data)?;
                        let mut pixels = xfm_preview::icon_pixels(&data, edge)
                            .ok_or(io::ErrorKind::InvalidData)?;
                        for px in pixels.pixels_mut() {
                            px.0.swap(0, 2);
                        }
                        let mut out = io::Cursor::new(Vec::new());
                        pixels
                            .write_to(&mut out, image::ImageFormat::Png)
                            .map_err(io::Error::other)?;
                        Ok(out.into_inner().into())
                    },
                )
                .map_err(io::Error::other)?
        })
        .and_then(|item| crate::file_drag::macos::promise(&*api, w, vec![item]));
        if result.is_err() {
            self.flash(tr("无法导出选中项目"), cx);
        }
    }
}
