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
mod native;
mod pins;
mod press;
mod priority;
mod programs;
mod queries;
mod shortcuts;
pub(crate) mod visibility;
use pins::is_group;
use priority::{QUICK, is_quick};
mod aim;
mod draw;
pub(crate) mod layout;

const ROOT: u32 = u32::MAX;
const TERMINAL: u32 = ROOT - 1;
const PANES: u32 = ROOT - 2;
const SORT: u32 = ROOT - 3;
const VIEW: u32 = ROOT - 4;
const OTHER_EXTENSIONS: u32 = ROOT - 5;
const OPEN_WITH: u32 = ROOT - 6;
const SECONDARY: u32 = ROOT - 7;

#[derive(Default)]
pub(crate) struct WindowsMenus {
    press: Option<press::Press>,
    dwell: u64,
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
        self.cancel_press();
        if let Some(f) = self.native.take() {
            f.store(true, Ordering::Release)
        }
        self.open = None;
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
    Shortcut(usize),
    Native,
    Properties,
    SystemProperties,
    AnalyzeSpace,
    Checksums,
    Waiting,
    Line,
    Retry,
    DriveHealth,
    UnlockDrive,
    EjectDrive,
    EditPin(usize),
    Program(usize),
    ManageOpeners,
}
#[derive(Clone)]
struct Row {
    label: String,
    action: Action,
    enabled: bool,
    checked: bool,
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
            checked: false,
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
    programs: Option<Box<programs::Selection>>,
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
    hide_icons: bool,
    at: Point<Pixels>,
    extended: bool,
    presented: Option<gpui::Size<Pixels>>,
    feedback: Option<gpui::Task<()>>,
    tree: bool,
    focus: FocusHandle,
    root: Vec<Row>,
    branches: HashMap<u32, Vec<Row>>,
    levels: Vec<Level>,
    sessions: HashMap<u32, priority::Session>,
    shortcuts: Vec<shortcuts::Link>,
    origins: [u64; priority::SOURCES],
    awaiting: Vec<u32>,
    pending: press::Pending,
    native: Option<Box<native::Pending>>,
    routes: HashMap<u32, u32>,
    requested: HashSet<u32>,
    redirects: HashMap<u32, u32>,
    secondary: Vec<String>,
    hidden: visibility::Hidden,
    inline: bool,
    issue: Option<&'static str>,
    group_count: u32,
    edit: Option<pins::Edit>,
}

impl Popup {
    fn rows(&self, id: u32) -> &[Row] {
        if id == ROOT {
            &self.root
        } else {
            self.branches
                .get(&self.resolved(id))
                .map_or(&[], Vec::as_slice)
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
            (
                None,
                ShellInteraction {
                    extended,
                    cancel,
                    bridge: None,
                },
            ),
            w,
            cx,
        ) {
            self.menus.native = None;
            self.menu_error(None, std::io::ErrorKind::Other, cx);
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
        if self.windows_native_menu {
            self.menus.reset();
            self.menus.generation = self.menus.generation.wrapping_add(1);
            self.open_native_menu(pane, at, target, extended, w, cx);
            return;
        }
        let (hit, paths, drive) = match target {
            MenuTarget::Drive(root) => (None, vec![root.to_owned()], true),
            MenuTarget::Listing(hit) => (hit, self.menu_paths(pane, hit), false),
        };
        let direct = !drive
            && hit.is_some()
            && paths.len() <= 64
            && paths.iter().all(|path| path.parent() == paths[0].parent());
        // 已确定属于文件处理器的固定项不适用于空白处, 不为此枚举整个目录背景菜单
        let plan = self.menu_plan(
            extended,
            direct || paths.is_empty(),
            layout::PinScope::new(drive, paths.is_empty()),
            &paths,
            hit,
        );
        let route = plan.root;
        let prepared = hit.and_then(|_| self.take_press(pane, at, &paths, extended, plan));
        self.menus.reset();
        if prepared.is_none() {
            self.menus.generation = self.menus.generation.wrapping_add(1);
        }
        let queries = prepared.unwrap_or_else(|| {
            plan.routes()
                .map(|(r, origin)| self.query_menu(pane, at, target, (extended, r, origin), w, cx))
                .collect()
        });
        let tab = self.pane(pane).tab();
        let mut popup = Popup {
            programs: None,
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
            hide_icons: self.desktop.view.hide_menu_icons,
            root: vec![],
            branches: HashMap::new(),
            levels: vec![],
            focus: cx.focus_handle(),
            extended,
            presented: None,
            feedback: None,
            sessions: HashMap::new(),
            shortcuts: Vec::new(),
            origins: plan.origins,
            awaiting: plan
                .routes()
                .filter(|(id, _)| priority::leaf(*id))
                .map(|(id, _)| id)
                .collect(),
            pending: press::Pending::default(),
            native: None,
            routes: HashMap::new(),
            requested: HashSet::new(),
            redirects: HashMap::new(),
            secondary: self.menu_secondary.clone(),
            hidden: visibility::Hidden::default(),
            inline: false,
            issue: None,
            group_count: 0,
            edit: None,
        };
        popup.prepare(self);
        popup.configure_routes(route, direct);
        popup.push(ROOT, at, w);
        popup.focus.focus(w);
        self.menus.open = Some(popup);
        for query in queries {
            self.attach_query(query, w, cx);
        }
        cx.notify();
    }
    fn dismiss_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.menus.open.take() {
            if p.focus.is_focused(w) {
                self.pane(p.pane).list_focus.focus(w)
            }
            cx.notify();
        }
    }
    pub(crate) fn menu_pointer_down(
        &mut self,
        at: Point<Pixels>,
        right: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if right && self.menus.press.is_some() {
            self.menus.dwell = self.menus.dwell.wrapping_add(1);
        } else {
            self.menus.cancel_press();
        }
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
        let Some(p) = self.menus.open.take() else {
            return;
        };
        self.pane(p.pane).list_focus.focus(w);
        cx.notify();
        if !p.valid(self) || self.privacy.active() {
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
            Action::ManageOpeners => self.open_menu_apps(w, cx),
            Action::Program(index) => self.run_menu_program(p, index, cx),
            Action::DriveHealth => {
                self.open_menu_health(w, cx);
            }
            Action::Open if drive => self.navigate(pane, target, w, cx),
            Action::Open => {
                if let Some(hit) = p.hit {
                    self.open_item(pane, hit, w, cx)
                }
            }
            Action::AnalyzeSpace | Action::Checksums => {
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
            Action::SystemProperties if p.hit.is_none() => {
                let Some(hwnd) = crate::title_bar::native_handle(w) else {
                    self.shell_menu_feedback(tr("Windows 右键菜单不可用"), cx);
                    return;
                };
                let api = self.browser.platform.clone();
                let job = cx.background_spawn(async move {
                    api.file_dialog(hwnd, &target, xfm_platform::FileDialog::Properties)
                });
                cx.spawn(async move |weak, cx| {
                    if let Err(error) = job.await {
                        let _ = weak.update(cx, |ws, cx| ws.menu_error(None, error.kind(), cx));
                    }
                })
                .detach();
            }
            Action::Properties => self.show_inspector(
                crate::inspector::Tool::FileDetails,
                Some(if p.paths.is_empty() {
                    vec![target]
                } else {
                    p.paths.clone()
                }),
                w,
                cx,
            ),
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
                if !p.dispatch(id) {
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
            }
            Action::Native => {
                self.menus.generation = self.menus.generation.wrapping_add(1);
                self.open_native_menu(pane, p.at, p.target(), p.extended, w, cx);
            }
            _ => {}
        }
    }
}
