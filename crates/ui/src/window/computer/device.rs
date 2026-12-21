//! 只在此电脑标签内保存设备对象. 不把设备路径塞给文件系统或会话.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use xfm_core::tr;
use xfm_platform::PortableEntry;
mod actions;
mod export;
pub(crate) use export::{DeviceClip, DeviceDrag};
mod view;

struct Location {
    id: String,
    name: String,
}

#[derive(Default)]
pub(crate) struct Page {
    // 第 0 项是设备, depth == 0 时已退回此电脑, 保留前进历史.
    trail: Vec<Location>,
    depth: usize,
    rows: Vec<PortableEntry>,
    cursor: Option<usize>,
    editor: Option<actions::Editor>,
    anchor: Option<usize>,
    marked: std::collections::BTreeSet<usize>,
    error: Option<&'static str>,
    pending: Option<Arc<AtomicBool>>,
    copying: Option<Arc<AtomicBool>>,
    scroll: gpui::UniformListScrollHandle,
}

fn cancel(slot: &mut Option<Arc<AtomicBool>>) {
    if let Some(flag) = slot.take() {
        flag.store(true, Ordering::Release);
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        cancel(&mut self.pending);
        cancel(&mut self.copying);
    }
}

impl DirectoryTab {
    pub(crate) fn device(&self) -> Option<&Page> {
        self.portable.as_deref().filter(|p| p.visible())
    }
    pub(crate) fn device_mut(&mut self) -> Option<&mut Page> {
        self.portable.as_deref_mut().filter(|p| p.visible())
    }
}

impl Page {
    fn new(id: String, name: String) -> Box<Self> {
        let mut page = Box::<Self>::default();
        page.trail.push(Location { id, name });
        page.depth = 1;
        page
    }
    pub(crate) fn id(&self) -> &str {
        &self.trail[0].id
    }
    pub(crate) fn device_offset(&self) -> Pixels {
        self.scroll.0.borrow().base_handle.offset().y
    }
    pub(crate) fn depth(&self) -> usize {
        self.depth
    }
    pub(crate) fn visible(&self) -> bool {
        self.depth > 0
    }
    pub(crate) fn has_forward(&self) -> bool {
        self.depth < self.trail.len()
    }
    pub(crate) fn title(&self) -> &str {
        &self.trail[self.depth - 1].name
    }
    pub(crate) fn breadcrumb(&self) -> String {
        std::iter::once(tr("此电脑"))
            .chain(self.trail.iter().take(self.depth).map(|l| l.name.as_str()))
            .collect::<Vec<_>>()
            .join(" > ")
    }

    fn enter(&mut self, row: PortableEntry) -> bool {
        if !row.folder
            || self.depth >= 256
            || self.trail[1..self.depth].iter().any(|loc| loc.id == row.id)
        {
            return false;
        }
        self.trail.truncate(self.depth);
        self.trail.push(Location {
            id: row.id,
            name: row.name,
        });
        self.jump(self.depth + 1)
    }

    fn jump(&mut self, depth: usize) -> bool {
        if depth > self.trail.len() {
            return false;
        }
        cancel(&mut self.pending);
        self.depth = depth;
        self.rows.clear();
        self.editor = None;
        self.cursor = None;
        self.marked.clear();
        self.anchor = None;
        self.error = None;
        self.scroll = Default::default();
        true
    }

    pub(crate) fn select_all(&mut self) {
        if self.depth < 2 {
            return;
        }
        self.marked = (0..self.rows.len())
            .filter(|i| self.rows[*i].available)
            .collect();
        self.cursor = self.marked.first().copied();
        self.anchor = self.cursor;
    }
    fn select(&mut self, i: usize, ctrl: bool, shift: bool) {
        if shift && let Some(start) = self.anchor {
            if !ctrl {
                self.marked.clear()
            }
            self.marked.extend(start.min(i)..=start.max(i));
        } else {
            if !ctrl {
                self.marked.clear()
            }
            if !self.marked.insert(i) {
                self.marked.remove(&i);
            }
            self.anchor = Some(i);
        }
        self.cursor = if self.marked.contains(&i) {
            Some(i)
        } else {
            self.marked.last().copied()
        };
    }
    pub(crate) fn preview_object(&self) -> Option<xfm_filesystem::virtual_file::DeviceFile> {
        if self.depth < 2 || self.marked.len() != 1 {
            return None;
        }
        let object = self.selected()?.clone();
        object
            .available
            .then(|| xfm_filesystem::virtual_file::DeviceFile {
                device: self.id().into(),
                object,
            })
    }
    pub(crate) fn preview_step(
        &mut self,
        id: &str,
        delta: isize,
        images: bool,
    ) -> Option<xfm_filesystem::virtual_file::DeviceFile> {
        use xfm_filesystem::virtual_file::VirtualFile;
        let mut i = self.rows.iter().position(|r| r.id == id)?;
        for _ in 0..delta.unsigned_abs() {
            loop {
                i = i.checked_add_signed(delta.signum())?;
                let object = self.rows.get(i)?;
                if !object.available || object.folder {
                    continue;
                }
                if !images
                    || xfm_preview::is_image(
                        &xfm_filesystem::virtual_file::DeviceFile {
                            device: self.id().into(),
                            object: object.clone(),
                        }
                        .descriptor(),
                    )
                {
                    break;
                }
            }
        }
        self.select(i, false, false);
        self.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
        self.preview_object()
    }
    fn selected(&self) -> Option<&PortableEntry> {
        self.rows.get(self.cursor?)
    }
    pub(crate) fn clear_selection(&mut self) {
        self.cursor = None;
        self.marked.clear();
        self.anchor = None;
    }
    pub(crate) fn move_cursor(&mut self, motion: RowMotion) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let height = self.scroll.0.borrow().base_handle.bounds().size.height;
        let page = (f32::from(height) / f32::from(theme::ROW)).floor().max(1.) as usize;
        let index = match motion {
            RowMotion::First => 0,
            RowMotion::Last => last,
            RowMotion::Down => self.cursor.map_or(0, |i| (i + 1).min(last)),
            RowMotion::Up => self.cursor.map_or(last, |i| i.saturating_sub(1)),
            RowMotion::PageUp => self.cursor.unwrap_or(0).saturating_sub(page),
            RowMotion::PageDown => self.cursor.map_or(page - 1, |i| i + page).min(last),
        };
        self.select(index, false, false);
        self.scroll.scroll_to_item(index, gpui::ScrollStrategy::Top);
    }
}

