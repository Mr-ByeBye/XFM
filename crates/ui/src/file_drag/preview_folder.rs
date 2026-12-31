//! 预览只是额外的落点. 复制, 移动, 确认和冲突处理沿用列表的操作队列.
use super::*;
use crate::preview::FolderTarget;
use gpui_component::WindowExt;

impl Workspace {
    pub(crate) fn preview_drag_path(&self) -> Option<&Path> {
        Some(
            &self
                .file_drag
                .as_ref()?
                .active
                .as_ref()?
                .folder
                .as_ref()?
                .path,
        )
    }

    pub(super) fn preview_drop_at(
        &self,
        drag: &FileDrag,
        pos: Point<Pixels>,
        w: &mut Window,
        cx: &mut gpui::App,
    ) -> Option<FolderTarget> {
        if !self.toolbar_settings.preview_pane.visible
            || self.privacy.active()
            || !self.operations.can_transfer()
            || w.has_active_dialog(cx)
        {
            return None;
        }
        let v = self.pane_preview_item(cx)?;
        let dest = v.folder_target(pos, w)?;
        let source = self.live_drag_source(drag)?;
        let active = drag.active.as_ref()?;
        (source == &drag.source
            && active.tabs.over.is_none()
            && !active
                .paths
                .iter()
                .any(|src| dest.path.starts_with(src) || src.parent() == Some(dest.path.as_path())))
        .then_some(dest)
    }

    pub(super) fn finish_preview_drop(
        &mut self,
        drag: FileDrag,
        pos: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = drag.active.as_ref() else {
            return;
        };
        let Some(target) = self.preview_drop_at(&drag, pos, w, cx) else {
            return;
        };
        if !active.folder.as_ref().is_some_and(|previous| {
            previous.path == target.path && previous.serial == target.serial
        }) {
            self.shell_menu_feedback(xfm_core::tr("目标已改变或有操作正在执行, 未复制"), cx);
            return;
        }
        let intent = active.intent(w.modifiers(), &target.path);
        let api = self.browser.platform.clone();
        let job = cx.background_spawn(async move {
            let ok = target.valid(api.as_ref());
            (target, ok)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (target, valid) = job.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if !valid
                    || this.privacy.active()
                    || w.has_active_dialog(cx)
                    || !this.operations.can_transfer()
                    || this.live_drag_source(&drag).is_none()
                {
                    this.shell_menu_feedback(
                        xfm_core::tr("目标已改变或有操作正在执行, 未复制"),
                        cx,
                    );
                    return;
                }
                if drag.right || matches!(intent, intent::Intent::Shortcut) {
                    if let Some(active) = drag.active {
                        this.drop_choices(
                            active.into_paths(),
                            target.path,
                            application::Origin::Internal,
                            w,
                            cx,
                        );
                    }
                } else {
                    let pane = drag.source.pane;
                    this.submit_drag(drag, pane, target.path, intent, w, cx);
                }
            });
        })
        .detach()
    }
}
