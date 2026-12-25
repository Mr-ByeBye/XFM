use super::*;
use gpui::{Bounds, FocusHandle, KeyDownEvent, Pixels, Point, ScrollHandle};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use xfm_core::tr;
use xfm_platform::{ShellBridge, ShellInteraction, TerminalKind};
mod access;
mod pins;
mod priority;
use pins::is_group;
use priority::{QUICK, Quick, is_quick};
mod aim;
mod draw;
pub(crate) mod layout;

const ROOT: u32 = u32::MAX;
const TERMINAL: u32 = ROOT - 1;
const PANES: u32 = ROOT - 2;
const SORT: u32 = ROOT - 3;
const VIEW: u32 = ROOT - 4;

#[derive(Default)]
pub(crate) struct WindowsMenus {
    pub(super) generation: u64,
    pub(super) open: Option<Popup>,
    pub(super) native: Option<Arc<AtomicBool>>,
}
impl Drop for WindowsMenus {
    fn drop(&mut self) {
        self.reset();
    }
}

impl WindowsMenus {
    pub(crate) fn showing(&self) -> bool {
        self.open.is_some() || self.native.is_some()
    }
    pub(crate) fn showing_drive_menu(&self) -> bool {
        self.native.is_some() || self.open.as_ref().is_some_and(|popup| popup.drive)
    }

