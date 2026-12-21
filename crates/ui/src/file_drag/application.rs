use super::*;
use gpui_component::{WindowExt, dialog::DialogButtonProps};
use std::ffi::OsStr;
use xfm_core::tr;
use xfm_platform::{FileStamp, ObjectKind, Platform};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    Internal,
    ExternalCopy,
}
impl Origin {
    pub(super) fn allows(self, index: usize) -> bool {
        self == Self::Internal || matches!(index, 0 | 3)
    }
}
#[test]
fn external_copy_cannot_move_through_a_folder_shortcut() {
    assert_eq!(
        [0, 1, 2, 3].map(|i| Origin::ExternalCopy.allows(i)),
        [true, false, false, true]
    );
    assert!((0..4).all(|i| Origin::Internal.allows(i)));
}
fn extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(OsStr::new(ext)))
}

fn resolve(platform: &dyn Platform, target: PathBuf) -> Option<(PathBuf, FileStamp)> {
    #[cfg(target_os = "macos")]
    let path = if platform.is_application(&target)
        && !std::fs::symlink_metadata(&target).ok()?.is_symlink()
    {
        target
    } else {
        let dest = PathBuf::from(platform.shortcut_target(&target)?);
        target.parent()?.join(dest)
    };
    #[cfg(windows)]
    let path = if extension(&target, "lnk") {
        PathBuf::from(platform.shortcut_target(&target)?)
    } else {
        target
    };
    if !path.is_absolute() {
        return None;
    }
    let stamp = platform.file_ops()?.inspect(&path).ok()?.stamp;
    match stamp.kind {
        ObjectKind::Directory => Some((path, stamp)),
        #[cfg(windows)]
        ObjectKind::File if extension(&path, "exe") => Some((path, stamp)),
        _ => None,
    }
}

impl Workspace {
    pub(super) fn app_at(&self, id: PaneId, cursor: Point<Pixels>) -> Option<PathBuf> {
        let bounds = self.list_bounds[id.index()].get()?;
        if !bounds.contains(&cursor)
            || cursor.x >= bounds.right() - px(12.)
            || !self.item_hit(id, cursor)
        {
            return None;
        }
        let tab = self.pane(id).tab();
        if tab.virtual_location() || tab.navigation.pending().is_some() {
            return None;
        }
        let index = tab.hit_index(
            cursor.x - bounds.left(),
            cursor.y - bounds.top() - tab.scroll.0.borrow().base_handle.offset().y,
        );
        let file = tab.visible()?.entry(index)?;
        #[cfg(target_os = "macos")]
        return (file.kind == Kind::Application
            || file.symlink && file.kind == Kind::Directory
            || extension(&file.path, "alias")
            || (file.symlink && extension(&file.path, "app")))
        .then(|| file.path.clone());
        #[cfg(windows)]
        (file.kind == Kind::File
            && !file.symlink
            && (extension(&file.path, "exe") || extension(&file.path, "lnk")))
        .then(|| file.path.clone())
    }

    pub(super) fn application_target(
        &self,
        drag: &FileDrag,
        pos: Point<Pixels>,
    ) -> Option<(PaneId, PathBuf)> {
        let active = drag.active.as_ref()?;
        if drag.right
            || self.tools.maximized
            || self.drag_location(drag.source.pane)? != drag.source
        {
            return None;
        }
        for location in [&drag.source, &drag.target] {
            let id = location.pane;
            if id != PaneId::Results
                && (self.dual || self.active == id)
                && self.drag_location(id).as_ref() == Some(location)
                && let Some(path) = self.app_at(id, pos)
                && !active.paths.contains(&path)
            {
                return Some((id, path));
            }
        }
        None
    }

    pub(super) fn application_hint(
        &self,
        drag: &FileDrag,
        cursor: Point<Pixels>,
        w: &Window,
    ) -> Option<String> {
        let keys = w.modifiers();
        if (cfg!(windows) && (keys.alt || (keys.control && keys.shift)))
            || (keys.platform && keys.alt)
        {
            return None;
        }
        let (_, app) = self.application_target(drag, cursor)?;
        let label = if extension(&app, if cfg!(windows) { "exe" } else { "app" }) {
            tr("使用此应用打开?")
        } else {
            tr("交给目标应用或快捷方式...")
        };
        Some(format!("{}  {}", label, app.file_name()?.to_string_lossy()))
    }