fn sort_rows(rows: &mut [PortableEntry]) {
    rows.sort_unstable_by(|a, b| {
        b.folder
            .cmp(&a.folder)
            .then_with(|| xfm_core::compare_names_naturally(a.name.as_ref(), b.name.as_ref()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn device_error(kind: std::io::ErrorKind) -> &'static str {
    use std::io::ErrorKind::*;
    match kind {
        NotConnected | NotFound => "设备或项目已断开, 请刷新后重试",
        WouldBlock | TimedOut => "设备繁忙或响应超时, 请稍后刷新",
        Unsupported => "设备未提供可靠的项目标识, 无法安全访问",
        OutOfMemory => "设备目录过大或内存不足",

        _ => "无法打开便携设备, 请解锁设备并选择文件传输后重试",
    }
}

impl Workspace {
    pub(crate) fn open_portable_device(
        &mut self,
        id: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        if self.operations.rename_recognizes_click() {
            let target = id.clone();
            if self.leave_rename_before(w, cx, move |this, w, cx| {
                this.open_portable_device(target, w, cx)
            }) {
                return;
            }
        }
        let Some(device) = self.browser.portable.iter().find(|d| d.id == id) else {
            self.shell_menu_feedback(tr("设备已断开, 请重新连接后刷新"), cx);
            return;
        };
        let name = crate::sidebar::portable_label(&device.name, &id);
        let pane = self.active;
        let tab = self.pane(pane).tab();
        if !tab.computer() || tab.navigation.pending().is_some() || tab.locked {
            // 只在当前栏中复用同一设备的标签, 保留原目录及其选择.
            if let Some(index) = self.pane(pane).tabs.iter().position(|t| {
                t.device().is_some_and(|d| d.id() == id)
                    && !t.locked
                    && t.navigation.pending().is_none()
            }) {
                let group = self.pane(pane).tabs[index].group.clone();
                self.panes[pane.index()].collapsed_groups.remove(&group);
                self.switch_tab(pane, index, w, cx);
                return;
            }
            self.new_tab_at(pane, xfm_core::COMPUTER.into(), w, cx);
        }
        self.activate_pane(pane, w, cx);
        self.pane(pane).list_focus.focus(w);
        let tab = self.panes[pane.index()].tab_mut();
        if !tab.computer() || tab.navigation.pending().is_some() {
            return;
        }
        if tab.portable.as_ref().is_some_and(|p| p.id() == id) {
            self.portable_jump(pane, 1, w, cx);
            return;
        }
        tab.selected_portable = Some(id.clone());
        tab.selected_drive = None;
        tab.portable = Some(Page::new(id, name));
        self.read_device_directory(pane, cx);
    }

    pub(crate) fn portable_jump(
        &mut self,
        pane: PaneId,
        depth: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_pane(pane, w, cx);
        self.pane(pane).list_focus.focus(w);
        let tab = self.panes[pane.index()].tab_mut();
        if tab.navigation.pending().is_some() {
            return;
        }
        let Some(page) = tab.portable.as_deref_mut() else {
            return;
        };
        if !page.jump(depth) {
            return;
        }
        if depth == 0 {
            tab.selected_portable = Some(page.id().to_owned());
            tab.selected_drive = None;
            self.refresh_drives(cx);
        } else {
            self.read_device_directory(pane, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_device_selection(
        &mut self,
        pane: PaneId,
        folders_only: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let tab = self.panes[pane.index()].tab_mut();
        if tab.navigation.pending().is_some() {
            return;
        }
        let Some(page) = tab.device_mut() else { return };
        let Some(row) = page.selected().cloned() else {
            return;
        };
        if !row.available {
            self.shell_menu_feedback(tr(device_error(std::io::ErrorKind::Unsupported)), cx);
            return;
        }
        if row.folder {
            if page.enter(row) {
                self.read_device_directory(pane, cx);
            } else {
                self.shell_menu_feedback(tr("无法进入此设备目录"), cx);
            }
        } else if !folders_only {
            self.save_device_file(pane, row, w, cx);
        }
    }

    pub(crate) fn read_device_directory(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        let Some(page) = self.panes[pane.index()].tab_mut().device_mut() else {
            return;
        };
        let device = page.id().to_owned();
        let parent = (page.depth > 1).then(|| page.trail[page.depth - 1].id.clone());
        let restore = page
            .selected()
            .map(|e| e.id.clone())
            .or_else(|| page.trail.get(page.depth).map(|p| p.id.clone()));
        page.error = None;
        page.rows.clear();
        page.editor = None;
        page.clear_selection();
        cancel(&mut page.pending);
        let flag = Arc::new(AtomicBool::new(false));
        page.pending = Some(flag.clone());
        let api = self.browser.platform.clone();
        let token = flag.clone();
        let task = cx.background_spawn(async move {
            let mut entries = api.portable_children(&device, parent.as_deref(), token.clone())?;
            if !token.load(Ordering::Acquire) {
                sort_rows(&mut entries);
            }
            Ok::<_, std::io::Error>(entries)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                // 可跨栏移动标签. 只把结果交给仍持有本次请求的页面.
                let Some(page) = this
                    .panes
                    .iter_mut()
                    .flat_map(|p| &mut p.tabs)
                    .filter_map(DirectoryTab::device_mut)
                    .find(|page| {
                        page.pending
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &flag))
                    })
                else {
                    return;
                };
                page.pending = None;
                if this.privacy.active() {
                    page.error = Some("请刷新后重试");
                    return;
                }
                match result {
                    Ok(entries) => {
                        page.rows = entries;
                        if let Some(index) =
                            restore.and_then(|id| page.rows.iter().position(|row| row.id == id))
                        {
                            page.select(index, false, false);
                            page.scroll
                                .scroll_to_item(index, gpui::ScrollStrategy::Center);
                        } else {
                            page.scroll = Default::default();
                        }
                    }
                    Err(e) => {
                        page.error = Some(device_error(e.kind()));
                        this.refresh_portable_devices(false, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, folder: bool) -> PortableEntry {
        PortableEntry {
            id: format!("id:{name}"),
            name: name.into(),
            folder,
            available: true,
            bytes: None,
            modified: None,
            free: None,
            capacity: None,
        }
    }

    #[test]
    fn device_navigation_keeps_local_history_separate_and_invalidates_old_reads() {
        let mut tab = DirectoryTab::new(7, xfm_core::COMPUTER.into());
        let mut page = Page::new("dev".into(), "Y700".into());
        assert!(page.enter(item("内部共享存储空间", true)));
        assert!(page.enter(item("DCIM", true)));
        assert!(!page.enter(item("DCIM", true)));
        assert!(!page.enter(item("test.txt", false)));
        assert!(
            page.breadcrumb()
                .ends_with("Y700 > 内部共享存储空间 > DCIM")
        );
        let request = Arc::new(AtomicBool::new(false));
        page.pending = Some(request.clone());
        assert!(page.jump(2));
        assert!(request.load(Ordering::Acquire));
        assert!(page.has_forward());
        assert!(page.enter(item("Pictures", true)));
        assert!(!page.has_forward());
        assert!(page.jump(0));
        tab.portable = Some(page);
        assert!(tab.device().is_none());
        assert!(!tab.can_step(false));
        assert!(tab.can_step(true));
        assert!(tab.portable.as_mut().unwrap().jump(1));
        assert!(tab.can_go_up());
        assert_eq!(tab.title(), "Y700");
        assert_eq!(tab.snapshot().path, Path::new(xfm_core::COMPUTER));
        assert!(tab.selection.is_empty());
    }

    #[test]
    fn device_listing_sorts_naturally_and_keyboard_selection_is_never_a_path() {
        let mut page = Page::new("dev".into(), "Y700".into());
        page.rows = vec![
            item("10.txt", false),
            item("2.txt", false),
            item("DCIM", true),
        ];
        sort_rows(&mut page.rows);
        page.move_cursor(RowMotion::Down);
        assert_eq!(page.selected().unwrap().name, "DCIM");
        page.move_cursor(RowMotion::Down);
        assert_eq!(page.selected().unwrap().name, "2.txt");
        page.move_cursor(RowMotion::Last);
        assert_eq!(page.selected().unwrap().name, "10.txt");
        assert!(page.jump(0));
        assert!(page.selected().is_none());
        assert!(page.rows.is_empty());
    }

    #[test]
    fn unplug_cancels_directory_and_export_together() {
        let mut page = Page::new("dev".into(), "Y700".into());
        let a = Arc::new(AtomicBool::new(false));
        let b = Arc::new(AtomicBool::new(false));
        page.pending = Some(a.clone());
        page.copying = Some(b.clone());
        drop(page);
        assert!(a.load(Ordering::Acquire));
        assert!(b.load(Ordering::Acquire));
    }
}