    pub(crate) fn reset(&mut self) {
        if let Some(f) = self.native.take() {
            f.store(true, Ordering::Release)
        }
        if let Some(menu) = self.open.take() {
            menu.cancel.store(true, Ordering::Release)
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Path(PathCommand),
    File(FileCommand),
    Terminal(TerminalKind),
    Background(xfm_platform::BackgroundAction),
    Copy(bool),
    Collect,
    Pin,
    Color,
    Tags,
    Branch(u32),
    Shell(u32),
    Native,
    Properties,
    AnalyzeSpace,
    Checksums,
    Waiting,
    Line,
    Retry,
    DriveHealth,
    UnlockDrive,
    EjectDrive,
    EditPin(usize),
}
#[derive(Clone)]
struct Row {
    label: String,
    action: Action,
    enabled: bool,
    icon: &'static str,
    hint: String,
    access: Option<char>,
    binding: Option<String>,
    verb: String,
}
impl Row {
    fn new(label: impl Into<String>, action: Action) -> Self {
        Self {
            label: label.into(),
            action,
            enabled: true,
            icon: "",
            hint: String::new(),
            access: None,
            binding: None,
            verb: String::new(),
        }
    }
    fn disabled(label: &str) -> Self {
        Self {
            enabled: false,
            ..Self::new(label, Action::Waiting)
        }
    }
    fn separator() -> Self {
        Self {
            enabled: false,
            ..Self::new("", Action::Line)
        }
    }
    fn line(&self) -> bool {
        matches!(self.action, Action::Line)
    }
}
struct Level {
    id: u32,
    bounds: Bounds<Pixels>,
    scroll: ScrollHandle,
    selected: Option<usize>,
}
pub(super) struct Popup {
    pane: PaneId,
    tab: usize,
    dir: PathBuf,
    hit: Option<Entry>,
    paths: Vec<PathBuf>,
    drive: bool,
    eject_token: Option<String>,
    selection: Arc<HashSet<PathBuf>>,
    aim: aim::Aim,
    hover_task: Option<gpui::Task<()>>,
    hover: Option<(usize, usize)>,
    keyboard: bool,
    at: Point<Pixels>,
    extended: bool,
    inline_start: Option<usize>,
    tree: bool,
    focus: FocusHandle,
    root: Vec<Row>,
    branches: HashMap<u32, Vec<Row>>,
    levels: Vec<Level>,
    send: mpsc::SyncSender<u32>,
    cancel: Arc<AtomicBool>,
    issue: Option<&'static str>,
    loading: bool,
    failed: bool,
    quick: Option<Quick>,
    complete: bool,
    group_count: u32,
    edit: Option<pins::Edit>,
    compacted: Option<(Point<Pixels>, std::time::Instant)>,
}

impl Popup {
    fn rows(&self, id: u32) -> &[Row] {
        if id == ROOT {
            &self.root
        } else {
            self.branches.get(&id).map_or(&[], Vec::as_slice)
        }
    }
    fn target(&self) -> MenuTarget<'_> {
        if self.drive {
            MenuTarget::Drive(&self.paths[0])
        } else {
            MenuTarget::Listing(self.hit.as_ref())
        }
    }
    fn valid(&self, ws: &Workspace) -> bool {
        let t = ws.pane(self.pane).tab();
        self.tab == t.id
            && t.path() == self.dir
            && (!self.drive || matches!(self.paths.as_slice(), [drive] if ws.has_menu_drive(drive)))
            && self.tree == t.tree_active()
            && self.selection == t.selection.snapshot()
            && self.hit.as_ref().is_none_or(|e| {
                t.visible()
                    .is_some_and(|list| list.row_for(&e.path).is_some())
            })
    }
}
impl Workspace {
    pub(crate) fn prepare_native_menu(&self, w: &mut Window) {
        if !self.windows_native_menu || self.privacy.active() || self.menus.native.is_some() {
            return;
        }
        let platform = self.browser.platform.clone();
        let blocked = self.menu_health.ids();
        // 只在用户选择原生模式时预热, 不占用启动首帧.
        w.on_next_frame(move |w, _| {
            if let Some(parent) = crate::title_bar::native_handle(w) {
                platform.warm_native_menu(parent, blocked);
            }
        });
    }
    pub(crate) fn keyboard_menu(&mut self, extended: bool, w: &mut Window, cx: &mut Context<Self>) {
        let pane = self.file_target();
        let tab = self.pane(pane).tab();
        if tab.computer() && tab.selected_drive.is_some() {
            let at = tab.scroll.0.borrow().base_handle.bounds().center();
            self.open_drive_menu(pane, at, extended, w, cx);
            return;
        }
        if tab.virtual_location()
            || tab.preview.is_some()
            || self.operations.inline_rename(pane, tab.id).is_some()
        {
            return;
        }
        let Some(list) = tab.visible() else { return };
        let path = tab
            .selection
            .cursor()
            .filter(|p| tab.selection.contains(p))
            .or_else(|| tab.selection.paths().next());
        let hit = path
            .and_then(|p| list.row_for(p))
            .and_then(|row| list.entry(row))
            .cloned();
        let at = tab.scroll.0.borrow().base_handle.bounds().center();
        if pane == PaneId::Results && hit.is_none() {
            return;
        }
        self.open_menu_at(pane, at, MenuTarget::Listing(hit.as_ref()), extended, w, cx);
        if let Some(p) = self.menus.open.as_mut() {
            p.keyboard = true;
            p.step(0, "home", w)
        }
    }
    pub(super) fn open_unified(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        hit: Option<&Entry>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 在菜单记录路径和选区快照之前更新列表, 两种菜单使用同一组选中项.
        if let Some(entry) = hit {
            self.panes[pane.index()]
                .tab_mut()
                .select_context_target(&entry.path);
            cx.notify();
        }
        self.open_menu_at(
            pane,
            at,
            MenuTarget::Listing(hit),
            w.modifiers().shift,
            w,
            cx,
        )
    }
    pub(crate) fn open_drive_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        extended: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() || !self.pane(pane).tab().computer() {
            return;
        }
        if let Some(root) = self.pane(pane).tab().selected_drive.clone() {
            self.open_menu_at(pane, at, MenuTarget::Drive(&root), extended, w, cx);
        }
    }
    pub(crate) fn sidebar_drive_menu(
        &mut self,
        root: &Path,
        event: &gpui::MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if !self.privacy.active() && self.has_menu_drive(root) {
            self.open_menu_at(
                self.active,
                event.position,
                MenuTarget::Drive(root),
                event.modifiers.shift,
                w,
                cx,
            );
        }
    }
    fn open_native_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        target: MenuTarget<'_>,
        extended: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.menus.native = Some(cancel.clone());
        if !self.open_shell_menu(
            pane,
            at,
            target,
            ShellInteraction {
                extended,
                cancel,
                bridge: None,
            },
            w,
            cx,
        ) {
            self.menus.native = None;
            self.menu_error(false, std::io::ErrorKind::Other, cx);
        }
    }
    fn open_menu_at(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        target: MenuTarget<'_>,
        extended: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menus.reset();
        self.menus.generation = self.menus.generation.wrapping_add(1);
        if self.windows_native_menu {
            self.open_native_menu(pane, at, target, extended, w, cx);
            return;
        }
        let generation = self.menus.generation;
        let tab = self.pane(pane).tab();
        let (send, choice) = mpsc::sync_channel(12);
        let (tx, rx) = async_channel::bounded(16);
        let cancel = Arc::new(AtomicBool::new(false));

        let (hit, paths, drive) = match target {
            MenuTarget::Drive(root) => (None, vec![root.to_owned()], true),
            MenuTarget::Listing(hit) => (hit, self.menu_paths(pane, hit), false),
        };
        let mut popup = Popup {
            pane,
            at,
            tab: tab.id,
            dir: tab.path().to_owned(),
            tree: tab.tree_active(),
            hit: hit.cloned(),
            drive,
            eject_token: None,
            paths,
            selection: tab.selection.snapshot(),
            aim: aim::Aim::default(),
            hover_task: None,
            hover: None,
            keyboard: false,
            root: vec![],
            branches: HashMap::new(),
            levels: vec![],
            focus: cx.focus_handle(),
            send,
            extended,
            inline_start: None,
            cancel: cancel.clone(),
            failed: false,
            issue: None,
            loading: false,
            quick: None,
            complete: false,
            group_count: 0,
            edit: None,
            compacted: None,
        };
        popup.prepare(self);
        popup
            .branches
            .insert(0, vec![Row::disabled(tr("正在读取 Windows 菜单..."))]);
        popup.push(ROOT, at, w);
        popup.focus.focus(w);
        let pins = popup
            .pins()
            .filter(|r| r.binding.as_ref().is_some_and(|s| s.starts_with("ext:")))
            .map(|r| xfm_platform::menu_label_key(&r.label))
            .collect::<Vec<_>>();
        self.menus.open = Some(popup);
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(500));
        cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |ws, cx| {
                if ws.menus.generation == generation
                    && let Some(p) = ws.menus.open.as_mut()
                    && !p.failed
                    && !p.complete
                {
                    p.loading = true;
                    cx.notify();
                }
            });
        })
        .detach();
        if hit.is_some()
            && let Some(source) = pins
                .iter()
                .find_map(|s| xfm_platform::PinnedHandler::for_label(s))
        {
            self.start_priority(source, w, cx);
        }
        cx.notify();
        let bridge = ShellBridge {
            priority: None,
            pins,
            choice,
            rows: Box::new(move |id, rows| tx.try_send((id, rows)).is_ok()),
        };
        if !self.open_shell_menu(
            pane,
            at,
            target,
            ShellInteraction {
                bridge: Some(bridge),
                cancel,
                extended,
            },
            w,
            cx,
        ) {
            self.menu_error(true, std::io::ErrorKind::Other, cx);
            return;
        }
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok((parent, items)) = rx.recv().await {
                let keep = weak.update_in(cx, |ws, w, cx| {
                    if ws.menus.generation != generation {
                        return false;
                    }
                    let Some(p) = ws.menus.open.as_mut() else {
                        return false;
                    };
                    if p.failed {
                        return false;
                    }
                    if parent == xfm_platform::SHELL_READING {
                        // 只更新仍在显示的等待行, 不重置已就绪的固定项或延长总时限.
                        p.issue = Some(tr("Windows 菜单加载较慢, 部分扩展可能未响应"));
                        cx.notify();
                        let delayed = tr("仍在读取 Windows 扩展...");
                        p.branches.insert(0, vec![Row::disabled(delayed)]);
                        if let Some(start) = p.inline_start
                            && let Some(row) = p.root.get_mut(start)
                        {
                            *row = Row::disabled(delayed);
                        } else if !p.levels.iter().any(|l| l.id == 0) {
                            return true;
                        }
                    } else {
                        p.receive(parent, items);
                    }
                    if parent == 0 {
                        p.loading = false;
                        p.issue = None;
                        p.reconcile_priority(w);
                        p.hide_unavailable(w);
                    }
                    p.resize(w);
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn menu_error(
        &mut self,
        custom: bool,
        kind: std::io::ErrorKind,
        cx: &mut Context<Self>,
    ) {
        use std::io::ErrorKind;
        let message = match kind {
            ErrorKind::TimedOut => tr("读取扩展超时, 点击重试"),
            ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset => {
                tr("菜单进程已断开, 点击重试")
            }
            _ => tr("无法读取扩展, 点击重试"),
        };
        if custom && let Some(p) = self.menus.open.as_mut() {
            p.failed = true;
            p.issue = Some(if kind == ErrorKind::TimedOut {
                tr("Windows 菜单加载超时, 部分扩展可能未响应")
            } else {
                tr("无法读取 Windows 菜单扩展")
            });
            p.hover_task = None;
            p.hover = None;
            p.aim = aim::Aim::default();
            // 多级扩展失效时只留一个重试入口, 不影响仍可用的内置菜单.
            if let Some(start) = p.inline_start {
                p.root.truncate(start);
                p.root.push(Row::new(message, Action::Retry));
                if p.levels[0].selected.is_some_and(|i| i >= start) {
                    p.levels.truncate(1);
                    p.levels[0].selected = None;
                }
            }
            if !p.levels.get(1).is_some_and(|level| is_quick(level.id)) {
                p.levels.truncate(2);
            }
            if let Some(level) = p.levels.get_mut(1)
                && level.id < QUICK
            {
                level.selected = None;
                level.scroll = ScrollHandle::new();
            }
            for row in p.pins_mut() {
                if matches!(
                    row.action,
                    Action::Shell(0..=0xffff) | Action::Branch(0x10000..=0x1ffff)
                ) {
                    row.enabled = false
                }
            }
            for (&id, rows) in &mut p.branches {
                if id < QUICK {
                    *rows = vec![Row::new(message, Action::Retry)]
                }
            }
            cx.notify()
        } else {
            self.shell_menu_feedback(
                if kind == ErrorKind::TimedOut {
                    tr("Windows 菜单加载超时, 请重试")
                } else {
                    tr("Windows 右键菜单不可用")
                },
                cx,
            )
        }
    }
    fn dismiss_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.menus.open.take() {
            // 已回包的菜单断开选择通道正常释放, 未完成的读取尽快停止.
            if p.branches.values().any(|rows| {
                rows.first()
                    .is_some_and(|r| matches!(r.action, Action::Waiting))
            }) {
                p.cancel.store(true, Ordering::Release)
            }
            if p.focus.is_focused(w) {
                self.pane(p.pane).list_focus.focus(w)
            }
            cx.notify();
        }
    }
    pub(crate) fn menu_pointer_down(
        &mut self,
        at: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(flag) = self.menus.native.take() {
            flag.store(true, Ordering::Release)
        }
        if self
            .menus
            .open
            .as_ref()
            .is_some_and(|p| !p.levels.iter().any(|l| l.bounds.contains(&at)))
        {
            self.dismiss_menu(w, cx)
        }
    }
    fn run_menu(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut p) = self.menus.open.take() else {
            return;
        };
        self.pane(p.pane).list_focus.focus(w);
        cx.notify();
        if !matches!(action, Action::Shell(_))
            && p.branches.values().any(|rows| {
                rows.first()
                    .is_some_and(|r| matches!(r.action, Action::Waiting))
            })
        {
            p.cancel.store(true, Ordering::Release);
        }
        if !p.valid(self) || self.privacy.active() {
            p.cancel.store(true, Ordering::Release);
            self.shell_menu_feedback(tr("选择已改变, 请重新打开菜单"), cx);
            return;
        }
        let pane = p.pane;
        let drive = p.drive;
        let target = if drive {
            p.paths[0].clone()
        } else {
            p.hit
                .as_ref()
                .map_or_else(|| p.dir.clone(), |e| e.path.clone())
        };
        match action {
            Action::UnlockDrive if drive => self.unlock_menu_drive(target, cx),
            Action::EjectDrive if drive => {
                if let Some(token) = p.eject_token {
                    Self::confirm_eject(cx.weak_entity(), target, token, w, cx);
                }
            }
            Action::DriveHealth => {
                p.cancel.store(true, Ordering::Release);
                self.open_menu_health(w, cx);
            }
            Action::Open if drive => self.navigate(pane, target, w, cx),
            Action::Open => {
                if let Some(hit) = p.hit {
                    self.open_item(pane, hit, w, cx)
                }
            }
            Action::AnalyzeSpace | Action::Checksums => {
                p.cancel.store(true, Ordering::Release);
                let tool = if matches!(action, Action::AnalyzeSpace) {
                    crate::inspector::Tool::AnalyzeSpace
                } else {
                    crate::inspector::Tool::FileChecksum
                };
                self.show_inspector(
                    tool,
                    Some(if p.paths.is_empty() {
                        vec![p.dir.clone()]
                    } else {
                        p.paths.clone()
                    }),
                    w,
                    cx,
                )
            }
            Action::Properties => {
                p.cancel.store(true, Ordering::Release);
                self.show_inspector(
                    crate::inspector::Tool::FileDetails,
                    Some(if p.paths.is_empty() {
                        vec![target]
                    } else {
                        p.paths.clone()
                    }),
                    w,
                    cx,
                )
            }
            Action::Path(cmd) => self.path_command(pane, cmd, target, w, cx),
            Action::File(cmd) => {
                if self.can_file_command(pane, cmd, p.hit.as_ref()) {
                    self.file_command(pane, cmd, p.hit, w, cx)
                }
            }
            Action::Copy(name) => {
                let files = if p.paths.is_empty() {
                    std::slice::from_ref(&p.dir)
                } else {
                    &p.paths
                };
                if let Some(items) = files
                    .iter()
                    .map(|f| {
                        if name {
                            f.file_name()?.to_str()
                        } else {
                            f.to_str()
                        }
                    })
                    .collect::<Option<Vec<_>>>()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(items.join("\r\n")))
                } else {
                    self.shell_menu_feedback(tr("路径或名称含有无法复制为文本的字符"), cx)
                }
            }
            Action::Collect => self.collect_paths(p.paths, w, cx),
            Action::Pin => self.toggle_pin(&p.paths, w, cx),
            Action::Tags => self.edit_tags(std::sync::Arc::new(p.paths), w, cx),
            Action::Color => self.file_color(p.paths, w, cx),
            Action::Terminal(kind) => {
                let dir = if p.hit.as_ref().is_some_and(|e| e.kind != Kind::Directory) {
                    target.parent().map_or(p.dir, Path::to_owned)
                } else {
                    target
                };
                self.open_terminal(dir, kind, w, cx)
            }
            Action::Background(cmd) => self.apply_background(pane, cmd, w, cx),
            Action::Shell(id) => {
                if is_quick(id) {
                    p.cancel.store(true, Ordering::Release);
                    if !p.quick.as_mut().is_some_and(|q| q.invoke(id)) {
                        self.shell_menu_feedback(tr("Windows 右键菜单不可用"), cx);
                    }
                } else if p.send.try_send(id).is_err() {
                    self.shell_menu_feedback(tr("Windows 右键菜单不可用"), cx)
                }
            }
            Action::EditPin(index) => {
                if let Some(edit) = p.edit {
                    self.update_pin(edit, index, w, cx);
                }
            }
            Action::Retry => {
                self.open_menu_at(pane, p.at, p.target(), p.extended, w, cx);
                if let Some(menu) = self.menus.open.as_mut()
                    && let Some(i) = menu
                        .root
                        .iter()
                        .position(|r| matches!(r.action, Action::Branch(0)))
                {
                    menu.select(0, i, true, w);
                }
            }
            Action::Native => {
                p.cancel.store(true, Ordering::Release);
                self.menus.generation = self.menus.generation.wrapping_add(1);
                self.open_native_menu(pane, p.at, p.target(), p.extended, w, cx);
            }
            _ => {}
        }
    }
}
