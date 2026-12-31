use super::*;
use gpui::{Pixels, Point};
use xfm_platform::{ObjectKind, Platform, PreviewAccess};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FolderTarget {
    pub(crate) serial: u64,
    pub(crate) path: PathBuf,
    chain: Vec<(PathBuf, FileId)>,
    modified: Option<std::time::SystemTime>,
}

impl FolderTarget {
    // 未展开的目录还没有文件 ID, 对照枚举时的修改时间. 已展开目录还须匹配原来的 ID.
    pub(crate) fn valid(&self, api: &dyn Platform) -> bool {
        let Some(ops) = api.file_ops() else {
            return false;
        };
        let mut guards = Vec::new();
        for (path, id) in self
            .chain
            .iter()
            .map(|(p, id)| (p, Some(*id)))
            .chain(std::iter::once((&self.path, None)))
        {
            if api.preview_summary_access(path) != PreviewAccess::Local {
                return false;
            }
            let Ok(handle) = ops.guard_directory(path) else {
                return false;
            };
            let Ok(info) = ops.inspect_open_file(&handle) else {
                return false;
            };
            if info.stamp.kind != ObjectKind::Directory
                || !api.preview_attributes_allowed(info.stamp.attributes)
                || id.is_some_and(|expected| info.stamp.id != expected)
                || (id.is_none()
                    && self.modified.is_some()
                    && self.modified != info.metadata.modified().ok())
            {
                return false;
            }
            guards.push(handle);
            if path == &self.path {
                return true;
            }
        }
        false
    }
}

impl Preview {
    pub(crate) fn folder_target(&self, pos: Point<Pixels>, w: &Window) -> Option<FolderTarget> {
        if self.pane.is_none()
            || !self.stage_bounds(w).contains(&pos)
            || self.wall.as_ref().is_some_and(|wall| !wall.tree)
        {
            return None;
        }
        let Summary::Folder { id, .. } = self.summary.as_ref()? else {
            return None;
        };
        let tree = &self.folders;
        let scroll = tree.scroll()?.0.borrow().base_handle.clone();
        let area = scroll.bounds();
        let visible = tree.visible();
        let row = if area.contains(&pos) {
            let y = pos.y - area.origin.y - scroll.offset().y;
            let i = visible.start + (f32::from(y) / f32::from(theme::ROW)).floor() as usize;
            visible.contains(&i).then_some(i)
        } else if pos.y >= area.bottom() {
            None
        } else {
            return None;
        };
        let index = row
            .filter(|&i| tree.rows[i].entry().is_some())
            .or_else(|| tree.index(tree.scope()?));
        let mut path = self.entry.path.clone();
        let mut chain = vec![(path.clone(), *id)];
        let mut modified = None;
        if let Some(i) = index {
            let Item::Entry(f, known) = &tree.rows[i].item else {
                return None;
            };
            if f.kind != Kind::Directory || !available(f) {
                return None;
            }
            path = f.path.clone();
            chain = tree.ancestors(&self.entry.path, *id, i);
            if let Some(id) = known {
                chain.push((path.clone(), *id))
            } else {
                modified = f.modified;
            }
        }
        Some(FolderTarget {
            path,
            chain,
            modified,
            serial: self.serial,
        })
    }

    pub(crate) fn hover_folder(&mut self, target: Option<&Path>, cx: &mut Context<Self>) {
        let tree = &mut self.folders;
        let Some(nav) = tree.nav.as_mut() else { return };
        if target == nav.hover.as_deref() {
            return;
        }
        nav.expand = None;
        nav.hover = target.map(Path::to_owned);
        cx.notify();
        if let Some(path) = target
            && tree.scope() != Some(path)
            && let Some(i) = tree.index(path)
            && !tree.expanded(i)
        {
            let path = path.to_owned();
            let wait = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(650));
            if let Some(nav) = tree.nav.as_mut() {
                nav.expand = Some(cx.spawn(async move |weak, cx| {
                    wait.await;
                    let _ = weak.update(cx, |v, cx| {
                        let tree = &v.folders;
                        if let Some(i) = tree.index(&path)
                            && tree.visible().contains(&i)
                            && !tree.expanded(i)
                            && tree.nav.as_ref().and_then(|n| n.hover.as_ref()) == Some(&path)
                        {
                            v.toggle_folder(i, cx);
                        }
                    });
                }));
            }
        }
    }

    pub(in crate::preview::summary) fn folder_drop_bar(
        &self,
        p: Palette,
        _cx: &Context<Self>,
    ) -> Option<Div> {
        let nav = self.folders.nav.as_ref()?;
        let path = self.folders.scope().unwrap_or(&self.entry.path);
        let active = nav.hover.as_deref() == Some(path);
        Some(
            div()
                .flex_none()
                .h(theme::ROW)
                .flex()
                .items_center()
                .justify_center()
                .bg(if active { p.selected } else { p.chrome })
                .text_color(if active { p.accent } else { p.muted })
                .border_t_1()
                .border_color(p.line)
                .px(theme::INSET)
                .gap(theme::GAP)
                .text_size(theme::SMALL_TEXT)
                .child(icon("down").size(px(14.)))
                .child(div().truncate().child(xfm_core::i18n::render(
                    "拖入 {}",
                    &[path.file_name()?.to_string_lossy().into_owned()],
                ))),
        )
    }

    pub(crate) fn refresh_folder(&mut self, path: &Path, w: &mut Window, cx: &mut Context<Self>) {
        if self.opened_folder.is_some() || !matches!(self.summary, Some(Summary::Folder { .. })) {
            return;
        }
        if self.entry.path == path {
            self.resume = self.bookmark();
            self.load(false, w, cx);
            cx.notify();
        } else if let Some(i) = self.folders.index(path)
            && self.folders.expanded(i)
        {
            self.folders.collapse(i);
            self.toggle_folder(i, cx);
        }
    }
}