    pub(super) fn offer_application(
        &mut self,
        target: PathBuf,
        paths: Vec<PathBuf>,
        origin: Origin,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || paths.contains(&target) || self.privacy.active() {
            return;
        }
        let platform = self.browser.platform.clone();
        let task = cx.background_spawn(async move { resolve(platform.as_ref(), target) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if this.privacy.active() || w.has_active_dialog(cx) {
                    return;
                }
                let Some((program, stamp)) = result else {
                    this.shell_menu_feedback(tr("仅支持应用程序或指向应用和文件夹的快捷方式"), cx);
                    return;
                };
                if stamp.kind == ObjectKind::Directory
                    && !this.browser.platform.is_application(&program)
                {
                    this.drop_choices(paths, program, origin, w, cx);
                    return;
                }
                if paths.contains(&program) {
                    return;
                }
                let summary = format!("{} {}", paths.len(), tr("项"));
                let owner = cx.weak_entity();
                let placement =
                    crate::operations::dialog_drag::DialogDrag::named("open-with-app", true, cx);
                let p = this.palette;
                let paths = Arc::new(paths);
                w.open_dialog(cx, move |dialog, win, _| {
                    let owner = owner.clone();
                    let items = paths.clone();
                    let app = program.clone();
                    let details = paths.clone();
                    let list =
                        gpui::uniform_list("drop-open-items", details.len(), move |range, _, _| {
                            range
                                .map(|i| {
                                    let path = &details[i];
                                    let name = path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned();
                                    let full = path.display().to_string();
                                    let dir = path
                                        .parent()
                                        .map(|p| p.display().to_string())
                                        .unwrap_or_default();
                                    div()
                                        .id(("open-name", i))
                                        .h(px(24.))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().min_w_0().flex_1().truncate().child(name))
                                        .child(
                                            div()
                                                .max_w(gpui::relative(0.52))
                                                .truncate()
                                                .text_color(p.muted)
                                                .child(dir),
                                        )
                                        .tooltip(move |w, cx| {
                                            gpui_component::tooltip::Tooltip::new(full.clone())
                                                .build(w, cx)
                                        })
                                })
                                .collect::<Vec<_>>()
                        })
                        .h(px(paths.len().min(5) as f32 * 24.))
                        .w_full();

                    placement
                        .standard(
                            dialog,
                            win,
                            tr("使用此应用打开?"),
                            564.,
                            270. + paths.len().min(5) as f32 * 24.,
                        )
                        .confirm()
                        .button_props(
                            DialogButtonProps::default()
                                .ok_text(tr("打开"))
                                .cancel_text(tr("取消")),
                        )
                        .child(
                            div()
                                .id("drop-app-info")
                                .max_h(px(116.))
                                .overflow_y_scroll()
                                .child(crate::operations::operation_field(
                                    p,
                                    "项目",
                                    summary.clone(),
                                ))
                                .child(crate::operations::operation_field(
                                    p,
                                    "应用程序",
                                    program.display().to_string(),
                                )),
                        )
                        .child(
                            div()
                                .py_1()
                                .px_2()
                                .bg(p.alternate)
                                .border_1()
                                .border_color(p.border)
                                .child(list),
                        )
                        .child(
                            div()
                                .text_color(p.muted)
                                .text_size(theme::SMALL_TEXT)
                                .child(tr("仅向应用传递所选路径, 不执行快捷方式附加参数")),
                        )
                        .on_ok(move |_, _, cx| {
                            let _ = owner.update(cx, |ws, cx| {
                                if ws.privacy.active() {
                                    return;
                                }
                                let platform = ws.browser.platform.clone();
                                let paths = items.clone();
                                let program = app.clone();
                                let task = cx.background_spawn(async move {
                                    platform.open_with_program(&program, stamp, &paths)
                                });
                                cx.spawn(async move |weak, cx| {
                                    if let Err(e) = task.await {
                                        let _ = weak.update(cx, |ws, cx| {
                                            ws.shell_menu_feedback(
                                                &format!("{} | {e}", tr("无法打开应用程序")),
                                                cx,
                                            )
                                        });
                                    }
                                })
                                .detach();
                            });
                            true
                        })
                });
            });
        })
        .detach();
    }
}
