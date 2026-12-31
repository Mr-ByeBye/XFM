//! 网络预览的授权仅跟随当前项目. 最近一次已解码的图片可在两个窗口之间交接,
//! 不把它变成按路径复用的长期缓存.
use super::*;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};
use xfm_core::{NetworkMode, tr};

#[derive(Default)]
pub(super) struct State {
    pub(super) remote: bool,
    pub(super) manual: bool,
    pub(super) offer: bool,
    pub(super) held: bool,
    adjacent: Option<Task<()>>,
}

#[derive(Clone)]
pub(super) struct Picture {
    entry: Entry,
    origin: Origin,
    image: Arc<RenderImage>,
    source: (u32, u32),
    edge: u32,
    sizes: Vec<u32>,
}

fn transferable(entry: &Entry, to_window: bool) -> bool {
    // 固定窗格可以接收当前动画帧. 弹回独立窗口时让解码器重新接管动画.
    xfm_preview::is_image(entry)
        && !entry.symlink
        && !entry
            .details
            .attributes()
            .is_some_and(|a| a.offline || a.link)
        && !(to_window
            && entry
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("gif") || s.eq_ignore_ascii_case("webp")))
}

impl Preview {
    pub(super) fn outgoing_picture(&self) -> Option<Picture> {
        if !self.network.remote
            || !matches!(self.origin, Origin::List(..))
            || self.pdf.is_some()
            || !transferable(&self.entry, self.pane.is_some())
        {
            return None;
        }
        Some(Picture {
            image: self.image.clone()?,
            source: self.source?,
            edge: self.edge,
            sizes: self.icon_sizes.clone(),
            entry: self.entry.clone(),
            origin: self.origin.clone(),
        })
    }

    pub(super) fn receive_picture(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(still) = self.resume.picture.take() else {
            return false;
        };
        if !still.origin.same_source(&self.origin)
            || !transferable(&self.entry, self.pane.is_none())
            || !same_file(&still.entry, &self.entry)
        {
            return false;
        }
        self.image = Some(still.image);
        self.source = Some(still.source);
        self.icon_sizes = still.sizes;
        self.edge = still.edge;
        self.network.remote = true;
        self.network.held = true;
        self.reason = "";
        self.restore_picture();
        self.fit_first_picture(win, cx);
        cx.notify();
        true
    }

    pub(super) fn stop_prefetch(&mut self) {
        self.network.adjacent = None;
        if let Some(provider) = &self.provider {
            provider.cancel_prefetch();
        }
    }

    pub(super) fn network_controls(&self, cx: &Context<Self>) -> gpui::Div {
        let serial = self.serial;
        let load = Button::new("network-load-once")
            .small()
            .primary()
            .label(tr(if self.entry.kind == xfm_core::Kind::Directory {
                "加载此文件夹"
            } else {
                "加载此文件"
            }))
            .on_click(cx.listener(move |this, _, win, cx| {
                if this.network.offer && this.serial == serial {
                    this.network.manual = true;
                    this.load(false, win, cx);
                }
            }));
        let settings = Button::new("network-preferences")
            .small()
            .ghost()
            .label(tr("预览设置"))
            .on_click(cx.listener(|this, _, win, cx| {
                let _ = this
                    .owner
                    .update(cx, |main, cx| main.open_preview_settings(win, cx));
            }));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(theme::GAP)
            .child(load)
            .child(settings)
    }

    // 只有网络文件已显示且用户开启了预读才查找前后图片, 在后台按可见顺序查找.
    pub(super) fn pane_neighbors(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let prefs = self.prefs.network;
        if !self.network.remote
            || !prefs.prefetch
            || prefs.mode == NetworkMode::Off
            || self.pane.is_none()
            || !xfm_preview::is_image(&self.entry)
        {
            return;
        }
        let Origin::List(id, tab_id) = self.origin else {
            return;
        };
        let Ok(Some(list)) = self.owner.read_with(cx, |main, _| {
            let tab = main.pane(id).tab();
            if !main.privacy.active() && tab.id == tab_id && tab.navigation.pending().is_none() {
                tab.listing.clone()
            } else {
                None
            }
        }) else {
            return;
        };
        let path = self.entry.path.clone();
        let order = Arc::downgrade(&list.order);
        let snapshot = Arc::downgrade(&list.snapshot);
        let edge = picture_edge(self.stage_bounds(win).size, win.scale_factor());
        let serial = self.serial;
        self.network.adjacent = Some(cx.spawn(async move |weak, cx| {
            let neighbors = cx
                .background_spawn(async move {
                    let Some(row) = list.row_for(&path) else {
                        return Vec::new();
                    };
                    let photo = |i| {
                        list.entry(i)
                            .filter(|e| {
                                xfm_preview::is_image(e) && e.path.parent() == path.parent()
                            })
                            .cloned()
                    };
                    [
                        (row + 1..list.order.len()).find_map(photo),
                        (0..row).rev().find_map(photo),
                    ]
                    .into_iter()
                    .flatten()
                    .collect()
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.serial != serial || this.prefs.network != prefs || neighbors.is_empty() {
                    return;
                }
                let valid = this
                    .owner
                    .read_with(cx, |main, _| {
                        let tab = main.pane(id).tab();
                        !main.privacy.active()
                            && tab.id == tab_id
                            && tab.navigation.pending().is_none()
                            && tab.listing.as_ref().is_some_and(|l| {
                                order.ptr_eq(&Arc::downgrade(&l.order))
                                    && snapshot.ptr_eq(&Arc::downgrade(&l.snapshot))
                            })
                    })
                    .unwrap_or(false);
                if valid && let Some(p) = &this.provider {
                    p.prefetch_with(&this.entry, neighbors, edge, prefs);
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::Kind;

    #[test]
    fn only_static_network_snapshots_are_reused_when_reopening() {
        let mut item = Entry {
            path: "test.jpg".into(),
            size: Some(100),
            label: xfm_core::EntryLabel::custom("test.jpg".into(), Some("JPG".into())),
            kind: Kind::File,
            modified: None,
            hidden: false,
            symlink: false,
            details: Default::default(),
        };
        assert!(transferable(&item, true));
        item.symlink = true;
        assert!(!transferable(&item, false));
        item.symlink = false;
        item.label = xfm_core::EntryLabel::custom("test.jpg".into(), Some("WebP".into()));
        assert!(transferable(&item, false));
        assert!(!transferable(&item, true));
        item.label = xfm_core::EntryLabel::custom("test.jpg".into(), Some("pdf".into()));
        assert!(!transferable(&item, false));
    }
}
