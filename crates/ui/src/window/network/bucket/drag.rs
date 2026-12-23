use super::*;

#[derive(Clone)]
pub(crate) struct ObjectDrag {
    pub owner: gpui::EntityId,
    pub pane: PaneId,
    pub tab: usize,
    pub index: usize,
    pub item: Object,
}

pub(super) struct Badge(pub String, pub Palette);
impl Render for Badge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(self.1.header)
            .text_color(self.1.accent)
            .p(theme::INSET)
            .max_w(px(320.))
            .truncate()
            .child(self.0.clone())
    }
}
impl Workspace {
    pub(crate) fn drop_objects(
        &mut self,
        drag: &ObjectDrag,
        to: PaneId,
        tab_id: usize,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.privacy.active() || drag.owner != cx.entity_id() || to == PaneId::Results {
            return;
        }
        let Some(tab) = self.pane(to).tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.navigation.pending().is_some()
            || tab.search.active()
            || !tab.path().is_absolute()
            || tab.virtual_location()
            || tab.preview.is_some()
        {
            return self.show_file_error(tr("请拖到已打开的本地文件夹").into(), cx);
        }
        let directory = tab.path().to_owned();
        let source = self.pane(drag.pane).tab();
        let Some(b) = source.network.bucket.as_ref().filter(|b| {
            source.id == drag.tab && b.ready() && b.rows.get(drag.index) == Some(&drag.item)
        }) else {
            return;
        };
        let items = if b.selected.contains(&drag.index) {
            b.selected.iter().map(|&i| b.rows[i].clone()).collect()
        } else {
            vec![drag.item.clone()]
        };
        if !items.iter().all(Object::actionable) {
            return self.show_file_error(tr("名称或版本不支持安全下载").into(), cx);
        }
        self.enqueue_downloads(b.connection.clone(), b.prefix.clone(), items, directory, cx);
    }
    pub(crate) fn upload_target(
        &self,
        cursor: gpui::Point<gpui::Pixels>,
    ) -> Option<(PaneId, usize)> {
        if self.privacy.active() || self.tools.maximized {
            return None;
        }
        for id in [PaneId::Left, PaneId::Right] {
            if !self.dual && id != self.active {
                continue;
            }
            let pane = self.pane(id);
            if let Some(tab) = self.tab_at(id, cursor) {
                if let Some(i) = pane.tabs.iter().position(|t| {
                    t.id == tab
                        && t.navigation.pending().is_none()
                        && t.network.bucket.as_ref().is_some_and(Panel::writable)
                }) {
                    return Some((id, i));
                }
            } else if self.accepts_upload(id)
                && self.list_bounds[id.index()]
                    .get()
                    .is_some_and(|b| b.contains(&cursor))
            {
                return Some((id, pane.current));
            }
        }
        None
    }
    pub(crate) fn accepts_upload(&self, id: PaneId) -> bool {
        let t = self.pane(id).tab();
        !self.privacy.active()
            && t.navigation.pending().is_none()
            && t.network.bucket.as_ref().is_some_and(Panel::writable)
    }
}
