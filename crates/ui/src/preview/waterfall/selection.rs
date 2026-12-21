use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(in crate::preview) struct Picks {
    pub(in crate::preview) set: BTreeSet<usize>,
    anchor: Option<usize>,
    exporting: std::sync::Arc<()>,
}
impl Picks {
    pub(super) fn new(index: Option<usize>) -> Self {
        Self {
            set: index.into_iter().collect(),
            anchor: index,
            exporting: Default::default(),
        }
    }
    pub(super) fn toggle(&mut self, index: usize, add: bool, range: bool) {
        self.exporting = Default::default();
        if range {
            let from = *self.anchor.get_or_insert(index);
            if !add {
                self.set.clear()
            }
            self.set.extend(from.min(index)..=from.max(index));
        } else {
            if !self.set.insert(index) {
                self.set.remove(&index);
            }
            self.anchor = Some(index);
        }
    }
    pub(super) fn all(&mut self, len: usize) {
        self.exporting = Default::default();
        self.set = (0..len).collect();
        self.anchor = (len > 0).then_some(0);
    }
    fn batch(&self, hit: Option<usize>) -> Vec<usize> {
        match hit {
            Some(i) if !self.set.contains(&i) => vec![i],
            _ => self.set.iter().copied().collect(),
        }
    }
}

impl Preview {
    pub(in crate::preview) fn export_photos(
        &mut self,
        hit: Option<usize>,
        drag: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(wall) = self.wall.as_mut().filter(|v| v.grid() && v.local()) else {
            return;
        };
        #[cfg(windows)]
        let Some(hwnd) = clip::owner(w) else { return };
        let Ok(Some(api)) = self.owner.read_with(cx, |o, _| {
            (!o.privacy.active()).then(|| o.browser.platform.clone())
        }) else {
            return;
        };
        let indices = wall.picks.batch(hit);
        if indices.is_empty() {
            return;
        }
        // 新操作,改变选区或关闭预览会终止尚在检查来源的旧批次.
        wall.picks.exporting = Default::default();
        let batch = Arc::downgrade(&wall.picks.exporting);
        let album = wall.album.clone();
        #[cfg(target_os = "macos")]
        if drag {
            // 与文件列表相同, 直接在当前事件中发布只读 URL.无需为 Finder 预读像素或生成副本.
            let leader = hit
                .and_then(|index| indices.iter().position(|&i| i == index))
                .unwrap_or_default();
            let paths = indices
                .iter()
                .map(|&i| {
                    let e = album.images.get(i)?;
                    (!e.symlink && e.kind == xfm_core::Kind::File).then(|| e.path.clone())
                })
                .collect::<Option<Vec<_>>>();
            if paths.is_none_or(|paths| {
                crate::file_drag::macos::files(&*api, w, &paths, &vec![false; paths.len()], leader)
                    .is_err()
            }) {
                self.flash(tr("无法导出选中项目"), cx);
            }
            return;
        }
        let sequence = (!drag).then(|| clip::sequence(&*api)).flatten();
        let serial = self.serial;
        cx.spawn_in(w, async move |weak, cx| {
            // 先在后台核对每个来源. 任一文件消失或已变化都拒绝整个批次.
            let check = api.clone();
            let source = album.clone();
            let active = batch.clone();
            let ready = cx
                .background_spawn(async move {
                    indices
                        .into_iter()
                        .map(|i| {
                            source.read_child(
                                check.as_ref(),
                                i,
                                u64::MAX,
                                || active.strong_count() == 0,
                                |_, _| Some(source.images[i].path.clone()),
                            )
                        })
                        .collect::<Option<Vec<_>>>()
                })
                .await;
            let valid = weak
                .read_with(cx, |v, cx| {
                    v.serial == serial
                        && v.wall
                            .as_ref()
                            .is_some_and(|wall| wall.grid() && Arc::ptr_eq(&album, &wall.album))
                        && v.owner
                            .read_with(cx, |o, _| !o.privacy.active())
                            .unwrap_or(false)
                })
                .unwrap_or(false);
            if !valid || batch.strong_count() == 0 {
                return;
            }
            // OLE 在窗口线程运行. COPY 是唯一允许的效果, 不修改系统剪贴板和原图.
            #[cfg(target_os = "macos")]
            let ok = ready.is_some_and(|paths| {
                sequence.is_some()
                    && clip::sequence(&*api) == sequence
                    && api.mac_copy_files(&paths).is_ok()
            });
            #[cfg(windows)]
            let ok = if drag {
                ready.is_some_and(|paths| api.windows_drag_files(hwnd, &paths).is_ok())
            } else {
                ready.is_some_and(|paths| {
                    sequence.is_some()
                        && api
                            .set_clipboard_files(hwnd, &paths, false, sequence)
                            .is_ok()
                })
            };
            let _ = weak.update_in(cx, |v, _, cx| {
                if v.serial == serial {
                    if !ok && !drag && sequence != clip::sequence(&*api) {
                        v.flash(tr("剪贴板已变化, 未覆盖"), cx)
                    } else if !ok {
                        v.flash(tr("无法导出选中项目"), cx)
                    } else if !drag {
                        v.flash(tr("已复制"), cx)
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn additive_ranges_and_grabbing_outside_selection() {
        let mut picks = Picks::default();
        picks.toggle(2, true, false);
        picks.toggle(7, true, false);
        picks.toggle(5, true, true);
        assert_eq!(picks.batch(Some(6)), [2, 5, 6, 7]);
        assert_eq!(picks.batch(Some(8)), [8]);
        picks.toggle(6, false, true);
        assert_eq!(picks.batch(None), [6, 7]);
        picks.toggle(7, true, false);
        assert_eq!(picks.batch(None), [6]);
        let old = Arc::downgrade(&picks.exporting);
        picks.all(5);
        assert!(old.upgrade().is_none());
        assert_eq!(picks.batch(Some(1)), [0, 1, 2, 3, 4]);
        picks.all(0);
        assert!(picks.batch(None).is_empty());
    }
}
