//! 右键按下只查询, 松开并核对本次目标后才把选择通道交给弹窗.
use super::*;
use std::time::{Duration, Instant};
use xfm_platform::{DriveKind, ShellRow};

pub(super) struct Query {
    pub route: u32,
    pub send: mpsc::SyncSender<u32>,
    pub cancel: Arc<AtomicBool>,
    pub rx: async_channel::Receiver<(u32, Vec<ShellRow>)>,
    pub error: Option<std::io::ErrorKind>,
}

// 关闭弹窗时取消未完成的查询. 已就绪的查询只断开选择通道,
// 由宿主释放菜单和目标后短时复用进程, 不复用菜单或命令
#[derive(Default)]
pub(super) struct Pending(pub Option<Query>);

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(query) = &self.0
            && !matches!(query.rx.try_recv(), Ok((0, _)))
        {
            query.cancel.store(true, Ordering::Release);
        }
    }
}

pub(super) struct Press {
    pane: PaneId,
    tab: usize,
    dir: PathBuf,
    at: Point<Pixels>,
    paths: Vec<PathBuf>,
    hidden: Vec<String>,
    extended: bool,
    started: Instant,
    snapshot: Arc<()>,
    clipboard: Option<u32>,
    pub query: Query,
}

impl WindowsMenus {
    pub(crate) fn cancel_press(&mut self) {
        if let Some(press) = self.press.take() {
            press.query.cancel.store(true, Ordering::Release);
        }
    }
}

impl Workspace {
    pub(super) fn local_menu_list(&self, pane: PaneId) -> bool {
        let tab = self.pane(pane).tab();
        pane != PaneId::Results
            && tab.normal_listing().is_some()
            && tab.preview.is_none()
            && !tab.virtual_location()
            && tab.navigation.pending().is_none()
            && tab.error.is_none()
            && !tab.search.recursive()
            && !tab.tree_active()
            && crate::browser::drive_for(&self.browser.places, tab.path()) == Some(DriveKind::Fixed)
    }

    pub(crate) fn press_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        entry: &Entry,
        extended: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.windows_native_menu
            || self.privacy.active()
            || self.menus.showing()
            || !w.is_window_active()
            || !self.local_menu_list(pane)
        {
            return;
        }
        let tab = self.pane(pane).tab();
        if tab.selection.len() > 64 || entry.symlink || entry.path.parent() != Some(tab.path()) {
            return;
        }
        let Some(route) = self.menu_route(extended, true, layout::PinScope::Selection) else {
            return;
        };
        let Some(list) = tab.visible() else {
            return;
        };
        let snapshot = list.snapshot.clone();
        let clipboard = self.browser.platform.clipboard_sequence();
        let tab_id = tab.id;
        let dir = tab.path().to_owned();
        let paths = self.menu_paths(pane, Some(entry));
        if paths.iter().any(|p| p.parent() != Some(&dir)) {
            return;
        }
        self.menus.cancel_press();
        self.menus.generation = self.menus.generation.wrapping_add(1);
        let started = Instant::now();
        let query = self.query_menu(
            pane,
            at,
            MenuTarget::Listing(Some(entry)),
            (extended, route),
            w,
            cx,
        );
        self.menus.press = Some(Press {
            pane,
            tab: tab_id,
            dir,
            at,
            paths,
            hidden: self.hidden_native_menu_items.clone(),
            extended,
            started,
            snapshot,
            clipboard,
            query,
        });
    }

    pub(super) fn take_press(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        paths: &[PathBuf],
        extended: bool,
    ) -> Option<Query> {
        let press = self.menus.press.take()?;
        let tab = self.pane(pane).tab();
        if !self.windows_native_menu
            && self.local_menu_list(pane)
            && press.pane == pane
            && press.tab == tab.id
            && press.dir == tab.path()
            && press.at == at
            && press.extended == extended
            && press.paths == paths
            && press.hidden == self.hidden_native_menu_items
            && tab
                .visible()
                .is_some_and(|list| Arc::ptr_eq(&press.snapshot, &list.snapshot))
            && press.clipboard == self.browser.platform.clipboard_sequence()
            && press.started.elapsed() < Duration::from_secs(2)
            && !press.query.cancel.load(Ordering::Acquire)
        {
            Some(press.query)
        } else {
            press.query.cancel.store(true, Ordering::Release);
            None
        }
    }

    pub(super) fn query_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        target: MenuTarget<'_>,
        (extended, route): (bool, u32),
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Query {
        let (send, choice) = mpsc::sync_channel(12);
        let (tx, rx) = async_channel::bounded(16);
        let cancel = Arc::new(AtomicBool::new(false));
        let bridge = ShellBridge {
            priority: priority::source(route),
            choice,
            rows: Box::new(move |id, rows| tx.try_send((id, rows)).is_ok()),
        };
        let ok = self.open_shell_menu(
            pane,
            at,
            target,
            ShellInteraction {
                bridge: Some(bridge),
                cancel: cancel.clone(),
                extended,
            },
            w,
            cx,
        );
        Query {
            route,
            send,
            rx,
            cancel,
            error: (!ok).then_some(std::io::ErrorKind::Other),
        }
    }

    // 默认布局无需克隆选区或启动查询. 过滤隐藏和已分组的命令后再决定查询范围
    pub(super) fn menu_route(
        &self,
        extended: bool,
        direct: bool,
        scope: layout::PinScope,
    ) -> Option<u32> {
        let mut hidden: Option<HashSet<String>> = None;
        priority::plan(
            self.menu_order
                .iter()
                .take(layout::LIMIT)
                .map(String::as_str)
                .filter(|id| {
                    if *id != "win:inline" && !id.starts_with("ext:") {
                        return false;
                    }
                    if self
                        .menu_groups
                        .get(*id)
                        .and_then(|s| layout::group_name(s))
                        .is_some()
                        && *id != "win:inline"
                    {
                        return false;
                    }
                    if extended || self.hidden_native_menu_items.is_empty() {
                        return true;
                    }
                    let label = layout::title(id);
                    let raw = id.strip_prefix("ext:").unwrap_or(&label);
                    let key = xfm_platform::menu_label_key;
                    let hidden = hidden.get_or_insert_with(|| {
                        self.hidden_native_menu_items
                            .iter()
                            .map(|name| key(name))
                            .collect()
                    });
                    !hidden.contains(&key(raw))
                        && !hidden.contains(&key(&label))
                        && !hidden.contains(&key(&format!("XFM - {label}")))
                }),
            direct,
            scope,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_popup_cancels_only_unfinished_unclaimed_queries() {
        for (claimed, reply) in [
            (false, None),
            (false, Some(xfm_platform::SHELL_READING)),
            (false, Some(0)),
            (true, Some(0)),
        ] {
            let cancel = Arc::new(AtomicBool::new(false));
            let (send, commands) = mpsc::sync_channel(1);
            let (rows, rx) = async_channel::bounded(1);
            let mut pending = Pending(Some(Query {
                route: 0,
                send,
                cancel: cancel.clone(),
                rx,
                error: None,
            }));
            if let Some(route) = reply {
                rows.try_send((route, Vec::new())).unwrap();
            }
            let query = if claimed { pending.0.take() } else { None };
            drop(pending);
            assert_eq!(cancel.load(Ordering::Acquire), !claimed && reply != Some(0));
            assert!(commands.try_recv().is_err());
            if let Some(query) = query {
                assert_eq!(query.rx.try_recv().unwrap().0, 0);
            }
        }
    }
}
